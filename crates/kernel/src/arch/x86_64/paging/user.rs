use super::{ADDRESS, DEVICE, Frames, PAGE, PRESENT, RO, RW, RX, Tables, W, current_root};
use crate::bsp::Cell;
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};
use kazuos_abi::{
    HEAP_BASE, HEAP_END, INVALID, KDM_MMIO_BASE, KDM_MMIO_END, OUT_OF_MEMORY, SHARED_BASE,
    SHARED_END, SURFACE_MAX_PAGES, SURFACE_STRIDE,
};

pub const BASE: u64 = 0x4000_0000_0000;
pub const END: u64 = BASE + 512 * PAGE;
const U: u64 = 4;
const SLOT: usize = (BASE >> 39) as usize;

// Walk only the private branch of the current CR3. Refuse large or supervisor entries.
fn user_page(addr: u64) -> Option<u64> {
    if !(BASE..BASE + (512 << 30)).contains(&addr) {
        return None;
    }
    let mut table = current_root();
    for shift in [39, 30, 21, 12] {
        // All levels are immutable kernel allocations in the identity map.
        let entry = unsafe {
            (table as *const u64)
                .add(((addr >> shift) & 511) as usize)
                .read_volatile()
        };
        if entry & (PRESENT | U | super::LARGE) != PRESENT | U {
            return None;
        }
        if shift == 12 {
            return Some(entry);
        }
        table = entry & ADDRESS;
    }
    None
}
pub fn copy_bytes(start: u64, len: u64, out: &mut [u8]) -> Option<&[u8]> {
    if start < BASE
        || start.checked_add(len)? > BASE + (512 << 30)
        || len == 0
        || len > out.len() as u64
    {
        return None;
    }
    let result = &mut out[..len as usize];
    // Copy through the supervisor direct map. Never form a reference to user memory.
    for (i, byte) in result.iter_mut().enumerate() {
        let addr = start + i as u64;
        let p = (user_page(addr)? & ADDRESS) | (addr & (PAGE - 1));
        *byte = unsafe { (p as *const u8).read_volatile() };
    }
    Some(result)
}
// Copy kernel bytes into a writable user range. Every page is
// validated present, user and writable before the first write, so a
// bad range changes nothing.
pub fn write_bytes(start: u64, data: &[u8]) -> bool {
    let Some(end) = start.checked_add(data.len() as u64) else {
        return false;
    };
    if start < BASE || end > BASE + (512 << 30) {
        return false;
    }
    let mut addr = start;
    while addr < end {
        match user_page(addr) {
            Some(entry) if entry & W != 0 => {}
            _ => return false,
        }
        addr = (addr & !(PAGE - 1)) + PAGE;
    }
    for (i, byte) in data.iter().enumerate() {
        let addr = start + i as u64;
        let p = (user_page(addr).unwrap() & ADDRESS) | (addr & (PAGE - 1));
        unsafe { (p as *mut u8).write_volatile(*byte) };
    }
    true
}
// Validate a user range without copying: every page present and
// user, and writable when `write` is set. FILE_WRITE checks its
// source this way before a device consumes it, and /dev/zero
// checks its sink before the first zero lands.
fn range_ok(start: u64, len: u64, write: bool) -> bool {
    let Some(end) = start.checked_add(len) else {
        return false;
    };
    if start < BASE || end > BASE + (512 << 30) {
        return false;
    }
    let mut addr = start;
    while addr < end {
        match user_page(addr) {
            Some(entry) if !write || entry & W != 0 => {}
            _ => return false,
        }
        addr = (addr & !(PAGE - 1)) + PAGE;
    }
    true
}
pub fn readable(start: u64, len: u64) -> bool {
    range_ok(start, len, false)
}
pub fn writable(start: u64, len: u64) -> bool {
    range_ok(start, len, true)
}
// Surface grants, keyed by address space root and window ID. The Space
// objects stay with the boot task, so the syscall path resolves a grant
// here instead of borrowing a Space. ID 0 means the caller's own
// writable surface, which is how a client finds its drawing buffer
// without knowing the desktop-chosen window ID. A caller with no
// writable surface falls back to an explicit grant with ID 0, which
// is the read-only peer of the initial shared page.
#[derive(Clone, Copy)]
struct Grant {
    va: u64,
    pages: u64,
    writable: bool,
}
static GRANTS: Cell<BTreeMap<(u64, u64), Grant>> = Cell::new(BTreeMap::new());

