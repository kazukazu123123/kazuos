use super::{ADDRESS, Frames, PAGE, PRESENT, RO, RW, RX, Tables, W, current_root};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    vec::Vec,
};
use kazuos_abi::{SHARED_BASE, SLOT_SIZE, SURFACE_SLOTS};

pub const BASE: u64 = 0x4000_0000_0000;
pub const END: u64 = BASE + 512 * PAGE;
const U: u64 = 4;
const SLOT: usize = (BASE >> 39) as usize;

// Walk only the private branch of the current CR3. Refuse large or supervisor entries.
fn user_page(addr: u64) -> Option<u64> {
    if !(BASE..BASE + (1 << 30)).contains(&addr) {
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
pub fn copy_path(start: u64, len: u64, out: &mut [u8; 64]) -> Option<&[u8]> {
    copy_bytes(start, len, out)
}
pub fn copy_bytes(start: u64, len: u64, out: &mut [u8]) -> Option<&[u8]> {
    if start < BASE || start.checked_add(len)? > END || len == 0 || len > out.len() as u64 {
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
pub fn grant(index: u64) -> Option<(u64, u64)> {
    if index >= SURFACE_SLOTS as u64 {
        return None;
    }
    // The bound above keeps this inside the shared region of the layout.
    let base = SHARED_BASE + index * SLOT_SIZE;
    let first = user_page(base)?;
    let pages = (0..512)
        .take_while(|i| user_page(base + i * PAGE).is_some())
        .count();
    Some((pages as u64 * PAGE, (first & W != 0) as u64))
}

pub struct Space {
    pages: Vec<u64>,
    shared: BTreeMap<u64, Rc<Vec<u64>>>,
    cache: BTreeSet<u64>,
}
impl Space {
    pub fn root(&self) -> u64 {
        self.pages[0]
    }
    pub fn new(kernel: &Tables, frames: &mut Frames) -> Result<Self, &'static str> {
        let mut space = Self {
            pages: Vec::new(),
            shared: BTreeMap::new(),
            cache: BTreeSet::new(),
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

    // The private directory spans 1 GiB. Only inactive spaces may gain mappings.
    fn extra(
        &mut self,
        frames: &mut Frames,
        v: u64,
        physical: u64,
        rights: u64,
    ) -> Result<(), &'static str> {
        assert_ne!(current_root(), self.root());
        if !(END..BASE + (1 << 30)).contains(&v) || !(v | physical).is_multiple_of(PAGE) {
            return Err("bad extra mapping");
        }
        // Tables are supervisor-owned, and user code cannot edit descriptor addresses.
        unsafe {
            let pd = (self.pages[2] as *mut u64).add(((v - BASE) >> 21) as usize);
            if pd.read() == 0 {
                let page = frames.alloc().ok_or("user table OOM")?;
                self.pages.push(page);
                (page as *mut u8).write_bytes(0, PAGE as usize);
                pd.write(page | PRESENT | U | W)
            }
            let slot = ((pd.read() & ADDRESS) as *mut u64).add(((v >> 12) & 511) as usize);
            if slot.read() != 0 {
                return Err("extra mapping collision");
            }
            slot.write(physical | PRESENT | U | rights);
        }
        Ok(())
    }

    // Both processes must be inactive. Build the writable side first so a
    // failed launch never leaves a partial mapping in the parked reader.
    pub fn share(
        &mut self,
        reader: &mut Space,
        frames: &mut Frames,
        index: u64,
        count: u64,
        cache: bool,
    ) -> Result<(), &'static str> {
        if !(1..=512).contains(&count) || index >= SURFACE_SLOTS as u64 {
            return Err("invalid grant");
        }
        let slot = index as usize;
        if self.shared.contains_key(&index) || reader.shared.contains_key(&index) {
            return Err("grant already exists");
        }
        if cache && !reader.cache.contains(&index) {
            // The reader's snapshot cache pages for this slot are mapped on
            // first use instead of being reserved up front, and stay mapped
            // for reuse after the client closes. A private stable snapshot
            // keeps client writes out of the scene.
            for i in 0..kazuos_abi::SURFACE_PAGES {
                let page = frames.alloc().ok_or("cache OOM")?;
                reader.pages.push(page);
                unsafe { (page as *mut u8).write_bytes(0, PAGE as usize) }
                reader.extra(
                    frames,
                    kazuos_abi::CACHE + index * SLOT_SIZE + i * PAGE,
                    page,
                    RW,
                )?;
            }
            reader.cache.insert(index);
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
        self.shared.insert(index, pages.clone());
        let base = SHARED_BASE + index * SLOT_SIZE;
        for (i, &p) in pages.iter().enumerate() {
            self.extra(frames, base + i as u64 * PAGE, p, RW)?;
        }
        // Exactly one dedicated leaf table per 2 MiB reader slot. Publish
        // the directory entry only after all read-only PTEs have been filled.
        assert_ne!(reader.root(), current_root());
        let dir = reader.grant_dir(slot);
        // The private page directory is in the kernel direct map.
        unsafe {
            if dir.read() != 0 {
                return Err("occupied reader slot");
            }
            let table = frames.alloc().ok_or("reader table OOM")?;
            reader.pages.push(table);
            (table as *mut u8).write_bytes(0, PAGE as usize);
            for (i, &p) in pages.iter().enumerate() {
                (table as *mut u64).add(i).write(p | PRESENT | U | RO);
            }
            reader.shared.insert(index, pages);
            dir.write(table | PRESENT | U | W);
        }
        Ok(())
    }

    fn grant_dir(&self, slot: usize) -> *mut u64 {
        let v = SHARED_BASE + slot as u64 * SLOT_SIZE;
        (self.pages[2] as *mut u64).wrapping_add(((v - BASE) >> 21) as usize)
    }

    // This space is parked on another CR3. Its peer still owns the backing.
    // CR3 reload on resume invalidates the non-global user translation.
    pub fn revoke_grant(&mut self, frames: &mut Frames, slot: usize) {
        assert_ne!(current_root(), self.root());
        let shared = self.shared.remove(&(slot as u64)).expect("shared grant");
        assert_eq!(Rc::strong_count(&shared), 2);
        let dir = self.grant_dir(slot);
        // Only the supervisor can edit this private directory entry.
        let table = unsafe { dir.replace(0) } & ADDRESS;
        let pos = self
            .pages
            .iter()
            .position(|&p| p == table)
            .expect("reader table");
        assert!(pos >= 4);
        self.pages.swap_remove(pos);
        frames.free(table).expect("reader table free");
    }

    pub fn cache_pages(&self) -> usize {
        // Surface pages plus one leaf table per cached slot.
        self.cache.len() * (kazuos_abi::SURFACE_PAGES as usize + 1)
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
        if scratch > kazuos_abi::CACHE - kazuos_abi::WORK {
            return Err("display scratch too large");
        }
        // Snapshot caches are mapped lazily at first grant, so unused
        // surface slots cost nothing until a window actually exists.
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
        }
        // Reap after join; only the last address space returns the shared frames.
        for (_, region) in self.shared.into_iter() {
            if let Some(pages) = Rc::into_inner(region) {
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
