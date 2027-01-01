#![no_std]
#![no_main]
use kazuos_gui::*;

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut app = Calc::default();
    kazuos_runtime::client::run(kazuos_abi::CALCULATOR, |event, c| {
        app.frame(event, c);
        true
    })
}

const BUTTONS: &[u8] = b"C<%/789*456-123+000=";
const LIMIT: i64 = 999_999_999;

#[derive(Default)]
struct Calc {
    lhs: i64,
    value: i64,
    op: u8,
    fresh: bool,
    error: bool,
    armed: Option<usize>,
    at: (i32, i32),
    held: bool,
}
fn button(i: usize) -> Rect {
    Rect(
        8 + i as i32 % 4 * 49,
        44 + i as i32 / 4 * 35,
        if i == 16 { 143 } else { 45 },
        31,
    )
}
impl Calc {
    fn apply(&mut self, k: u8) {
        if k == b'C' || self.error {
            *self = Self::default();
            return;
        }
        if k.is_ascii_digit() {
            if self.fresh {
                self.value = 0;
                self.fresh = false
            }
            let next = self.value * 10 + i64::from(k - b'0');
            if next.abs() <= LIMIT {
                self.value = next
            }
        } else if k == b'<' {
            self.value /= 10
        } else if k == b'%' {
            self.value /= 100
        } else {
            if self.op != 0 && !self.fresh {
                let (a, b) = (self.lhs, self.value);
                self.value = match self.op {
                    b'+' => a + b,
                    b'-' => a - b,
                    b'*' => a * b,
                    b'/' if b != 0 => a / b,
                    _ => {
                        self.error = true;
                        0
                    }
                };
                if self.value.abs() > LIMIT {
                    self.error = true;
                    self.value = 0
                }
            }
            self.lhs = self.value;
            self.op = if k == b'=' { 0 } else { k };
            self.fresh = true;
        }
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        match event & 255 {
            POINTER => {
                let (x, y, b) = coords(event);
                self.at = (x, y);
                if !self.held && b & 1 != 0 {
                    self.armed = (0..20).find(|&i| button(i).contains(x, y));
                    if let Some(i) = self.armed {
                        self.apply(BUTTONS[i])
                    }
                }
                self.held = b & 1 != 0;
                if !self.held {
                    self.armed = None
                }
            }
            KEY if event & (1 << 24) != 0 => {
                let shift = event & (1 << 25) != 0;
                let key = match (event >> 8) as u16 {
                    9 if shift => b'*',
                    2..=11 => b"1234567890"[(event as usize >> 8 & 65535) - 2],
                    12 => b'-',
                    13 if shift => b'+',
                    13 | 28 | 0x11c => b'=',
                    53 => b'/',
                    14 => b'<',
                    1 | 46 => b'C',
                    _ => 0,
                };
                if key != 0 {
                    self.apply(key)
                }
            }
            _ => {}
        }
        c.fill(PANEL);
        let label = Label::<16>::format(format_args!("{}", self.value));
        let text = if self.error { "Error" } else { label.text() };
        c.framed(Rect(8, 8, c.w - 16, 30), INK, WHITE);
        c.text(c.w - 16 - width(text), 16, INK, text);
        if self.op != 0 {
            c.text(16, 16, ACCENT, core::str::from_utf8(&[self.op]).unwrap());
        }
        for (i, ch) in BUTTONS.iter().enumerate() {
            if i == 17 || i == 18 {
                continue;
            }
            let r = button(i);
            c.button(
                r,
                core::str::from_utf8(&[*ch]).unwrap(),
                self.armed == Some(i) && button(i).contains(self.at.0, self.at.1),
            );
        }
    }
}
