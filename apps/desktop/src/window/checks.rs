use super::*;

impl Manager {
    fn id_of(&self, app: usize) -> usize {
        self.windows
            .iter()
            .find(|w| w.app == app)
            .map(|w| w.id)
            .unwrap()
    }
    fn pid_of(&self, id: usize) -> u64 {
        self.win(id).map_or(0, |w| w.pid)
    }
    fn info_of(&self, pid: u64) -> (u64, u64, u64) {
        for index in 0.. {
            let info = call(GET_PROCESS_INFO, index, 0);
            if info.0 == pid || info.0 == NO_PROCESS {
                return info;
            }
        }
        unreachable!()
    }
    pub fn verify_idle(&self) {
        assert!(self.windows.is_empty());
        // No own writable surface, and no grant under any window ID the
        // desktop has issued so far: closed surfaces are fully revoked.
        assert_eq!(call(SURFACE_INFO, 0, 0).0, DENIED);
        for id in 1..self.next_id {
            assert_eq!(call(SURFACE_INFO, id as u64, 0).0, DENIED);
        }
        assert_eq!(call(APP_LAUNCH, 0, 0).0, INVALID);
        // Enumeration holds exactly idle, init and the desktop.
        let mut pids = [0; 4];
        for (index, slot) in pids.iter_mut().enumerate() {
            *slot = call(GET_PROCESS_INFO, index as u64, 0).0;
        }
        assert_eq!(pids, [IDLE_PID, INIT_PID, DESKTOP, NO_PROCESS]);
        assert_eq!(call(START_SESSION, 0, 0).0, DENIED);
    }
    fn check_label(&self, index: usize, x: usize, y: usize, s: &str, fg: u32, bg: u32) {
        let mut buf = [0; 16 * 8 * 14];
        let width = width(s) as usize;
        let pixels = &mut buf[..width * 14];
        pixels.fill(bg | OPAQUE);
        Canvas::new(pixels, width as i32, 14).text(0, 0, fg, s);
        let win = self.win(index).unwrap();
        for row in 0..14 {
            let at = (y + row) * win.size.0 as usize + x;
            assert_eq!(
                &win.snapshot[at..at + width],
                &pixels[row * width..(row + 1) * width]
            );
        }
    }