pub fn grant(id: u64) -> Option<(u64, u64)> {
    let root = current_root();
    let found = GRANTS.with(|grants| {
        if id == 0 {
            grants
                .iter()
                .find(|((r, _), g)| *r == root && g.writable)
                .map(|(_, g)| *g)
                .or_else(|| grants.get(&(root, 0)).copied())
        } else {
            grants.get(&(root, id)).copied()
        }
    })?;
    // The registry is kernel bookkeeping; confirm the first page is
    // really mapped with the recorded writability before reporting it.
    let first = user_page(found.va)?;
    if (first & W != 0) != found.writable {
        return None;
    }
    Some((found.va, (found.pages * PAGE) << 1 | found.writable as u64))
}

// Dynamic heap allocations, keyed by address space root. The Space
// objects stay with the boot task, so the syscall path tracks its own
// mappings here instead of borrowing a Space. Only the BSP edits these
// tables, the syscall gate runs with interrupts clear, and no entry is
// held across a schedule. Frames come from the published pool, the same
// arrangement the scheduler uses for late stack growth.
struct HeapAlloc {
    va: u64,
    frames: Vec<u64>,
}
struct HeapSpace {
    allocs: Vec<HeapAlloc>,
    // Leaf tables created for the heap region. They stay mapped for
    // reuse after MEM_FREE and are returned when the space is released.
    tables: Vec<u64>,
}
static HEAPS: Cell<BTreeMap<u64, HeapSpace>> = Cell::new(BTreeMap::new());

fn invlpg(va: u64) {
    // The caller just edited this leaf entry in the active tables.
    unsafe { core::arch::asm!("invlpg [{}]", in(reg) va, options(nostack)) }
}

// Walk the active tables to the page directory entry for a heap
// address, creating the directory when `create` is set. Created tables
// are tracked in the heap space and returned at release.
fn heap_dir(space: &mut HeapSpace, frames: &mut Frames, va: u64) -> Result<*mut u64, u64> {
    let root = current_root();
    // Tables are supervisor-owned, and user code cannot edit them.
    unsafe {
        let pdpt_entry = (root as *const u64).add(SLOT).read_volatile();
        if pdpt_entry & (PRESENT | U | super::LARGE) != PRESENT | U {
            return Err(INVALID);
        }
        let pdpt = (pdpt_entry & ADDRESS) as *mut u64;
        let at = pdpt.add(((va - BASE) >> 30) as usize);
        if at.read_volatile() == 0 {
            let table = frames.alloc().ok_or(OUT_OF_MEMORY)?;
            space.tables.push(table);
            (table as *mut u8).write_bytes(0, PAGE as usize);
            at.write_volatile(table | PRESENT | U | W);
        }
        let pd = (at.read_volatile() & ADDRESS) as *mut u64;
        Ok(pd.add(((va >> 21) & 511) as usize))
    }
}

fn heap_leaf(va: u64) -> Option<*mut u64> {
    let mut table = current_root();
    for shift in [39, 30, 21] {
        // All levels are immutable kernel allocations in the identity map.
        let entry = unsafe {
            (table as *const u64)
                .add(((va >> shift) & 511) as usize)
                .read_volatile()
        };
        if entry & (PRESENT | U | super::LARGE) != PRESENT | U {
            return None;
        }
        table = entry & ADDRESS;
    }
    Some((table as *mut u64).wrapping_add(((va >> 12) & 511) as usize))
}

