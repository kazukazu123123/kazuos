#![no_std]
#![no_main]
extern crate alloc;
use alloc::string::String;
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::{file_open, file_read};

// Kernel Log Viewer: tails /dev/klog in a window. The fd keeps
// its own read offset in the kernel, so this app reads the log
// from the start on open and then only the new lines on each
// 500 ms timer PAINT. App LOG_WRITE text never lands in klog,
// so what shows here is kernel log lines only.
const TOP: i32 = 40;
const ROW: i32 = 16;
const FG: u32 = 0xe6ebf0;
const DIM: u32 = 0x96a5b4;
const BG: u32 = 0x161c26;
const BAR_W: i32 = 10;
// Keep at most this much text; older lines drop off the top,
// like the kernel ring buffer itself.
const KEEP: usize = 64 * 1024;
const FOLLOW: Rect = Rect(8, 8, 112, 24);
const CLEAR: Rect = Rect(128, 8, 72, 24);

#[derive(Default)]
struct Viewer {
    fd: Option<u64>,
    text: String,
    // First visible line. In follow mode it sticks to the last
    // page; scrolling up leaves follow mode.
    scroll: usize,
    follow: bool,
    follow_btn: Button,
    clear_btn: Button,
    status: &'static str,
    // Size of the last frame actually drawn. A timer PAINT at
    // a new size must draw even with no new log lines, because
    // the resize PAINT may have coalesced into it.
    drawn_size: (i32, i32),
}

