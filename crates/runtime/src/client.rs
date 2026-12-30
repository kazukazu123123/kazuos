use super::{call, exit, grant, ipc_receive, ipc_send};
use kazuos_abi::*;
use kazuos_gui::{COMMIT, Canvas, SET_BLUR, SIZES, STOP};

/// Ask the compositor to blur the backdrop behind the transparent
/// parts of this window surface, or to stop doing so.
pub fn set_backdrop_blur(on: bool) {
    ipc_send(DESKTOP, SET_BLUR | (on as u64) << 8);
}

/// Run one application with its own writable surface. Only accept desktop commands.
pub fn run(index: usize, mut render: impl FnMut(u64, &mut Canvas)) -> ! {
    let (w, h) = SIZES[index];
    // The image index determines layout, not the surface assigned to
    // this instance. ID 0 resolves to this instance's writable surface;
    // every other surface is unmapped in this address space.
    let base = grant(0, true);
    assert_eq!(
        call(DEVICE_OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    assert_eq!(call(APP_LAUNCH, 0, 0).0, DENIED);
    assert_eq!(call(APP_TERMINATE, 0, 0).0, DENIED);
    if index != TASKMGR {
        assert_eq!(call(GET_PROCESS_INFO, 0, 0).0, DENIED);
    }
    assert!((w * h) as u64 * 4 <= SURFACE_PAGES * 4096);
    loop {
        while let Some((sender, event)) = ipc_receive() {
            if sender != DESKTOP {
                continue;
            }
            if event == STOP {
                exit(0)
            }
            // Exclusive producer until COMMIT. The grant was validated above;
            // no slice survives the reply or the next dispatch.
            let pixels = unsafe { core::slice::from_raw_parts_mut(base, (w * h) as usize) };
            render(event, &mut Canvas::new(pixels, w, h));
            ipc_send(DESKTOP, COMMIT);
        }
        call(WAIT_EVENT, u64::MAX, 0);
    }
}
