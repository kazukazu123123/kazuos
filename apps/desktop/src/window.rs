use crate::shell::{self, BORDER, COUNT, LAUNCHER, TASKBAR, TITLE, Tasks};
use crate::{
    input::Input,
    os::{self, call},
    screen::Screen,
};
use kazuos_abi::*;
use kazuos_gui::*;

#[cfg(feature = "selftest")]
mod checks;
const QUEUE: usize = 64;
struct Window {
    pid: u64,
    app: usize,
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
        if call(SEND, self.pid, self.queue[self.head]).0 != 0 {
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
    windows: [Window; CLIENTS],
    bounds: [Rect; COUNT],
    visible: [bool; COUNT],
    order: [usize; COUNT],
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
        let windows = core::array::from_fn(|i| {
            assert_eq!(call(BUFFER, i as u64, 0).0, DENIED);
            let start = (CACHE + i as u64 * SLOT_SIZE) as *mut u32;
            let capacity = (SURFACE_PAGES * 4096 / 4) as usize;
            // Private, nonoverlapping cache slots mapped only for the compositor.
            let snapshot = unsafe { core::slice::from_raw_parts_mut(start, capacity) };
            Window {
                pid: 0,
                app: 0,
                busy: false,
                source: core::ptr::null(),
                snapshot,
                queue: [0; QUEUE],
                head: 0,
                len: 0,
            }
        });
        let mut bounds = [Rect(0, 0, 0, 0); COUNT];
        bounds[LAUNCHER] = Rect((s.w as i32 - 240) / 2, (s.h as i32 - 200) / 2, 240, 200);
        let mut visible = [false; COUNT];
        visible[LAUNCHER] = true;
        Self {
            windows,
            bounds,
            visible,
            focus: Some(LAUNCHER),
            tasks: Tasks::new(s.w as i32, s.h as i32),
            cascade: 0,
            order: core::array::from_fn(|i| i),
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
    pub fn replies(&mut self) -> bool {
        let mut changed = false;
        while let Some((pid, msg)) = os::receive() {
            let Some(i) = self.windows.iter().position(|w| w.pid == pid && pid != 0) else {
                // A reply queued before close must not touch a new occupant's mapping.
                continue;
            };
            if i == TASKMGR && msg & 255 == END_TASK {
                let target = msg >> 8;
                if target != 0
                    && let Some(id) = self.windows.iter().position(|w| w.pid == target)
                    && id != TASKMGR
                {
                    self.hide(id, true);
                    changed = true;
                }
                continue;
            }
            if msg == COMMIT && self.windows[i].busy {
                self.windows[i].commit();
                changed |= self.visible[i];
            }
        }
        for w in &mut self.windows {
            w.dispatch()
        }
        changed
    }
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        for i in 0..CLIENTS {
            let pid = self.windows[i].pid;
            if pid != 0 && call(PROCESS_INFO, i as u64, 0).0 != pid {
                self.hide(i, true);
                changed = true;
            }
        }
        if self.visible[TASKMGR] {
            self.windows[TASKMGR].enqueue(PAINT)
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
        let w = &self.windows[id];
        if self
            .windows
            .iter()
            .any(|other| other.pid != 0 && other.pid != w.pid && other.app == w.app)
        {
            Label::format(format_args!("{} #{}", TITLES[w.app], w.pid))
        } else {
            Label::format(format_args!("{}", TITLES[w.app]))
        }
    }
    fn launch(&mut self, app: usize, s: &Screen) {
        self.error = None;
        let i = if app == TASKMGR {
            if self.windows[TASKMGR].pid != 0 {
                self.raise(TASKMGR);
                self.windows[TASKMGR].enqueue(PAINT);
                return;
            }
            TASKMGR
        } else if self.windows[app].pid == 0 {
            app
        } else if let Some(i) = (0..CLIENTS).find(|&i| i != TASKMGR && self.windows[i].pid == 0) {
            i
        } else {
            self.error = Some("Window limit reached");
            self.raise(LAUNCHER);
            return;
        };
        let pid = call(LAUNCH, i as u64, app as u64).0;
        if !(DESKTOP + 1..=u32::MAX as u64).contains(&pid) {
            self.error = Some("Cannot start application");
            self.raise(LAUNCHER);
            return;
        }
        let win = &mut self.windows[i];
        let (w, h) = SIZES[app];
        assert!((w * h) as usize <= win.snapshot.len());
        win.app = app;
        win.pid = pid;
        win.source = os::grant(i, false);
        win.snapshot[..(w * h) as usize].fill(PANEL);
        win.enqueue(PAINT);
        win.dispatch();
        let (w, h) = (w + 2 * BORDER, h + TITLE + BORDER);
        let off = self.cascade * 24;
        self.cascade = (self.cascade + 1) % CLIENTS as i32;
        self.bounds[i] = Rect(
            (150 + off).min(s.w as i32 - w),
            (80 + off).min(s.h as i32 - TASKBAR - h),
            w,
            h,
        );
        self.tasks.open(i);
        self.raise(i);
        if i != TASKMGR && self.visible[TASKMGR] {
            self.windows[TASKMGR].enqueue(PAINT)
        }
    }
    fn raise(&mut self, i: usize) {
        let z = self.order.iter().position(|&id| id == i).unwrap();
        self.order[z..].rotate_left(1);
        self.tasks.reveal(i);
        self.focus = Some(i);
        self.visible[i] = true;
    }
    fn hide(&mut self, i: usize, close: bool) {
        if i == LAUNCHER {
            return;
        }
        self.visible[i] = false;
        if close {
            self.error = None;
            self.tasks.close(i);
            let win = &mut self.windows[i];
            // Give a responsive application a chance to EXIT. END_APP also
            // handles a crashed or unresponsive child and waits for reclamation.
            if call(SEND, win.pid, STOP).0 == 0 {
                call(YIELD, 0, 0);
            }
            assert_eq!(call(END_APP, i as u64, win.pid).0, 0);
            win.pid = 0;
            win.busy = false;
            win.len = 0;
            win.head = 0;
            win.source = core::ptr::null();
            assert_eq!(call(BUFFER, i as u64, 0).0, DENIED);
            if i != TASKMGR && self.visible[TASKMGR] {
                self.windows[TASKMGR].enqueue(PAINT)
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
        (0..APPS.len()).find(|&i| shell::button(self.bounds[LAUNCHER], i).contains(x, y))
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
            .into_iter()
            .rev()
            .find(|&i| self.visible[i] && self.bounds[i].contains(x, y))
        else {
            self.focus = None;
            return;
        };
        self.raise(i);
        let r = self.bounds[i];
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
                let r = &mut self.bounds[i];
                r.0 = (x - ox).clamp(64 - r.2, s.w as i32 - 64);
                r.1 = (y - oy).clamp(0, s.h as i32 - TASKBAR - TITLE);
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
        let r = self.bounds[i];
        let (w, h) = SIZES[self.windows[i].app];
        self.windows[i].enqueue(pointer(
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
                if let Some(i) = self.order.iter().copied().find(|&i| self.visible[i]) {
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
                    self.windows[i].enqueue(key(code, down, self.shift))
                }
            }
        }
        false
    }
    pub fn draw(&self, s: &mut Screen) {
        s.compose();
        let mut c = Canvas::new(s.pixels, s.w as i32, s.h as i32);
        for &i in &self.order {
            if !self.visible[i] {
                continue;
            }
            let r = self.bounds[i];
            shell::frame(&mut c, r, i, self.focus == Some(i), self.label(i).text());
            if i == LAUNCHER {
                shell::launcher(&mut c, r, self.pressed);
                if let Some(error) = self.error {
                    c.text(r.0 + 15, r.1 + 174, 0xa02020, error)
                }
            } else {
                self.windows[i].draw(&mut c, r)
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
                call(WAIT, 200_000_000, 0);
            }
        }
    }
}
