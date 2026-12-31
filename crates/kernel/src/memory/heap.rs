use super::Frames;
use crate::arch::paging::{RW, Tables};
use alloc::{boxed::Box, vec::Vec};
use core::{
    alloc::{GlobalAlloc, Layout},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};
use kazuos_boot_protocol::PAGE;
use linked_list_allocator::LockedHeap;

const START: u64 = 0xffff_a000_0000_0000;
// The heap starts at 2 MiB and grows on demand by pinning fresh
// frames right after the current top, up to a 32 MiB cap. The whole
// range stays inside one page directory (START is 1 GiB aligned),
// so growth only adds leaf tables under the shared supervisor
// branch and every existing address space sees the new pages
// without a root update. Growth stops while 1 MiB of frames
// remain, matching the launch frame reserve, so heap metadata
// can never starve surfaces, stacks and page tables.
const INITIAL: usize = 2 * 1024 * 1024;
const MAX: usize = 32 * 1024 * 1024;
const CHUNK: usize = 1024 * 1024;
// Grow before the arena runs dry, not only after an allocation
// fails. Keeping at least this much free after every allocation
// (whenever growth is possible) preserves the headroom the
// launch and resize pre-checks rely on to report OUT_OF_MEMORY
// instead of reaching the alloc error handler.
const LOW_WATER: usize = 256 * 1024;
const FRAME_RESERVE_PAGES: u64 = 256;

static HEAP: LockedHeap = LockedHeap::empty();
static CAPACITY: AtomicUsize = AtomicUsize::new(0);
// Pinned frames backing the arena, leaf tables included. The
// session leak checks account for growth through this count.
static PINNED_PAGES: AtomicUsize = AtomicUsize::new(0);
static GROWING: AtomicBool = AtomicBool::new(false);
struct PreemptSafe;
#[global_allocator]
static ALLOCATOR: PreemptSafe = PreemptSafe;
// The BSP must never preempt a heap lock holder. Growth runs with
// interrupts masked, takes no other lock and allocates nothing,
// so it is safe while the caller holds a bsp::Cell borrow or a
// Frames reference: it only pins frames, maps the reserved heap
// range and extends the arena, none of which the caller can be
// using concurrently on the single BSP.
unsafe impl GlobalAlloc for PreemptSafe {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        crate::arch::interrupts::without_interrupts(|| {
            let mut ptr = unsafe { HEAP.alloc(l) };
            // A failed allocation grows the arena and retries.
            // Each round adds at least one chunk, and extend
            // coalesces with a hole at the old top, so repeated
            // growth also repairs fragmentation at the top end.
            while ptr.is_null() && grow(l.size().saturating_add(l.align())) {
                ptr = unsafe { HEAP.alloc(l) };
            }
            if !ptr.is_null() && HEAP.lock().free() < LOW_WATER {
                grow(CHUNK);
            }
            ptr
        })
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        crate::arch::interrupts::without_interrupts(|| unsafe { HEAP.dealloc(p, l) })
    }
}

// Pin and map one more chunk after the current top and hand it to
// the allocator. Returns false when the cap is reached, the frame
// reserve would be touched, or the kernel tables are not
// published yet (early boot, where the initial arena must do).
fn grow(needed: usize) -> bool {
    if GROWING.swap(true, Relaxed) {
        return false;
    }
    let grown = grow_inner(needed);
    GROWING.store(false, Relaxed);
    grown
}

