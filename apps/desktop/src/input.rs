use crate::os::call;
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
        let open = |path: &str| call(DEVICE_OPEN, path.as_ptr() as u64, path.len() as u64).0;
        assert_eq!(open("/dev/input/other"), NO_FILE);
        assert_eq!(call(DEVICE_OPEN, u64::MAX, 10).0, INVALID);
        let keyboard = open(KEYBOARD);
        let mouse = open(MOUSE);
        assert_ne!(keyboard, mouse);
        assert!(keyboard < 7 && mouse < 7);
        Self { keyboard, mouse }
    }
    pub fn next(&mut self) -> Option<Input> {
        let fd = call(INPUT_NEXT_FD, 0, 0).0;
        if fd == AGAIN {
            return None;
        }
        let (ret, a, b) = call(DEVICE_READ, fd, 0);
        assert_eq!(ret, 0);
        Some(if fd == self.mouse {
            Input::Mouse(a as i16, (a >> 16) as i16, b as u8)
        } else {
            assert_eq!(fd, self.keyboard);
            Input::Key(a as u16, b != 0)
        })
    }
    #[cfg(feature = "selftest")]
    pub fn close(self) {
        for fd in [self.keyboard, self.mouse] {
            assert_eq!(call(DEVICE_CLOSE, fd, 0).0, 0);
            assert_eq!(call(DEVICE_READ, fd, 0).0, BAD_FD);
        }
    }
}
