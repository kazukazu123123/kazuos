use crate::archive::executable;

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
fn duplicate_init_is_ambiguous() {
    let mut buf = [0u8; 384];
    let mut next = member(&mut buf, b"bin/init", 1);
    next += member(&mut buf[next..], b"bin/init", 1);
    member(&mut buf[next..], b"TRAILER!!!", 0);
    assert!(executable(&buf, "bin/init").is_none())
}
