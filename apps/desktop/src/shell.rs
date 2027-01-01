// Window decoration and taskbar geometry adapted from kazuos-legacy's gui.rs.
use alloc::vec::Vec;
use kazuos_gui::*;

// The taskbar Start button reports this desktop-local ID, which
// can never collide with a client window ID (those count upward
// from 1). The launcher itself is a separate process now; the
// button toggles its window.
pub const START: usize = usize::MAX;
pub const BORDER: i32 = 4;
pub const TITLE: i32 = 28;
pub const TASKBAR: i32 = 40;
const CLOSE: i32 = 18;
const BTN_GAP: i32 = 4;
pub const CLOCK_W: i32 = 100;
const PAD: i32 = 6;
const SLOT: i32 = 136;
const PAGER: i32 = 24;

#[cfg(feature = "selftest")]
pub fn close_rect(r: Rect) -> Rect {
    button_rect(r, WND_BTN_ALL, WND_BTN_CLOSE).unwrap()
}
// Enabled titlebar buttons pack against the right edge in
// minimize, maximize, close order. A disabled button leaves no
// gap, so the remaining buttons shift right.
pub fn button_rect(Rect(x, y, w, _): Rect, buttons: u64, which: u64) -> Option<Rect> {
    if buttons & which == 0 {
        return None;
    }
    let right_of = [WND_BTN_MIN, WND_BTN_MAX, WND_BTN_CLOSE]
        .iter()
        .skip_while(|&&b| b != which)
        .skip(1)
        .filter(|&&b| buttons & b != 0)
        .count() as i32;
    // Buttons keep BORDER padding from the right edge whether
    // or not the window is maximized and frameless.
    Some(Rect(
        x + w - BORDER - CLOSE - right_of * (CLOSE + BTN_GAP),
        y + (TITLE - CLOSE) / 2,
        CLOSE,
        CLOSE,
    ))
}
pub fn button_at(r: Rect, buttons: u64, x: i32, y: i32) -> Option<u64> {
    [WND_BTN_MIN, WND_BTN_MAX, WND_BTN_CLOSE]
        .into_iter()
        .find(|&b| button_rect(r, buttons, b).is_some_and(|rect| rect.contains(x, y)))
}
#[allow(clippy::too_many_arguments)]
pub fn frame(
    c: &mut Canvas,
    r: Rect,
    active: bool,
    title: &str,
    titlebar: bool,
    buttons: u64,
    hover: Option<u64>,
    pressed: Option<u64>,
    closing: bool,
    maximized: bool,
) {
    let Rect(x, y, w, h) = r;
    // A maximized window is frameless: no border around the
    // client area, only the titlebar strip at the top. The
    // border is only the edge strips; the client area is never
    // filled here, so transparent surface pixels composite over
    // whatever is below the window instead of a frame color.
    if !maximized {
        let border = if active { 0x3a6ab8 } else { 0x444e5e };
        c.rect(Rect(x, y, BORDER, h), border);
        c.rect(Rect(x + w - BORDER, y, BORDER, h), border);
        c.rect(Rect(x, y + h - BORDER, w, BORDER), border);
        if !titlebar {
            c.rect(Rect(x, y, w, BORDER), border);
        }
    }
    if !titlebar {
        return;
    }
    // A window in its close grace period dims its titlebar so
    // the pending close is visible while it stays on screen.
    let bar = if closing {
        0x5a5a5a
    } else if active {
        ACCENT
    } else {
        0x4a5566
    };
    c.rect(Rect(x, y, w, TITLE), bar);
    // The title stops before the first enabled button (or the
    // right edge when there are none) and ellipsizes instead
    // of running underneath the buttons on narrow windows.
    let buttons_left = [WND_BTN_MIN, WND_BTN_MAX, WND_BTN_CLOSE]
        .into_iter()
        .filter_map(|which| button_rect(r, buttons, which))
        .map(|b| b.0)
        .min();
    let title_right = buttons_left.map_or(x + w - BORDER, |left| left - 4);
    c.text_ellipsized(
        x + BORDER + 4,
        y + (TITLE - GLYPH_H) / 2,
        if active && !closing { WHITE } else { 0xced6e0 },
        title,
        title_right - (x + BORDER + 4),
    );
    for which in [WND_BTN_MIN, WND_BTN_MAX, WND_BTN_CLOSE] {
        let Some(b) = button_rect(r, buttons, which) else {
            continue;
        };
        let shade = if pressed == Some(which) {
            if which == WND_BTN_CLOSE {
                0x802828
            } else {
                0x2c3644
            }
        } else if hover == Some(which) {
            if which == WND_BTN_CLOSE {
                0xe05050
            } else {
                0x66788e
            }
        } else if which == WND_BTN_CLOSE {
            0xc04040
        } else {
            0x546276
        };
        c.rect(b, shade);
        // The glyph shifts one pixel while pressed, like the
        // Files context menu items.
        let shift = i32::from(pressed == Some(which));
        match which {
            WND_BTN_MIN => c.rect(Rect(b.0 + 4 + shift, b.1 + CLOSE - 6 + shift, 10, 2), WHITE),
            WND_BTN_MAX if maximized => {
                // Restore glyph: two overlapping squares, the
                // back one peeking out at the top right.
                let back = Rect(b.0 + 7 + shift, b.1 + 3 + shift, 8, 8);
                c.rect(back, WHITE);
                c.rect(Rect(back.0 + 2, back.1 + 2, 4, 4), shade);
                let front = Rect(b.0 + 3 + shift, b.1 + 7 + shift, 8, 8);
                c.rect(front, WHITE);
                c.rect(Rect(front.0 + 2, front.1 + 2, 4, 4), shade);
            }
            WND_BTN_MAX => {
                let g = Rect(b.0 + 4 + shift, b.1 + 4 + shift, 10, 10);
                c.rect(g, WHITE);
                c.rect(Rect(g.0 + 2, g.1 + 2, 6, 6), shade);
            }
            _ => {
                // Close icon: two diagonal strokes in the same
                // 10x10 box the maximize square uses, drawn as
                // shapes like the minimize and maximize icons
                // instead of a text glyph.
                let g = Rect(b.0 + 4 + shift, b.1 + 4 + shift, 10, 10);
                c.line((g.0, g.1), (g.0 + 8, g.1 + 8), 2, WHITE);
                c.line((g.0 + 8, g.1), (g.0, g.1 + 8), 2, WHITE);
            }
        }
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
        // One slot is always the Start button; the rest page
        // through the open windows.
        let per_page = (((room - PAGER - 4) / SLOT) - 1).max(1) as usize;
        Self {
            ids: Vec::new(),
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
        self.page = self.page.min(self.len().saturating_sub(1) / self.per_page);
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
                    Rect(
                        PAD + (j as i32 + 1) * SLOT,
                        self.top + 5,
                        SLOT - 4,
                        TASKBAR - 10,
                    ),
                )
            })
    }
    fn start_rect(&self) -> Rect {
        Rect(PAD, self.top + 5, SLOT - 4, TASKBAR - 10)
    }
    pub fn start_contains(&self, x: i32, y: i32) -> bool {
        self.start_rect().contains(x, y)
    }
    pub fn click(&mut self, x: i32, y: i32) -> Option<usize> {
        if self.start_rect().contains(x, y) {
            return Some(START);
        }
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
    // Layout: [Start] [window list] [space filler] [pager]
    // [uptime]. Start sits outside the window list as a plain
    // button: it only reacts to hover and press, and never
    // lights up with the launcher window's focus.
    pub fn draw(
        &self,
        c: &mut Canvas,
        focus: Option<usize>,
        start_hover: bool,
        start_pressed: bool,
        title: impl Fn(usize) -> Label<32>,
    ) {
        glass(c);
        let start = self.start_rect();
        let (shade, alpha, fg) = if start_pressed {
            (0x2c3644, 130, WHITE)
        } else if start_hover {
            (0x4a5a70, 100, WHITE)
        } else {
            (0x384456, 70, 0xc6d0dc)
        };
        c.glass(start, 0, shade, alpha);
        let shift = i32::from(start_pressed);
        c.text(
            start.0 + 6 + shift,
            start.1 + (start.3 - GLYPH_H) / 2 + shift,
            fg,
            "KazuOS",
        );
        for (id, r) in self.buttons() {
            let active = focus == Some(id);
            if active {
                c.glass(r, 0, 0x4c8ce0, 150);
                c.rect(Rect(r.0, r.1 + r.3 - 2, r.2, 2), 0x80b4ff);
            } else {
                c.glass(r, 0, 0x384456, 70);
            }
            // Long titles ellipsize inside the slot instead of
            // spilling over the neighbouring buttons.
            c.text_ellipsized(
                r.0 + 6,
                r.1 + (r.3 - GLYPH_H) / 2,
                if active { WHITE } else { 0xc6d0dc },
                title(id).text(),
                r.2 - 12,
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

// Titlebar context menu: Restore, Minimize, Maximize, Close.
// Disabled items stay visible but dimmed, like Windows.
pub const MENU_W: i32 = 148;
pub const MENU_ITEM_H: i32 = 24;
pub const MENU_ITEMS: usize = 4;
pub fn menu_rect(x: i32, y: i32) -> Rect {
    Rect(x, y, MENU_W, MENU_ITEM_H * MENU_ITEMS as i32 + 2)
}
pub fn menu_item_at(x: i32, y: i32, mx: i32, my: i32) -> Option<usize> {
    let r = menu_rect(x, y);
    if !r.contains(mx, my) {
        return None;
    }
    let item = ((my - y - 1) / MENU_ITEM_H) as usize;
    (item < MENU_ITEMS).then_some(item)
}
pub fn draw_menu(
    c: &mut Canvas,
    x: i32,
    y: i32,
    items: [(&str, bool); MENU_ITEMS],
    hover: Option<usize>,
) {
    let r = menu_rect(x, y);
    c.rect(r, 0x2a3442);
    c.rect(Rect(r.0, r.1, r.2, 1), 0x5a6a7e);
    c.rect(Rect(r.0, r.1 + r.3 - 1, r.2, 1), 0x5a6a7e);
    c.rect(Rect(r.0, r.1, 1, r.3), 0x5a6a7e);
    c.rect(Rect(r.0 + r.2 - 1, r.1, 1, r.3), 0x5a6a7e);
    for (i, (label, enabled)) in items.iter().enumerate() {
        let item = Rect(
            x + 1,
            y + 1 + i as i32 * MENU_ITEM_H,
            MENU_W - 2,
            MENU_ITEM_H,
        );
        if hover == Some(i) && *enabled {
            c.rect(item, ACCENT);
        }
        let fg = if !enabled {
            0x6a7684
        } else if hover == Some(i) {
            WHITE
        } else {
            0xd6dee8
        };
        c.text(item.0 + 10, item.1 + (MENU_ITEM_H - GLYPH_H) / 2, fg, label);
    }
}
