use super::{call, call3, exit, grant, ipc_create, ipc_open, ipc_receive, ipc_send};
use core::sync::atomic::{AtomicU64, Ordering::SeqCst};
use kazuos_abi::*;
use kazuos_gui::{
    COMMIT, COMMIT_UNCHANGED, Canvas, SET_BLUR, SET_STYLE, STOP, STYLE_BORDERLESS, STYLE_MOVABLE,
    STYLE_RESIZABLE, STYLE_TITLEBAR, WND_BTN_ALL, paint_size,
};
pub use kazuos_gui::{WND_BTN_ALL as WND_BUTTONS, WND_BTN_CLOSE, WND_BTN_MAX, WND_BTN_MIN};

// Sender fd for the compositor channel, opened by run() (or
// lazily by the first request below). Zero means not opened yet;
// real fds start at 3.
static DESKTOP_FD: AtomicU64 = AtomicU64::new(0);
pub fn desktop_fd() -> u64 {
    let fd = DESKTOP_FD.load(SeqCst);
    if fd != 0 {
        return fd;
    }
    let fd = ipc_open(DESKTOP_CHANNEL).expect("desktop channel");
    DESKTOP_FD.store(fd, SeqCst);
    fd
}
// Send one request to the compositor, retrying while its queue
// is full instead of dropping a COMMIT or a style request.
fn send_desktop(msg: u64) {
    while ipc_send(desktop_fd(), msg) == Err(AGAIN) {
        call(YIELD, 0, 0);
    }
}

/// Ask the compositor to blur the backdrop behind the transparent
/// parts of this window surface, or to stop doing so.
pub fn set_backdrop_blur(on: bool) {
    send_desktop(SET_BLUR | (on as u64) << 8);
}

/// Window decoration and behavior requested from the compositor.
/// The default is a framed window with a titlebar that can be moved
/// and resized from its edges and corners.
#[derive(Clone, Copy)]
pub struct WindowStyle {
    pub borderless: bool,
    pub titlebar: bool,
    pub movable: bool,
    pub resizable: bool,
    // Titlebar buttons: any combination of WND_BTN_CLOSE,
    // WND_BTN_MIN and WND_BTN_MAX.
    pub buttons: u64,
}
impl Default for WindowStyle {
    fn default() -> Self {
        Self {
            borderless: false,
            titlebar: true,
            movable: true,
            resizable: true,
            buttons: WND_BTN_ALL,
        }
    }
}
pub fn set_window_style(style: WindowStyle) {
    let mut msg = SET_STYLE;
    if style.borderless {
        msg |= STYLE_BORDERLESS;
    }
    if style.titlebar {
        msg |= STYLE_TITLEBAR;
    }
    if style.movable {
        msg |= STYLE_MOVABLE;
    }
    if style.resizable {
        msg |= STYLE_RESIZABLE;
    }
    msg |= style.buttons & WND_BTN_ALL;
    send_desktop(msg);
}

/// Run one application with its own writable surface. Only accept desktop commands.
/// The render callback returns whether it drew a new frame.
/// Returning false answers COMMIT_UNCHANGED, so an event that
/// changed nothing (a timer tick with no new data) costs no
/// surface copy or recomposition in the compositor.
pub fn run(index: usize, mut render: impl FnMut(u64, &mut Canvas) -> bool) -> ! {
    let (mut w, mut h) = SIZES[index];
    // The image index determines layout, not the surface assigned to
    // this instance. ID 0 resolves to this instance's writable surface;
    // every other surface is unmapped in this address space.
    let base = grant(0, true);
    assert_eq!(
        call(FILE_OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    assert_eq!(call(APP_LAUNCH, 0, 0).0, DENIED);
    assert_eq!(call(APP_TERMINATE, 0, 0).0, DENIED);
    assert_eq!(call(SURFACE_RESIZE, 0, 0).0, DENIED);
    // Window apps are not driver modules and claim no hardware.
    assert_eq!(call3(KDM_CLAIM, KDM_PORTS, 0x70, 2).0, DENIED);
    if index != TASKMGR {
        assert_eq!(call(GET_PROCESS_INFO, 0, 0).0, DENIED);
    }
    assert!(w as u64 <= SURFACE_MAX_W && h as u64 <= SURFACE_MAX_H);
    // This window's own channel, which the compositor opens by
    // name to send PAINT, KEY, POINTER and STOP. The name carries
    // the PID, and the kernel only lets that PID create it.
    let pid = call(GET_PID, 0, 0).0;
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(b"win-");
    let mut digits = [0u8; 10];
    let mut n = pid;
    let mut count = 0;
    loop {
        digits[count] = b'0' + (n % 10) as u8;
        count += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for i in 0..count {
        name[4 + i] = digits[count - 1 - i];
    }
    let inbox =
        ipc_create(core::str::from_utf8(&name[..4 + count]).unwrap()).expect("window channel");
    desktop_fd();
    loop {
        while let Some((sender, image, event)) = ipc_receive(inbox) {
            // Only the compositor may drive this window, whatever
            // another client queued into the channel.
            if sender != DESKTOP || image != DESKTOP_IMAGE as u64 {
                continue;
            }
            if event == STOP {
                exit(0)
            }
            if let Some(size) = paint_size(event) {
                assert!(size.0 as u64 <= SURFACE_MAX_W && size.1 as u64 <= SURFACE_MAX_H);
                (w, h) = size;
            }
            // Exclusive producer until COMMIT. The grant was validated above;
            // no slice survives the reply or the next dispatch.
            let pixels = unsafe { core::slice::from_raw_parts_mut(base, (w * h) as usize) };
            let drawn = render(event, &mut Canvas::new(pixels, w, h));
            send_desktop(if drawn { COMMIT } else { COMMIT_UNCHANGED });
        }
        call(WAIT_EVENT, u64::MAX, 0);
    }
}