fn map_heap_page(
    space: &mut HeapSpace,
    frames: &mut Frames,
    va: u64,
    physical: u64,
) -> Result<(), u64> {
    map_page(space, frames, va, physical, RW)
}
fn map_page(
    space: &mut HeapSpace,
    frames: &mut Frames,
    va: u64,
    physical: u64,
    flags: u64,
) -> Result<(), u64> {
    let dir = heap_dir(space, frames, va)?;
    // Tables are supervisor-owned, and user code cannot edit them.
    unsafe {
        if dir.read_volatile() == 0 {
            let table = frames.alloc().ok_or(OUT_OF_MEMORY)?;
            space.tables.push(table);
            (table as *mut u8).write_bytes(0, PAGE as usize);
            dir.write_volatile(table | PRESENT | U | W);
        }
    }
    let leaf = heap_leaf(va).ok_or(INVALID)?;
    unsafe {
        if leaf.read_volatile() != 0 {
            return Err(INVALID);
        }
        leaf.write_volatile(physical | PRESENT | U | flags);
    }
    invlpg(va);
    Ok(())
}

// MEM_ALLOC: map `pages` fresh zeroed private RW+NX pages in the heap
// region of the calling process and return the first address.
pub fn mem_alloc(pages: u64) -> Result<u64, u64> {
    if pages == 0 || pages > (HEAP_END - HEAP_BASE) / PAGE {
        return Err(INVALID);
    }
    // Each allocation retains kernel heap metadata (backing list,
    // table list, map nodes). Refuse before allocating when the
    // metadata plus a reserve for cleanup paths cannot fit, so a
    // process looping MEM_ALLOC reports OUT_OF_MEMORY instead of
    // exhausting the fixed kernel heap and panicking.
    let metadata = pages.saturating_mul(16).saturating_add(64 * 1024);
    if (crate::memory::heap::free() as u64) < metadata {
        return Err(OUT_OF_MEMORY);
    }
    let root = current_root();
    HEAPS.with(|heaps| {
        let space = heaps.entry(root).or_insert_with(|| HeapSpace {
            allocs: Vec::new(),
            tables: Vec::new(),
        });
        // First fit over this process's own allocations. The heap region
        // holds nothing else, so tracked ranges are the only collisions.
        let mut va = HEAP_BASE;
        loop {
            let end = va + pages * PAGE;
            if end > HEAP_END {
                return Err(OUT_OF_MEMORY);
            }
            match space
                .allocs
                .iter()
                .find(|a| va < a.va + a.frames.len() as u64 * PAGE && a.va < end)
            {
                Some(conflict) => va = conflict.va + conflict.frames.len() as u64 * PAGE,
                None => break,
            }
        }
        // The boot task owns the frame pool for the whole session and is
        // parked while a user process runs. BSP only, interrupts clear.
        let (_tables, frames) = unsafe { super::take() };
        let mut backing = Vec::new();
        for _ in 0..pages {
            match frames.alloc() {
                Some(p) => {
                    // Zero before granting access to the caller.
                    unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
                    backing.push(p);
                }
                None => {
                    for page in backing {
                        frames.free(page).expect("heap rollback");
                    }
                    return Err(OUT_OF_MEMORY);
                }
            }
        }
        for (i, &p) in backing.iter().enumerate() {
            if let Err(e) = map_heap_page(space, frames, va + i as u64 * PAGE, p) {
                // Roll back the partial mapping. Leaf tables stay
                // tracked for reuse, as after a MEM_FREE.
                for j in 0..i {
                    if let Some(leaf) = heap_leaf(va + j as u64 * PAGE) {
                        unsafe { leaf.write_volatile(0) }
                        invlpg(va + j as u64 * PAGE);
                    }
                }
                for page in backing {
                    frames.free(page).expect("heap rollback");
                }
                return Err(e);
            }
        }
        space.allocs.push(HeapAlloc {
            va,
            frames: backing,
        });
        Ok(va)
    })
}

