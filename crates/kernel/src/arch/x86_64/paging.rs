use crate::memory::Frames;
use kazuos_boot_protocol::PAGE;
use x86_64::{
    PhysAddr, VirtAddr,
    instructions::tlb,
    registers::control::{Cr3, Cr3Flags},
    structures::paging::PhysFrame,
};

const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const PRESENT: u64 = 1;
const W: u64 = 2;
const NX: u64 = 1 << 63;
const LARGE: u64 = 128;
pub const BIG: u64 = PAGE * 512;
pub const RX: u64 = 0;
pub const RO: u64 = NX;
pub const RW: u64 = NX | W;
pub const DEVICE: u64 = RW | 0x18;

pub struct Tables {
    root: u64,
    active: bool,
    // Intermediate tables created by the walker. They are pinned and
    // never reclaimed, so leak checks account for their growth. The
    // walker only borrows the tables, hence the Cell.
    created: core::cell::Cell<usize>,
}

fn table(frames: &mut Frames) -> u64 {
    let p = frames.pin();
    // Fresh, exclusively held frame in the identity-mapped conventional RAM window.
    unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
    p
}

pub mod user;

pub fn current_root() -> u64 {
    Cr3::read().0.start_address().as_u64()
}

// Kernel page tables and frames, published after init for late stack
// and heap growth. The owners live in the boot task for the whole
// session. Only the BSP edits them, with interrupts masked, and a
// borrower never uses its own reference across a growth call.
static mut TABLES: *mut Tables = core::ptr::null_mut();
static mut FRAMES: *mut Frames = core::ptr::null_mut();
pub unsafe fn publish(tables: *mut Tables, frames: *mut Frames) {
    unsafe {
        TABLES = tables;
        FRAMES = frames;
    }
}
pub unsafe fn take() -> (&'static mut Tables, &'static mut Frames) {
    unsafe { (&mut *TABLES, &mut *FRAMES) }
}
// Like take, but None before publication. Heap growth uses this so
// early boot allocations simply fail instead of dereferencing null.
pub unsafe fn try_take() -> Option<(&'static mut Tables, &'static mut Frames)> {
    unsafe {
        if TABLES.is_null() || FRAMES.is_null() {
            None
        } else {
            Some((&mut *TABLES, &mut *FRAMES))
        }
    }
}
/// The root must share the entire supervisor map and outlive the scheduled thread.
pub unsafe fn switch(root: u64) {
    if current_root() != root {
        let frame = PhysFrame::from_start_address(PhysAddr::new(root)).unwrap();
        unsafe { Cr3::write(frame, Cr3Flags::empty()) }
    }
}
impl Tables {
    pub fn new(frames: &mut Frames) -> Self {
        Self {
            root: table(frames),
            active: false,
            created: core::cell::Cell::new(0),
        }
    }
    pub fn created_tables(&self) -> usize {
        self.created.get()
    }

    // Only addresses installed by this walker can be followed. Pinned table
    // frames are never freed, and the BSP is the single page-table editor.
    fn walk(&self, v: u64, depth: u32, mut frames: Option<&mut Frames>) -> Option<(*mut u64, u32)> {
        VirtAddr::try_new(v).ok()?;
        let mut addr = self.root;
        for shift in [39, 30, 21, 12] {
            let slot = (addr as *mut u64).wrapping_add(((v >> shift) & 511) as usize);
            let value = unsafe { slot.read_volatile() };
            if shift == depth || value & LARGE != 0 {
                return Some((slot, shift));
            }
            addr = if value & PRESENT == 0 {
                let next = table(frames.as_deref_mut()?);
                self.created.set(self.created.get() + 1);
                unsafe { slot.write_volatile(next | PRESENT | W) }
                next
            } else {
                value & ADDRESS
            };
        }
        None
    }

    /// The caller owns the mapping and must preserve Rust aliasing and device cache types.
    pub unsafe fn map(&mut self, frames: &mut Frames, v: u64, p: u64, flags: u64, big: bool) {
        let depth = if big { 21 } else { 12 };
        assert_eq!((v | p) & ((1 << depth) - 1), 0, "misaligned mapping");
        assert_eq!(p & !ADDRESS, 0);
        let (slot, shift) = self
            .walk(v, depth, Some(frames))
            .expect("invalid virtual address");
        assert_eq!(shift, depth, "huge page collision");
        unsafe {
            assert_eq!(slot.read_volatile(), 0, "mapping already exists: {v:#x}");
            slot.write_volatile(p | flags | PRESENT | if big { LARGE } else { 0 });
        }
        if self.active {
            tlb::flush(VirtAddr::new(v))
        }
    }
    pub fn translate(&self, v: u64) -> Option<(u64, u64)> {
        let (slot, shift) = self.walk(v, 12, None)?;
        // The walker only returns initialized entries in pinned tables.
        let value = unsafe { slot.read_volatile() };
        (value & PRESENT != 0).then_some((
            (value & ADDRESS) | (v & ((1 << shift) - 1)),
            value & !(ADDRESS | PRESENT | LARGE | 0x60),
        ))
    }
    /// No active references may depend on the removed 4 KiB mapping.
    pub unsafe fn unmap(&mut self, v: u64) -> Option<u64> {
        let (slot, shift) = self.walk(v, 12, None)?;
        if shift != 12 || !v.is_multiple_of(PAGE) {
            return None;
        }
        let p = self.translate(v)?.0;
        unsafe { slot.write_volatile(0) }
        if self.active {
            tlb::flush(VirtAddr::new(v))
        }
        Some(p)
    }

    /// The new tree must cover all live code, stack, descriptors and data.
    pub unsafe fn activate(&mut self) {
        let root = PhysFrame::from_start_address(PhysAddr::new(self.root)).unwrap();
        unsafe { Cr3::write(root, Cr3Flags::empty()) }
        self.active = true;
    }
}
