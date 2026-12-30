use crate::boot::{overlaps, regions, reserved};
use kazuos_boot_protocol::{BootInfo, PAGE, Range};

const FREE: u8 = 1;
const OWNED: u8 = 2;
const MIN: u64 = 1024 * 1024;

pub struct Frames {
    state: &'static mut [u8],
    cursor: usize,
    capacity: usize,
    used: usize,
}

fn usable(info: &BootInfo) -> impl Iterator<Item = Range> + '_ {
    // Only conventional, write-back RAM. Reject runtime and protected attributes.
    regions(info)
        .iter()
        .filter(|r| {
            r.kind == 7
                && r.attributes & 8 != 0
                && r.attributes & ((1 << 63) | 0x1000 | 0x2000 | 0x20000) == 0
                && r.range.end().unwrap() <= 1 << 47
        })
        .map(|r| r.range)
        .filter(|r| r.end().unwrap() > MIN)
}

impl Frames {
    /// Requires a validated firmware map and exclusive ownership of free RAM.
    pub unsafe fn new(info: &'static BootInfo) -> Self {
        let end = usable(info)
            .map(|r| r.end().unwrap())
            .max()
            .expect("no conventional RAM");
        let bytes = (end / PAGE).next_multiple_of(PAGE);
        let excluded = reserved(info);
        let blocked = |m| excluded.iter().any(|&x| overlaps(x, m)) || m.contains(info.rsdp);
        let metadata = usable(info)
            .map(|r| (r.start.max(MIN), r.end().unwrap()))
            .filter_map(|(start, end)| {
                let m = Range { start, bytes };
                (start + bytes <= end && !blocked(m)).then_some(m)
            })
            .next()
            .expect("no contiguous RAM for frame metadata");
        // Reserve metadata before publishing any frames. All other pages start unavailable.
        let state = unsafe {
            let p = metadata.start as *mut u8;
            p.write_bytes(0, bytes as usize);
            core::slice::from_raw_parts_mut(p, (end / PAGE) as usize)
        };
        let mut capacity = 0;
        for r in usable(info) {
            let mut start = r.start.max(MIN);
            let end = r.end().unwrap();
            while start < end {
                let page = Range { start, bytes: PAGE };
                if !metadata.contains(start) && !blocked(page) {
                    state[(start / PAGE) as usize] = FREE;
                    capacity += 1;
                }
                start += PAGE;
            }
        }
        Self {
            state,
            cursor: 0,
            capacity,
            used: 0,
        }
    }

    fn take(&mut self, kind: u8) -> Option<u64> {
        if self.used == self.capacity {
            return None;
        }
        let idx = (self.cursor..self.state.len())
            .chain(0..self.cursor)
            .find(|&i| self.state[i] == FREE)?;
        self.state[idx] = kind;
        self.cursor = idx + 1;
        self.used += 1;
        Some(idx as u64 * PAGE)
    }
    // Pinned pages back live page tables and the permanent heap.
    pub fn pin(&mut self) -> u64 {
        self.take(3).expect("out of pinned frames")
    }
    pub fn alloc(&mut self) -> Option<u64> {
        self.take(OWNED)
    }
    pub fn free(&mut self, addr: u64) -> Result<(), &'static str> {
        if !addr.is_multiple_of(PAGE) {
            return Err("unaligned");
        }
        let slot = self
            .state
            .get_mut((addr / PAGE) as usize)
            .ok_or("outside RAM")?;
        match *slot {
            OWNED => {
                *slot = FREE;
                self.used -= 1;
                Ok(())
            }
            FREE => Err("double free"),
            _ => Err("reserved"),
        }
    }
    pub fn stats(&self) -> (u64, u64) {
        (
            (self.capacity - self.used) as u64 * PAGE,
            self.used as u64 * PAGE,
        )
    }

    pub fn verify(&mut self, info: &BootInfo) {
        let before = self.stats();
        let a = self.alloc().expect("out of frames");
        let b = self.alloc().expect("out of frames");
        assert_ne!(a, b);
        assert!(self.free(a + 1).is_err());
        for r in reserved(info) {
            assert!(self.free(r.start).is_err())
        }
        self.free(a).unwrap();
        assert_eq!(self.free(a), Err("double free"));
        self.free(b).unwrap();
        assert_eq!(self.stats(), before);
        log!(
            "INFO",
            "frames free={} KiB used={} KiB; protection OK",
            before.0 / 1024,
            before.1 / 1024
        );
    }
}
