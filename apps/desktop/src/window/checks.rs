use super::*;

impl Manager {
    pub fn verify_idle(&self) {
        for i in 0..CLIENTS {
            assert_eq!(call(PROCESS_INFO, i as u64, 0).0, NO_PROCESS);
            assert_eq!(call(BUFFER, i as u64, 0).0, DENIED);
        }
        assert_eq!(call(LAUNCH, CLIENTS as u64, 0).0, INVALID);
        assert_eq!(call(PROCESS_INFO, IDLE_SLOT as u64, 0).0, IDLE_PID);
        assert_eq!(call(PROCESS_INFO, INIT_SLOT as u64, 0).0, INIT_PID);
        assert_eq!(call(START_SESSION, 0, 0).0, DENIED);
    }
    fn check_label(&self, index: usize, x: usize, y: usize, s: &str, fg: u32, bg: u32) {
        let mut buf = [0; 16 * 8 * 14];
        let width = width(s) as usize;
        let pixels = &mut buf[..width * 14];
        pixels.fill(bg);
        Canvas::new(pixels, width as i32, 14).text(0, 0, fg, s);
        for row in 0..14 {
            let at = (y + row) * SIZES[self.windows[index].app].0 as usize + x;
            assert_eq!(
                &self.windows[index].snapshot[at..at + width],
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
        for i in 0..CLIENTS {
            if self.windows[i].pid != 0 {
                self.hide(i, true)
            }
            assert_eq!(call(PROCESS_INFO, i as u64, 0).0, NO_PROCESS);
        }
    }
    pub fn check(&mut self, s: &mut Screen) {
        // The first real click opened Notes; the second may have cleared focus.
        assert!(self.visible[0]);
        self.check_label(NOTES, 12, 39, "a", INK, WHITE);
        let first = self.windows[NOTES].pid;
        assert_eq!(call(PROCESS_INFO, NOTES as u64, 0).0, first);
        let Rect(x, y, _, _) = self.bounds[0];
        self.move_to(s, x + 60, y + 16, 1);
        self.move_to(s, x + 40, y + 16, 1);
        self.move_to(s, x + 40, y + 16, 0);
        assert_eq!(self.bounds[0].0, x - 20);
        let cross = shell::close_rect(self.bounds[0]);
        self.click(s, cross.0 + 5, cross.1 + 5);
        assert!(self.windows[0].pid == 0 && !self.visible[0]);
        self.start();
        self.verify_idle();

        // Releasing on a different button must not open either application.
        let notes = shell::button(self.bounds[LAUNCHER], 0);
        let calc = shell::button(self.bounds[LAUNCHER], 1);
        self.move_to(s, notes.0 + 8, notes.1 + 8, 1);
        self.move_to(s, calc.0 + 8, calc.1 + 8, 0);
        assert!(self.windows[0].pid == 0 && self.windows[1].pid == 0);
        self.click(s, notes.0 + 8, notes.1 + 8);
        assert_eq!(self.focus, Some(0));
        let second = self.windows[NOTES].pid;
        assert!(second > first);
        assert_eq!(call(END_APP, NOTES as u64, first).0, NO_PROCESS);
        assert_eq!(call(PROCESS_INFO, NOTES as u64, 0).0, second);
        let bar = s.h as i32 - 20;
        self.click(s, 20, bar);
        assert_eq!(self.focus, Some(LAUNCHER));
        self.click(s, calc.0 + 8, calc.1 + 8);
        assert_eq!(self.focus, Some(1));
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
            CALCULATOR,
            SIZES[CALCULATOR].0 as usize - 32,
            16,
            "42",
            INK,
            WHITE,
        );
        // Stable taskbar order: launcher, Notes, then Calculator.
        self.click(s, 300, bar);
        assert!(!self.visible[1] && self.windows[1].pid != 0);
        self.click(s, 300, bar);
        assert_eq!(self.focus, Some(1));
        self.click(s, 160, bar);
        assert_eq!(self.focus, Some(0));
        self.event(s, Input::Key(61, true));
        let r = self.bounds[2];
        let (x, y) = (r.0 + BORDER, r.1 + TITLE);
        self.move_to(s, x + 90, y + 95, 1);
        self.move_to(s, x + 120, y + 95, 1);
        self.move_to(s, x + 120, y + 95, 0);
        self.start();
        self.draw(s);
        assert_eq!(s.pixels[(y + 95) as usize * s.w + (x + 105) as usize], INK);

        self.event(s, Input::Key(56, true));
        self.event(s, Input::Key(15, true));
        assert_eq!(self.focus, Some(LAUNCHER));
        self.draw(s);
        let r = self.bounds[LAUNCHER];
        assert_eq!(s.pixels[r.1 as usize * s.w + r.0 as usize], ACCENT);
        self.event(s, Input::Key(56, false));
        let task = shell::button(r, TASKMGR);
        self.click(s, task.0 + 6, task.1 + 6);
        self.start();
        assert_eq!(self.focus, Some(TASKMGR));
        let manager = self.windows[TASKMGR].pid;
        for (i, w) in self.windows.iter().enumerate() {
            let (pid, data, ticks) = call(PROCESS_INFO, i as u64, 0);
            if w.pid == 0 {
                assert_eq!(pid, NO_PROCESS);
                continue;
            }
            let (bytes, image) = unpack_process(data);
            assert_eq!((pid, image), (w.pid, w.app));
            assert!(pid > DESKTOP && bytes > SURFACE_PAGES * 4096 && ticks > 0);
        }
        for (row, name) in [(0, "idle"), (1, "init"), (2, "desktop"), (5, "paint")] {
            self.check_label(TASKMGR, 326, 53 + 16 * row, name, 0xe6ebf0, 0x161c26);
        }
        self.event(s, Input::Key(62, true));
        self.start();
        assert_eq!(self.windows[TASKMGR].pid, manager);
        assert_eq!(
            call(LAUNCH, TASKMGR as u64, TASKMGR as u64).0,
            ALREADY_RUNNING
        );
        assert_eq!(call(LAUNCH, 4, TASKMGR as u64).0, ALREADY_RUNNING);
        let Rect(x, y, _, _) = self.bounds[TASKMGR];
        let (x, y) = (x + BORDER, y + TITLE);
        // Protected first and last rows must be harmless.
        for row in [0, 1, 2, 6] {
            self.click(s, x + 80, y + 60 + 16 * row);
            self.click(s, x + 460, y + 20);
            self.start();
            assert_eq!(call(PROCESS_INFO, TASKMGR as u64, 0).0, manager);
            assert_eq!(call(PROCESS_INFO, DESKTOP_SLOT as u64, 0).0, DESKTOP);
        }
        let paint = self.windows[PAINT_APP].pid;
        self.click(s, x + 80, y + 140);
        self.click(s, x + 460, y + 20);
        self.start();
        assert_eq!(self.windows[PAINT_APP].pid, 0);
        assert_eq!(call(SEND, paint, STOP).0, NO_PROCESS);
        assert_eq!(self.focus, Some(TASKMGR));
        self.check_label(TASKMGR, 326, 133, "taskmgr", 0xe6ebf0, 0x161c26);
        self.event(s, Input::Key(61, true));
        self.start();
        assert!(self.windows[PAINT_APP].pid > paint);
        assert_eq!(
            self.windows[PAINT_APP].snapshot[(95 * SIZES[PAINT_APP].0 + 105) as usize],
            WHITE
        );
        self.hide(TASKMGR, true);
        for code in [29, 42, 1] {
            self.event(s, Input::Key(code, true));
        }
        self.start();
        assert_eq!(self.focus, Some(TASKMGR));
        assert!(self.windows[TASKMGR].pid > manager);
        for code in [1, 42, 29] {
            self.event(s, Input::Key(code, false));
        }
        self.check_instances(s);
        // At the minimum supported width, exercise the legacy page switcher.
        let mut tasks = Tasks::new(640, 480);
        for i in 0..CLIENTS {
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
        let original = self.windows[NOTES].pid;
        self.event(s, Input::Key(59, true));
        self.start();
        let other = self.focus.unwrap();
        assert_ne!(other, NOTES);
        assert!(self.windows[other].pid > original);
        let ticks = |i: usize| call(PROCESS_INFO, i as u64, 0).2;
        let before = ticks(other);
        let sleeping = ticks(NOTES);
        self.event(s, Input::Key(30, true));
        self.start();
        assert!(ticks(other) > before);
        assert_eq!(ticks(NOTES), sleeping);
        self.check_label(other, 12, 39, "a", INK, WHITE);
        assert_ne!(self.windows[NOTES].snapshot, self.windows[other].snapshot);
        // Stop only the second instance. The first survives with its original PID.
        self.hide(other, true);
        assert_eq!(call(PROCESS_INFO, NOTES as u64, 0).0, original);
        self.hide(TASKMGR, true);
        for code in [61, 60, 59, 61] {
            self.event(s, Input::Key(code, true));
        }
        self.start();
        assert_eq!(
            self.windows.iter().filter(|w| w.pid != 0).count(),
            CLIENTS - 1
        );
        self.event(s, Input::Key(59, true));
        assert!(self.error.is_some());
        self.event(s, Input::Key(62, true));
        self.start();
        assert_eq!(self.focus, Some(TASKMGR));
        assert!(self.windows.iter().all(|w| w.pid != 0));
        self.check_label(TASKMGR, 326, 53 + 16 * 10, "taskmgr", 0xe6ebf0, 0x161c26);
        self.draw(s);
    }
}