fn grow_inner(needed: usize) -> bool {
    let capacity = CAPACITY.load(Relaxed);
    if capacity == 0 || capacity >= MAX {
        return false;
    }
    let want = needed
        .next_multiple_of(PAGE as usize)
        .max(CHUNK)
        .min(MAX - capacity);
    // The owners live in the boot task. Growth runs on the BSP
    // with interrupts masked and never blocks, so no second
    // editor can interleave, matching the scheduler stack path.
    let Some((pt, frames)) = (unsafe { crate::arch::paging::try_take() }) else {
        return false;
    };
    // Pre-check every frame this round can pin: the chunk pages
    // plus at most one new leaf table, keeping the frame reserve
    // intact. With interrupts masked nothing else consumes
    // frames in between, so the pin calls below cannot fail.
    let pages = (want / PAGE as usize) as u64;
    if frames.stats().0 / PAGE < pages + 2 + FRAME_RESERVE_PAGES {
        return false;
    }
    let tables = pt.created_tables();
    for offset in (capacity..capacity + want).step_by(PAGE as usize) {
        let p = frames.pin();
        // Dedicated heap pages, not reachable by the frame free path.
        unsafe { pt.map(frames, START + offset as u64, p, RW, false) }
    }
    PINNED_PAGES.fetch_add(pages as usize + pt.created_tables() - tables, Relaxed);
    // The new range is mapped writable, directly after the old
    // top, and owned by the allocator for the rest of the session.
    unsafe { HEAP.lock().extend(want) }
    CAPACITY.store(capacity + want, Relaxed);
    true
}

pub fn init(pt: &mut Tables, frames: &mut Frames) {
    for offset in (0..INITIAL).step_by(PAGE as usize) {
        let p = frames.pin();
        // Dedicated heap pages, not reachable by the frame free path.
        unsafe { pt.map(frames, START + offset as u64, p, RW, false) }
    }
    // The entire range is writable and exclusively owned by GlobalAlloc.
    unsafe { HEAP.lock().init(START as *mut u8, INITIAL) }
    CAPACITY.store(INITIAL, Relaxed);
    PINNED_PAGES.store(INITIAL / PAGE as usize, Relaxed);
}
pub fn used() -> usize {
    crate::arch::interrupts::without_interrupts(|| HEAP.lock().used())
}
pub fn capacity() -> usize {
    CAPACITY.load(Relaxed)
}
pub fn pinned_pages() -> usize {
    PINNED_PAGES.load(Relaxed)
}
pub fn free() -> usize {
    capacity().saturating_sub(used())
}

pub fn verify() {
    #[repr(align(4096))]
    struct Aligned(u64);
    let before = used();
    {
        let data = Box::new(Aligned(0xfeed));
        assert_eq!(core::ptr::from_ref(&*data) as usize % 4096, 0);
        let list: Vec<_> = (0..256).map(|i| data.0 + i).collect();
        assert_eq!(list[255], 0xffec);
        assert!(used() > before);
    }
    assert_eq!(used(), before);
    let too_large = Layout::from_size_align(MAX + PAGE as usize, 16).unwrap();
    // A valid layout exceeding total capacity must be rejected without panicking.
    assert!(unsafe { HEAP.alloc(too_large) }.is_null());
    log!(
        "INFO",
        "heap alloc/free/align/OOM OK; used={}/{} bytes",
        used(),
        capacity()
    );
}

// Growth needs the published kernel tables, so this runs after
// scheduler init in test builds. It pins a few extra MiB for the
// rest of the test session, which the session leak baseline then
// includes, and proves the arena passes the old fixed 2 MiB cap
// and that a fragmented arena still serves a large request.
#[cfg(feature = "selftest")]
pub fn verify_growth() {
    let before = used();
    let start_capacity = capacity();
    let mut big = Vec::new();
    big.resize(3 * 1024 * 1024, 0x5au8);
    assert!(capacity() > start_capacity, "heap did not grow");
    assert!(big.iter().step_by(PAGE as usize).all(|&b| b == 0x5a));
    drop(big);
    // Fragment the arena with interleaved live and freed blocks,
    // then ask for more than any single hole can serve.
    let mut blocks: Vec<Vec<u8>> = (0..64).map(|_| alloc::vec![0xa5u8; 64 * 1024]).collect();
    for block in blocks.iter_mut().step_by(2) {
        *block = Vec::new();
    }
    let mut large = Vec::new();
    large.resize(1024 * 1024, 0x3cu8);
    assert!(large.iter().step_by(PAGE as usize).all(|&b| b == 0x3c));
    drop(large);
    drop(blocks);
    assert_eq!(used(), before);
    log!("INFO", "heap growth OK; capacity={} bytes", capacity());
}

#[alloc_error_handler]
fn oom(layout: Layout) -> ! {
    panic!(
        "heap exhausted: {layout:?} used={} capacity={}",
        used(),
        capacity()
    )
}
