use kazuos_boot_protocol::*;

fn word<const N: usize>(data: &[u8], i: usize) -> Option<[u8; N]> {
    data.get(i..i.checked_add(N)?)?.try_into().ok()
}
fn u16_at(data: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(word(data, i)?))
}
fn u32_at(data: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(word(data, i)?))
}
fn u64_at(data: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(word(data, i)?))
}

#[derive(Default)]
pub struct Image {
    pub bytes: u64,
    pub entry: u64,
    pub count: usize,
    pub segments: [Segment; 8],
    sources: [core::ops::Range<usize>; 8],
}

impl Image {
    pub fn parse(data: &[u8]) -> Option<Self> {
        Self::parse_at(data, BASE, MAX_IMAGE)
    }
    pub fn parse_at(data: &[u8], base: u64, limit: u64) -> Option<Self> {
        base.checked_add(limit)?;
        if data.get(..7)? != b"\x7fELF\x02\x01\x01"
            || u16_at(data, 16)? != 2
            || u16_at(data, 18)? != 62
            || u32_at(data, 20)? != 1
            || u16_at(data, 52)? != 64
            || u16_at(data, 54)? != 56
        {
            return None;
        }
        let entry = u64_at(data, 24)?;
        let ph = u64_at(data, 32)? as usize;
        let n = u16_at(data, 56)? as usize;
        if ph < 64 || n == 0 || n == 0xffff {
            return None;
        }
        let mut image = Self {
            entry,
            ..Self::default()
        };
        let mut executable = false;
        for h in data.get(ph..ph.checked_add(n * 56)?)?.as_chunks::<56>().0 {
            match u32_at(h, 0)? {
                1 => {}
                2 | 3 => return None,
                _ => continue,
            }
            let flags = u32_at(h, 4)?;
            let src = u64_at(h, 8)?;
            let addr = u64_at(h, 16)?;
            let offset = addr.checked_sub(base)?;
            let file = u64_at(h, 32)?;
            let len = u64_at(h, 40)?;
            let align = u64_at(h, 48)?;
            if !matches!(flags, 4..=6)
                || file > len
                || len == 0
                || !offset.is_multiple_of(PAGE)
                || (align > 1 && (!align.is_power_of_two() || addr % align != src % align))
            {
                return None;
            }
            let bytes = len.checked_next_multiple_of(PAGE)?;
            let end = offset.checked_add(bytes)?;
            let source = src as usize..src.checked_add(file)? as usize;
            data.get(source.clone())?;
            if end > limit
                || image.segments[..image.count]
                    .iter()
                    .any(|s| s.offset < end && offset < s.offset + s.bytes)
            {
                return None;
            }
            executable |= flags & EXEC != 0 && entry >= addr && entry - addr < file;
            *image.segments.get_mut(image.count)? = Segment {
                offset,
                bytes,
                flags,
                reserved: 0,
            };
            image.sources[image.count] = source;
            image.bytes = image.bytes.max(end);
            image.count += 1;
        }
        executable.then_some(image)
    }

    pub fn segment<'a>(&self, index: usize, data: &'a [u8]) -> Option<&'a [u8]> {
        data.get(self.sources.get(index)?.clone())
    }

    // Destination is a fresh zeroed allocation of image.bytes bytes.
    pub fn load(&self, data: &[u8], dest: &mut [u8]) {
        for (s, src) in self.segments.iter().zip(&self.sources).take(self.count) {
            let start = s.offset as usize;
            dest[start..start + src.len()].copy_from_slice(&data[src.clone()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_and_preserve_zero_tail() {
        let mut b = [0u8; 128];
        b[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        b[16] = 2;
        b[18] = 62;
        b[20] = 1;
        b[24..32].copy_from_slice(&BASE.to_le_bytes());
        b[32] = 64;
        b[52] = 64;
        b[54] = 56;
        b[56] = 1;
        b[64] = 1;
        b[68] = 5;
        b[72] = 120;
        b[80..88].copy_from_slice(&BASE.to_le_bytes());
        b[96] = 1;
        b[104] = 2;
        b[120] = 0xcc;
        let mut dst = [0; 4096];
        Image::parse(&b).unwrap().load(&b, &mut dst);
        assert_eq!(&dst[..2], &[0xcc, 0]);
        for len in 0..121 {
            assert!(Image::parse(&b[..len]).is_none());
        }
        for (i, v) in [
            (32, 0),
            (68, 7),
            (96, 3),
            (18, 3),
            (80, 1),
            (56, 2),
            (79, 255),
            (24, 1),
            (104, 0),
        ] {
            let mut invalid = b;
            invalid[i] = v;
            assert!(Image::parse(&invalid).is_none());
        }
    }
}
