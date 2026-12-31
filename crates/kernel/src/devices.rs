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
