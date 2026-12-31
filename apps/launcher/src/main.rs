#![no_std]
#![no_main]
extern crate alloc;
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::client::{WND_BTN_CLOSE, WindowStyle, desktop_fd, set_window_style};
use kazuos_runtime::ipc_send;

// The launcher is its own Ring 3 process, split out of the
// compositor. It lists the launchable catalog apps (every app
// except itself) and asks the compositor to launch the chosen
// one over LAUNCH_REQUEST, exactly like Files does from /bin.
// APP_LAUNCH itself stays desktop-only. The compositor answers
// with LAUNCH_RESULT, shown on the status line so memory
// exhaustion reads differently from other launch failures.
// Button geometry is shared with the desktop selftest, which
// clicks these buttons by position.
const TOP: i32 = 12;
const ROW: i32 = 32;
const BUTTON_H: i32 = 24;
const SIDE: i32 = 16;

fn button(c: &Canvas, i: usize) -> Rect {
    Rect(SIDE, TOP + ROW * i as i32, c.w - 2 * SIDE, BUTTON_H)
}

#[derive(Default)]
struct Launcher {
    selected: usize,
    hover: Option<usize>,
    // Button the left press started on. It launches only when
    // the button is released over the same entry, so dragging
    // off cancels, like the old built-in panel.
    armed: Option<usize>,
    held_left: bool,
    styled: bool,
    status: Option<&'static str>,
    status_error: bool,
}

impl Launcher {
    fn launch(&mut self, app: usize) {
        let _ = ipc_send(desktop_fd(), LAUNCH_REQUEST | (app as u64) << 8);
        self.status = Some("Launching...");
        self.status_error = false;
    }
    fn hit(&self, c: &Canvas, x: i32, y: i32) -> Option<usize> {
        (0..LAUNCHER_APP).find(|&i| button(c, i).contains(x, y))
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        if !self.styled {
            // A launcher panel, not a document window: framed and
            // movable so it can be parked, but fixed size with
            // only a close button.
            self.styled = true;
            set_window_style(WindowStyle {
                borderless: false,
                titlebar: true,
                movable: true,
                resizable: false,
                buttons: WND_BTN_CLOSE,
            });
        }
        match event & 255 {
            LAUNCH_RESULT => {
                let code = event >> 8;
                self.status = Some(if code == 0 {
                    "Launched"
                } else if code == OUT_OF_MEMORY {
                    "Out of memory"
                } else {
                    "Cannot start application"
                });
                self.status_error = code != 0;
            }
            POINTER => {
                let (x, y, b) = coords(event);
                // Press edges only: POINTER repeats the held level
                // on every mouse packet during a drag.
                let left = b & BUTTON_LEFT != 0;
                let press = left && !self.held_left;
                let release = !left && self.held_left;
                self.held_left = left;
                self.hover = self.hit(c, x, y);
                if press {
                    self.armed = self.hover;
                    if let Some(i) = self.hover {
                        self.selected = i;
                    }
                } else if release
                    && let Some(i) = self.armed.take()
                    && self.hover == Some(i)
                {
                    self.launch(i);
                }
            }
            KEY if event & (1 << 24) != 0 => match (event >> 8) & 0x1ff {
                0x148 => self.selected = self.selected.saturating_sub(1),
                0x150 => self.selected = (self.selected + 1).min(LAUNCHER_APP - 1),
                28 | 0x11c => self.launch(self.selected),
                _ => {}
            },
            _ => {}
        }
        self.draw(c);
    }
    fn draw(&self, c: &mut Canvas) {
        c.fill(PANEL);
        for (i, label) in TITLES[..LAUNCHER_APP].iter().enumerate() {
            let b = button(c, i);
            let pressed = self.held_left && self.armed == Some(i) && self.hover == Some(i);
            let face = if pressed {
                0x909090
            } else if self.hover == Some(i) {
                0xe2e2e2
            } else {
                0xc8c8c8
            };
            // The keyboard selection keeps an accent outline so
            // Enter has a visible target.
            if i == self.selected {
                c.rect(Rect(b.0 - 2, b.1 - 2, b.2 + 4, b.3 + 4), ACCENT);
            }
            c.framed(b, INK, face);
            let shift = i32::from(pressed);
            c.text(b.0 + 8 + shift, b.1 + 5 + shift, INK, label);
        }
        if let Some(status) = self.status {
            c.text(
                SIDE,
                c.h - 20,
                if self.status_error {
                    0xa02020
                } else {
                    0x405060
                },
                status,
            );
        }
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut launcher = Launcher::default();
    kazuos_runtime::client::run(LAUNCHER_APP, |event, c| launcher.frame(event, c))
}