// MEM_FREE: unmap one exact MEM_ALLOC range of the calling process and
// return its frames. Anything else is INVALID and changes nothing.
pub fn mem_free(va: u64, pages: u64) -> Result<(), u64> {
    if pages == 0
        || pages > (HEAP_END - HEAP_BASE) / PAGE
        || !va.is_multiple_of(PAGE)
        || !(HEAP_BASE..HEAP_END).contains(&va)
        || va + pages * PAGE > HEAP_END
    {
        return Err(INVALID);
    }
    let root = current_root();
    HEAPS.with(|heaps| {
        let space = heaps.get_mut(&root).ok_or(INVALID)?;
        let pos = space
            .allocs
            .iter()
            .position(|a| a.va == va && a.frames.len() as u64 == pages)
            .ok_or(INVALID)?;
        let alloc = space.allocs.swap_remove(pos);
        let (_tables, frames) = unsafe { super::take() };
        for (i, &p) in alloc.frames.iter().enumerate() {
            let at = va + i as u64 * PAGE;
            let leaf = heap_leaf(at).expect("tracked heap mapping");
            // The tracked frame must be the mapped frame. A mismatch is
            // a kernel bookkeeping bug, not user input.
            assert_eq!(unsafe { leaf.read_volatile() } & ADDRESS, p);
            unsafe { leaf.write_volatile(0) }
            invlpg(at);
            frames.free(p).expect("heap page free");
        }
        Ok(())
    })
}

// Frames held by one space's dynamic heap, leaf tables included. The
// session leak check accounts for the desktop heap staying resident.
pub fn heap_pages(root: u64) -> usize {
    HEAPS.with(|heaps| {
        heaps.get(&root).map_or(0, |space| {
            space.tables.len() + space.allocs.iter().map(|a| a.frames.len()).sum::<usize>()
        })
    })
}

// Return every dynamic heap frame of a dying space. The mappings die
// with the tables, so only the frames need accounting here.
fn reclaim_heap(root: u64, frames: &mut Frames) {
    let Some(space) = HEAPS.with(|heaps| heaps.remove(&root)) else {
        return;
    };
    for alloc in space.allocs {
        for page in alloc.frames {
            frames.free(page).expect("heap page reclaim");
        }
    }
    for table in space.tables {
        frames.free(table).expect("heap table reclaim");
    }
}

// KDM MMIO mappings, keyed by address space root like the heap.
// The tracked frames are the device physical pages: they are
// borrowed, never returned to Frames. Only the leaf tables the
// mapping created are kernel frames, reclaimed at release.
static DEVICES: Cell<BTreeMap<u64, HeapSpace>> = Cell::new(BTreeMap::new());

