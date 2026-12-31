use kazuos_boot_protocol::*;

// Kernel command line copied out of BootInfo at entry. No flags
// are defined yet; it is stored and logged so future flags have
// a mechanism to hang off. Tokens are whitespace-separated.
static CMDLINE: crate::bsp::Cell<([u8; MAX_CMDLINE], usize)> =
    crate::bsp::Cell::new(([0; MAX_CMDLINE], 0));
pub fn set_cmdline(info: &BootInfo) {
    let len = (info.cmdline_len as usize).min(MAX_CMDLINE);
    CMDLINE.with(|(buf, stored)| {
        buf[..len].copy_from_slice(&info.cmdline[..len]);
        *stored = len;
    });
}
pub fn cmdline() -> ([u8; MAX_CMDLINE], usize) {
    CMDLINE.with(|(buf, len)| (*buf, *len))
}

pub fn regions(info: &BootInfo) -> &[Region] {
    &info.regions[..info.region_count as usize]
}

pub fn reserved(info: &BootInfo) -> [Range; 6] {
    [
        info.kernel,
        info.stack,
        info.tables,
        Range {
            start: core::ptr::from_ref(info) as u64,
            bytes: (size_of::<BootInfo>() as u64).next_multiple_of(PAGE),
        },
        Range {
            start: info.initramfs.start,
            bytes: info
                .initramfs
                .bytes
                .checked_next_multiple_of(PAGE)
                .expect("initramfs size"),
        },
        info.framebuffer.memory,
    ]
}

pub fn overlaps(a: Range, b: Range) -> bool {
    a.contains(b.start) || b.contains(a.start)
}

pub fn validate(i: &BootInfo) {
    assert_eq!(
        (i.magic, i.version, i.size),
        (MAGIC, ABI, size_of::<BootInfo>() as u32),
        "boot ABI"
    );
    assert!(
        (1..=MAX_REGIONS).contains(&(i.region_count as usize)),
        "memory map size"
    );
    assert!((1..=i.segments.len()).contains(&(i.segment_count as usize)));
    let map = regions(i);
    for (index, r) in map.iter().enumerate() {
        let m = r.range;
        assert!(
            m.bytes != 0 && m.start % PAGE == 0 && m.bytes % PAGE == 0 && m.end().is_some(),
            "invalid region"
        );
        assert!(
            !map[..index].iter().any(|s| overlaps(m, s.range)),
            "overlapping descriptors"
        );
    }
    assert!((1..=16 * 1024 * 1024).contains(&i.initramfs.bytes));
    assert!(
        (i.cmdline_len as usize) <= MAX_CMDLINE
            && i.cmdline[..i.cmdline_len as usize]
                .iter()
                .all(|b| (0x20..0x7f).contains(b)),
        "cmdline"
    );
    let ranges = reserved(i);
    for (idx, &m) in ranges.iter().enumerate() {
        assert!(m.start != 0 && m.bytes != 0 && m.end().is_some_and(|e| e <= 1 << 47));
        assert!(!ranges[..idx].iter().any(|&r| overlaps(m, r)));
        if idx < 5 {
            assert!(
                m.start % PAGE == 0
                    && m.bytes % PAGE == 0
                    && map.iter().any(|r| r.kind == 2
                        && r.range.contains(m.start)
                        && r.range.end() >= m.end()),
                "loader allocation"
            );
        }
    }
    assert!(i.kernel.bytes <= MAX_IMAGE && i.stack.bytes >= 64 * 1024);
    for (idx, s) in i.segments[..i.segment_count as usize].iter().enumerate() {
        assert!(
            matches!(s.flags, 4..=6)
                && s.bytes > 0
                && s.offset % PAGE == 0
                && s.bytes % PAGE == 0
                && s.offset
                    .checked_add(s.bytes)
                    .is_some_and(|end| end <= i.kernel.bytes)
        );
        assert!(
            !i.segments[..idx]
                .iter()
                .any(|p| s.offset < p.offset + p.bytes && p.offset < s.offset + s.bytes)
        );
    }
    let entry = crate::_start as *const () as u64;
    assert!(
        i.segments[..i.segment_count as usize]
            .iter()
            .any(|s| s.flags & EXEC != 0
                && (BASE + s.offset..BASE + s.offset + s.bytes).contains(&entry)),
        "entry not in executable segment"
    );
    let f = i.framebuffer;
    assert!(
        matches!(f.format, RGB | BGR)
            && f.width >= 8
            && f.height >= 16
            && f.stride >= f.width
            && f.memory.start % 4 == 0
            && (f.stride as u64 * f.height as u64)
                .checked_mul(4)
                .is_some_and(|bytes| bytes <= f.memory.bytes),
        "invalid GOP"
    );
    assert!(
        i.rsdp != 0
            && map
                .iter()
                .any(|r| matches!(r.kind, 9 | 10) && r.range.contains(i.rsdp)),
        "RSDP outside map"
    );
}
