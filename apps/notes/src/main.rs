#![no_std]
#![no_main]
use kazuos_gui::*;

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut app = Notes::new();
    kazuos_runtime::client::run(kazuos_abi::NOTES, |event, c| {
        app.frame(event, c);
        true
    })
}

const BLANK: Rect = Rect(6, 5, 56, 24);

struct Notes {
    buf: [u8; 1024],
    len: usize,
    new_button: Button,
}
fn ascii(code: u16, shift: bool) -> Option<u8> {
    let keys: &[u8] = if shift {
        b"_+{}:\"~|<>?"
    } else {
        b"-=[];' \\,./"
    };
    match code {
        2..=11 => Some(if shift {
            b"!@#$%^&*()"[(code - 2) as usize]
        } else {
            b"1234567890"[(code - 2) as usize]
        }),
        16..=25 => Some(b"qwertyuiop"[(code - 16) as usize]),
        30..=38 => Some(b"asdfghjkl"[(code - 30) as usize]),
        44..=50 => Some(b"zxcvbnm"[(code - 44) as usize]),
        57 => Some(b' '),
        28 | 0x11c => Some(b'\n'),
        41 if !shift => Some(b'`'),
        _ => [12, 13, 26, 27, 39, 40, 41, 43, 51, 52, 53]
            .iter()
            .position(|&n| n == code)
            .map(|i| keys[i]),
    }
    .map(|b| if shift { b.to_ascii_uppercase() } else { b })
}

impl Notes {
    fn new() -> Self {
        Self {
            buf: [0; 1024],
            len: 0,
            new_button: Button::default(),
        }
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        match event & 255 {
            KEY if event & (1 << 24) != 0 => {
                let code = (event >> 8) as u16;
                if code == 14 {
                    self.len = self.len.saturating_sub(1)
                } else if let Some(b) = ascii(code, event & (1 << 25) != 0)
                    && self.len < self.buf.len()
                {
                    self.buf[self.len] = b;
                    self.len += 1;
                }
            }
            POINTER => {
                let (x, y, b) = coords(event);
                if self.new_button.update(BLANK, x, y, b) {
                    self.len = 0;
                }
            }
            _ => {}
        }
        c.fill(PANEL);
        c.button(BLANK, "New", self.new_button.pressed);
        c.framed(Rect(6, 34, c.w - 12, c.h - 40), INK, WHITE);
        let count = Label::<32>::format(format_args!("{} / 1024", self.len));
        c.text(c.w - 8 - width(count.text()), 10, INK, count.text());
        let (mut column, mut line) = (0, 0);
        let mut positions = [(0, 0); 1024];
        for (i, &ch) in self.buf[..self.len].iter().enumerate() {
            let span = ADVANCE;
            if column + span > c.w - 28 || ch == b'\n' {
                line += 1;
                column = 0
            }
            if ch != b'\n' {
                positions[i] = (column, line);
                column += span
            }
        }
        let first = (line - 15).max(0);
        for (i, &ch) in self.buf[..self.len].iter().enumerate() {
            let (x, row) = positions[i];
            if row >= first && ch != b'\n' {
                c.text(
                    x + 12,
                    39 + (row - first) * 16,
                    INK,
                    core::str::from_utf8(&[ch]).unwrap(),
                )
            }
        }
        c.rect(Rect(12 + column, 39 + (line - first) * 16, 1, GLYPH_H), INK);
    }
}