impl Viewer {
    fn new() -> Self {
        Self {
            follow: true,
            ..Self::default()
        }
    }
    fn lines(&self) -> usize {
        self.text.bytes().filter(|&b| b == b'\n').count()
            + usize::from(!self.text.is_empty() && !self.text.ends_with('\n'))
    }
    fn visible(c: &Canvas) -> usize {
        ((c.h - TOP - 8) / ROW).max(1) as usize
    }
    fn cols(c: &Canvas) -> usize {
        ((c.w - BAR_W - 24) / ADVANCE).max(1) as usize
    }
    // Display rows after wrapping long lines at cols, so the
    // tail of a long kernel line is shown instead of cut off.
    fn rows(&self, cols: usize) -> usize {
        self.text
            .lines()
            .map(|line| line.len().div_ceil(cols).max(1))
            .sum()
    }
    fn max_scroll(&self, c: &Canvas) -> usize {
        self.rows(Self::cols(c)).saturating_sub(Self::visible(c))
    }
    fn bar(c: &Canvas) -> Rect {
        Rect(c.w - BAR_W - 4, TOP, BAR_W, c.h - TOP - 8)
    }
    // Thumb geometry is the single source for both drawing and
    // pointer mapping, so the drag scale always matches the
    // thumb on screen, even when it is taller than the minimum.
    fn thumb(&self, c: &Canvas) -> Rect {
        let bar = Self::bar(c);
        let total = self.rows(Self::cols(c)).max(1);
        let visible = Self::visible(c).min(total);
        let height = (bar.3 * visible as i32 / total as i32).max(24).min(bar.3);
        let span = bar.3 - height;
        let max = self.max_scroll(c);
        let y = bar.1
            + if max == 0 {
                0
            } else {
                span * self.scroll.min(max) as i32 / max as i32
            };
        Rect(bar.0, y, bar.2, height)
    }
    fn scroll_to(&mut self, c: &Canvas, y: i32) {
        let bar = Self::bar(c);
        let thumb = self.thumb(c);
        let span = (bar.3 - thumb.3).max(1);
        let at = (y - bar.1 - thumb.3 / 2).clamp(0, span);
        let max = self.max_scroll(c);
        // Round to the nearest row so the pointer position and
        // the drawn thumb position stay inverses of each other.
        self.scroll = (at as usize * max + span as usize / 2) / span as usize;
        self.scroll = self.scroll.min(max);
        self.follow = self.scroll >= max;
    }
    // True when new log text (or a new status) arrived, so
    // the caller knows whether a redraw would change anything.
    fn poll(&mut self) -> bool {
        if self.fd.is_none() {
            match file_open(DEV_KLOG) {
                Ok(fd) => self.fd = Some(fd),
                Err(_) => {
                    let changed = self.status != "Cannot open /dev/klog";
                    self.status = "Cannot open /dev/klog";
                    return changed;
                }
            }
        }
        let fd = self.fd.unwrap();
        let mut buf = [0u8; 4096];
        let mut changed = false;
        loop {
            match file_read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    changed = true;
                    self.text
                        .push_str(core::str::from_utf8(&buf[..n]).unwrap_or(""));
                    if self.text.len() > KEEP {
                        // Drop whole lines from the front.
                        let cut = self.text.len() - KEEP;
                        let at = self.text[cut..].find('\n').map_or(cut, |i| cut + i + 1);
                        self.text.drain(..at);
                    }
                }
                Err(_) => {
                    changed |= self.status != "Read error";
                    self.status = "Read error";
                    break;
                }
            }
        }
        changed
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) -> bool {
        // New lines arrive on the timer PAINT; other events just
        // redraw, but polling then too keeps the view current
        // after a resize or a click.
        let changed = self.poll();
        // A timer tick with no new lines and the same size
        // would redraw the identical frame. Answer unchanged
        // instead, so hundreds of viewers do not each copy and
        // recomposite a full window twice a second.
        if paint_is_timer(event) && !changed && self.drawn_size == (c.w, c.h) {
            return false;
        }
        match event & 255 {
            POINTER => {
                let (x, y, b) = coords(event);
                if self.follow_btn.update(FOLLOW, x, y, b) {
                    self.follow = !self.follow;
                }
                if self.clear_btn.update(CLEAR, x, y, b) {
                    // Clears the view only; the kernel ring and
                    // this fd's offset are untouched, so only
                    // lines logged from now on appear.
                    self.text.clear();
                    self.scroll = 0;
                }
                // Scrollbar: click or drag in the track.
                if b & BUTTON_LEFT != 0 && Self::bar(c).contains(x, y) && self.max_scroll(c) > 0 {
                    self.scroll_to(c, y);
                }
            }
            KEY if event & (1 << 24) != 0 => {
                let page = Self::visible(c);
                match (event >> 8) & 0x1ff {
                    0x148 => {
                        self.scroll = self.scroll.saturating_sub(1);
                        self.follow = false;
                    }
                    0x150 => self.scroll += 1,
                    0x149 => {
                        self.scroll = self.scroll.saturating_sub(page);
                        self.follow = false;
                    }
                    0x151 => self.scroll += page,
                    // Home / End.
                    0x147 => {
                        self.scroll = 0;
                        self.follow = false;
                    }
                    0x14f => self.follow = true,
                    // F toggles follow.
                    33 => self.follow = !self.follow,
                    _ => {}
                }
                if self.scroll >= self.max_scroll(c) {
                    self.follow = true;
                }
            }
            _ => {}
        }
        if self.follow {
            self.scroll = self.max_scroll(c);
        }
        self.scroll = self.scroll.min(self.max_scroll(c));
        self.follow_btn.selected = self.follow;
        self.draw(c);
        self.drawn_size = (c.w, c.h);
        true
    }
    fn draw(&self, c: &mut Canvas) {
        c.fill(BG);
        self.follow_btn.draw(
            c,
            FOLLOW,
            if self.follow {
                "Follow: On"
            } else {
                "Follow: Off"
            },
        );
        self.clear_btn.draw(c, CLEAR, "Clear");
        let status = if self.status.is_empty() {
            Label::<32>::format(format_args!("{} lines", self.lines()))
        } else {
            Label::<32>::format(format_args!("{}", self.status))
        };
        c.text(212, 13, DIM, status.text());
        let visible = Self::visible(c);
        let cols = Self::cols(c);
        // Wrap long lines onto following rows. Kernel log text
        // is ASCII, so byte chunks are char boundaries.
        let mut row = 0usize;
        'outer: for line in self.text.lines() {
            let mut rest = line;
            loop {
                let take = rest.len().min(cols);
                if row >= self.scroll {
                    let i = row - self.scroll;
                    if i >= visible {
                        break 'outer;
                    }
                    c.text(12, TOP + i as i32 * ROW, FG, &rest[..take]);
                }
                row += 1;
                if take >= rest.len() {
                    break;
                }
                rest = &rest[take..];
            }
        }
        // Scrollbar thumb, sized by the visible fraction.
        if self.max_scroll(c) > 0 {
            c.rect(Self::bar(c), 0x202938);
            c.rect(self.thumb(c), 0x465466);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut viewer = Viewer::new();
    kazuos_runtime::client::run(KLOGVIEWER, |event, c| viewer.frame(event, c))
}
