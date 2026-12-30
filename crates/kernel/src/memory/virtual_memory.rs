use super::Frames;
use crate::{
    arch::paging::*,
    boot::{overlaps, regions, reserved},
};
use kazuos_boot_protocol::*;

fn flags(s: &Segment) -> u64 {
    if s.flags & EXEC != 0 {
        RX
    } else if s.flags & WRITE != 0 {
        RW
    } else {
        RO
    }
}

// A sparse identity direct map keeps physical references stable across CR3.
// Firmware runtime pages and the kernel's physical alias are deliberately absent.
pub fn init(info: &BootInfo, frames: &mut Frames) -> Tables {
    let mut pt = Tables::new(frames);
    let fb = info.framebuffer.memory;
    for r in regions(info) {
        if !matches!(r.kind, 7 | 9 | 10)
            || r.attributes & (1 << 63) != 0
            || r.range.end().unwrap() > 1 << 47
        {
            continue;
        }
        let mut addr = r.range.start.max(PAGE);
        let end = r.range.end().unwrap();
        while addr < end {
            let big = addr % BIG == 0
                && end - addr >= BIG
                && !overlaps(
                    fb,
                    Range {
                        start: addr,
                        bytes: BIG,
                    },
                );
            let bytes = if big { BIG } else { PAGE };
            if !overlaps(fb, Range { start: addr, bytes }) {
                // Only WB conventional memory is writable. ACPI tables are read-only.
                let rights = if r.kind == 7 && r.attributes & 8 != 0 {
                    RW
                } else {
                    RO
                };
                unsafe { pt.map(frames, addr, addr, rights, big) }
            }
            addr += bytes;
        }
    }
    let [_, stack, _, boot, archive, _] = reserved(info);
    for (r, rights) in [(stack, RW), (boot, RO), (archive, RO), (fb, DEVICE)] {
        for p in ((r.start & !(PAGE - 1))..r.end().unwrap()).step_by(PAGE as usize) {
            // Dedicated, nonoverlapping ranges from the validated handoff.
            unsafe { pt.map(frames, p, p, rights, false) }
        }
    }
    for s in &info.segments[..info.segment_count as usize] {
        for off in (s.offset..s.offset + s.bytes).step_by(PAGE as usize) {
            // Preserve the executing higher-half image, without a writable text alias.
            unsafe { pt.map(frames, BASE + off, info.kernel.start + off, flags(s), false) }
        }
    }
    assert_eq!(pt.translate(stack.start), Some((stack.start, RW)));
    assert_eq!(pt.translate(boot.start), Some((boot.start, RO)));
    assert_eq!(pt.translate(fb.start), Some((fb.start, DEVICE)));
    // GDT, TSS, IDT and IST reside in kernel data. No firmware pointers remain live.
    unsafe { pt.activate() }
    for s in &info.segments[..info.segment_count as usize] {
        assert_eq!(
            pt.translate(BASE + s.offset),
            Some((info.kernel.start + s.offset, flags(s)))
        );
    }
    assert!(pt.translate(info.kernel.start).is_none() && pt.translate(0).is_none());
    log!(
        "INFO",
        "kernel CR3 active; higher half RX/RO/RW+NX, sparse direct map"
    );
    pt
}

pub fn verify(pt: &mut Tables, frames: &mut Frames) {
    const TEST: u64 = 0xffff_c000_0000_0000;
    let frame = frames.alloc().expect("test frame");
    // Scratch page has no other live users. Remove its alias before freeing it.
    unsafe {
        pt.map(frames, TEST, frame, RW, false);
        (TEST as *mut u64).write_volatile(0x1234);
        assert_eq!((frame as *const u64).read_volatile(), 0x1234);
        assert_eq!(pt.translate(TEST + 9), Some((frame + 9, RW)));
        assert_eq!(pt.unmap(TEST), Some(frame));
        assert_eq!(pt.translate(TEST), None);
        pt.map(frames, TEST, frame, RO, false);
        assert_eq!(pt.translate(TEST), Some((frame, RO)));
        pt.unmap(TEST).unwrap();
    }
    frames.free(frame).unwrap();
    log!(
        "INFO",
        "map/translate/remap/unmap OK; pinned={} KiB",
        frames.stats().1 / 1024
    );
}
