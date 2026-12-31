#![no_std]
pub mod archive;
pub mod elf;

// Executable header prepended to every initramfs program by the
// image builder. Apps carry the KXE magic and live in /bin as
// name.kxe; KDM drivers carry KDM and live in /drv as name.kdm.
// The kernel loader verifies magic, version and ELF offset, so
// an app can never be loaded as a driver or the reverse, even
// if a file is renamed. Layout, all little-endian:
//   0..4   magic, "KXE\0" or "KDM\0"
//   4..8   header version, 1
//   8..12  ELF offset from the start of the file, 16
//   12..16 reserved, zero
pub const KXE_MAGIC: [u8; 4] = *b"KXE\0";
pub const KDM_MAGIC: [u8; 4] = *b"KDM\0";
pub const HEADER_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 16;
// Verify the header against the expected magic and return the
// ELF bytes behind it. Any mismatch is None, which the loader
// reports as an invalid executable.
pub fn strip_header<'a>(bytes: &'a [u8], magic: [u8; 4]) -> Option<&'a [u8]> {
    if bytes.len() <= HEADER_LEN || bytes[..4] != magic {
        return None;
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let offset = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    if version != HEADER_VERSION || offset != HEADER_LEN || bytes[12..16] != [0; 4] {
        return None;
    }
    Some(&bytes[offset..])
}
#[cfg(test)]
mod tests;
