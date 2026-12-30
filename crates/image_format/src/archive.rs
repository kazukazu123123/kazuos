// Uncompressed CPIO newc, regular executable files only. Validate the entire
// archive including the trailer before returning a borrowed file.
pub fn executable<'a>(mut data: &'a [u8], path: &str) -> Option<&'a [u8]> {
    let mut found = None;
    loop {
        let header = data.get(..110)?;
        if &header[..6] != b"070701" || !header[6..].iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let number =
            |i| usize::from_str_radix(core::str::from_utf8(&header[i..i + 8]).ok()?, 16).ok();
        let mode = number(14)?;
        let name_end = 110usize.checked_add(number(94)?)?;
        let name = data.get(110..name_end)?.strip_suffix(&[0])?;
        if name.is_empty() || name.contains(&0) {
            return None;
        }
        let offset = name_end.checked_next_multiple_of(4)?;
        let end = offset.checked_add(number(54)?)?;
        let file = data.get(offset..end)?;
        data = data.get(end.checked_next_multiple_of(4)?..)?;
        if name == b"TRAILER!!!" {
            return if file.is_empty() && data.iter().all(|&b| b == 0) {
                found
            } else {
                None
            };
        }
        if name == path.as_bytes() {
            if mode & 0o170000 != 0o100000 || mode & 0o111 == 0 || found.is_some() {
                return None;
            }
            found = Some(file)
        }
    }
}