// Map a claimed device range UC+RW+NX into the calling driver at
// a first-fit address in the KDM MMIO region.
pub fn mmio_map(physical: u64, pages: u64) -> Result<u64, u64> {
    if pages == 0 || pages > (KDM_MMIO_END - KDM_MMIO_BASE) / PAGE {
        return Err(INVALID);
    }
    if (crate::memory::heap::free() as u64) < pages.saturating_mul(16).saturating_add(64 * 1024) {
        return Err(OUT_OF_MEMORY);
    }
    let root = current_root();
    DEVICES.with(|devices| {
        let space = devices.entry(root).or_insert_with(|| HeapSpace {
            allocs: Vec::new(),
            tables: Vec::new(),
        });
        let mut va = KDM_MMIO_BASE;
        let mut sorted: Vec<(u64, u64)> = space
            .allocs
            .iter()
            .map(|a| (a.va, a.frames.len() as u64))
            .collect();
        sorted.sort_unstable();
        for (at, count) in sorted {
            if va + pages * PAGE <= at {
                break;
            }
            va = va.max(at + count * PAGE);
        }
        if va + pages * PAGE > KDM_MMIO_END {
            return Err(OUT_OF_MEMORY);
        }
        let (_tables, frames) = unsafe { super::take() };
        let mut mapped = 0;
        let result = (|| {
            for i in 0..pages {
                map_page(space, frames, va + i * PAGE, physical + i * PAGE, DEVICE)?;
                mapped += 1;
            }
            Ok(())
        })();
        if let Err(e) = result {
            for i in 0..mapped {
                let at = va + i * PAGE;
                if let Some(leaf) = heap_leaf(at) {
                    unsafe { leaf.write_volatile(0) }
                    invlpg(at);
                }
            }
            return Err(e);
        }
        space.allocs.push(HeapAlloc {
            va,
            frames: (0..pages).map(|i| physical + i * PAGE).collect(),
        });
        Ok(va)
    })
}
// Unmap one exact MMIO mapping of the caller. The device pages
// themselves are not freed; only the translation goes away.
pub fn mmio_unmap(va: u64, pages: u64) -> Result<(), u64> {
    let root = current_root();
    DEVICES.with(|devices| {
        let space = devices.get_mut(&root).ok_or(INVALID)?;
        let pos = space
            .allocs
            .iter()
            .position(|a| a.va == va && a.frames.len() as u64 == pages)
            .ok_or(INVALID)?;
        space.allocs.swap_remove(pos);
        for i in 0..pages {
            let at = va + i * PAGE;
            let leaf = heap_leaf(at).expect("tracked device mapping");
            unsafe { leaf.write_volatile(0) }
            invlpg(at);
        }
        Ok(())
    })
}
fn reclaim_device(root: u64, frames: &mut Frames) {
    let Some(space) = DEVICES.with(|devices| devices.remove(&root)) else {
        return;
    };
    for table in space.tables {
        frames.free(table).expect("device table reclaim");
    }
}

struct Shared {
    va: u64,
    pages: Rc<Vec<u64>>,
}

