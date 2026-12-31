use super::{ADVANCE, GLYPH_H, Rect, ellipsize, font::FONT_7X14, width};
pub struct Canvas<'a> {
    pub px: &'a mut [u32],
    pub w: i32,
    pub h: i32,
    // Drawing is clipped to this rectangle. The compositor sets it to
    // the dirty region so a window drag only repaints what changed.
    pub clip: Rect,
}

// Surface pixels are ARGB8888. Drawing helpers set the alpha byte to
// opaque; a client that wants transparency writes alpha explicitly,
// and an unwritten pixel stays zero, which is fully transparent.
pub const OPAQUE: u32 = 0xff00_0000;

pub fn blend(a: u32, b: u32, t: u32) -> u32 {
    let t = t.min(256);
    let rb = 0xff00ff;
    ((((a & rb) * (256 - t) + (b & rb) * t) >> 8) & rb)
        | ((((a & 0xff00) * (256 - t) + (b & 0xff00) * t) >> 8) & 0xff00)
}
// Composite one ARGB source pixel over an opaque destination.
pub fn blend_alpha(dst: u32, src: u32) -> u32 {
    match src >> 24 {
        0 => dst,
        255 => src | OPAQUE,
        alpha => blend(dst, src, alpha) | OPAQUE,
    }
}
impl<'a> Canvas<'a> {
    pub fn new(px: &'a mut [u32], w: i32, h: i32) -> Self {
        assert_eq!(px.len(), w as usize * h as usize);
        Self {
            px,
            w,
            h,
            clip: Rect(0, 0, w, h),
        }
    }
    pub fn fill(&mut self, c: u32) {
        self.px.fill(c | OPAQUE)
    }
    pub fn clear(&mut self) {
        self.px.fill(0)
    }
    pub fn pixel(&mut self, x: i32, y: i32, c: u32) {
        if self.clip.contains(x, y) && (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            self.px[(y * self.w + x) as usize] = c | OPAQUE
        }
    }
    pub fn tint(&mut self, x: i32, y: i32, c: u32, t: u32) {
        if self.clip.contains(x, y) && (0..self.w).contains(&x) && (0..self.h).contains(&y) {
            let p = &mut self.px[(y * self.w + x) as usize];
            *p = blend(*p, c, t) | OPAQUE
        }
    }
    pub fn rect(&mut self, r: Rect, c: u32) {
        self.round(r, 0, c)
    }
    pub fn round(&mut self, r: Rect, radius: i32, c: u32) {
        self.glass(r, radius, c, 256)
    }
    pub fn glass(&mut self, Rect(x, y, w, h): Rect, radius: i32, c: u32, alpha: u32) {
        let radius = radius.min(w / 2).min(h / 2);
        for row in y.max(0).max(self.clip.1)..(y + h).min(self.h).min(self.clip.1 + self.clip.3) {
            let vertical = (row - y).min(y + h - 1 - row);
            let mut inset = 0;
            if vertical < radius {
                let dy = radius - vertical - 1;
                while (radius - inset) * (radius - inset) + dy * dy > radius * radius {
                    inset += 1
                }
            }
            let left = (x + inset).max(0).max(self.clip.0);
            let right = (x + w - inset).min(self.w).min(self.clip.0 + self.clip.2);
            if left >= right {
                continue;
            }
            let i = row * self.w;
            let span = &mut self.px[(i + left) as usize..(i + right) as usize];
            if alpha == 256 {
                span.fill(c | OPAQUE)
            } else {
                for p in span {
                    *p = blend(*p, c, alpha) | OPAQUE
                }
            }
        }
    }
    pub fn dot(&mut self, x: i32, y: i32, r: i32, c: u32) {
        self.round(Rect(x - r, y - r, r * 2, r * 2), r, c)
    }
    pub fn line(&mut self, a: (i32, i32), b: (i32, i32), weight: i32, c: u32) {
        let steps = (a.0 - b.0).abs().max((a.1 - b.1).abs()).max(1);
        for j in 0..=steps {
            let x = a.0 + (b.0 - a.0) * j / steps;
            let y = a.1 + (b.1 - a.1) * j / steps;
            self.rect(Rect(x, y, weight, weight), c)
        }
    }
    pub fn text(&mut self, mut x: i32, y: i32, c: u32, s: &str) {
        for ch in s.bytes() {
            if (32..=126).contains(&ch) {
                let base = (ch - 32) as usize * GLYPH_H as usize;
                for row in 0..GLYPH_H {
                    let bits = FONT_7X14[base + row as usize];
                    for col in 0..7 {
                        if bits & (0x80 >> col) != 0 {
                            self.pixel(x + col, y + row, c)
                        }
                    }
                }
            }
            x += ADVANCE;
        }
    }
    // Like `text`, but text wider than `max_width` is cut with
    // a trailing "..." instead of overflowing its slot.
    pub fn text_ellipsized(&mut self, x: i32, y: i32, c: u32, s: &str, max_width: i32) {
        let (head, dots) = ellipsize(s, max_width);
        self.text(x, y, c, head);
        if dots {
            self.text(x + width(head), y, c, "...");
        }
    }
    pub fn framed(&mut self, Rect(x, y, w, h): Rect, border: u32, face: u32) {
        self.rect(Rect(x, y, w, h), border);
        self.rect(Rect(x + 1, y + 1, w - 2, h - 2), face);
    }
    // Legacy entry point for apps not yet on the Button
    // widget. It draws through the widget palette so old and
    // new buttons match; new code uses Button::draw, which
    // also knows hover, selected, and disabled.
    pub fn button(&mut self, r: Rect, label: &str, pressed: bool) {
        let state = if pressed {
            crate::widget::State::Pressed
        } else {
            crate::widget::State::Normal
        };
        crate::widget::draw_button(self, r, label, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_glyphs_and_button_capture() {
        assert_eq!(FONT_7X14.len(), 95 * GLYPH_H as usize);
        let mut pixels = [0; 16 * 14];
        Canvas::new(&mut pixels, 16, 14).text(0, 0, 1, "A~");
        assert_eq!(pixels[2 * 16 + 3], 1 | OPAQUE);
        assert_eq!(pixels[3 * 16 + 8 + 1], 1 | OPAQUE);
        let r = Rect(20, 10, 40, 16);
        let mut b = crate::Button::default();
        for (x, buttons) in [(0, 1), (24, 1), (24, 0), (24, 1), (60, 0), (24, 1)] {
            assert!(!b.update(r, x, 15, buttons));
        }
        assert!(b.pressed);
        assert!(b.update(r, 24, 15, 0));
        assert!(!b.pressed)
    }
    #[test]
    fn clipping_and_blending() {
        let mut pixels = [0; 100];
        let mut c = Canvas::new(&mut pixels, 10, 10);
        c.round(Rect(-6, -6, 9, 9), 2, 0x112233);
        c.rect(Rect(13, 0, 2, 3), 1);
        assert_eq!(c.px[0], 0x112233 | OPAQUE);
        assert_eq!(c.px[4], 0);
        assert_eq!(blend(0, 0xffffff, 128), 0x7f7f7f);
        assert_eq!(blend_alpha(0x112233, 0), 0x112233);
        assert_eq!(blend_alpha(0, 0x80ffffff), 0x7f7f7f | OPAQUE);
        assert_eq!(blend_alpha(0, 0xff112233), 0x112233 | OPAQUE);
        let mut c = Canvas::new(&mut pixels, 10, 10);
        c.clip = Rect(2, 2, 3, 3);
        c.rect(Rect(0, 0, 10, 10), 7);
        c.pixel(9, 9, 7);
        assert_eq!(c.px[2 * 10 + 2], 7 | OPAQUE);
        assert_eq!(c.px[4 * 10 + 4], 7 | OPAQUE);
        assert_eq!(c.px[5 * 10 + 5], 0);
        assert_eq!(c.px[9 * 10 + 9], 0);
        assert_eq!(Rect(0, 0, 4, 4).union(Rect(6, 2, 4, 4)), Rect(0, 0, 10, 6));
        assert_eq!(
            Rect(0, 0, 4, 4).intersect(Rect(2, 3, 4, 4)),
            Rect(2, 3, 2, 1)
        );
    }
    #[test]
    fn ellipsize_cuts_overflow_with_dots() {
        // Fits, including exactly, stays whole.
        assert_eq!(ellipsize("Notes", 5 * ADVANCE), ("Notes", false));
        assert_eq!(ellipsize("Notes", 100), ("Notes", false));
        // Overflow keeps what fits beside the ellipsis and
        // trims the space before it.
        assert_eq!(
            ellipsize("Kernel Log Viewer", 15 * ADVANCE),
            ("Kernel Log V", true)
        );
        assert_eq!(
            ellipsize("Kernel Log Viewer", 14 * ADVANCE),
            ("Kernel Log", true)
        );
        // Too narrow for the full ellipsis: as many dots as
        // fit, down to nothing.
        assert_eq!(ellipsize("Notes", 2 * ADVANCE), ("..", false));
        assert_eq!(ellipsize("Notes", ADVANCE - 1), ("", false));
        assert_eq!(ellipsize("Notes", 0), ("", false));
        assert_eq!(ellipsize("Notes", -8), ("", false));
        // Drawing stays inside the slot and the dots land in
        // the last three character cells.
        let mut pixels = [0; 200 * 14];
        Canvas::new(&mut pixels, 200, 14).text_ellipsized(
            0,
            0,
            1,
            "Kernel Log Viewer",
            15 * ADVANCE,
        );
        let lit = |x: usize| pixels.iter().skip(x).step_by(200).any(|&p| p != 0);
        assert!((12 * ADVANCE as usize..15 * ADVANCE as usize).any(lit));
        assert!(!(15 * ADVANCE as usize..200).any(lit));
    }
}
