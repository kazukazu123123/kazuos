#![no_std]
#![no_main]
extern crate alloc;
mod input;
mod landscape;
use kazuos_runtime as os;
mod screen;
mod shell;
mod window;
fn now() -> u64 {
    call(MONOTONIC_NS, 0, 0).0
}
use input::{Devices, Input};
use kazuos_abi::*;
use os::*;
use screen::Screen;

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut devices = Devices::open();
    let mut screen = Screen::new();
    let mut wm = window::Manager::new(&screen);
    #[cfg(feature = "selftest")]
    wm.verify_idle();
    wm.draw(&mut screen);
    screen.present();
    #[cfg(feature = "selftest")]
    screen.verify();
    call(DISPLAY_PRESENT, 0, 0);
    #[cfg(feature = "selftest")]
    let (mut seen, start) = (0, now());
    let mut last_poll = 0;
    loop {
        let mut redraw = wm.replies();
        // Poll twice a second so Task Manager refreshes on a fixed
        // 500 ms timer. The taskbar clock still updates per second
        // inside Screen::present.
        let second = now() / 500_000_000;
        if second != last_poll {
            last_poll = second;
            redraw |= wm.tick();
        }
        let mut motion = false;
        while let Some(event) = devices.next() {
            #[cfg(feature = "selftest")]
            match event {
                Input::Key(30, true) => seen |= 1,
                Input::Key(30, false) if seen & 1 != 0 => seen |= 2,
                Input::Mouse(dx, dy, b) => {
                    if (dx, dy) == (12, -7) {
                        seen |= 4
                    }
                    if b == 1 {
                        seen |= 8
                    }
                    if b == 0 && seen & 8 != 0 {
                        seen |= 16
                    }
                }
                _ => {}
            }
            motion |= matches!(event, Input::Mouse(..));
            redraw |= wm.event(&mut screen, event);
        }
        redraw |= wm.replies();
        if redraw {
            wm.draw(&mut screen)
        }
        if redraw || motion || screen.tick() {
            screen.present()
        }
        #[cfg(feature = "selftest")]
        {
            assert!(now() - start < 10_000_000_000);
            if seen == 31 && !wm.pending() {
                wm.check(&mut screen);
                wm.shutdown();
                devices.close();
                exit(0)
            }
        }
        let wait = if wm.awaiting_client() {
            1_000_000
        } else if wm.closing_pending() {
            // Poll for the closing app to exit itself, and for
            // the grace deadline, without sleeping a full tick.
            50_000_000
        } else {
            screen.next_tick()
        };
        call(WAIT_EVENT, wait, 0);
    }
}
