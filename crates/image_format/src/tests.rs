use crate::{KDM_MAGIC, KXE_MAGIC, archive::executable, strip_header};

fn member(buf: &mut [u8], name: &[u8], size: usize) -> usize {
    buf[..110].fill(b'0');
    buf[..6].copy_from_slice(b"070701");
    buf[14..22].copy_from_slice(b"000081ed");
    buf[101] = b"0123456789abcdef"[name.len() + 1];
    buf[61] = b'0' + size as u8;
    buf[110..110 + name.len()].copy_from_slice(name);
    (111 + name.len()).next_multiple_of(4) + size.next_multiple_of(4)
}

#[test]
fn archive_rejects_truncation_and_malformed_entries() {
    let mut buf = [0u8; 256];
    let next = member(&mut buf, b"bin/init", 1);
    buf[120] = 42;
    let len = next + member(&mut buf[next..], b"TRAILER!!!", 0);
    assert_eq!(executable(&buf, "bin/init"), Some(&[42][..]));
    for cut in 0..len {
        assert!(executable(&buf[..cut], "bin/init").is_none())
    }
    for (at, value) in [
        (0, b'1'),
        (94, b'f'),
        (54, b'f'),
        (118, b'x'),
        (18, b'0'),
        (len, 1),
    ] {
        let mut bad = buf;
        bad[at] = value;
        assert!(executable(&bad, "bin/init").is_none(), "corruption at {at}");
    }
}

#[test]
fn header_verifies_magic_version_and_offset() {
    let mut file = [0u8; 20];
    file[..4].copy_from_slice(&KXE_MAGIC);
    file[4..8].copy_from_slice(&1u32.to_le_bytes());
    file[8..12].copy_from_slice(&16u32.to_le_bytes());
    file[16..].copy_from_slice(b"\x7fELF");
    assert_eq!(strip_header(&file, KXE_MAGIC), Some(&b"\x7fELF"[..]));
    // An app header never passes as a driver, or the reverse.
    assert!(strip_header(&file, KDM_MAGIC).is_none());
    for (at, value) in [(0, b'X'), (4, 2), (8, 15), (12, 1)] {
        let mut bad = file;
        bad[at] = value;
        assert!(
            strip_header(&bad, KXE_MAGIC).is_none(),
            "corruption at {at}"
        );
    }
    assert!(strip_header(&file[..16], KXE_MAGIC).is_none());
}

#[test]
fn duplicate_init_is_ambiguous() {
    let mut buf = [0u8; 384];
    let mut next = member(&mut buf, b"bin/init", 1);
    next += member(&mut buf[next..], b"bin/init", 1);
    member(&mut buf[next..], b"TRAILER!!!", 0);
    assert!(executable(&buf, "bin/init").is_none())
}
