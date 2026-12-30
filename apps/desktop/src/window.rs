use crate::shell::{self, BORDER, LAUNCHER, TASKBAR, TITLE, Tasks};
use crate::{
    input::Input,
    os::{self, call},
    screen::Screen,
};
use alloc::vec::Vec;
use kazuos_abi::*;
use kazuos_gui::*;

#[cfg(feature = "selftest")]
mod checks;
const QUEUE: usize = 64;
struct Window {
    // The surface slot doubles as the stable window ID while it is open.
    id: usize,
    pid: u64,
    app: usize,
    bounds: Rect,
    visible: bool,
    busy: bool,
    source: *const u32,
    snapshot: &'static mut [u32],
    queue: [u64; QUEUE],
    head: usize,
    len: usize,
}
impl Window {
    fn enqueue(&mut self, event: u64) {
        if self.len > 1 && event & 255 == POINTER {
            let last = &mut self.queue[(self.head + self.len - 1) % QUEUE];
            if *last & 255 == POINTER && *last >> 40 == event >> 40 {
                *last = event;
                return;
            }
        }
        if self.len == QUEUE {
            return;
        }
        self.queue[(self.head + self.len) % QUEUE] = event;
        self.len += 1;
    }
    fn dispatch(&mut self) {
        if self.busy || self.len == 0 {
            return;
        }
        if call(IPC_SEND, self.pid, self.queue[self.head]).0 != 0 {
            return;
        }
        self.busy = true;
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1
    }
    fn commit(&mut self) {
        assert!(self.busy && self.pid != 0);
        // A client has no new drawing request until its reply is copied.
        // Never trust it to provide a buffer address, length or stride.
        let (w, h) = SIZES[self.app];
        for (i, d) in self.snapshot[..(w * h) as usize].iter_mut().enumerate() {
            *d = unsafe { self.source.add(i).read_volatile() };
        }
        self.busy = false;
    }
    fn draw(&self, c: &mut Canvas, r: Rect) {
        let (w, h) = SIZES[self.app];
        let (x, y) = (r.0 + BORDER, r.1 + TITLE);
        let left = x.max(0);
        let right = (x + w).min(c.w);
        if right <= left {
            return;
        }
        let n = (right - left) as usize;
        for yy in y.max(0)..(y + h).min(c.h) {
            let p = (yy * c.w + left) as usize;
            let q = ((yy - y) * w + left - x) as usize;
            c.px[p..p + n].copy_from_slice(&self.snapshot[q..q + n]);
        }
    }
}

