use super::{call, exit, grant, receive, send};
use kazuos_abi::*;
use kazuos_gui::{COMMIT, Canvas, SIZES, STOP};

/// Run one application with its own writable surface. Only accept desktop commands.
pub fn run(index: usize, mut render: impl FnMut(u64, &mut Canvas)) -> ! {
    let (w, h) = SIZES[index];
    // The image index determines layout, not the surface assigned to this instance.
    let mut grants = (0..CLIENTS).filter(|&i| call(BUFFER, i as u64, 0).0 == 0);
    let slot = grants.next().expect("missing surface");
    assert!(grants.next().is_none());
    let base = grant(slot, true);
    assert_eq!(
        call(OPEN, MOUSE.as_ptr() as u64, MOUSE.len() as u64).0,
        DENIED
    );
    assert_eq!(call(LAUNCH, 0, 0).0, DENIED);
    assert_eq!(call(END_APP, 0, 0).0, DENIED);
    if index != TASKMGR {
        assert_eq!(call(PROCESS_INFO, 0, 0).0, DENIED);
    }
    assert!((w * h) as u64 * 4 <= SURFACE_PAGES * 4096);
    loop {
        while let Some((sender, event)) = receive() {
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
            send(DESKTOP, COMMIT);
        }
        call(WAIT, u64::MAX, 0);
    }
}