    fn move_to(&mut self, s: &mut Screen, x: i32, y: i32, b: u8) {
        self.event(s, Input::Mouse((x - s.x) as i16, (y - s.y) as i16, b));
    }
    fn click(&mut self, s: &mut Screen, x: i32, y: i32) {
        self.move_to(s, x, y, 1);
        self.move_to(s, x, y, 0);
    }
    pub fn shutdown(&mut self) {
        let ids: Vec<usize> = self.windows.iter().map(|w| w.id).collect();
        for id in ids {
            self.hide(id, true)
        }
        self.verify_idle();
    }
    pub fn check(&mut self, s: &mut Screen) {
        // The first real click opened Notes; the second may have cleared focus.
        let notes_id = self.id_of(NOTES);
        assert!(self.visible(notes_id));
        self.check_label(notes_id, 12, 39, "a", INK, WHITE);
        let first = self.pid_of(notes_id);
        assert_eq!(self.info_of(first).0, first);
        let Rect(x, y, _, _) = self.bounds(notes_id);
        self.move_to(s, x + 60, y + 16, 1);
        self.move_to(s, x + 40, y + 16, 1);
        self.move_to(s, x + 40, y + 16, 0);
        assert_eq!(self.bounds(notes_id).0, x - 20);
        let cross = shell::close_rect(self.bounds(notes_id));
        self.click(s, cross.0 + 5, cross.1 + 5);
        assert!(self.win(notes_id).is_none());
        self.start();
        self.verify_idle();

        // Releasing on a different button must not open either application.
        let notes = shell::button(self.launcher, 0);
        let calc = shell::button(self.launcher, 1);
        self.move_to(s, notes.0 + 8, notes.1 + 8, 1);
        self.move_to(s, calc.0 + 8, calc.1 + 8, 0);
        assert!(self.windows.is_empty());
        self.click(s, notes.0 + 8, notes.1 + 8);
        let notes_id = self.id_of(NOTES);
        assert_eq!(self.focus, Some(notes_id));
        let second = self.pid_of(notes_id);
        assert!(second > first);
        assert_eq!(call(APP_TERMINATE, notes_id as u64, first).0, NO_PROCESS);
        assert_eq!(self.info_of(second).0, second);
        let bar = s.h as i32 - 20;
        self.click(s, 20, bar);
        assert_eq!(self.focus, Some(LAUNCHER));
        self.click(s, calc.0 + 8, calc.1 + 8);
        let calc_id = self.id_of(CALCULATOR);
        assert_eq!(self.focus, Some(calc_id));
        for (code, down) in [
            (8, true),
            (42, true),
            (9, true),
            (42, false),
            (7, true),
            (28, true),
        ] {
            self.event(s, Input::Key(code, down));
        }
        self.start();

        self.check_label(
            calc_id,
            SIZES[CALCULATOR].0 as usize - 32,
            16,
            "42",
            INK,
            WHITE,
        );
        // Stable taskbar order: launcher, Notes, then Calculator. Buttons
        // are 136 px apart starting at x=6, so centers sit at 73/209/345
        // for the first three entries; the exact window IDs do not matter.
        self.click(s, 345, bar);
        assert!(!self.visible(calc_id) && self.pid_of(calc_id) != 0);
        self.click(s, 345, bar);
        assert_eq!(self.focus, Some(calc_id));
        self.click(s, 209, bar);
        assert_eq!(self.focus, Some(notes_id));
        self.event(s, Input::Key(61, true));
        let paint_id = self.id_of(PAINT_APP);
        let r = self.bounds(paint_id);
        let (x, y) = (r.0 + BORDER, r.1 + TITLE);
        self.move_to(s, x + 90, y + 95, 1);
        self.move_to(s, x + 120, y + 95, 1);
        self.move_to(s, x + 120, y + 95, 0);
        self.start();
        self.draw(s);
        assert_eq!(
            s.pixels[(y + 95) as usize * s.w + (x + 105) as usize],
            INK | OPAQUE
        );

        self.event(s, Input::Key(56, true));
        self.event(s, Input::Key(15, true));
        assert_eq!(self.focus, Some(LAUNCHER));
        self.draw(s);
        let r = self.launcher;
        assert_eq!(s.pixels[r.1 as usize * s.w + r.0 as usize], ACCENT | OPAQUE);
        self.event(s, Input::Key(56, false));
        let task = shell::button(r, TASKMGR);
        self.click(s, task.0 + 6, task.1 + 6);
        self.start();
        let taskmgr_id = self.id_of(TASKMGR);
        assert_eq!(self.focus, Some(taskmgr_id));
        let manager = self.pid_of(taskmgr_id);
        for w in &self.windows {
            let (pid, data, ticks) = self.info_of(w.pid);
            let (bytes, image) = unpack_process(data);
            assert_eq!((pid, image), (w.pid, w.app));
            assert!(pid > DESKTOP && bytes > SURFACE_PAGES * 4096 && ticks > 0);
        }
        for (row, name) in [(0, "idle"), (1, "init"), (2, "desktop"), (5, "paint")] {
            self.check_label(taskmgr_id, 316, 53 + 16 * row, name, 0xe6ebf0, 0x161c26);
        }
        self.event(s, Input::Key(62, true));
        self.start();
        assert_eq!(self.pid_of(taskmgr_id), manager);
        // Singleton is by application identity, not by window ID.
        assert_eq!(
            call(APP_LAUNCH, self.next_id as u64, TASKMGR as u64).0,
            ALREADY_RUNNING
        );
        let Rect(x, y, _, _) = self.bounds(taskmgr_id);
        let (x, y) = (x + BORDER, y + TITLE);
        // Protected first and last rows must be harmless.
        for row in [0, 1, 2, 6] {
            self.click(s, x + 80, y + 60 + 16 * row);
            self.click(s, x + 460, y + 20);
            self.start();
            assert_eq!(self.info_of(manager).0, manager);
            assert_eq!(self.info_of(DESKTOP).0, DESKTOP);
        }
        let paint = self.pid_of(paint_id);
        self.click(s, x + 80, y + 140);
        self.click(s, x + 460, y + 20);
        self.start();
        assert!(self.win(paint_id).is_none());
        assert_eq!(call(IPC_SEND, paint, STOP).0, NO_PROCESS);
        assert_eq!(self.focus, Some(taskmgr_id));
        self.check_label(taskmgr_id, 316, 133, "taskmgr", 0xe6ebf0, 0x161c26);
        self.event(s, Input::Key(61, true));
        self.start();
        let paint_id = self.id_of(PAINT_APP);
        assert!(self.pid_of(paint_id) > paint);
        assert_eq!(
            self.win(paint_id).unwrap().snapshot
                [(95 * self.win(paint_id).unwrap().size.0 + 105) as usize],
            WHITE | OPAQUE
        );
        // Transparent and semi-transparent surface pixels composite
        // over what is below instead of replacing it.
        {
            let win = self.win_mut(paint_id).unwrap();
            win.snapshot[0] = 0;
            win.snapshot[1] = 0x80ff_ffff;
            win.snapshot[2] = 0xff11_2233;
            win.opaque = false;
            let mut pixels = alloc::vec![0x0011_2233; 8 * 8];
            let mut canvas = Canvas::new(&mut pixels, 8, 8);
            win.draw(&mut canvas, Rect(-BORDER, -TITLE, 8, 8));
            assert_eq!(pixels[0], 0x0011_2233);
            assert_eq!(pixels[1], blend_alpha(0x0011_2233, 0x80ff_ffff));
            assert_eq!(pixels[2], 0xff11_2233);
            win.snapshot[0] = WHITE | OPAQUE;
            win.snapshot[1] = WHITE | OPAQUE;
            win.snapshot[2] = WHITE | OPAQUE;
            win.opaque = true;
            // Backdrop blur averages a checkerboard behind a fully
            // transparent surface instead of showing it sharply.
            for px in win.snapshot.iter_mut() {
                *px = 0;
            }
            win.opaque = false;
            win.blur = true;
            let mut pixels: Vec<u32> = (0..64 * 64)
                .map(|i| {
                    if (i % 64 + i / 64) % 2 == 0 {
                        0xff00_0000
                    } else {
                        0xffff_ffff
                    }
                })
                .collect();
            let mut canvas = Canvas::new(&mut pixels, 64, 64);
            win.draw(&mut canvas, Rect(-BORDER, -TITLE, 64, 64));
            let center = pixels[32 * 64 + 32] & 0xffffff;
            assert!(center > 0x202020 && center < 0xdfdfdf);
            win.blur = false;
            win.enqueue_paint();
            // Window styles: borderless has no insets, edge hit testing
            // picks resize cursors, and resizing changes the client size
            // within the surface capacity.
            {
                assert_eq!(edge_at(Rect(100, 100, 200, 100), 102, 150), EDGE_L);
                assert_eq!(edge_at(Rect(100, 100, 200, 100), 298, 198), EDGE_R | EDGE_B);
                assert!(cursor_for(EDGE_L) == Cursor::Horizontal);
                assert!(cursor_for(EDGE_T) == Cursor::Vertical);
                assert!(cursor_for(EDGE_L | EDGE_T) == Cursor::DiagonalNwSe);
                assert!(cursor_for(EDGE_R | EDGE_T) == Cursor::DiagonalNeSw);
                // At the surface capacity limit, widening keeps the
                // height and heightening keeps the width. A corner
                // drag stops where the drag ray crosses the capacity
                // boundary, so dragging further in the same direction
                // never trades width for height.
                let capacity = (SURFACE_PAGES * 1024) as i32;
                assert_eq!(
                    clamp_client_size((1024, 300), (400, 300), (1024, 768), capacity),
                    (capacity / 300, 300)
                );
                assert_eq!(
                    clamp_client_size((400, 768), (400, 300), (1024, 768), capacity),
                    (400, capacity / 400)
                );
                assert_eq!(
                    clamp_client_size((800, 600), (400, 300), (1024, 768), capacity),
                    (455, 341)
                );
                assert_eq!(
                    clamp_client_size((1024, 300), (400, 300), (1024, 768), capacity),
                    (capacity / 300, 300)
                );
                assert_eq!(
                    clamp_client_size((10, 10), (400, 300), (1024, 768), capacity),
                    (MIN_W, MIN_H)
                );
                // Regression: from the Notes size, a corner drag used
                // to grow the width and then shrink it back toward
                // the start width as the mouse moved further down.
                // Along one drag direction the clamped size is now
                // stable once the boundary is reached.
                let notes = (464, 304);
                assert_eq!(
                    clamp_client_size((700, 500), notes, (1024, 760), capacity),
                    (484, 321)
                );
                assert_eq!(
                    clamp_client_size((1024, 760), notes, (1024, 760), capacity),
                    (484, 321)
                );
                assert_eq!(
                    clamp_client_size((492, 326), notes, (1024, 760), capacity),
                    (485, 320)
                );
                assert_eq!(
                    clamp_client_size((520, 349), notes, (1024, 760), capacity),
                    (485, 320)
                );
                // Exhaustive clamp invariants over a coarse grid:
                // the result fits the capacity, stays inside the
                // minimum and maximum, and lies between the start
                // size and the clamped desired size in each
                // dimension, so no dimension ever moves against the
                // drag direction or past the start size.
                for sw in (MIN_W..=1024).step_by(37) {
                    for sh in (MIN_H..=760).step_by(41) {
                        if sw * sh > capacity {
                            continue;
                        }
                        for dw in (0..1400).step_by(53) {
                            for dh in (0..1000).step_by(47) {
                                let (w, h) =
                                    clamp_client_size((dw, dh), (sw, sh), (1024, 760), capacity);
                                assert!((MIN_W..=1024).contains(&w));
                                assert!((MIN_H..=760).contains(&h));
                                assert!(w * h <= capacity);
                                let cw = dw.clamp(MIN_W, 1024);
                                let ch = dh.clamp(MIN_H, 760);
                                assert!(w >= sw.min(cw) && w <= sw.max(cw));
                                assert!(h >= sh.min(ch) && h <= sh.max(ch));
                            }
                        }
                    }
                }
                let win = self.win_mut(paint_id).unwrap();
                win.style = Style {
                    borderless: true,
                    titlebar: false,
                    movable: false,
                    resizable: false,
                };
                assert_eq!(win.insets(), (0, 0, 0));
                win.style = Style::default();
                assert_eq!(win.insets(), (BORDER, TITLE, BORDER));
                let start = self.bounds(paint_id);
                let size = self.win(paint_id).unwrap().size;
                self.resize(paint_id, EDGE_R | EDGE_B, start, -80, -40, s);
                assert_eq!(self.win(paint_id).unwrap().size, (size.0 - 80, size.1 - 40));
                let shrunk = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R | EDGE_B, shrunk, 80, 40, s);
                assert_eq!(self.win(paint_id).unwrap().size, size);
                // Dragging far past the capacity limit from the
                // right edge clamps the width and keeps the height.
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, start, 5000, 0, s);
                let wide = self.win(paint_id).unwrap().size;
                assert_eq!(wide.1, size.1);
                assert_eq!(wide.0, capacity / size.1);
                let wide_bounds = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, wide_bounds, size.0 - wide.0, 0, s);
                assert_eq!(self.win(paint_id).unwrap().size, size);
                // From the left edge the right side stays anchored.
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_L, start, -5000, 0, s);
                let grown = self.bounds(paint_id);
                assert_eq!(grown.0 + grown.2, start.0 + start.2);
                assert_eq!(self.win(paint_id).unwrap().size.1, size.1);
                self.resize(paint_id, EDGE_L, grown, start.0 - grown.0, 0, s);
                assert_eq!(self.bounds(paint_id), start);
                self.win_mut(paint_id).unwrap().enqueue_paint();
            }
            self.start();
        }
        self.start();
        self.hide(taskmgr_id, true);
        for code in [29, 42, 1] {
            self.event(s, Input::Key(code, true));
        }
        self.start();
        let taskmgr_id = self.id_of(TASKMGR);
        assert_eq!(self.focus, Some(taskmgr_id));
        assert!(self.pid_of(taskmgr_id) > manager);
        for code in [1, 42, 29] {
            self.event(s, Input::Key(code, false));
        }
        self.check_instances(s);
        // At the minimum supported width, exercise the legacy page switcher
        // with more entries than fit on one page.
        let mut tasks = Tasks::new(640, 480);
        for i in 0..12 {
            tasks.open(i)
        }
        tasks.reveal(2);
        assert_eq!(tasks.click(20, 460), Some(2));
        tasks.click(528, 450);
        assert_eq!(tasks.click(20, 460), Some(LAUNCHER));
        tasks.click(528, 470);
        assert_eq!(tasks.click(20, 460), Some(2));
        tasks.click(528, 470);
        assert_eq!(tasks.click(20, 460), Some(5));
    }

    fn check_instances(&mut self, s: &mut Screen) {
        let notes_id = self.id_of(NOTES);
        let original = self.pid_of(notes_id);
        self.event(s, Input::Key(59, true));
        self.start();
        let other = self.focus.unwrap();
        assert_ne!(other, notes_id);
        assert!(self.pid_of(other) > original);
        let ticks = |m: &Self, id: usize| m.info_of(m.pid_of(id)).2;
        let before = ticks(self, other);
        let sleeping = ticks(self, notes_id);
        self.event(s, Input::Key(30, true));
        self.start();
        assert!(ticks(self, other) > before);
        assert_eq!(ticks(self, notes_id), sleeping);
        self.check_label(other, 12, 39, "a", INK, WHITE);
        assert_ne!(
            self.win(notes_id).unwrap().snapshot,
            self.win(other).unwrap().snapshot
        );
        // Stop only the second instance. The first survives with its original PID.
        self.hide(other, true);
        assert_eq!(self.info_of(original).0, original);
        let taskmgr_id = self.id_of(TASKMGR);
        self.hide(taskmgr_id, true);
        // Open well past the old seven-client limit, the 33-window
        // desktop heap limit, and the 192 surface-slot layout limit:
        // two hundred client windows plus the task manager must all
        // coexist, bounded only by physical memory.
        while self.windows.len() < 200 {
            self.event(s, Input::Key(60, true));
            self.start();
            assert!(self.error.is_none(), "window limit still enforced");
        }
        assert_eq!(self.windows.len(), 200);
        self.event(s, Input::Key(62, true));
        self.start();
        let taskmgr_id = self.id_of(TASKMGR);
        assert_eq!(self.focus, Some(taskmgr_id));
        assert_eq!(self.windows.len(), 201);
        self.draw(s);
    }
}