pub struct Manager {
    windows: Vec<Window>,
    launcher: Rect,
    order: Vec<usize>,
    focus: Option<usize>,
    tasks: Tasks,
    cascade: i32,
    drag: Option<(usize, i32, i32)>,
    capture: Option<usize>,
    armed: Option<usize>,
    pressed: Option<usize>,
    buttons: u8,
    shift: bool,
    alt: bool,
    ctrl: bool,
    error: Option<&'static str>,
}
impl Manager {
    pub fn new(s: &Screen) -> Self {
        Self {
            windows: Vec::new(),
            launcher: Rect((s.w as i32 - 240) / 2, (s.h as i32 - 200) / 2, 240, 200),
            order: alloc::vec![LAUNCHER],
            focus: Some(LAUNCHER),
            tasks: Tasks::new(s.w as i32, s.h as i32),
            cascade: 0,
            armed: None,
            pressed: None,
            drag: None,
            capture: None,
            buttons: 0,
            shift: false,
            alt: false,
            ctrl: false,
            error: None,
        }
    }
    fn win(&self, id: usize) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }
    fn win_mut(&mut self, id: usize) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }
    fn bounds(&self, id: usize) -> Rect {
        if id == LAUNCHER {
            self.launcher
        } else {
            self.win(id).unwrap().bounds
        }
    }
    fn visible(&self, id: usize) -> bool {
        id == LAUNCHER || self.win(id).is_some_and(|w| w.visible)
    }
    pub fn replies(&mut self) -> bool {
        let mut changed = false;
        while let Some((pid, msg)) = os::ipc_receive() {
            let Some(i) = self
                .windows
                .iter()
                .find(|w| w.pid == pid && pid != 0)
                .map(|w| w.id)
            else {
                // A reply queued before close must not touch a new occupant's mapping.
                continue;
            };
            if self.win(i).unwrap().app == TASKMGR && msg & 255 == END_TASK {
                let target = msg >> 8;
                if target != 0
                    && let Some(id) = self
                        .windows
                        .iter()
                        .find(|w| w.pid == target && w.app != TASKMGR)
                        .map(|w| w.id)
                {
                    self.hide(id, true);
                    changed = true;
                }
                continue;
            }
            if msg == COMMIT && self.win(i).unwrap().busy {
                let visible = self.visible(i);
                self.win_mut(i).unwrap().commit();
                changed |= visible;
            }
        }
        for w in &mut self.windows {
            w.dispatch()
        }
        changed
    }
    pub fn tick(&mut self) -> bool {
        // Enumerate live processes once; windows whose PID is gone crashed
        // or exited without a close request.
        let mut live = alloc::vec::Vec::new();
        for index in 0.. {
            let pid = call(GET_PROCESS_INFO, index, 0).0;
            if pid == NO_PROCESS {
                break;
            }
            live.push(pid);
        }
        let gone: Vec<usize> = self
            .windows
            .iter()
            .filter(|w| !live.contains(&w.pid))
            .map(|w| w.id)
            .collect();
        let changed = !gone.is_empty();
        for id in gone {
            self.hide(id, true);
        }
        if let Some(w) = self
            .windows
            .iter_mut()
            .find(|w| w.app == TASKMGR && w.visible)
        {
            w.enqueue(PAINT)
        }
        changed
    }
    #[cfg(feature = "selftest")]
    pub fn pending(&self) -> bool {
        self.windows.iter().any(|w| w.busy || w.len != 0)
    }
    fn label(&self, id: usize) -> Label<32> {
        if id == LAUNCHER {
            return Label::format(format_args!("KazuOS"));
        }
        let w = self.win(id).unwrap();
        if self
            .windows
            .iter()
            .any(|other| other.pid != w.pid && other.app == w.app)
        {
            Label::format(format_args!("{} #{}", TITLES[w.app], w.pid))
        } else {
            Label::format(format_args!("{}", TITLES[w.app]))
        }
    }
    fn launch(&mut self, app: usize, s: &Screen) {
        self.error = None;
        if app == TASKMGR
            && let Some(id) = self.windows.iter().find(|w| w.app == TASKMGR).map(|w| w.id)
        {
            self.raise(id);
            self.win_mut(id).unwrap().enqueue(PAINT);
            return;
        }
        // Allocate the lowest free surface slot. Slots are reused after a
        // window closes, so only concurrent windows consume the layout.
        let Some(id) = (0..SURFACE_SLOTS).find(|id| self.win(*id).is_none()) else {
            self.error = Some("Window limit reached");
            self.raise(LAUNCHER);
            return;
        };
        let pid = call(APP_LAUNCH, id as u64, app as u64).0;
        if !(DESKTOP + 1..=u32::MAX as u64).contains(&pid) {
            self.error = Some("Cannot start application");
            self.raise(LAUNCHER);
            return;
        }
        let (w, h) = SIZES[app];
        let capacity = (SURFACE_PAGES * 4096 / 4) as usize;
        assert!((w * h) as usize <= capacity);
        // Private, nonoverlapping cache slot mapped only for the compositor
        // by the kernel at grant time.
        let snapshot = unsafe {
            core::slice::from_raw_parts_mut((CACHE + id as u64 * SLOT_SIZE) as *mut u32, capacity)
        };
        snapshot[..(w * h) as usize].fill(PANEL);
        let (fw, fh) = (w + 2 * BORDER, h + TITLE + BORDER);
        let off = self.cascade * 24;
        self.cascade = (self.cascade + 1) % 16;
        let mut win = Window {
            id,
            pid,
            app,
            bounds: Rect(
                (150 + off).min(s.w as i32 - fw),
                (80 + off).min(s.h as i32 - TASKBAR - fh),
                fw,
                fh,
            ),
            visible: false,
            busy: false,
            source: os::grant(id, false),
            snapshot,
            queue: [0; QUEUE],
            head: 0,
            len: 0,
        };
        win.enqueue(PAINT);
        win.dispatch();
        self.windows.push(win);
        self.order.push(id);
        self.tasks.open(id);
        self.raise(id);
        if app != TASKMGR
            && let Some(w) = self
                .windows
                .iter_mut()
                .find(|w| w.app == TASKMGR && w.visible)
        {
            w.enqueue(PAINT)
        }
    }
    fn raise(&mut self, i: usize) {
        let z = self.order.iter().position(|&id| id == i).unwrap();
        self.order[z..].rotate_left(1);
        self.tasks.reveal(i);
        self.focus = Some(i);
        if let Some(w) = self.win_mut(i) {
            w.visible = true;
        }
    }
    fn hide(&mut self, i: usize, close: bool) {
        if i == LAUNCHER {
            return;
        }
        if let Some(w) = self.win_mut(i) {
            w.visible = false;
        }
        if close {
            self.error = None;
            self.tasks.close(i);
            self.order.retain(|&id| id != i);
            let pos = self.windows.iter().position(|w| w.id == i).unwrap();
            let win = self.windows.remove(pos);
            // Give a responsive application a chance to EXIT. APP_TERMINATE also
            // handles a crashed or unresponsive child and waits for reclamation.
            if call(IPC_SEND, win.pid, STOP).0 == 0 {
                call(YIELD, 0, 0);
            }
            assert_eq!(call(APP_TERMINATE, i as u64, win.pid).0, 0);
            assert_eq!(call(SURFACE_INFO, i as u64, 0).0, DENIED);
            if win.app != TASKMGR
                && let Some(w) = self
                    .windows
                    .iter_mut()
                    .find(|w| w.app == TASKMGR && w.visible)
            {
                w.enqueue(PAINT)
            }
        }
        if self.drag.is_some_and(|(id, _, _)| id == i) {
            self.drag = None
        }
        if self.capture == Some(i) {
            self.capture = None
        }
        if self.focus == Some(i) {
            self.focus = None
        }
    }
    fn launcher_hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..APPS.len()).find(|&i| shell::button(self.launcher, i).contains(x, y))
    }
    fn press(&mut self, s: &Screen) {
        let (x, y) = (s.x, s.y);
        if y >= s.h as i32 - TASKBAR {
            match self.tasks.click(x, y) {
                Some(i) if i != LAUNCHER && self.focus == Some(i) => self.hide(i, false),
                Some(i) => self.raise(i),
                None => self.focus = None,
            }
            return;
        }
        let Some(i) = self
            .order
            .iter()
            .rev()
            .copied()
            .find(|&i| self.visible(i) && self.bounds(i).contains(x, y))
        else {
            self.focus = None;
            return;
        };
        self.raise(i);
        let r = self.bounds(i);
        if i != LAUNCHER && shell::close_rect(r).contains(x, y) {
            self.hide(i, true)
        } else if y < r.1 + TITLE {
            self.drag = Some((i, x - r.0, y - r.1))
        } else if Rect(
            r.0 + BORDER,
            r.1 + TITLE,
            r.2 - 2 * BORDER,
            r.3 - TITLE - BORDER,
        )
        .contains(x, y)
        {
            self.capture = Some(i);
            if i == LAUNCHER {
                self.armed = self.launcher_hit(x, y);
            }
        }
    }
    fn mouse(&mut self, s: &Screen, b: u8) -> bool {
        let down = b & 1 != 0;
        let initial = down && self.buttons & 1 == 0;
        self.buttons = b;
        if initial {
            self.press(s)
        }
        let (x, y) = (s.x, s.y);
        if let Some((i, ox, oy)) = self.drag {
            if down {
                if i == LAUNCHER {
                    let r = &mut self.launcher;
                    r.0 = (x - ox).clamp(64 - r.2, s.w as i32 - 64);
                    r.1 = (y - oy).clamp(0, s.h as i32 - TASKBAR - TITLE);
                } else if let Some(w) = self.win_mut(i) {
                    let r = &mut w.bounds;
                    r.0 = (x - ox).clamp(64 - r.2, s.w as i32 - 64);
                    r.1 = (y - oy).clamp(0, s.h as i32 - TASKBAR - TITLE);
                }
            } else {
                self.drag = None
            }
            return true;
        }
        let Some(i) = self.capture else {
            return initial;
        };
        if !down {
            self.capture = None
        }
        if i == LAUNCHER {
            let hit = self.launcher_hit(x, y);
            if down {
                let changed = self.pressed != hit;
                self.pressed = hit;
                return initial || changed;
            }
            self.pressed = None;
            if let Some(id) = self.armed.take()
                && Some(id) == hit
            {
                self.launch(id, s)
            }
            return true;
        }
        let r = self.bounds(i);
        let app = self.win(i).unwrap().app;
        let (w, h) = SIZES[app];
        self.win_mut(i).unwrap().enqueue(pointer(
            (x - r.0 - BORDER).clamp(0, w - 1),
            (y - r.1 - TITLE).clamp(0, h - 1),
            b,
        ));
        initial
    }
    pub fn event(&mut self, s: &mut Screen, event: Input) -> bool {
        let (code, down) = match event {
            Input::Mouse(dx, dy, b) => {
                s.motion(dx, dy);
                return self.mouse(s, b);
            }
            Input::Key(code, down) => (code, down),
        };
        match code {
            42 | 54 => self.shift = down,
            56 => self.alt = down,
            29 | 0x11d => self.ctrl = down,
            1 if self.ctrl && self.shift && down => {
                self.launch(TASKMGR, s);
                return true;
            }
            15 if down && self.alt => {
                if let Some(i) = self.order.iter().copied().find(|&i| self.visible(i)) {
                    self.raise(i);
                }
                return true;
            }
            62 if down && !self.alt => {
                self.launch(TASKMGR, s);
                return true;
            }
            59..=61 if down => {
                self.launch((code - 59) as usize, s);
                return true;
            }
            0x15b if down => {
                self.raise(LAUNCHER);
                return true;
            }
            62 if down && self.alt => {
                if let Some(i) = self.focus {
                    self.hide(i, true)
                }
                return true;
            }
            _ => {
                if let Some(i) = self.focus
                    && i != LAUNCHER
                {
                    let event = key(code, down, self.shift);
                    if let Some(w) = self.win_mut(i) {
                        w.enqueue(event)
                    }
                }
            }
        }
        false
    }
    pub fn draw(&self, s: &mut Screen) {
        s.compose();
        let mut c = Canvas::new(s.pixels, s.w as i32, s.h as i32);
        for &i in &self.order {
            if !self.visible(i) {
                continue;
            }
            let r = self.bounds(i);
            shell::frame(&mut c, r, i, self.focus == Some(i), self.label(i).text());
            if i == LAUNCHER {
                shell::launcher(&mut c, r, self.pressed);
                if let Some(error) = self.error {
                    c.text(r.0 + 15, r.1 + 174, 0xa02020, error)
                }
            } else {
                self.win(i).unwrap().draw(&mut c, r)
            }
        }
        self.tasks.draw(&mut c, self.focus, |i| self.label(i))
    }
    #[cfg(feature = "selftest")]
    pub fn start(&mut self) {
        let deadline = crate::now() + 5_000_000_000;
        while self.pending() {
            self.replies();
            assert!(crate::now() < deadline, "client reply timeout");
            if self.pending() {
                call(WAIT_EVENT, 200_000_000, 0);
            }
        }
    }
}
