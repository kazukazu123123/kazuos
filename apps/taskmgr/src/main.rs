#![no_std]
#![no_main]
// Process list and selection adapted from kazuos-legacy/userspace/programs/taskmgr.rs.
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::{call, send};

const END: Rect = Rect(440, 10, 108, 30);
const TOP: i32 = 52;
const ROW: i32 = 16;
const FG: u32 = 0xe6ebf0;
const DIM: u32 = 0x96a5b4;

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
    rows: [Process; PROCESS_SLOTS],
    count: usize,
    selected: Option<u64>,
    end: Button,
}

impl Manager {
    fn refresh(&mut self) {
        self.count = 0;
        for slot in 0..PROCESS_SLOTS {
            let (pid, data, ticks) = call(PROCESS_INFO, slot as u64, 0);
            let (memory, image) = unpack_process(data);
            if pid == NO_PROCESS {
                continue;
            }
            let name = match slot {
                IDLE_SLOT => "idle",
                INIT_SLOT => "init",
                DESKTOP_SLOT => "desktop",
                _ => APPS[image],
            };
            self.rows[self.count] = Process {
                pid,
                name,
                memory,
                ticks,
                protected: slot >= CLIENTS || slot == TASKMGR,
            };
            self.count += 1;
        }
        self.rows[..self.count].sort_unstable_by_key(|p| p.pid);
        if !self.rows[..self.count]
            .iter()
            .any(|p| Some(p.pid) == self.selected)
        {
            self.selected = None;
        }
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        if event & 255 == POINTER {
            let (x, y, b) = coords(event);
            // Select from the list the user saw, never from a refreshed row number.
            if b & 1 != 0 && (8..c.w - 8).contains(&x) && y >= TOP {
                self.selected = self.rows[..self.count]
                    .get(((y - TOP) / ROW) as usize)
                    .map(|p| p.pid);
            }
            if self.end.update(END, x, y, b)
                && let Some(p) = self.rows[..self.count]
                    .iter()
                    .find(|p| Some(p.pid) == self.selected && !p.protected)
            {
                send(DESKTOP, END_TASK | p.pid << 8);
                self.selected = None;
            }
        }
        self.refresh();
        c.px.fill(0x161c26);
        for (x, s) in [
            (12, "PID"),
            (100, "Memory (KiB)"),
            (212, "CPU ticks"),
            (326, "Image"),
        ] {
            c.text(x, 18, FG, s);
        }
        let mut enabled = false;
        for (i, p) in self.rows[..self.count].iter().enumerate() {
            let y = TOP + i as i32 * ROW;
            if Some(p.pid) == self.selected {
                c.rect(Rect(8, y, c.w - 16, ROW), 0x2d4b69);
                enabled = !p.protected;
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
        if enabled {
            c.button(END, "End task", self.end.pressed)
        } else {
            c.framed(END, 0x465466, 0x202938);
            c.text(END.0 + 8, END.1 + 8, DIM, "End task");
        }
        c.rect(Rect(8, c.h - 34, c.w - 16, 1), 0x465466);
        let summary = Label::<48>::format(format_args!("Processes: {}", self.count));
        c.text(12, c.h - 24, DIM, summary.text());
        c.text(360, c.h - 24, DIM, "3,579,545 ticks/sec");
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut manager = Manager::default();
    kazuos_runtime::client::run(TASKMGR, |event, c| manager.frame(event, c))
}
