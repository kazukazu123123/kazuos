use crate::os::{call, call3};
use kazuos_abi::*;
pub enum Input {
    Key(u16, bool),
    Mouse(i16, i16, u8),
}
pub struct Devices {
    keyboard: u64,
    mouse: u64,
}
impl Devices {
    pub fn open() -> Self {
        let open = |path: &str| call(FILE_OPEN, path.as_ptr() as u64, path.len() as u64).0;
        assert_eq!(open("/dev/input/other"), NOT_FOUND);
        assert_eq!(call(FILE_OPEN, u64::MAX, 10).0, INVALID);
        let keyboard = open(KEYBOARD);
        let mouse = open(MOUSE);
        assert_ne!(keyboard, mouse);
        assert!(keyboard < 3 + MAX_FDS as u64 && mouse < 3 + MAX_FDS as u64);
        Self { keyboard, mouse }
    }
    pub fn next(&mut self) -> Option<Input> {
        let fd = call(INPUT_NEXT_FD, 0, 0).0;
        if fd == AGAIN {
            return None;
        }
        // One 8-byte record: kind 1 = key, kind 2 = mouse.
        let mut record = [0; 8];
        let n = call3(
            FILE_READ,
            fd,
            record.as_mut_ptr() as u64,
            record.len() as u64,
        )
        .0;
        assert_eq!(n, 8);
        assert!(fd == self.mouse || fd == self.keyboard);
        Some(match record[0] {
            2 => Input::Mouse(
                i16::from_le_bytes([record[1], record[2]]),
                i16::from_le_bytes([record[3], record[4]]),
                record[5],
            ),
            1 => Input::Key(u16::from_le_bytes([record[1], record[2]]), record[3] != 0),
            _ => unreachable!(),
        })
    }
    #[cfg(feature = "selftest")]
    pub fn close(self) {
        for fd in [self.keyboard, self.mouse] {
            assert_eq!(call(FILE_CLOSE, fd, 0).0, 0);
            let mut record = [0; 8];
            assert_eq!(
                call3(FILE_READ, fd, record.as_mut_ptr() as u64, 8).0,
                BAD_FD
            );
        }
    }
}
