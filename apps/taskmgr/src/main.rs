#![no_std]
#![no_main]
extern crate alloc;
use alloc::vec::Vec;
// Process list and selection adapted from kazuos-legacy/userspace/programs/taskmgr.rs.
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::client::desktop_fd;
use kazuos_runtime::{call, ipc_send};

const END: Rect = Rect(440, 10, 108, 30);
const TOP: i32 = 52;
const ROW: i32 = 16;
const FG: u32 = 0xe6ebf0;
const DIM: u32 = 0x96a5b4;
const BAR_W: i32 = 10;
// Column x positions. The font advance is 8 px, so each header gets
// at least a two character gap before the next column starts. The
// widest header, "Memory (KiB)", is 12 characters (96 px) and ends
// 16 px before the CPU % column. Headers and values share these
// positions so they stay aligned at any window width.
const COL_PID: i32 = 12;
const COL_MEMORY: i32 = 64;
const COL_CPU: i32 = 176;
const COL_TICKS: i32 = 232;
const COL_IMAGE: i32 = 320;
const COL_PROTECTED: i32 = 424;
// CPU ticks are ACPI PM timer counts at this rate. Percent is the tick
// delta over a sampling window divided by the elapsed wall time in
// ticks, so idle time is included in the denominator.
const TICKS_PER_SEC: u128 = 3_579_545;
const TAB_PROCESSES: Rect = Rect(12, 6, 104, 26);
const TAB_PERFORMANCE: Rect = Rect(124, 6, 128, 26);
// One sample per 500 ms timer refresh, so the graphs cover 30 seconds.
const HISTORY: usize = 60;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Processes,
    Performance,
}

#[derive(Clone, Copy, Default)]
struct Process {
    pid: u64,
    image: usize,
    name: &'static str,
    memory: u64,
    ticks: u64,
    // CPU use in tenths of a percent over the last sampling window.
    // None until the process has been seen in two samples, which also
    // covers new processes and PID reuse with a different image.
    cpu: Option<u32>,
    protected: bool,
}

