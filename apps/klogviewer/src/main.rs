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
    fn poll(&mut self) {
        if self.fd.is_none() {
            match file_open(DEV_KLOG) {
                Ok(fd) => self.fd = Some(fd),
                Err(_) => {
                    self.status = "Cannot open /dev/klog";
                    return;
                }
            }
        }
        let fd = self.fd.unwrap();
        let mut buf = [0u8; 4096];
        loop {
            match file_read(fd, &mut buf) {
                Ok(0) => break,
                Ok(n) => {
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
                    self.status = "Read error";
                    break;
                }
            }
        }
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        // New lines arrive on the timer PAINT; other events just
        // redraw, but polling then too keeps the view current
        // after a resize or a click.
        self.poll();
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
                let bar = Rect(c.w - BAR_W - 4, TOP, BAR_W, c.h - TOP - 8);
                if b & BUTTON_LEFT != 0 && bar.contains(x, y) && self.max_scroll(c) > 0 {
                    let span = (bar.3 - 24).max(1);
                    let at = (y - bar.1 - 12).clamp(0, span);
                    self.scroll = (at as usize * self.max_scroll(c)).div_ceil(span as usize);
                    self.follow = self.scroll >= self.max_scroll(c);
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
        self.draw(c);
    }
    fn draw(&self, c: &mut Canvas) {
        c.fill(BG);
        c.button(
            FOLLOW,
            if self.follow {
                "Follow: On"
            } else {
                "Follow: Off"
            },
            self.follow_btn.pressed,
        );
        c.button(CLEAR, "Clear", self.clear_btn.pressed);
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
        let max = self.max_scroll(c);
        if max > 0 {
            let track = Rect(c.w - BAR_W - 4, TOP, BAR_W, c.h - TOP - 8);
            c.rect(track, 0x202938);
            let total = self.rows(cols).max(1);
            let thumb_h = (track.3 * visible as i32 / total as i32).clamp(24, track.3);
            let span = track.3 - thumb_h;
            let thumb_y = track.1 + span * self.scroll as i32 / max as i32;
            c.rect(Rect(track.0, thumb_y, BAR_W, thumb_h), 0x465466);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut viewer = Viewer::new();
    kazuos_runtime::client::run(KLOGVIEWER, |event, c| viewer.frame(event, c))
}
