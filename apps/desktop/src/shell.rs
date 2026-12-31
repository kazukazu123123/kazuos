// Window decoration and taskbar geometry adapted from kazuos-legacy's gui.rs.
use alloc::vec;
use alloc::vec::Vec;
use kazuos_gui::*;

// The launcher uses a desktop-local ID that can never collide with a
// client window ID, which count upward from 1.
pub const LAUNCHER: usize = usize::MAX;
pub const BORDER: i32 = 4;
pub const TITLE: i32 = 28;
pub const TASKBAR: i32 = 40;
const CLOSE: i32 = 18;
pub const CLOCK_W: i32 = 100;
const PAD: i32 = 6;
const SLOT: i32 = 136;
const PAGER: i32 = 24;

pub fn close_rect(Rect(x, y, w, _): Rect) -> Rect {
    Rect(
        x + w - CLOSE - BORDER,
        y + (TITLE - CLOSE) / 2,
        CLOSE,
        CLOSE,
    )
}
pub fn frame(c: &mut Canvas, r: Rect, i: usize, active: bool, title: &str, titlebar: bool) {
    let Rect(x, y, w, _) = r;
    c.rect(r, if active { 0x3a6ab8 } else { 0x444e5e });
    if !titlebar {
        return;
    }
    c.rect(Rect(x, y, w, TITLE), if active { ACCENT } else { 0x4a5566 });
    c.text(
        x + BORDER + 4,
        y + (TITLE - GLYPH_H) / 2,
        if active { WHITE } else { 0xced6e0 },
        title,
    );
    if i != LAUNCHER {
        let close = close_rect(r);
        c.rect(close, 0xc04040);
        c.text(
            close.0 + (CLOSE - ADVANCE) / 2,
            close.1 + (CLOSE - GLYPH_H) / 2,
            WHITE,
            "x",
        );
    }
}
pub fn button(r: Rect, i: usize) -> Rect {
    Rect(r.0 + BORDER + 11, r.1 + TITLE + 12 + 32 * i as i32, 150, 24)
}
pub fn launcher(c: &mut Canvas, r: Rect, pressed: Option<usize>, hover: Option<usize>) {
    c.rect(
        Rect(
            r.0 + BORDER,
            r.1 + TITLE,
            r.2 - 2 * BORDER,
            r.3 - TITLE - BORDER,
        ),
        PANEL,
    );
    for (i, label) in TITLES.iter().enumerate() {
        let b = button(r, i);
        c.framed(
            b,
            INK,
            if pressed == Some(i) {
                0x909090
            } else if hover == Some(i) {
                0xe2e2e2
            } else {
                0xc8c8c8
            },
        );
        c.text(b.0 + 8, b.1 + 5, INK, label);
    }
}

// Delay writes by one radius so we can subtract the original pixels
// from the rolling sum without allocating a second taskbar image.
fn blur_line(p: &mut [u32], stride: usize, n: usize) {
    const R: usize = 8;
    let mut queue = [0; R + 1];
    let mut sum = [0u32; 3];
    let channels = |v: u32| [v & 255, (v >> 8) & 255, (v >> 16) & 255];
    let (mut lo, mut hi) = (0, 0);
    for x in 0..n {
        while hi < (x + R + 1).min(n) {
            for (s, v) in sum.iter_mut().zip(channels(p[hi * stride])) {
                *s += v
            }
            hi += 1;
        }
        let count = (hi - lo) as u32;
        queue[x % (R + 1)] = (sum[2] / count) << 16 | (sum[1] / count) << 8 | (sum[0] / count);
        if x >= R {
            for (s, v) in sum.iter_mut().zip(channels(p[lo * stride])) {
                *s -= v
            }
            p[lo * stride] = queue[lo % (R + 1)];
            lo += 1;
        }
    }
    for i in lo..n {
        p[i * stride] = queue[i % (R + 1)]
    }
}
fn glass(c: &mut Canvas) {
    let top = c.h - TASKBAR;
    let w = c.w as usize;
    let strip = &mut c.px[top as usize * w..];
    for _ in 0..3 {
        for row in strip.chunks_exact_mut(w) {
            blur_line(row, 1, w)
        }
        for x in 0..w {
            blur_line(&mut strip[x..], w, TASKBAR as usize)
        }
    }
    c.glass(Rect(0, top, c.w, TASKBAR), 0, 0x1e2a3c, 120);
    c.glass(Rect(0, top, c.w, 1), 0, 0x9cc4f0, 90);
}