#[derive(Default)]
struct Manager {
    rows: Vec<Process>,
    selected: Option<u64>,
    end: Button,
    tab_processes: Button,
    tab_performance: Button,
    // First visible row. The list is longer than the window once many
    // apps are open, so it scrolls instead of drawing past the footer.
    scroll: usize,
    dragging: bool,
    held: bool,
    // Previous tick sample keyed by PID and image, with its monotonic
    // timestamp. The list refreshes only on the flagged 500 ms timer
    // PAINT, never on input or resize PAINTs, so each refresh is one
    // sampling window.
    prev: Vec<(u64, usize, u64)>,
    prev_at: u64,
    shown: Vec<(u64, Option<u32>)>,
    tab: Tab,
    // Total, kernel and user CPU use in tenths of a percent, from
    // the CPU_INFO mode buckets over the sampling window. Kernel
    // includes syscall and interrupt time for user processes.
    total_cpu: Option<u32>,
    kernel_cpu: Option<u32>,
    user_cpu: Option<u32>,
    cpu_history: Vec<u32>,
    kernel_history: Vec<u32>,
    prev_buckets: Option<(u64, u64, u64)>,
    prev_buckets_at: u64,
    // Physical frame bytes from MEMORY_INFO, with the used share in
    // tenths of a percent for the bar and graph.
    mem_used: u64,
    mem_free: u64,
    mem_total: u64,
    mem_percent: Option<u32>,
    mem_history: Vec<u32>,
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
                RTC_IMAGE => "rtc",
                _ => APPS[image],
            };
            self.rows.push(Process {
                pid,
                image,
                name,
                memory,
                ticks,
                cpu: None,
                protected: image >= DESKTOP_IMAGE,
            });
        }
        self.rows.sort_unstable_by_key(|p| p.pid);
        self.sample_cpu();
        self.sample_performance();
        if !self.rows.iter().any(|p| Some(p.pid) == self.selected) {
            self.selected = None;
        }
    }
    fn sample_cpu(&mut self) {
        let now = call(MONOTONIC_NS, 0, 0).0;
        if self.prev_at == 0 {
            self.prev = self
                .rows
                .iter()
                .map(|p| (p.pid, p.image, p.ticks))
                .collect();
            self.prev_at = now;
            return;
        }
        {
            let elapsed = (u128::from(now.saturating_sub(self.prev_at)) * TICKS_PER_SEC
                / 1_000_000_000)
                .max(1);
            self.shown.clear();
            for p in &self.rows {
                let cpu = self
                    .prev
                    .iter()
                    .find(|(pid, image, _)| *pid == p.pid && *image == p.image)
                    .and_then(|(_, _, ticks)| p.ticks.checked_sub(*ticks))
                    .map(|delta| ((u128::from(delta) * 1000 / elapsed).min(1000)) as u32);
                self.shown.push((p.pid, cpu));
            }
            self.prev = self
                .rows
                .iter()
                .map(|p| (p.pid, p.image, p.ticks))
                .collect();
            self.prev_at = now;
        }
        for p in &mut self.rows {
            p.cpu = self
                .shown
                .iter()
                .find(|(pid, _)| *pid == p.pid)
                .and_then(|(_, cpu)| *cpu);
        }
    }
    fn sample_performance(&mut self) {
        let (kernel, user, idle) = call(CPU_INFO, 0, 0);
        let now = call(MONOTONIC_NS, 0, 0).0;
        if kernel != DENIED {
            if let Some((pk, pu, _)) = self.prev_buckets {
                let elapsed = (u128::from(now.saturating_sub(self.prev_buckets_at))
                    * TICKS_PER_SEC
                    / 1_000_000_000)
                    .max(1);
                let share = |delta: u64| (u128::from(delta) * 1000 / elapsed).min(1000) as u32;
                self.kernel_cpu = kernel.checked_sub(pk).map(share);
                self.user_cpu = user.checked_sub(pu).map(share);
                self.total_cpu = match (self.kernel_cpu, self.user_cpu) {
                    (Some(k), Some(u)) => Some((k + u).min(1000)),
                    _ => None,
                };
                if let Some(cpu) = self.total_cpu {
                    push_history(&mut self.cpu_history, cpu);
                }
                if let Some(cpu) = self.kernel_cpu {
                    push_history(&mut self.kernel_history, cpu);
                }
            }
            self.prev_buckets = Some((kernel, user, idle));
            self.prev_buckets_at = now;
        }
        let (used, free, total) = call(MEMORY_INFO, 0, 0);
        if total > 0 && used != DENIED {
            self.mem_used = used;
            self.mem_free = free;
            self.mem_total = total;
            let percent = (u128::from(used) * 1000 / u128::from(total)).min(1000) as u32;
            self.mem_percent = Some(percent);
            push_history(&mut self.mem_history, percent);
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
        // Press edge for this event. POINTER repeats with the
        // button held on every mouse packet during a drag, so
        // row selection and scrollbar grabs must not act on the
        // held level, or one drag becomes a stream of clicks.
        let mut press = false;
        if event & 255 == POINTER {
            let (x, y, b) = coords(event);
            press = b & 1 != 0 && !self.held;
            // Tabs are toggle buttons: they switch on release
            // over the tab where the press began, like every
            // other button, and the active one draws selected.
            if self.tab_processes.update(TAB_PROCESSES, x, y, b) {
                self.tab = Tab::Processes;
            }
            if self.tab_performance.update(TAB_PERFORMANCE, x, y, b) {
                self.tab = Tab::Performance;
            }
            self.held = b & 1 != 0;
        }
        if self.tab == Tab::Processes && event & 255 == KEY && event & (1 << 24) != 0 {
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
        if self.tab == Tab::Processes && event & 255 == POINTER {
            let (x, y, b) = coords(event);
            let bar = Self::bar(c);
            if press && bar.contains(x, y) {
                self.dragging = true;
            }
            if self.dragging {
                if b & 1 != 0 {
                    self.scroll_to(c, y);
                } else {
                    self.dragging = false;
                }
            } else if press && (8..bar.0 - 4).contains(&x) && (TOP..c.h - 34).contains(&y) {
                // Select from the list the user saw, never from a
                // refreshed row number.
                let row = self.scroll + ((y - TOP) / ROW) as usize;
                self.selected = self.rows[..].get(row).map(|p| p.pid);
            }
            self.end.enabled = self.rows[..]
                .iter()
                .any(|p| Some(p.pid) == self.selected && !p.protected);
            if self.end.update(END, x, y, b)
                && let Some(p) = self.rows[..]
                    .iter()
                    .find(|p| Some(p.pid) == self.selected && !p.protected)
            {
                let _ = ipc_send(desktop_fd(), END_TASK | p.pid << 8);
                self.selected = None;
            }
        }
        // Input and resize events only redraw the data already
        // shown, at the current size. Process enumeration and CPU
        // and performance sampling happen solely on the flagged
        // timer PAINT the desktop sends every 500 ms.
        if paint_is_timer(event) {
            self.refresh();
        }
        self.scroll = self.scroll.min(self.max_scroll(c));
        c.fill(0x161c26);
        self.tab_processes.selected = self.tab == Tab::Processes;
        self.tab_performance.selected = self.tab == Tab::Performance;
        self.tab_processes.draw(c, TAB_PROCESSES, "Processes");
        self.tab_performance.draw(c, TAB_PERFORMANCE, "Performance");
        match self.tab {
            Tab::Processes => self.draw_processes(c),
            Tab::Performance => self.draw_performance(c),
        }
        if self.tab == Tab::Processes {
            c.rect(Rect(8, c.h - 34, c.w - 16, 1), 0x465466);
            let summary = Label::<48>::format(format_args!("Processes: {}", self.rows.len()));
            c.text(12, c.h - 24, DIM, summary.text());
            match self.kernel_cpu {
                Some(tenths) => {
                    let label = Label::<32>::format(format_args!(
                        "Kernel CPU: {}.{}%",
                        tenths / 10,
                        tenths % 10
                    ));
                    c.text(176, c.h - 24, DIM, label.text());
                }
                None => c.text(176, c.h - 24, DIM, "Kernel CPU: -"),
            }
            c.text(360, c.h - 24, DIM, "3,579,545 ticks/sec");
        }
    }

    fn draw_processes(&mut self, c: &mut Canvas) {
        for (x, s) in [
            (COL_PID, "PID"),
            (COL_MEMORY, "Memory (KiB)"),
            (COL_CPU, "CPU %"),
            (COL_TICKS, "CPU ticks"),
            (COL_IMAGE, "Image"),
        ] {
            c.text(x, 36, FG, s);
        }
        self.end.enabled = self.rows[..]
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
            for (x, v) in [
                (COL_PID, p.pid),
                (COL_MEMORY, p.memory / 1024),
                (COL_TICKS, p.ticks),
            ] {
                let label = Label::<24>::format(format_args!("{}", v));
                c.text(x, y + 1, if x == COL_PID { FG } else { DIM }, label.text());
            }
            match p.cpu {
                Some(tenths) => {
                    let label =
                        Label::<16>::format(format_args!("{}.{}", tenths / 10, tenths % 10));
                    c.text(COL_CPU, y + 1, DIM, label.text());
                }
                None => c.text(COL_CPU, y + 1, DIM, "-"),
            }
            c.text(COL_IMAGE, y + 1, FG, p.name);
            if p.protected {
                c.text(COL_PROTECTED, y + 1, DIM, "Protected")
            }
        }
        if self.rows.len() > visible {
            let bar = Self::bar(c);
            c.rect(bar, 0x202938);
            c.framed(self.thumb(c), 0x465466, 0x2d4b69);
        }
        self.end.draw(c, END, "End task");
    }
    fn draw_performance(&self, c: &mut Canvas) {
        c.text(12, 44, FG, "CPU");
        match self.total_cpu {
            Some(tenths) => {
                let label = Label::<16>::format(format_args!("{}.{}%", tenths / 10, tenths % 10));
                c.text(64, 44, DIM, label.text());
            }
            None => c.text(64, 44, DIM, "-"),
        }
        match (self.kernel_cpu, self.user_cpu) {
            (Some(k), Some(u)) => {
                let label = Label::<48>::format(format_args!(
                    "kernel {}.{}%  user {}.{}%",
                    k / 10,
                    k % 10,
                    u / 10,
                    u % 10
                ));
                c.text(160, 44, DIM, label.text());
            }
            _ => c.text(160, 44, DIM, "kernel -  user -"),
        }
        graph(
            c,
            Rect(12, 62, c.w - 24, 72),
            &self.cpu_history,
            0x4cc38a,
            Some((&self.kernel_history, 0xe5c07b)),
        );
        c.text(12, 142, FG, "Memory");
        if self.mem_total > 0 {
            let label = Label::<64>::format(format_args!(
                "{} MiB used / {} MiB total, {} MiB free",
                self.mem_used / 1048576,
                self.mem_total / 1048576,
                self.mem_free / 1048576
            ));
            c.text(88, 142, DIM, label.text());
        } else {
            c.text(88, 142, DIM, "-");
        }
        let bar = Rect(12, 160, c.w - 24, 16);
        c.framed(bar, 0x465466, 0x10151f);
        if let Some(tenths) = self.mem_percent {
            let width = (bar.2 - 2) * tenths as i32 / 1000;
            if width > 0 {
                c.rect(Rect(bar.0 + 1, bar.1 + 1, width, bar.3 - 2), 0x3a7ca5);
            }
            let label = Label::<16>::format(format_args!("{}.{}%", tenths / 10, tenths % 10));
            c.text(bar.0 + bar.2 / 2 - 20, bar.1 + 1, FG, label.text());
        }
        let graph_h = c.h - 184 - 12;
        if graph_h >= 24 {
            graph(
                c,
                Rect(12, 184, c.w - 24, graph_h),
                &self.mem_history,
                0x5aa9e6,
                None,
            );
        }
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut manager = Manager::default();
    kazuos_runtime::client::run(TASKMGR, |event, c| {
        manager.frame(event, c);
        true
    })
}
fn push_history(history: &mut Vec<u32>, value: u32) {
    if history.len() == HISTORY {
        history.remove(0);
    }
    history.push(value);
}

// Line graph of tenths of a percent, oldest sample at the left edge.
// The newest sample is pinned to the right edge so the line scrolls
// left as samples arrive, like the Windows performance graphs.
fn graph(c: &mut Canvas, rect: Rect, history: &[u32], color: u32, overlay: Option<(&[u32], u32)>) {
    c.framed(rect, 0x465466, 0x10151f);
    for quarter in 1..4 {
        let y = rect.1 + rect.3 * quarter / 4;
        c.rect(Rect(rect.0 + 1, y, rect.2 - 2, 1), 0x202938);
    }
    let point = |i: usize, tenths: u32| {
        let x = rect.0 + rect.2
            - 2
            - (history.len() - 1 - i) as i32 * (rect.2 - 4) / (HISTORY as i32 - 1);
        let y = rect.1 + rect.3 - 2 - tenths as i32 * (rect.3 - 4) / 1000;
        (x, y)
    };
    for i in 1..history.len() {
        c.line(point(i - 1, history[i - 1]), point(i, history[i]), 1, color);
    }
    if let Some(&last) = history.last() {
        let (x, y) = point(history.len() - 1, last);
        c.rect(Rect(x - 1, y - 1, 3, 3), color);
    }
    // Overlay series (kernel CPU) on the same scale, pinned to the
    // right edge like the main series.
    if let Some((series, overlay_color)) = overlay {
        let at = |i: usize, tenths: u32| {
            let x = rect.0 + rect.2
                - 2
                - (series.len() - 1 - i) as i32 * (rect.2 - 4) / (HISTORY as i32 - 1);
            let y = rect.1 + rect.3 - 2 - tenths as i32 * (rect.3 - 4) / 1000;
            (x, y)
        };
        for i in 1..series.len() {
            c.line(at(i - 1, series[i - 1]), at(i, series[i]), 1, overlay_color);
        }
        if let Some(&last) = series.last() {
            let (x, y) = at(series.len() - 1, last);
            c.rect(Rect(x - 1, y - 1, 3, 3), overlay_color);
        }
    }
}
