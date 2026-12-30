#![no_std]
#![no_main]
extern crate alloc;
use alloc::vec::Vec;
// Process list and selection adapted from kazuos-legacy/userspace/programs/taskmgr.rs.
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::{call, ipc_send};

const END: Rect = Rect(440, 10, 108, 30);
const TOP: i32 = 52;
const ROW: i32 = 16;
const FG: u32 = 0xe6ebf0;
const DIM: u32 = 0x96a5b4;
const BAR_W: i32 = 10;

#[derive(Clone, Copy, Default)]
struct Process {
    pid: u64,
    name: &'static str,
    memory: u64,
    ticks: u64,
    protected: bool,
}

#[derive(Default)]
struct Manager {
    rows: Vec<Process>,
    selected: Option<u64>,
    end: Button,
    // First visible row. The list is longer than the window once many
    // apps are open, so it scrolls instead of drawing past the footer.
    scroll: usize,
    dragging: bool,
    end_enabled: bool,
}

impl Manager {
    fn refresh(&mut self) {
        self.rows.clear();
        // GET_PROCESS_INFO enumerates live processes by index until NO_PROCESS.
        for index in 0.. {
            let (pid, data, ticks) = call(GET_PROCESS_INFO, index, 0);
            if pid == NO_PROCESS {
                break;
            }
            let (memory, image) = unpack_process(data);
            let name = match image {
                IDLE_IMAGE => "idle",
                INIT_IMAGE => "init",
                DESKTOP_IMAGE => "desktop",
                _ => APPS[image],
            };
            self.rows.push(Process {
                pid,
                name,
                memory,
                ticks,
                protected: image >= DESKTOP_IMAGE || image == TASKMGR,
            });
        }
        self.rows.sort_unstable_by_key(|p| p.pid);
        if !self.rows.iter().any(|p| Some(p.pid) == self.selected) {
            self.selected = None;
        }
    }
    fn visible_rows(c: &Canvas) -> usize {
        ((c.h - 34 - TOP) / ROW).max(1) as usize
    }
    fn max_scroll(&self, c: &Canvas) -> usize {
        self.rows.len().saturating_sub(Self::visible_rows(c))
    }
    fn bar(c: &Canvas) -> Rect {
        Rect(c.w - 8 - BAR_W, TOP, BAR_W, c.h - 34 - TOP)
    }
    fn thumb(&self, c: &Canvas) -> Rect {
        let bar = Self::bar(c);
        let total = self.rows.len().max(1);
        let visible = Self::visible_rows(c).min(total);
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
        // Map a pointer position on the track to a scroll offset,
        // centering the thumb on the pointer.
        let bar = Self::bar(c);
        let thumb = self.thumb(c);
        let span = (bar.3 - thumb.3).max(1);
        let at = (y - bar.1 - thumb.3 / 2).clamp(0, span);
        self.scroll = (at as usize * self.max_scroll(c)).div_ceil(span as usize);
        self.scroll = self.scroll.min(self.max_scroll(c));
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        if event & 255 == KEY && event & (1 << 24) != 0 {
            // PS/2 set 1 codes with the E0 prefix in bit 8.
            let page = Self::visible_rows(c);
            match (event >> 8) & 0x1ff {
                0x148 => self.scroll = self.scroll.saturating_sub(1),
                0x150 => self.scroll += 1,
                0x149 => self.scroll = self.scroll.saturating_sub(page),
                0x151 => self.scroll += page,
                _ => {}
            }
            self.scroll = self.scroll.min(self.max_scroll(c));
        }
        if event & 255 == POINTER {
            let (x, y, b) = coords(event);
            let bar = Self::bar(c);
            if b & 1 != 0 && bar.contains(x, y) {
                self.dragging = true;
            }
            if self.dragging {
                if b & 1 != 0 {
                    self.scroll_to(c, y);
                } else {
                    self.dragging = false;
                }
            } else if b & 1 != 0 && (8..bar.0 - 4).contains(&x) && (TOP..c.h - 34).contains(&y) {
                // Select from the list the user saw, never from a
                // refreshed row number.
                let row = self.scroll + ((y - TOP) / ROW) as usize;
                self.selected = self.rows[..].get(row).map(|p| p.pid);
            }
            if self.end.update(END, x, y, b)
                && let Some(p) = self.rows[..]
                    .iter()
                    .find(|p| Some(p.pid) == self.selected && !p.protected)
            {
                ipc_send(DESKTOP, END_TASK | p.pid << 8);
                self.selected = None;
            }
        }
        self.refresh();
        self.scroll = self.scroll.min(self.max_scroll(c));
        c.px.fill(0x161c26);
        for (x, s) in [
            (12, "PID"),
            (100, "Memory (KiB)"),
            (212, "CPU ticks"),
            (326, "Image"),
        ] {
            c.text(x, 18, FG, s);
        }
        self.end_enabled = self.rows[..]
            .iter()
            .any(|p| Some(p.pid) == self.selected && !p.protected);
        let visible = Self::visible_rows(c);
        for (i, p) in self.rows[..]
            .iter()
            .skip(self.scroll)
            .take(visible)
            .enumerate()
        {
            let y = TOP + i as i32 * ROW;
            if Some(p.pid) == self.selected {
                c.rect(Rect(8, y, c.w - 16 - BAR_W - 4, ROW), 0x2d4b69);
            }
            for (x, v) in [(12, p.pid), (100, p.memory / 1024), (212, p.ticks)] {
                let label = Label::<24>::format(format_args!("{}", v));
                c.text(x, y + 1, if x == 12 { FG } else { DIM }, label.text());
            }
            c.text(326, y + 1, FG, p.name);
            if p.protected {
                c.text(448, y + 1, DIM, "Protected")
            }
        }
        if self.rows.len() > visible {
            let bar = Self::bar(c);
            c.rect(bar, 0x202938);
            c.framed(self.thumb(c), 0x465466, 0x2d4b69);
        }
        if self.end_enabled && self.selected.is_some() {
            c.button(END, "End task", self.end.pressed)
        } else {
            c.framed(END, 0x465466, 0x202938);
            c.text(END.0 + 8, END.1 + 8, DIM, "End task");
        }
        c.rect(Rect(8, c.h - 34, c.w - 16, 1), 0x465466);
        let summary = Label::<48>::format(format_args!("Processes: {}", self.rows.len()));
        c.text(12, c.h - 24, DIM, summary.text());
        c.text(360, c.h - 24, DIM, "3,579,545 ticks/sec");
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut manager = Manager::default();
    kazuos_runtime::client::run(TASKMGR, |event, c| manager.frame(event, c))
}