// Blur the already composed backdrop inside a window client rect.
// The region is copied with a margin first, so repeated partial
// recompositions blur the fresh backdrop, never blurred pixels.
pub fn blur_region(c: &mut Canvas, rect: Rect) {
    let target = rect.intersect(c.clip).intersect(Rect(0, 0, c.w, c.h));
    if target.is_empty() {
        return;
    }
    let margin = 24;
    let area = Rect(
        target.0 - margin,
        target.1 - margin,
        target.2 + 2 * margin,
        target.3 + 2 * margin,
    )
    .intersect(Rect(0, 0, c.w, c.h));
    let (aw, ah) = (area.2 as usize, area.3 as usize);
    let mut copy = alloc::vec![0; aw * ah];
    for y in 0..ah {
        let at = (area.1 as usize + y) * c.w as usize + area.0 as usize;
        copy[y * aw..(y + 1) * aw].copy_from_slice(&c.px[at..at + aw]);
    }
    for _ in 0..3 {
        for row in copy.chunks_exact_mut(aw) {
            blur_line(row, 1, aw)
        }
        for x in 0..aw {
            blur_line(&mut copy[x..], aw, ah)
        }
    }
    for y in target.1..target.1 + target.3 {
        let at = (y as usize) * c.w as usize + target.0 as usize;
        let from = (y - area.1) as usize * aw + (target.0 - area.0) as usize;
        for (d, &px) in c.px[at..at + target.2 as usize]
            .iter_mut()
            .zip(&copy[from..from + target.2 as usize])
        {
            *d = px | OPAQUE;
        }
    }
}

pub struct Tasks {
    // Opening order stays independent of stacking order.
    ids: Vec<usize>,
    page: usize,
    per_page: usize,
    top: i32,
    pager_x: i32,
}
impl Tasks {
    pub fn new(w: i32, h: i32) -> Self {
        let room = w - CLOCK_W - PAD;
        let per_page = ((room - PAGER - 4) / SLOT).max(1) as usize;
        Self {
            ids: vec![LAUNCHER],
            page: 0,
            per_page,
            top: h - TASKBAR,
            pager_x: w - CLOCK_W - PAGER,
        }
    }
    pub fn open(&mut self, i: usize) {
        self.ids.push(i);
    }
    // Reserve room for one more task button before launching, so
    // the push in open cannot abort the desktop on OOM.
    pub fn reserve(&mut self) -> bool {
        self.ids.try_reserve(1).is_ok()
    }
    fn len(&self) -> usize {
        self.ids.len()
    }
    pub fn reveal(&mut self, i: usize) {
        self.page = self.ids.iter().position(|&id| id == i).unwrap() / self.per_page;
    }
    pub fn close(&mut self, i: usize) {
        let pos = self.ids.iter().position(|&id| id == i).unwrap();
        self.ids.remove(pos);
        self.page = self.page.min((self.len() - 1) / self.per_page);
    }
    fn buttons(&self) -> impl Iterator<Item = (usize, Rect)> + '_ {
        self.ids[..]
            .iter()
            .skip(self.page * self.per_page)
            .take(self.per_page)
            .enumerate()
            .map(|(j, &id)| {
                (
                    id,
                    Rect(PAD + j as i32 * SLOT, self.top + 5, SLOT - 4, TASKBAR - 10),
                )
            })
    }
    pub fn click(&mut self, x: i32, y: i32) -> Option<usize> {
        if self.len() > self.per_page && (self.pager_x..self.pager_x + PAGER).contains(&x) {
            if y < self.top + TASKBAR / 2 {
                self.page = self.page.saturating_sub(1)
            } else {
                self.page = (self.page + 1).min((self.len() - 1) / self.per_page)
            }
            return None;
        }
        self.buttons()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| id)
    }
    pub fn draw(&self, c: &mut Canvas, focus: Option<usize>, title: impl Fn(usize) -> Label<32>) {
        glass(c);
        for (id, r) in self.buttons() {
            let active = focus == Some(id);
            if active {
                c.glass(r, 0, 0x4c8ce0, 150);
                c.rect(Rect(r.0, r.1 + r.3 - 2, r.2, 2), 0x80b4ff);
            } else {
                c.glass(r, 0, 0x384456, 70);
            }
            c.text(
                r.0 + 6,
                r.1 + (r.3 - GLYPH_H) / 2,
                if active { WHITE } else { 0xc6d0dc },
                title(id).text(),
            );
        }
        if self.len() > self.per_page {
            let x = self.pager_x + (PAGER - ADVANCE) / 2;
            let color = |enabled| if enabled { WHITE } else { 0x5a6676 };
            c.text(x, self.top + 4, color(self.page > 0), "^");
            c.text(
                x,
                self.top + TASKBAR - GLYPH_H - 4,
                color(self.page < (self.len() - 1) / self.per_page),
                "v",
            );
        }
    }
}

pub fn clock(c: &mut Canvas, uptime: u64) {
    let h = uptime / 3600;
    let prefix = if h < 1000 { "up " } else { "" };
    let s = Label::<24>::format(format_args!(
        "{}{}:{:02}:{:02}",
        prefix,
        h % 1_000_000,
        uptime / 60 % 60,
        uptime % 60
    ));
    c.text(c.w - PAD - width(s.text()), 0, 0xdae4f0, s.text());
}
