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
    // One shared Button widget per catalog entry. A click
    // fires on release over the entry where the press began,
    // so dragging off cancels.
    buttons: [Button; LAUNCHER_APP],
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
                for i in 0..LAUNCHER_APP {
                    let r = button(c, i);
                    if self.buttons[i].update(r, x, y, b) {
                        self.selected = i;
                        self.launch(i);
                    } else if self.buttons[i].pressed {
                        // Pressing an entry also moves the
                        // keyboard selection to it.
                        self.selected = i;
                    }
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
    fn draw(&mut self, c: &mut Canvas) {
        c.fill(PANEL);
        for (i, label) in TITLES[..LAUNCHER_APP].iter().enumerate() {
            // The keyboard selection shows as the widget's
            // selected state so Enter has a visible target.
            self.buttons[i].selected = i == self.selected;
            let r = button(c, i);
            self.buttons[i].draw(c, r, label);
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
    kazuos_runtime::client::run(LAUNCHER_APP, |event, c| {
        launcher.frame(event, c);
        true
    })
}
