use crate::arch::Port;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
static ACTIVE: AtomicBool = AtomicBool::new(false);
const COM: u16 = 0x3f8;

pub fn init() {
    // The BSP exclusively owns the legacy UART. Reject an absent port.
    unsafe {
        if Port::<u8>::new(COM + 5).read() == 0xff {
            return;
        }
        for (r, v) in [(1, 0u8), (3, 0x80), (0, 1), (1, 0), (3, 3), (2, 7), (4, 3)] {
            Port::new(COM + r).write(v);
        }
    }
    ACTIVE.store(true, Relaxed);
}

pub fn put(byte: u8) {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    for _ in 0..10000 {
        // THRE must be set before writing. Never stall panic output indefinitely.
        unsafe {
            if Port::<u8>::new(COM + 5).read() & 0x20 != 0 {
                Port::new(COM).write(byte);
                return;
            }
        }
        core::hint::spin_loop();
    }
    ACTIVE.store(false, Relaxed);
}
