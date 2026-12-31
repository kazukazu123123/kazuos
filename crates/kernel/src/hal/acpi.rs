use crate::boot::regions;
use alloc::vec::Vec;
use kazuos_boot_protocol::BootInfo;

#[derive(Debug, Clone)]
pub struct Platform {
    pub lapic: u64,
    pub io: Vec<(u32, u32)>,
    pub legacy_pic: bool,
    pub i8042: bool,
    pub overrides: Vec<(u8, u32, u16)>,
    pub cpus: usize,
    pub pm_port: u16,
    pub pm_mask: u32,
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn bytes(info: &BootInfo, addr: u64, n: usize) -> &[u8] {
    let end = addr.checked_add(n as u64).expect("ACPI overflow");
    assert!(
        addr >= 4096
            && end <= 1 << 47
            && n <= 1024 * 1024
            && regions(info).iter().any(|r| matches!(r.kind, 9 | 10)
                && r.attributes & (1 << 63) == 0
                && r.range.contains(addr)
                && r.range.end().unwrap() >= end),
        "ACPI outside mapped reclaim/NVS: {addr:#x}+{n}"
    );
    // The whole slice is in one read-only ACPI descriptor, never in free RAM.
    unsafe { core::slice::from_raw_parts(addr as *const u8, n) }
}

fn checked(data: &[u8]) -> &[u8] {
    assert_eq!(
        data.iter().copied().fold(0u8, u8::wrapping_add),
        0,
        "bad ACPI checksum"
    );
    data
}

fn table(info: &BootInfo, p: u64) -> &[u8] {
    let len = u32_at(bytes(info, p, 36), 4) as usize;
    assert!(len >= 36, "short ACPI header");
    checked(bytes(info, p, len))
}

pub fn discover(info: &BootInfo) -> Platform {
    let rsdp = checked(bytes(info, info.rsdp, 20));
    assert_eq!(&rsdp[..8], b"RSD PTR ");
    let mut addr = u32_at(rsdp, 16) as u64;
    let mut width = 4;
    if rsdp[15] >= 2 {
        let header = bytes(info, info.rsdp, 36);
        let len = u32_at(header, 20) as usize;
        assert!((36..=4096).contains(&len));
        checked(bytes(info, info.rsdp, len));
        let xsdt = u64_at(header, 24);
        if xsdt != 0 {
            addr = xsdt;
            width = 8
        }
    }
    let root = table(info, addr);
    assert_eq!(&root[..4], if width == 8 { b"XSDT" } else { b"RSDT" });
    assert_eq!((root.len() - 36) % width, 0);
    let mut madt = None;
    let mut fadt = None;
    for ptr in root[36..].chunks_exact(width) {
        let p = if width == 8 {
            u64_at(ptr, 0)
        } else {
            u32_at(ptr, 0) as u64
        };
        let t = table(info, p);
        match &t[..4] {
            b"APIC" => madt = Some(t),
            b"FACP" => fadt = Some(t),
            _ => {}
        }
    }
    let fadt = fadt.expect("no FADT");
    let (pm_port, pm_mask) = timer(fadt);
    let m = madt.expect("no MADT");
    assert!(m.len() >= 44);
    let mut platform = Platform {
        lapic: u32_at(m, 36) as u64,
        io: Vec::new(),
        overrides: Vec::new(),
        i8042: fadt[8] < 2 || fadt[109] & 2 != 0,
        legacy_pic: u32_at(m, 40) & 1 != 0,
        cpus: 0,
        pm_port,
        pm_mask,
    };
    let mut rest = &m[44..];
    while !rest.is_empty() {
        assert!(rest.len() >= 2);
        let len = rest[1] as usize;
        assert!((2..=rest.len()).contains(&len), "MADT subtable length");
        let (s, next) = rest.split_at(len);
        match s[0] {
            0 if len >= 8 => platform.cpus += (u32_at(s, 4) & 1) as usize,
            1 if len >= 12 => platform.io.push((u32_at(s, 4), u32_at(s, 8))),
            2 if len >= 10 => {
                if s[2] == 0 {
                    platform
                        .overrides
                        .push((s[3], u32_at(s, 4), u16::from_le_bytes([s[8], s[9]])))
                }
            }
            5 if len >= 12 => platform.lapic = u64_at(s, 4),
            9 if len >= 16 => platform.cpus += (u32_at(s, 8) & 1) as usize,
            0 | 1 | 2 | 5 | 9 => panic!("short MADT entry"),
            _ => {}
        }
        rest = next;
    }
    assert!(
        !platform.io.is_empty() && platform.cpus > 0,
        "MADT has no usable APIC topology"
    );
    platform
}

fn timer(fadt: &[u8]) -> (u16, u32) {
    assert!(fadt.len() >= 116 && fadt[91] == 4, "ACPI PM timer required");
    let mut port = u32_at(fadt, 76) as u64;
    if fadt.len() >= 220 && u64_at(fadt, 212) != 0 {
        assert_eq!(fadt[208], 1, "PM timer must use system I/O");
        port = u64_at(fadt, 212);
    }
    assert!((1..=0xfffc).contains(&port));
    (
        port as u16,
        if u32_at(fadt, 112) & 256 != 0 {
            u32::MAX
        } else {
            0xff_ffff
        },
    )
}
