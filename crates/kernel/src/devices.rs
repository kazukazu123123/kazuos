use crate::{
    arch::paging::user,
    input::{self, Event},
};
use kazuos_abi::*;

static MODE: crate::bsp::Cell<Option<kazuos_boot_protocol::Framebuffer>> =
    crate::bsp::Cell::new(None);
static CLOCK: crate::bsp::Cell<u64> = crate::bsp::Cell::new(u64::MAX);
pub fn setup(f: kazuos_boot_protocol::Framebuffer, clock: u64) {
    MODE.with(|m| *m = Some(f));
    CLOCK.with(|v| *v = clock)
}
pub fn clock() -> u64 {
    CLOCK.with(|v| *v)
}
pub fn mode() -> (u64, u64, u64, bool) {
    let f = MODE.with(|m| m.unwrap());
    (
        0,
        u64::from(f.width) | (u64::from(f.height) << 32),
        u64::from(f.stride) | (u64::from(f.format) << 32),
        false,
    )
}

pub fn present() {
    use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static READY: AtomicBool = AtomicBool::new(false);
    if !READY.swap(true, Relaxed) {
        #[cfg(feature = "selftest")]
        crate::debug::serial_line("KAZUOS INPUT READY");
        #[cfg(not(feature = "selftest"))]
        crate::debug::serial_line("KazuOS READY");
    }
}

#[derive(Clone, Copy)]
pub struct Files([Option<bool>; 4]);
impl Files {
    pub const EMPTY: Self = Self([None; 4]);
    pub fn io(&mut self, op: u64, arg: u64, len: u64) -> (u64, u64, u64) {
        if op == DEVICE_OPEN {
            let mut buf = [0; 64];
            let Some(path) = user::copy_path(arg, len, &mut buf) else {
                return (INVALID, 0, 0);
            };
            let mouse = if path == MOUSE.as_bytes() {
                true
            } else if path == KEYBOARD.as_bytes() {
                false
            } else {
                return (NO_FILE, 0, 0);
            };
            let Some(i) = self.0.iter().position(Option::is_none) else {
                return (AGAIN, 0, 0);
            };
            self.0[i] = Some(mouse);
            return (i as u64 + 3, 0, 0);
        }
        if op == INPUT_NEXT_FD {
            let Some(event) = input::front() else {
                return (AGAIN, 0, 0);
            };
            let mouse = matches!(event, Event::Mouse { .. });
            return (
                self.0
                    .iter()
                    .position(|s| *s == Some(mouse))
                    .map_or(BAD_FD, |i| 3 + i as u64),
                0,
                0,
            );
        }
        let Some(slot) = self.0.get_mut(arg.wrapping_sub(3) as usize) else {
            return (BAD_FD, 0, 0);
        };
        let Some(mouse) = *slot else {
            return (BAD_FD, 0, 0);
        };
        if op == DEVICE_CLOSE {
            *slot = None;
            return (0, 0, 0);
        }
        match input::take(mouse) {
            Some(Event::Key { code, down }) => (0, code.into(), down.into()),
            Some(Event::Mouse { dx, dy, buttons }) => (
                0,
                dx as u16 as u64 | ((dy as u16 as u64) << 16),
                buttons.into(),
            ),
            None => (AGAIN, 0, 0),
        }
    }
}
