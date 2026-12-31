#![no_std]

pub const PAGE: u64 = 4096;
pub const BASE: u64 = 0xffff_ffff_8000_0000;
pub const MAX_IMAGE: u64 = 64 * 1024 * 1024;
pub const MAGIC: u64 = u64::from_le_bytes(*b"KAZUOS64");
pub const ABI: u32 = 4;
pub const MAX_CMDLINE: usize = 512;
pub const RGB: u32 = 1;
pub const BGR: u32 = 2;
pub const EXEC: u32 = 1;
pub const WRITE: u32 = 2;
pub const READ: u32 = 4;
pub const MAX_REGIONS: usize = 2048;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Range {
    pub start: u64,
    pub bytes: u64,
}
impl Range {
    pub fn end(self) -> Option<u64> {
        self.start.checked_add(self.bytes)
    }
    pub fn contains(self, addr: u64) -> bool {
        addr >= self.start && addr - self.start < self.bytes
    }
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Segment {
    pub offset: u64,
    pub bytes: u64,
    pub flags: u32,
    pub reserved: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Region {
    pub range: Range,
    pub attributes: u64,
    pub kind: u32,
    pub reserved: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Framebuffer {
    pub memory: Range,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: u32,
}
#[repr(C)]
pub struct BootInfo {
    pub magic: u64,
    pub version: u32,
    pub size: u32,
    pub kernel: Range,
    pub stack: Range,
    pub tables: Range,
    pub initramfs: Range,
    pub framebuffer: Framebuffer,
    pub rsdp: u64,
    // Seconds since firmware midnight or u64::MAX when no valid RTC is available.
    pub clock: u64,
    // Kernel command line, ASCII, not NUL-terminated. The loader
    // fills it from CMDLINE.TXT on the boot volume, falling back
    // to the UEFI LoadOptions. No flags are defined yet; the
    // kernel stores and logs it for future use.
    pub cmdline_len: u32,
    pub cmdline: [u8; MAX_CMDLINE],
    pub segment_count: u32,
    pub region_count: u32,
    pub segments: [Segment; 8],
    pub regions: [Region; MAX_REGIONS],
}
