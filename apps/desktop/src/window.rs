use crate::shell::{self, BORDER, LAUNCHER, TASKBAR, TITLE, Tasks};
use crate::{
    input::Input,
    os::{self, call},
    screen::{Cursor, Screen},
};
use alloc::vec::Vec;
use kazuos_abi::*;
use kazuos_gui::*;

#[cfg(feature = "selftest")]
mod checks;
const QUEUE: usize = 64;
const EDGE: i32 = 6;
const MIN_W: i32 = 160;
const MIN_H: i32 = 100;
// The launcher distinguishes memory exhaustion, where closing a
// window helps, from other launch failures.
fn launch_error(code: u64) -> &'static str {
    if code == OUT_OF_MEMORY {
        "Out of memory"
    } else {
        "Cannot start application"
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    borderless: bool,
    titlebar: bool,
    movable: bool,
    resizable: bool,
    buttons: u64,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            borderless: false,
            titlebar: true,
            movable: true,
            resizable: true,
            buttons: WND_BTN_ALL,
        }
    }
}
#[derive(Clone, Copy)]
enum Drag {
    Move(usize, i32, i32),
    Resize(usize, u8, Rect, i32, i32),
}
// Edge bitmask for resize hit testing.
const EDGE_L: u8 = 1;
const EDGE_R: u8 = 2;
const EDGE_T: u8 = 4;
const EDGE_B: u8 = 8;
fn edge_at(r: Rect, x: i32, y: i32) -> u8 {
    let mut edges = 0;
    if x < r.0 + EDGE {
        edges |= EDGE_L;
    }
    if x >= r.0 + r.2 - EDGE {
        edges |= EDGE_R;
    }
    if y < r.1 + EDGE {
        edges |= EDGE_T;
    }
    if y >= r.1 + r.3 - EDGE {
        edges |= EDGE_B;
    }
    edges
}
fn cursor_for(edges: u8) -> Cursor {
    match edges {
        e if e == EDGE_L | EDGE_T || e == EDGE_R | EDGE_B => Cursor::DiagonalNwSe,
        e if e == EDGE_R | EDGE_T || e == EDGE_L | EDGE_B => Cursor::DiagonalNeSw,
        e if e & (EDGE_L | EDGE_R) != 0 => Cursor::Horizontal,
        e if e & (EDGE_T | EDGE_B) != 0 => Cursor::Vertical,
        _ => Cursor::Normal,
    }
}

