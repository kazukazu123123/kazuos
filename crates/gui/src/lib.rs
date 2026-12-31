#![no_std]
mod draw;
mod font;
pub use draw::*;

// Small, allocation-free ASCII formatting for labels and numeric fields.
pub struct Label<const N: usize> {
    bytes: [u8; N],
    len: usize,
}
impl<const N: usize> Label<N> {
    pub fn format(args: core::fmt::Arguments<'_>) -> Self {
        use core::fmt::Write;
        let mut s = Self {
            bytes: [0; N],
            len: 0,
        };
        s.write_fmt(args).expect("label too long");
        s
    }
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap()
    }
}
impl<const N: usize> core::fmt::Write for Label<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        if end > N {
            return Err(core::fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

pub const COMMIT: u64 = 1;
pub const PAINT: u64 = 2;
pub const END_TASK: u64 = 3;
pub const STOP: u64 = 4;
pub const KEY: u64 = 5;
pub const POINTER: u64 = 6;
// Client to compositor: bit 8 requests backdrop blur behind the
// transparent parts of the window surface. Default is off.
pub const SET_BLUR: u64 = 7;
// Client to compositor: style bits in bits 8 and up.
pub const SET_STYLE: u64 = 8;
// Files or Launcher to compositor: launch the app index in
// bits 8 and up. The
// compositor stays the launch authority, so APP_LAUNCH remains
// desktop-only and neither needs extra kernel permission. The
// compositor answers the requesting window with LAUNCH_RESULT and
// a result code in bits 8 and up: 0 on success, otherwise the
// error code APP_LAUNCH returned, such as OUT_OF_MEMORY.
pub const LAUNCH_REQUEST: u64 = 9;
pub const LAUNCH_RESULT: u64 = 10;
// Pointer button bits, as reported by the PS/2 mouse.
pub const BUTTON_LEFT: u8 = 1;
pub const BUTTON_RIGHT: u8 = 2;
pub const STYLE_BORDERLESS: u64 = 1 << 8;
pub const STYLE_TITLEBAR: u64 = 1 << 9;
pub const STYLE_MOVABLE: u64 = 1 << 10;
pub const STYLE_RESIZABLE: u64 = 1 << 11;
// Titlebar button flags carried in SET_STYLE. A window without
// WND_BTN_CLOSE has no close button; Task Manager can still end
// it. The default style enables all three.
pub const WND_BTN_CLOSE: u64 = 1 << 12;
pub const WND_BTN_MIN: u64 = 1 << 13;
pub const WND_BTN_MAX: u64 = 1 << 14;
pub const WND_BTN_ALL: u64 = WND_BTN_CLOSE | WND_BTN_MIN | WND_BTN_MAX;

// PAINT carries the current client size so a resized window can
// redraw at its new dimensions. The kernel grows the surface to
// fit before the compositor sends the new size. Bit 40 marks the
// compositor's 500 ms timer PAINT, as opposed to a resize or other
// redraw PAINT, so Task Manager can refresh its data only on the
// timer and merely redraw existing data at a new size otherwise.
pub const PAINT_TIMER: u64 = 1 << 40;
pub fn paint(w: i32, h: i32) -> u64 {
    PAINT | ((w as u16 as u64) << 8) | ((h as u16 as u64) << 24)
}
pub fn timer_paint(w: i32, h: i32) -> u64 {
    paint(w, h) | PAINT_TIMER
}
pub fn paint_is_timer(event: u64) -> bool {
    event & 255 == PAINT && event & PAINT_TIMER != 0
}
pub fn paint_size(event: u64) -> Option<(i32, i32)> {
    if event & 255 != PAINT {
        return None;
    }
    let (w, h) = ((event >> 8) as u16 as i32, (event >> 24) as u16 as i32);
    (w > 0 && h > 0).then_some((w, h))
}
pub const WHITE: u32 = 0xffffff;
pub const INK: u32 = 0;
pub const PANEL: u32 = 0xe8e8e8;
pub const ACCENT: u32 = 0x2860c0;
pub const TITLES: [&str; 7] = [
    "Notes",
    "Calculator",
    "Paint",
    "Task Manager",
    "Files",
    "Kernel Log Viewer",
    "Launcher",
];

// Pointer coordinates are client-relative and signed: while a
// press is captured by a window, dragging outside it reports
// positions beyond the client rectangle instead of clamping to
// its edge, so buttons un-press and a release outside does not
// fire. With no buttons held, the topmost client under the
// cursor receives hover events (buttons 0), and leaving it is
// reported once with outside coordinates.
pub fn pointer(x: i32, y: i32, b: u8) -> u64 {
    POINTER
        | ((x as i16 as u16 as u64) << 8)
        | ((y as i16 as u16 as u64) << 24)
        | ((b as u64) << 40)
}
pub fn coords(v: u64) -> (i32, i32, u8) {
    (
        (v >> 8) as u16 as i16 as i32,
        (v >> 24) as u16 as i16 as i32,
        (v >> 40) as u8,
    )
}
pub fn key(code: u16, down: bool, shift: bool) -> u64 {
    KEY | ((code as u64) << 8) | ((down as u64) << 24) | ((shift as u64) << 25)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect(pub i32, pub i32, pub i32, pub i32);
impl Rect {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.0 && x < self.0 + self.2 && y >= self.1 && y < self.1 + self.3
    }
    pub fn is_empty(self) -> bool {
        self.2 <= 0 || self.3 <= 0
    }
    pub fn intersects(self, other: Rect) -> bool {
        !self.intersect(other).is_empty()
    }
    pub fn intersect(self, other: Rect) -> Rect {
        let x = self.0.max(other.0);
        let y = self.1.max(other.1);
        let right = (self.0 + self.2).min(other.0 + other.2);
        let bottom = (self.1 + self.3).min(other.1 + other.3);
        Rect(x, y, (right - x).max(0), (bottom - y).max(0))
    }
    pub fn union(self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x = self.0.min(other.0);
        let y = self.1.min(other.1);
        let right = (self.0 + self.2).max(other.0 + other.2);
        let bottom = (self.1 + self.3).max(other.1 + other.3);
        Rect(x, y, right - x, bottom - y)
    }
}
/// Fire only on release inside the control where the press began.
#[derive(Default)]
pub struct Button {
    held: bool,
    armed: bool,
    pub pressed: bool,
}
impl Button {
    pub fn update(&mut self, r: Rect, x: i32, y: i32, buttons: u8) -> bool {
        let down = buttons & 1 != 0;
        let inside = r.contains(x, y);
        if down && !self.held {
            self.armed = inside
        }
        let fire = self.held && !down && self.armed && inside;
        self.held = down;
        self.pressed = self.armed && down && inside;
        fire
    }
}
pub const ADVANCE: i32 = 8;
pub const GLYPH_H: i32 = 14;
pub fn width(s: &str) -> i32 {
    s.len() as i32 * ADVANCE
}
// Split `s` for drawing inside `max_width` pixels. When the
// text fits, the whole string comes back with `false`. When it
// overflows, a trimmed prefix comes back with `true`, meaning
// the caller appends "..." so the cut is visible instead of
// the text running into whatever sits next to it. A width too
// narrow for the full ellipsis yields as many dots as fit.
pub fn ellipsize(s: &str, max_width: i32) -> (&str, bool) {
    if width(s) <= max_width {
        return (s, false);
    }
    let dots = width("...");
    if max_width < dots {
        let n = (max_width / ADVANCE).clamp(0, 3) as usize;
        return (&"..."[..n], false);
    }
    let keep = ((max_width - dots) / ADVANCE) as usize;
    let mut end = keep.min(s.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (s[..end].trim_end(), true)
}
