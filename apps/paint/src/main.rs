#![no_std]
#![no_main]
use kazuos_gui::*;

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut app = Paint::default();
    kazuos_runtime::client::run(kazuos_abi::PAINT_APP, |event, c| {
        app.frame(event, c);
        true
    })
}

const COLORS: [u32; 6] = [INK, 0xc04040, 0x2860c0, 0x008040, 0xffa000, WHITE];
const CLEAR: Rect = Rect(398, 6, 72, 24);

#[derive(Default)]
struct Paint {
    ink: usize,
    clear: Button,
    drawing: bool,
    held: bool,
    previous: Option<(i32, i32)>,
}
impl Paint {
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        if event & 255 == PAINT {
            c.fill(WHITE);
            *self = Self::default()
        }
        if event & 255 == POINTER {
            let (x, y, b) = coords(event);
            let down = b & 1 != 0;
            if self.clear.update(CLEAR, x, y, b) {
                c.fill(WHITE)
            }
            if down && !self.held {
                self.drawing = y >= 38;
                if (12..228).contains(&x) && y < 36 {
                    self.ink = (x - 12) as usize / 36
                }
            }
            self.held = down;
            if !down || !self.drawing || y < 38 || x < 0 || x >= c.w || y >= c.h {
                self.previous = None;
            } else {
                let p = (x - 2, y - 2);
                c.line(self.previous.unwrap_or(p), p, 5, COLORS[self.ink]);
                self.previous = Some(p)
            }
        }
        c.rect(Rect(0, 0, c.w, 36), PANEL);
        c.rect(Rect(0, 35, c.w, 1), INK);
        for (i, &color) in COLORS.iter().enumerate() {
            let x = 18 + i as i32 * 36;
            if self.ink == i {
                c.rect(Rect(x - 3, 3, 30, 30), ACCENT)
            }
            c.framed(Rect(x, 6, 24, 24), INK, color);
        }
        c.button(CLEAR, "Clear", self.clear.pressed);
    }
}