// Plain per-dimension min/max clamp. The kernel grows the surface
// to whatever size this returns (the caller caps it at the screen),
// so the two dimensions never trade against each other: widening
// at the limit keeps the height, and vice versa.
fn clamp_client_size(desired: (i32, i32), max: (i32, i32)) -> (i32, i32) {
    let max = (max.0.max(MIN_W), max.1.max(MIN_H));
    (desired.0.clamp(MIN_W, max.0), desired.1.clamp(MIN_H, max.1))
}
// Size a snapshot buffer to `pixels` without aborting on failure.
// Allocation failure in this runtime aborts the process, so every
// snapshot sized by a window resize goes through here first and
// the caller keeps the old window state when this returns false.
// The buffer is left unchanged on failure.
fn prepare_snapshot(buf: &mut Vec<u32>, pixels: usize) -> bool {
    if buf.capacity() < pixels && buf.try_reserve_exact(pixels - buf.len()).is_err() {
        return false;
    }
    buf.resize(pixels, 0);
    true
}
// Copy one committed frame into private RAM and report whether
// every pixel is fully opaque. The caller guarantees the surface
// behind `source` holds at least `dst.len()` pixels: it was grown
// to the size the client was told to draw at before that PAINT was
// dispatched, and surfaces never shrink.
fn copy_frame(source: *const u32, dst: &mut [u32]) -> bool {
    let mut opaque = true;
    for (i, d) in dst.iter_mut().enumerate() {
        *d = unsafe { source.add(i).read_volatile() };
        opaque &= *d >> 24 == 255;
    }
    opaque
}
// Send one event to a client's own channel, opened by name for
// the send and closed right after, so hundreds of windows do not
// exhaust the descriptor table. False while the client has not
// created its channel yet or its queue is full; the caller keeps
// the event queued and retries.
fn send_window(pid: u64, event: u64) -> bool {
    let name = alloc::format!("win-{pid}");
    let Ok(fd) = os::ipc_open(&name) else {
        return false;
    };
    let sent = os::ipc_send(fd, event).is_ok();
    let _ = os::ipc_close(fd);
    sent
}
struct Window {
    // Monotonic desktop-chosen ID, stable while the window is open and
    // independent of the surface address the kernel allocated for it.
    id: usize,
    pid: u64,
    app: usize,
    bounds: Rect,
    // Requested client size. The bounds and PAINT events use this
    // size even while the frame on screen is still the old size.
    size: (i32, i32),
    // Size of the frame held in `snapshot`. It catches up with
    // `size` only when a frame drawn at the requested size
    // commits, so a reply drawn before a resize is displayed at
    // its own size instead of being read with the new stride.
    shown: (i32, i32),
    // Size the client was last told to draw at, taken from the
    // PAINT most recently dispatched. A COMMIT answers the one
    // in-flight request, so its pixels have exactly this size.
    client_size: (i32, i32),
    style: Style,
    // Bounds to return to when un-maximizing.
    restore: Option<Rect>,
    // Close requested: STOP was sent and the window stays
    // visible until the app exits or this deadline passes and
    // the compositor force-terminates it.
    closing_deadline: Option<u64>,
    stop_sent: bool,
    visible: bool,
    busy: bool,
    source: *const u32,
    snapshot: Vec<u32>,
    // Staging buffer for the next requested size, allocated
    // fallibly during resize so a failed allocation keeps the
    // old size. After a swap it holds the previous snapshot as
    // spare capacity for the next resize.
    pending_snapshot: Vec<u32>,
    // Every snapshot pixel has alpha 255. Only then may this window
    // occlude windows below it during recomposition.
    opaque: bool,
    blur: bool,
    queue: [u64; QUEUE],
    head: usize,
    len: usize,
}
impl Window {
    fn enqueue(&mut self, event: u64) {
        if self.len > 0 && event & 255 == PAINT {
            let last = &mut self.queue[(self.head + self.len - 1) % QUEUE];
            if *last & 255 == PAINT {
                // Coalescing a resize PAINT over a queued timer
                // PAINT keeps the timer flag, so the refresh the
                // timer asked for is not lost. The reverse order
                // carries the flag on the new event already.
                *last = event | (*last & PAINT_TIMER);
                return;
            }
        }
        // Coalesce a drag move into the previous move, but never
        // into the press that started the drag: clients act on
        // the press edge, and a queued PAINT ahead of it must not
        // change that.
        if self.len > 1 && event & 255 == POINTER {
            let prev = self.queue[(self.head + self.len - 2) % QUEUE];
            let last = &mut self.queue[(self.head + self.len - 1) % QUEUE];
            if prev & 255 == POINTER && *last & 255 == POINTER && *last >> 40 == event >> 40 {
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
    fn enqueue_paint(&mut self) {
        self.enqueue(paint(self.size.0, self.size.1))
    }
    fn enqueue_timer_paint(&mut self) {
        self.enqueue(timer_paint(self.size.0, self.size.1))
    }
    // The displayed frame covers the whole client area and is
    // fully opaque. Only then may this window occlude windows
    // below it; while a resize is pending the old frame can be
    // smaller than the bounds and must not hide what is under
    // the uncovered strip.
    fn fully_opaque(&self) -> bool {
        self.opaque && self.shown == self.size
    }
    fn queue_has_paint(&self, size: (i32, i32)) -> bool {
        // A queued timer PAINT for this size counts too. Its flag
        // must not make the resize retry enqueue a plain PAINT over
        // it and drop the pending refresh.
        (0..self.len).any(|i| paint_size(self.queue[(self.head + i) % QUEUE]) == Some(size))
    }
    // Left, top and bottom frame insets for the current style.
    fn insets(&self) -> (i32, i32, i32) {
        if self.style.borderless {
            (0, 0, 0)
        } else if self.style.titlebar {
            (BORDER, TITLE, BORDER)
        } else {
            (BORDER, BORDER, BORDER)
        }
    }
    fn client_rect(&self, r: Rect) -> Rect {
        let (left, top, _) = self.insets();
        Rect(r.0 + left, r.1 + top, self.size.0, self.size.1)
    }
    fn dispatch(&mut self) {
        if self.busy || self.len == 0 {
            return;
        }
        let event = self.queue[self.head];
        if !send_window(self.pid, event) {
            return;
        }
        if let Some(size) = paint_size(event) {
            self.client_size = size;
        }
        self.busy = true;
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1
    }
    fn commit(&mut self) {
        assert!(self.busy && self.pid != 0);
        // A client has no new drawing request until its reply is copied.
        // Never trust it to provide a buffer address, length or stride.
        // The frame was drawn at `client_size`, the size from the
        // PAINT that started this request. A resize since then does
        // not change the stride of the pixels already drawn.
        let drawn = self.client_size;
        let pixels = (drawn.0 * drawn.1) as usize;
        if drawn == self.size && self.shown != self.size {
            // The requested size arrived. Resize prepared the
            // staging buffer fallibly, so the swap cannot fail.
            assert_eq!(self.pending_snapshot.len(), pixels);
            self.opaque = copy_frame(self.source, &mut self.pending_snapshot);
            core::mem::swap(&mut self.snapshot, &mut self.pending_snapshot);
            self.shown = self.size;
        } else if drawn == self.shown {
            self.opaque = copy_frame(self.source, &mut self.snapshot[..pixels]);
        } else if prepare_snapshot(&mut self.snapshot, pixels) {
            // A frame from before the latest resize. Show it at
            // its own size until the requested size commits. If
            // the buffer cannot grow, keep the frame on screen;
            // the pending size already has its buffer reserved.
            self.opaque = copy_frame(self.source, &mut self.snapshot);
            self.shown = drawn;
        }
        self.busy = false;
    }
    fn draw(&self, c: &mut Canvas, r: Rect) {
        // The snapshot stride is the displayed size. While a
        // resize is pending that frame can be larger or smaller
        // than the requested client area, so clip it to the
        // requested size and anchor it at the client origin.
        let stride = self.shown.0;
        let w = self.shown.0.min(self.size.0);
        let h = self.shown.1.min(self.size.1);
        let client = self.client_rect(r);
        let (x, y) = (client.0, client.1);
        if self.blur && !self.opaque {
            shell::blur_region(c, Rect(x, y, w, h));
        }
        let left = x.max(0).max(c.clip.0);
        let right = (x + w).min(c.w).min(c.clip.0 + c.clip.2);
        if right <= left {
            return;
        }
        let n = (right - left) as usize;
        for yy in y.max(0).max(c.clip.1)..(y + h).min(c.h).min(c.clip.1 + c.clip.3) {
            let p = (yy * c.w + left) as usize;
            let q = ((yy - y) * stride + left - x) as usize;
            let src = &self.snapshot[q..q + n];
            if self.opaque {
                c.px[p..p + n].copy_from_slice(src);
            } else {
                for (d, &px) in c.px[p..p + n].iter_mut().zip(src) {
                    *d = blend_alpha(*d, px);
                }
            }
        }
    }
}

// One stacking entry collected for a single recomposition, so
// the occlusion scan compares plain rectangles instead of
// searching the window list for every pair of windows.
#[derive(Clone, Copy)]
struct SceneEntry {
    id: usize,
    bounds: Rect,
    // The launcher, or a window whose displayed frame is fully
    // opaque. Only these may occlude windows below them.
    opaque: bool,
}

pub struct Manager {
    // Creator fd of the "desktop" channel clients send requests to.
    inbox: u64,
    windows: Vec<Window>,
    launcher: Rect,
    order: Vec<usize>,
    // Scratch space for draw, kept across frames so recompositing
    // does not allocate. Launch reserves its slot fallibly along
    // with the window and stacking slots.
    scene: Vec<SceneEntry>,
    focus: Option<usize>,
    tasks: Tasks,
    next_id: usize,
    cascade: i32,
    drag: Option<Drag>,
    capture: Option<usize>,
    // Client window currently receiving hover pointer events
    // (no buttons held), so leaving it can be reported once.
    hover: Option<usize>,
    // Launcher button under the cursor, for its hover shade.
    hover_launcher: Option<usize>,
    armed: Option<usize>,
    pressed: Option<usize>,
    // Titlebar button under the cursor, and the one armed by a
    // press (window ID, WND_BTN_* flag). The action fires on
    // release over the same button, like other buttons.
    hover_btn: Option<(usize, u64)>,
    armed_btn: Option<(usize, u64)>,
    pressed_btn: Option<(usize, u64)>,
    // How long a closing window may take to exit itself before
    // it is force-terminated. Selftests shorten it.
    close_grace_ns: u64,
    buttons: u8,
    screen: (i32, i32),
    // Scene region changed since the last draw. Dragging invalidates
    // only the old and new bounds, so recompositing a move does not
    // scale with the screen or the number of windows.
    dirty: Option<Rect>,
    full: bool,
    shift: bool,
    alt: bool,
    ctrl: bool,
    error: Option<&'static str>,
}
impl Manager {
    pub fn new(s: &Screen) -> Self {
        Self {
            inbox: os::ipc_create(DESKTOP_CHANNEL).expect("desktop channel"),
            windows: Vec::new(),
            launcher: Rect((s.w as i32 - 240) / 2, (s.h as i32 - 232) / 2, 240, 232),
            order: alloc::vec![LAUNCHER],
            scene: Vec::with_capacity(1),
            focus: Some(LAUNCHER),
            tasks: Tasks::new(s.w as i32, s.h as i32),
            next_id: 1,
            cascade: 0,
            armed: None,
            pressed: None,
            hover_btn: None,
            armed_btn: None,
            pressed_btn: None,
            close_grace_ns: 5_000_000_000,
            drag: None,
            capture: None,
            hover: None,
            hover_launcher: None,
            buttons: 0,
            screen: (s.w as i32, s.h as i32),
            dirty: None,
            full: true,
            shift: false,
            alt: false,
            ctrl: false,
            error: None,
        }
    }
    // Window IDs count upward and windows are only appended and
    // removed, so the list stays sorted by ID and lookup is a
    // binary search instead of a scan over every open window.
    fn win(&self, id: usize) -> Option<&Window> {
        let at = self.windows.binary_search_by_key(&id, |w| w.id).ok()?;
        Some(&self.windows[at])
    }
    fn win_mut(&mut self, id: usize) -> Option<&mut Window> {
        let at = self.windows.binary_search_by_key(&id, |w| w.id).ok()?;
        Some(&mut self.windows[at])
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
    fn invalidate(&mut self, r: Rect) {
        if !r.is_empty() {
            self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
        }
    }
    fn invalidate_id(&mut self, id: usize) {
        if id == LAUNCHER || self.win(id).is_some() {
            let r = self.bounds(id);
            self.invalidate(r);
        }
    }
    fn invalidate_taskbar(&mut self) {
        let (w, h) = self.screen;
        self.invalidate(Rect(0, h - TASKBAR, w, TASKBAR));
    }
    fn set_focus(&mut self, focus: Option<usize>) {
        if self.focus != focus {
            if let Some(old) = self.focus {
                self.invalidate_id(old);
            }
            if let Some(new) = focus {
                self.invalidate_id(new);
            }
            self.invalidate_taskbar();
            self.focus = focus;
        }
    }
    pub fn replies(&mut self) -> bool {
        let mut changed = false;
        while let Some((pid, image, msg)) = os::ipc_receive(self.inbox) {
            let Some(i) = self
                .windows
                .iter()
                .find(|w| w.pid == pid && pid != 0 && w.app as u64 == image)
                .map(|w| w.id)
            else {
                // A reply queued before close must not touch a new occupant's mapping.
                continue;
            };
            if self.win(i).unwrap().app == FILES && msg & 255 == LAUNCH_REQUEST {
                // Files asks, the compositor launches. APP_LAUNCH
                // stays desktop-only, and the app index is checked
                // against the fixed catalog, so no arbitrary path
                // can be executed. The result goes back to the
                // requesting window for its status line.
                let app = (msg >> 8) as usize;
                let code = if app < APPS.len() {
                    self.launch(app)
                } else {
                    INVALID
                };
                if let Some(w) = self.win_mut(i) {
                    w.enqueue(LAUNCH_RESULT | code << 8);
                }
                changed = true;
                continue;
            }
            if self.win(i).unwrap().app == TASKMGR && msg & 255 == END_TASK {
                let target = msg >> 8;
                if target != 0
                    && let Some(id) = self.windows.iter().find(|w| w.pid == target).map(|w| w.id)
                {
                    self.request_close(id);
                    changed = true;
                }
                continue;
            }
            if msg & 255 == SET_STYLE {
                let style = Style {
                    borderless: msg & STYLE_BORDERLESS != 0,
                    titlebar: msg & STYLE_TITLEBAR != 0,
                    movable: msg & STYLE_MOVABLE != 0,
                    resizable: msg & STYLE_RESIZABLE != 0,
                    buttons: msg & WND_BTN_ALL,
                };
                let win = self.win_mut(i).unwrap();
                if win.style != style {
                    let old = win.bounds;
                    let client = win.client_rect(old);
                    win.style = style;
                    let (left, top, bottom) = win.insets();
                    win.bounds = Rect(
                        client.0 - left,
                        client.1 - top,
                        win.size.0 + 2 * left,
                        win.size.1 + top + bottom,
                    );
                    let new = win.bounds;
                    if self.visible(i) {
                        self.invalidate(old.union(new));
                        changed = true;
                    }
                }
                continue;
            }
            if msg & 255 == SET_BLUR {
                let on = msg >> 8 & 1 != 0;
                if self.win(i).unwrap().blur != on {
                    self.win_mut(i).unwrap().blur = on;
                    if self.visible(i) {
                        self.invalidate_id(i);
                        changed = true;
                    }
                }
                continue;
            }
            if msg == COMMIT && self.win(i).unwrap().busy {
                let visible = self.visible(i);
                self.win_mut(i).unwrap().commit();
                if visible {
                    self.invalidate_id(i);
                }
                changed |= visible;
            }
        }
        for w in &mut self.windows {
            // A resize paint can be dropped when the queue is
            // full. Keep asking until the requested size is in
            // flight or queued, so the displayed frame cannot
            // stay at the old size forever.
            if w.shown != w.size
                && !(w.busy && w.client_size == w.size)
                && !w.queue_has_paint(w.size)
            {
                w.enqueue_paint();
            }
            w.dispatch()
        }
        changed | self.poll_closing()
    }
    // Finish closing windows whose app exited itself, and
    // force-terminate the ones still alive at their deadline.
    // The window stays visible for the whole grace period.
    fn poll_closing(&mut self) -> bool {
        if !self.windows.iter().any(|w| w.closing_deadline.is_some()) {
            return false;
        }
        let mut live = alloc::vec::Vec::new();
        for index in 0.. {
            let pid = call(GET_PROCESS_INFO, index, 0).0;
            if pid == NO_PROCESS {
                break;
            }
            live.push(pid);
        }
        let now = crate::now();
        let done: Vec<usize> = self
            .windows
            .iter()
            .filter(|w| {
                w.closing_deadline
                    .is_some_and(|deadline| !live.contains(&w.pid) || now >= deadline)
            })
            .map(|w| w.id)
            .collect();
        // Retry STOP for windows whose channel was not ready
        // when the close was requested.
        let retry: Vec<u64> = self
            .windows
            .iter()
            .filter(|w| w.closing_deadline.is_some() && !w.stop_sent && !done.contains(&w.id))
            .map(|w| w.pid)
            .collect();
        for pid in retry {
            if send_window(pid, STOP)
                && let Some(w) = self.windows.iter_mut().find(|w| w.pid == pid)
            {
                w.stop_sent = true;
            }
        }
        let changed = !done.is_empty();
        for id in done {
            self.hide(id, true);
        }
        changed
    }
    pub fn closing_pending(&self) -> bool {
        self.windows.iter().any(|w| w.closing_deadline.is_some())
    }
    // Ask a window to close without hiding it: STOP goes out,
    // the titlebar dims, and poll_closing removes the window
    // when the app exits or the grace period expires.
    fn request_close(&mut self, i: usize) {
        let deadline = crate::now() + self.close_grace_ns;
        let Some(win) = self.win_mut(i) else { return };
        if win.closing_deadline.is_some() {
            return;
        }
        win.closing_deadline = Some(deadline);
        let pid = win.pid;
        win.stop_sent = send_window(pid, STOP);
        self.invalidate_id(i);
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
            // The only flagged timer PAINT. Launch, close, raise and
            // resize send plain PAINTs, which redraw existing data.
            w.enqueue_timer_paint()
        }
        changed
    }
    #[cfg(feature = "selftest")]
    pub fn pending(&self) -> bool {
        self.windows
            .iter()
            .any(|w| w.busy || w.len != 0 || w.closing_deadline.is_some())
    }
    // A queued event could not be dispatched yet, usually because
    // the client has not created its channel. The main loop polls
    // briefly instead of sleeping until the next clock tick.
    pub fn awaiting_client(&self) -> bool {
        self.windows.iter().any(|w| !w.busy && w.len != 0)
    }
    fn label(&self, id: usize) -> Label<32> {
        if id == LAUNCHER {
            return Label::format(format_args!("KazuOS"));
        }
        let w = self.win(id).unwrap();
        let duplicate = self
            .windows
            .iter()
            .any(|other| other.pid != w.pid && other.app == w.app);
        Self::window_label(w, duplicate)
    }
    fn window_label(w: &Window, duplicate: bool) -> Label<32> {
        if duplicate {
            Label::format(format_args!("{} #{}", TITLES[w.app], w.pid))
        } else {
            Label::format(format_args!("{}", TITLES[w.app]))
        }
    }
    fn launch(&mut self, app: usize) -> u64 {
        if self.error.take().is_some() {
            self.invalidate_id(LAUNCHER);
        }
        if app == TASKMGR
            && let Some(id) = self.windows.iter().find(|w| w.app == TASKMGR).map(|w| w.id)
        {
            self.raise(id);
            self.win_mut(id).unwrap().enqueue_paint();
            return 0;
        }
        // Window IDs count upward and are never reused, so a stale
        // request can never name a later window. The kernel allocates
        // the surface address dynamically; running out of physical
        // memory is the only launch limit.
        let id = self.next_id;
        let (w, h) = SIZES[app];
        assert!(w as u64 <= SURFACE_MAX_W && h as u64 <= SURFACE_MAX_H);
        // Private snapshot in the compositor heap, sized to the app.
        // A stable copy keeps client writes out of the scene. It starts
        // fully transparent until the client first commits. Allocate
        // it fallibly before launching, so memory pressure reports
        // the usual launch error instead of aborting the desktop.
        let mut snapshot = Vec::new();
        // Reserve the window, stacking and task slots up front too,
        // so no infallible push after a successful launch can abort
        // the desktop when its heap is exhausted.
        if !prepare_snapshot(&mut snapshot, (w * h) as usize)
            || self.windows.try_reserve(1).is_err()
            || self.order.try_reserve(1).is_err()
            || self
                .scene
                .try_reserve((self.order.len() + 1).saturating_sub(self.scene.len()))
                .is_err()
            || !self.tasks.reserve()
        {
            self.error = Some("Out of memory");
            self.invalidate_id(LAUNCHER);
            self.raise(LAUNCHER);
            return OUT_OF_MEMORY;
        }
        let pid = call(APP_LAUNCH, id as u64, app as u64).0;
        if !(DESKTOP + 1..=u32::MAX as u64).contains(&pid) {
            self.error = Some(launch_error(pid));
            self.invalidate_id(LAUNCHER);
            self.raise(LAUNCHER);
            return pid;
        }
        self.next_id += 1;
        let (fw, fh) = (w + 2 * BORDER, h + TITLE + BORDER);
        let off = self.cascade * 24;
        self.cascade = (self.cascade + 1) % 16;
        let mut win = Window {
            id,
            pid,
            app,
            bounds: Rect(
                (150 + off).min(self.screen.0 - fw),
                (80 + off).min(self.screen.1 - TASKBAR - fh),
                fw,
                fh,
            ),
            size: (w, h),
            shown: (w, h),
            client_size: (w, h),
            style: Style::default(),
            restore: None,
            closing_deadline: None,
            stop_sent: false,
            visible: false,
            busy: false,
            source: os::grant(id as u64, false),
            snapshot,
            pending_snapshot: Vec::new(),
            opaque: false,
            blur: false,
            queue: [0; QUEUE],
            head: 0,
            len: 0,
        };
        win.enqueue_paint();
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
            w.enqueue_paint()
        }
        0
    }
    fn raise(&mut self, i: usize) {
        let z = self.order.iter().position(|&id| id == i).unwrap();
        self.order[z..].rotate_left(1);
        self.tasks.reveal(i);
        if let Some(w) = self.win_mut(i) {
            w.visible = true;
        }
        // Restacking and the focus frame only affect this window, the
        // previously focused one, and the taskbar buttons.
        self.invalidate_id(i);
        self.set_focus(Some(i));
        self.invalidate_taskbar();
    }
    fn hide(&mut self, i: usize, close: bool) {
        if i == LAUNCHER {
            return;
        }
        self.invalidate_id(i);
        self.invalidate_taskbar();
        if let Some(w) = self.win_mut(i) {
            w.visible = false;
        }
        if close {
            if self.error.take().is_some() {
                self.invalidate_id(LAUNCHER);
            }
            self.tasks.close(i);
            self.order.retain(|&id| id != i);
            let pos = self.windows.iter().position(|w| w.id == i).unwrap();
            let win = self.windows.remove(pos);
            // Give a responsive application a chance to EXIT. APP_TERMINATE also
            // handles a crashed or unresponsive child and waits for reclamation.
            if send_window(win.pid, STOP) {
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
                w.enqueue_paint()
            }
        }
        if self.drag.is_some_and(|d| match d {
            Drag::Move(id, ..) | Drag::Resize(id, ..) => id == i,
        }) {
            self.drag = None
        }
        if self.capture == Some(i) {
            self.capture = None
        }
        if self.hover == Some(i) {
            self.hover = None
        }
        if self.hover_btn.is_some_and(|(id, _)| id == i) {
            self.hover_btn = None
        }
        if self.armed_btn.is_some_and(|(id, _)| id == i) {
            self.armed_btn = None;
            self.pressed_btn = None;
        }
        if self.focus == Some(i) {
            self.set_focus(None)
        }
    }
    // Move and resize a window to new bounds, growing the
    // surface and queueing PAINT when the client size changes.
    // False keeps the old bounds, as in resize().
    fn set_bounds(&mut self, i: usize, r: Rect) -> bool {
        let win = self.win(i).unwrap();
        let (left, top, bottom) = win.insets();
        let size = (r.2 - 2 * left, r.3 - top - bottom);
        if win.size != size {
            if call(
                SURFACE_RESIZE,
                i as u64,
                size.0 as u64 | (size.1 as u64) << 32,
            )
            .0 != 0
            {
                return false;
            }
            let win = self.win_mut(i).unwrap();
            if !prepare_snapshot(&mut win.pending_snapshot, (size.0 * size.1) as usize) {
                return false;
            }
            win.size = size;
            win.enqueue_paint();
        }
        let old = self.bounds(i);
        self.win_mut(i).unwrap().bounds = r;
        self.invalidate(old.union(r));
        self.invalidate_taskbar();
        true
    }
    fn toggle_maximize(&mut self, i: usize) {
        if let Some(restore) = self.win(i).unwrap().restore {
            if self.set_bounds(i, restore) {
                self.win_mut(i).unwrap().restore = None;
            }
        } else {
            let old = self.bounds(i);
            let full = Rect(0, 0, self.screen.0, self.screen.1 - TASKBAR);
            if self.set_bounds(i, full) {
                self.win_mut(i).unwrap().restore = Some(old);
            }
        }
    }
    fn titlebar_button(&self, x: i32, y: i32) -> Option<(usize, u64)> {
        let i = self
            .order
            .iter()
            .rev()
            .copied()
            .find(|&i| self.visible(i) && self.bounds(i).contains(x, y))?;
        if i == LAUNCHER {
            return None;
        }
        let win = self.win(i).unwrap();
        if win.style.borderless || !win.style.titlebar {
            return None;
        }
        shell::button_at(self.bounds(i), win.style.buttons, x, y).map(|b| (i, b))
    }
    fn launcher_hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..APPS.len()).find(|&i| shell::button(self.launcher, i).contains(x, y))
    }
    fn press(&mut self, s: &Screen) {
        let (x, y) = (s.x, s.y);
        if y >= s.h as i32 - TASKBAR {
            // A pager click changes the buttons without a focus change.
            self.invalidate_taskbar();
            match self.tasks.click(x, y) {
                Some(i) if i != LAUNCHER && self.focus == Some(i) => self.hide(i, false),
                Some(i) => self.raise(i),
                None => self.set_focus(None),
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
            self.set_focus(None);
            return;
        };
        self.raise(i);
        let r = self.bounds(i);
        if i == LAUNCHER {
            if y < r.1 + TITLE {
                self.drag = Some(Drag::Move(i, x - r.0, y - r.1))
            } else if Rect(
                r.0 + BORDER,
                r.1 + TITLE,
                r.2 - 2 * BORDER,
                r.3 - TITLE - BORDER,
            )
            .contains(x, y)
            {
                self.capture = Some(i);
                self.armed = self.launcher_hit(x, y);
            }
            return;
        }
        let win = self.win(i).unwrap();
        let (style, client) = (win.style, win.client_rect(r));
        if style.titlebar
            && !style.borderless
            && let Some(which) = shell::button_at(r, style.buttons, x, y)
        {
            // Arm the titlebar button; the action fires on
            // release over the same button.
            self.armed_btn = Some((i, which));
            self.pressed_btn = Some((i, which));
            self.invalidate_id(i);
        } else if style.resizable && edge_at(r, x, y) != 0 {
            self.drag = Some(Drag::Resize(i, edge_at(r, x, y), r, x, y))
        } else if style.movable && !client.contains(x, y) {
            // Dragging starts from the frame: titlebar or border. A
            // borderless window has no frame, so it cannot be dragged
            // this way even when movable.
            self.drag = Some(Drag::Move(i, x - r.0, y - r.1))
        } else if client.contains(x, y) {
            self.capture = Some(i);
        }
    }
    // A right press raises the window under the cursor and, inside
    // a client area, captures the pointer so the client sees the
    // press, the drag and the release. It never starts a move or
    // resize drag and never clicks the launcher or taskbar.
    fn right_press(&mut self, s: &Screen) {
        let (x, y) = (s.x, s.y);
        if y >= s.h as i32 - TASKBAR {
            return;
        }
        let Some(i) = self
            .order
            .iter()
            .rev()
            .copied()
            .find(|&i| self.visible(i) && self.bounds(i).contains(x, y))
        else {
            self.set_focus(None);
            return;
        };
        self.raise(i);
        if i != LAUNCHER {
            let r = self.bounds(i);
            if self.win(i).unwrap().client_rect(r).contains(x, y) {
                self.capture = Some(i);
            }
        }
    }
    fn mouse(&mut self, s: &mut Screen, b: u8) -> bool {
        let down = b & BUTTON_LEFT != 0;
        let initial = down && self.buttons & BUTTON_LEFT == 0;
        let initial_right = b & BUTTON_RIGHT != 0 && self.buttons & BUTTON_RIGHT == 0;
        self.buttons = b;
        if initial {
            self.press(s)
        } else if initial_right && self.drag.is_none() && self.capture.is_none() {
            self.right_press(s)
        }
        let (x, y) = (s.x, s.y);
        if let Some(armed) = self.armed_btn {
            if down {
                let pressed = (self.titlebar_button(x, y) == Some(armed)).then_some(armed);
                if self.pressed_btn != pressed {
                    self.pressed_btn = pressed;
                    self.invalidate_id(armed.0);
                }
                return true;
            }
            self.armed_btn = None;
            self.pressed_btn = None;
            self.invalidate_id(armed.0);
            if self.titlebar_button(x, y) == Some(armed) {
                match armed.1 {
                    WND_BTN_MIN => self.hide(armed.0, false),
                    WND_BTN_MAX => self.toggle_maximize(armed.0),
                    _ => self.request_close(armed.0),
                }
            }
            return true;
        }
        if let Some(drag) = self.drag {
            if down {
                match drag {
                    Drag::Move(i, ox, oy) => {
                        let old = self.bounds(i);
                        let r = if i == LAUNCHER {
                            &mut self.launcher
                        } else {
                            &mut self.win_mut(i).unwrap().bounds
                        };
                        r.0 = (x - ox).clamp(64 - r.2, s.w as i32 - 64);
                        r.1 = (y - oy).clamp(0, s.h as i32 - TASKBAR - TITLE);
                        let new = self.bounds(i);
                        if new != old {
                            if let Some(win) = self.win_mut(i) {
                                win.restore = None;
                            }
                            self.invalidate(old.union(new));
                        }
                    }
                    Drag::Resize(i, edges, start, sx, sy) => {
                        self.resize(i, edges, start, x - sx, y - sy, s);
                    }
                }
            } else {
                self.drag = None
            }
            return true;
        }
        let Some(i) = self.capture else {
            if b == 0 {
                // Hover: with no buttons held, the topmost client
                // under the cursor still gets pointer events, so
                // menus and buttons can highlight under the mouse.
                // Without this, clients only ever saw the press
                // position and hover never moved. Leaving a client
                // is reported once with outside coordinates.
                // The topmost window whose bounds cover the cursor
                // owns hover; a frame covering a lower client must
                // not let the lower client highlight.
                let top = if y < s.h as i32 - TASKBAR {
                    self.order
                        .iter()
                        .rev()
                        .copied()
                        .find(|&i| self.visible(i) && self.bounds(i).contains(x, y))
                } else {
                    None
                };
                let target = top.filter(|&i| {
                    i != LAUNCHER
                        && self
                            .win(i)
                            .is_some_and(|win| win.client_rect(self.bounds(i)).contains(x, y))
                });
                if self.hover != target {
                    if let Some(old) = self.hover
                        && let Some(win) = self.win_mut(old)
                    {
                        win.enqueue(pointer(-1, -1, 0));
                    }
                    self.hover = target;
                }
                if let Some(i) = target {
                    let client = self.win(i).unwrap().client_rect(self.bounds(i));
                    self.win_mut(i)
                        .unwrap()
                        .enqueue(pointer(x - client.0, y - client.1, 0));
                }
                // The launcher is drawn by the compositor itself,
                // so its hover shade is tracked here instead.
                let launcher_hover = if top == Some(LAUNCHER) {
                    self.launcher_hit(x, y)
                } else {
                    None
                };
                if self.hover_launcher != launcher_hover {
                    self.hover_launcher = launcher_hover;
                    self.invalidate_id(LAUNCHER);
                }
                let btn_hover = self.titlebar_button(x, y);
                if self.hover_btn != btn_hover {
                    if let Some((old, _)) = self.hover_btn {
                        self.invalidate_id(old);
                    }
                    if let Some((new, _)) = btn_hover {
                        self.invalidate_id(new);
                    }
                    self.hover_btn = btn_hover;
                }
                // Hover cursor: resize arrows on the edges of a
                // resizable window. A movable frame keeps the
                // normal arrow.
                let mut cursor = Cursor::Normal;
                if y < s.h as i32 - TASKBAR
                    && let Some(&i) = self
                        .order
                        .iter()
                        .rev()
                        .find(|&&i| self.visible(i) && self.bounds(i).contains(x, y))
                    && i != LAUNCHER
                {
                    let win = self.win(i).unwrap();
                    let r = self.bounds(i);
                    if win.style.resizable && edge_at(r, x, y) != 0 {
                        cursor = cursor_for(edge_at(r, x, y));
                    }
                }
                if s.cursor != cursor {
                    s.cursor = cursor;
                    return true;
                }
            }
            return initial;
        };
        if b & (BUTTON_LEFT | BUTTON_RIGHT) == 0 {
            self.capture = None
        }
        if i == LAUNCHER {
            let hit = self.launcher_hit(x, y);
            if down {
                let changed = self.pressed != hit;
                self.pressed = hit;
                if changed {
                    self.invalidate_id(LAUNCHER);
                }
                return initial || changed;
            }
            if self.pressed.take().is_some() {
                self.invalidate_id(LAUNCHER);
            }
            if let Some(id) = self.armed.take()
                && Some(id) == hit
            {
                self.launch(id);
            }
            return true;
        }
        let r = self.bounds(i);
        let client = self.win(i).unwrap().client_rect(r);
        // Captured drags report true client-relative coordinates,
        // including outside the client rectangle. Clamping to the
        // edge made buttons look pressed (and releases fire) while
        // the cursor was actually outside the window.
        self.win_mut(i)
            .unwrap()
            .enqueue(pointer(x - client.0, y - client.1, b));
        initial
    }
    fn resize(&mut self, i: usize, edges: u8, start: Rect, dx: i32, dy: i32, s: &Screen) {
        let win = self.win(i).unwrap();
        let (left, top, bottom) = win.insets();
        let mut r = start;
        if edges & EDGE_R != 0 {
            r.2 = start.2 + dx;
        }
        if edges & EDGE_B != 0 {
            r.3 = start.3 + dy;
        }
        if edges & EDGE_L != 0 {
            r.0 = start.0 + dx;
            r.2 = start.2 - dx;
        }
        if edges & EDGE_T != 0 {
            r.1 = start.1 + dy;
            r.3 = start.3 - dy;
        }
        // Client size clamps per dimension to the minimum and
        // the screen (height leaves room for the taskbar). The
        // kernel grows the surface to fit before the client is
        // told the size.
        let max_w = s.w as i32;
        let max_h = s.h as i32 - TASKBAR;
        let (w, h) = clamp_client_size((r.2 - 2 * left, r.3 - top - bottom), (max_w, max_h));
        if edges & EDGE_L != 0 {
            r.0 = start.0 + start.2 - (w + 2 * left);
        }
        if edges & EDGE_T != 0 {
            r.1 = start.1 + start.3 - (h + top + bottom);
        }
        r.2 = w + 2 * left;
        r.3 = h + top + bottom;
        let old = self.bounds(i);
        if r == old {
            return;
        }
        if self.win(i).unwrap().size != (w, h) {
            if call(SURFACE_RESIZE, i as u64, w as u64 | (h as u64) << 32).0 != 0 {
                // Out of memory for a bigger surface: keep the old
                // size instead of telling the client a size it
                // cannot draw.
                return;
            }
            // Reserve the staging snapshot for the new size before
            // changing any window state. If it cannot be allocated,
            // keep the old bounds and size; the grown surface is a
            // harmless high-water mark. The frame on screen stays
            // in `snapshot` at the old size until a frame drawn at
            // the new size commits.
            let win = self.win_mut(i).unwrap();
            if !prepare_snapshot(&mut win.pending_snapshot, (w * h) as usize) {
                return;
            }
            win.size = (w, h);
            win.enqueue_paint();
        }
        let win = self.win_mut(i).unwrap();
        win.bounds = r;
        win.restore = None;
        self.invalidate(old.union(r));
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
                self.launch(TASKMGR);
                return true;
            }
            15 if down && self.alt => {
                if let Some(i) = self.order.iter().copied().find(|&i| self.visible(i)) {
                    self.raise(i);
                }
                return true;
            }
            62 if down && !self.alt => {
                self.launch(TASKMGR);
                return true;
            }
            59..=61 if down => {
                self.launch((code - 59) as usize);
                return true;
            }
            0x15b if down => {
                self.raise(LAUNCHER);
                return true;
            }
            62 if down && self.alt => {
                if let Some(i) = self.focus {
                    self.request_close(i)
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
    pub fn draw(&mut self, s: &mut Screen) {
        let region = if self.full {
            self.full = false;
            self.dirty = None;
            s.full()
        } else if let Some(r) = self.dirty.take() {
            // The taskbar glass blur reads the whole strip, so any
            // change touching it recomposes the strip as a whole
            // instead of blurring already blurred pixels again.
            if r.intersects(s.taskbar()) {
                r.union(s.taskbar())
            } else {
                r
            }
        } else {
            return;
        };
        s.compose_region(region);
        let taskbar = region.intersects(s.taskbar());
        let mut c = Canvas::new(s.pixels, s.w as i32, s.h as i32);
        c.clip = region;
        // Collect the stacking entries that can touch the region
        // once, in order. An occluder covering a window inside the
        // region intersects the region itself, so filtering here
        // does not change the occlusion result, and the scan below
        // compares rectangles instead of searching the window list
        // for every pair. Per-app counts likewise keep title
        // labels from rescanning every window.
        let mut counts = [0usize; APPS.len()];
        for w in &self.windows {
            counts[w.app] += 1;
        }
        self.scene.clear();
        for &i in &self.order {
            let entry = if i == LAUNCHER {
                SceneEntry {
                    id: i,
                    bounds: self.launcher,
                    opaque: true,
                }
            } else {
                let Some(w) = self.win(i) else { continue };
                if !w.visible {
                    continue;
                }
                SceneEntry {
                    id: i,
                    bounds: w.bounds,
                    opaque: w.fully_opaque(),
                }
            };
            if entry.bounds.intersects(region) {
                self.scene.push(entry);
            }
        }
        for z in 0..self.scene.len() {
            let entry = self.scene[z];
            let (i, r) = (entry.id, entry.bounds);
            // A window fully covered by an opaque window above it
            // contributes nothing to the scene. A transparent surface
            // above it lets it show through, so it must still draw.
            let covered = self.scene[z + 1..].iter().any(|above| {
                if !above.opaque {
                    return false;
                }
                let a = above.bounds;
                a.0 <= r.0 && a.1 <= r.1 && a.0 + a.2 >= r.0 + r.2 && a.1 + a.3 >= r.1 + r.3
            });
            if covered {
                continue;
            }
            if i == LAUNCHER {
                shell::frame(
                    &mut c,
                    r,
                    i,
                    self.focus == Some(i),
                    self.label(i).text(),
                    true,
                    0,
                    None,
                    None,
                    false,
                );
                shell::launcher(&mut c, r, self.pressed, self.hover_launcher);
                if let Some(error) = self.error {
                    c.text(r.0 + 15, r.1 + r.3 - 26, 0xa02020, error)
                }
            } else {
                let w = self.win(i).unwrap();
                if !w.style.borderless {
                    shell::frame(
                        &mut c,
                        r,
                        i,
                        self.focus == Some(i),
                        Self::window_label(w, counts[w.app] > 1).text(),
                        w.style.titlebar,
                        w.style.buttons,
                        self.hover_btn.filter(|&(id, _)| id == i).map(|(_, b)| b),
                        self.pressed_btn.filter(|&(id, _)| id == i).map(|(_, b)| b),
                        w.closing_deadline.is_some(),
                    );
                }
                w.draw(&mut c, r)
            }
        }
        if taskbar {
            self.tasks.draw(&mut c, self.focus, |i| self.label(i));
            s.mark_taskbar_fresh();
        }
    }
    #[cfg(feature = "selftest")]
    pub fn start(&mut self) {
        let deadline = crate::now() + 5_000_000_000;
        while self.pending() {
            self.replies();
            assert!(crate::now() < deadline, "client reply timeout");
            if self.pending() {
                // A client that has not created its channel yet
                // cannot reply, so poll for it instead of sleeping
                // until a COMMIT that cannot arrive.
                let wait = if self.awaiting_client() {
                    1_000_000
                } else {
                    200_000_000
                };
                call(WAIT_EVENT, wait, 0);
            }
        }
    }
}