pub struct Space {
    pages: Vec<u64>,
    shared: BTreeMap<u64, Shared>,
    // Page directories by GiB index within the user branch. Index 0 is
    // installed at creation; higher directories appear on demand as
    // surfaces and heap regions are mapped, and stay for reuse.
    dirs: BTreeMap<u64, u64>,
}
impl Space {
    pub fn root(&self) -> u64 {
        self.pages[0]
    }
    pub fn new(kernel: &Tables, frames: &mut Frames) -> Result<Self, &'static str> {
        let mut space = Self {
            pages: Vec::new(),
            shared: BTreeMap::new(),
            dirs: BTreeMap::new(),
        };
        for _ in 0..4 {
            let Some(p) = frames.alloc() else {
                space.release(frames);
                return Err("address space OOM");
            };
            // The identity map covers the new frame, with no live references.
            unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
            space.pages.push(p);
        }
        space.dirs.insert(0, space.pages[2]);
        // Share supervisor-only PML4 entries and install one private 2 MiB window.
        unsafe {
            let root = space.root() as *mut u64;
            for i in 0..512 {
                let e = (kernel.root as *const u64).add(i).read_volatile();
                assert_eq!(e & U, 0);
                root.add(i).write(e);
            }
            assert_eq!(root.add(SLOT).read(), 0, "user range overlaps kernel map");
            for i in 0..3 {
                (space.pages[i] as *mut u64)
                    .add(if i == 0 { SLOT } else { 0 })
                    .write(space.pages[i + 1] | PRESENT | W | U);
            }
        }
        Ok(space)
    }

    pub fn page(
        &mut self,
        frames: &mut Frames,
        v: u64,
        rights: u64,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        if !(BASE..END).contains(&v)
            || !v.is_multiple_of(PAGE)
            || bytes.len() > PAGE as usize
            || !matches!(rights, RX | RW | RO)
        {
            return Err("invalid user page");
        }
        // Private, inactive leaf table. Never publish a page before initialization.
        unsafe {
            let slot = (self.pages[3] as *mut u64).add(((v - BASE) / PAGE) as usize);
            if slot.read() & PRESENT != 0 {
                return Err("overlapping user pages");
            }
            let p = frames.alloc().ok_or("user page OOM")?;
            self.pages.push(p);
            (p as *mut u8).write_bytes(0, PAGE as usize);
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
            slot.write((p & ADDRESS) | U | PRESENT | rights);
        }
        Ok(())
    }

    // Leaf entry for an address in this inactive space, creating the
    // page directory and leaf table on demand when `create` is set.
    // Tables are supervisor-owned and tracked in `pages` for release;
    // they stay mapped for reuse after individual pages are unmapped.
    fn leaf(
        &mut self,
        frames: &mut Frames,
        v: u64,
        create: bool,
    ) -> Result<Option<*mut u64>, &'static str> {
        assert_ne!(current_root(), self.root());
        let gib = (v - BASE) >> 30;
        let pd = match self.dirs.get(&gib) {
            Some(&pd) => pd,
            None if create => {
                let page = frames.alloc().ok_or("user table OOM")?;
                self.pages.push(page);
                // The identity map covers the new frame, with no live references.
                unsafe {
                    (page as *mut u8).write_bytes(0, PAGE as usize);
                    (self.pages[1] as *mut u64)
                        .add(gib as usize)
                        .write(page | PRESENT | U | W);
                }
                self.dirs.insert(gib, page);
                page
            }
            None => return Ok(None),
        };
        // Tables are supervisor-owned, and user code cannot edit descriptor addresses.
        unsafe {
            let entry = (pd as *mut u64).add(((v >> 21) & 511) as usize);
            if entry.read() == 0 {
                if !create {
                    return Ok(None);
                }
                let page = frames.alloc().ok_or("user table OOM")?;
                self.pages.push(page);
                (page as *mut u8).write_bytes(0, PAGE as usize);
                entry.write(page | PRESENT | U | W);
            }
            let table = entry.read() & ADDRESS;
            Ok(Some((table as *mut u64).add(((v >> 12) & 511) as usize)))
        }
    }

    // Only inactive spaces may gain mappings outside the private window.
    fn extra(
        &mut self,
        frames: &mut Frames,
        v: u64,
        physical: u64,
        rights: u64,
    ) -> Result<(), &'static str> {
        if !(END..BASE + (512 << 30)).contains(&v) || !(v | physical).is_multiple_of(PAGE) {
            return Err("bad extra mapping");
        }
        let slot = self.leaf(frames, v, true)?.expect("created leaf");
        // The leaf table is supervisor-owned in the kernel direct map.
        unsafe {
            if slot.read() != 0 {
                return Err("extra mapping collision");
            }
            slot.write(physical | PRESENT | U | rights);
        }
        Ok(())
    }

    fn unmap_extra(&mut self, frames: &mut Frames, v: u64, count: u64) {
        for i in 0..count {
            let at = v + i * PAGE;
            let slot = self
                .leaf(frames, at, false)
                .expect("leaf lookup")
                .expect("tracked surface mapping");
            // Only the supervisor can edit this private leaf entry.
            unsafe { slot.write(0) }
        }
    }

    // Both processes must be inactive. The surface address is allocated
    // first-fit in the shared region from the reader's live grants, so
    // the same address names the surface in both spaces and a closed
    // window's address is reused by a later one. Physical memory, not
    // the layout, is what runs out first.
    pub fn share(
        &mut self,
        reader: &mut Space,
        frames: &mut Frames,
        id: u64,
        count: u64,
    ) -> Result<(), &'static str> {
        if !(1..=SURFACE_MAX_PAGES).contains(&count) {
            return Err("invalid grant");
        }
        if self.shared.contains_key(&id) || reader.shared.contains_key(&id) {
            return Err("grant already exists");
        }
        let mut ranges: Vec<(u64, u64)> = reader
            .shared
            .values()
            .chain(self.shared.values())
            .map(|s| (s.va, s.va + SURFACE_STRIDE))
            .collect();
        ranges.sort_unstable();
        let mut va = SHARED_BASE;
        for (start, end) in ranges {
            if va + SURFACE_STRIDE <= start {
                break;
            }
            va = va.max(end);
        }
        if va + SURFACE_STRIDE > SHARED_END {
            return Err("shared address space OOM");
        }
        let mut backing = Vec::new();
        for _ in 0..count {
            let Some(p) = frames.alloc() else {
                for page in backing {
                    frames.free(page)?
                }
                return Err("shared buffer OOM");
            };
            // Zero before granting access to either address space.
            unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
            backing.push(p);
        }
        let pages = Rc::new(backing);
        let map = |space: &mut Space, rights: u64, frames: &mut Frames| {
            for (i, &p) in pages.iter().enumerate() {
                space.extra(frames, va + i as u64 * PAGE, p, rights)?;
            }
            Ok::<(), &'static str>(())
        };
        if let Err(e) = map(self, RW, frames) {
            self.unmap_extra(frames, va, count);
            for page in Rc::into_inner(pages).expect("unshared backing") {
                frames.free(page).expect("shared rollback");
            }
            return Err(e);
        }
        if let Err(e) = map(reader, RO, frames) {
            reader.unmap_extra(frames, va, count);
            self.unmap_extra(frames, va, count);
            for page in Rc::into_inner(pages).expect("unshared backing") {
                frames.free(page).expect("shared rollback");
            }
            return Err(e);
        }
        self.shared.insert(
            id,
            Shared {
                va,
                pages: pages.clone(),
            },
        );
        reader.shared.insert(id, Shared { va, pages });
        GRANTS.with(|grants| {
            grants.insert(
                (self.root(), id),
                Grant {
                    va,
                    pages: count,
                    writable: true,
                },
            );
            grants.insert(
                (reader.root(), id),
                Grant {
                    va,
                    pages: count,
                    writable: false,
                },
            );
        });
        Ok(())
    }

    // Grow a live surface to `count` pages at its existing address.
    // Both processes must be inactive. The surface never shrinks:
    // pages stay mapped as a high-water mark until the window
    // closes, so a client still drawing at the old size can never
    // fault on a page the resize took away, and the address both
    // sides already hold stays valid. Returns the pages added.
    pub fn grow_shared(
        &mut self,
        reader: &mut Space,
        frames: &mut Frames,
        id: u64,
        count: u64,
    ) -> Result<u64, &'static str> {
        if !(1..=SURFACE_MAX_PAGES).contains(&count) {
            return Err("invalid grant");
        }
        let (va, old) = {
            let mine = self.shared.get(&id).ok_or("no such grant")?;
            let theirs = reader.shared.get(&id).ok_or("no such grant")?;
            assert_eq!(mine.va, theirs.va);
            assert_eq!(mine.pages.len(), theirs.pages.len());
            assert_eq!(Rc::strong_count(&mine.pages), 2);
            (mine.va, mine.pages.len() as u64)
        };
        if count <= old {
            return Ok(0);
        }
        let added = count - old;
        // The grown backing list is cloned into a fresh Rc, so the
        // kernel heap transiently holds both lists. Refuse up front
        // when heap or frames cannot cover the growth plus reserve,
        // keeping the old surface instead of panicking.
        if (crate::memory::heap::free() as u64) < 128 * 1024 + added * 32
            || frames.stats().0 / PAGE < added + 256
        {
            return Err("shared buffer OOM");
        }
        let mut fresh = Vec::new();
        for _ in 0..added {
            let Some(p) = frames.alloc() else {
                for page in fresh {
                    frames.free(page).expect("shared rollback");
                }
                return Err("shared buffer OOM");
            };
            // Zero before granting access to either address space, so
            // the grown region composites as transparent until drawn.
            unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
            fresh.push(p);
        }
        // Map the new pages into both spaces. On failure unmap only
        // the pages that actually landed and return the frames; the
        // old surface is untouched either way.
        let mut mapped = [0u64; 2];
        let mut failure = None;
        for (side, (space, rights)) in [(&mut *self, RW), (&mut *reader, RO)]
            .into_iter()
            .enumerate()
        {
            for (i, &page) in fresh.iter().enumerate() {
                match space.extra(frames, va + (old + i as u64) * PAGE, page, rights) {
                    Ok(()) => mapped[side] += 1,
                    Err(e) => {
                        failure = Some(e);
                        break;
                    }
                }
            }
            if failure.is_some() {
                break;
            }
        }
        if let Some(e) = failure {
            self.unmap_extra(frames, va + old * PAGE, mapped[0]);
            reader.unmap_extra(frames, va + old * PAGE, mapped[1]);
            for page in fresh {
                frames.free(page).expect("shared rollback");
            }
            return Err(e);
        }
        let mut backing = (*self.shared[&id].pages).clone();
        backing.extend_from_slice(&fresh);
        let pages = Rc::new(backing);
        self.shared.get_mut(&id).expect("grant").pages = pages.clone();
        reader.shared.get_mut(&id).expect("grant").pages = pages;
        GRANTS.with(|grants| {
            for root in [self.root(), reader.root()] {
                if let Some(grant) = grants.get_mut(&(root, id)) {
                    grant.pages = count;
                }
            }
        });
        Ok(added)
    }

    // This space is parked on another CR3. Its peer still owns the backing.
    // CR3 reload on resume invalidates the non-global user translation.
    // Leaf tables stay mapped for reuse by a later surface at this address.
    pub fn revoke_grant(&mut self, frames: &mut Frames, id: u64) {
        assert_ne!(current_root(), self.root());
        let shared = self.shared.remove(&id).expect("shared grant");
        assert_eq!(Rc::strong_count(&shared.pages), 2);
        self.unmap_extra(frames, shared.va, shared.pages.len() as u64);
        GRANTS.with(|grants| {
            grants.remove(&(self.root(), id));
        });
    }

    pub fn owned_bytes(&self) -> u64 {
        self.pages.len() as u64 * PAGE
    }

    pub fn display(
        &mut self,
        frames: &mut Frames,
        f: &kazuos_boot_protocol::Framebuffer,
    ) -> Result<(), &'static str> {
        let visible = u64::from(f.stride) * u64::from(f.height) * 4;
        let bytes = visible.next_multiple_of(PAGE);
        if f.width < 640
            || f.height < 480
            || bytes > f.memory.bytes
            || bytes > 64 * 1024 * 1024
            || !f.memory.start.is_multiple_of(PAGE)
        {
            return Err("unsupported GOP geometry/alignment");
        }
        for off in (0..bytes).step_by(PAGE as usize) {
            // UC on both aliases. The aperture is borrowed and never returned to Frames.
            self.extra(
                frames,
                kazuos_abi::SCANOUT + off,
                f.memory.start + off,
                super::DEVICE,
            )?;
        }
        let scratch = u64::from(f.width) * u64::from(f.height) * 8;
        if scratch > 64 * 1024 * 1024 {
            return Err("display scratch too large");
        }
        for off in (0..scratch).step_by(PAGE as usize) {
            let p = frames.alloc().ok_or("compositor OOM")?;
            self.pages.push(p);
            // The desktop receives zeroed, private WB memory for composition.
            unsafe { (p as *mut u8).write_bytes(0, PAGE as usize) }
            self.extra(frames, kazuos_abi::WORK + off, p, RW)?;
        }
        Ok(())
    }

    pub fn release(self, frames: &mut Frames) {
        // A partial allocation may have failed before even acquiring a root.
        if let Some(&root) = self.pages.first() {
            assert_ne!(current_root(), root);
            // Dynamic heap pages are reclaimed here, whether the process
            // freed them itself or not.
            reclaim_heap(root, frames);
            reclaim_device(root, frames);
            GRANTS.with(|grants| grants.retain(|(r, _), _| *r != root));
        }
        // Reap after join; only the last address space returns the shared frames.
        for (_, region) in self.shared.into_iter() {
            if let Some(pages) = Rc::into_inner(region.pages) {
                for page in pages {
                    frames.free(page).expect("shared page")
                }
            }
        }
        for p in self.pages {
            frames.free(p).expect("private page")
        }
    }
}
