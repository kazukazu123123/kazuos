use super::*;

impl Manager {
    fn id_of(&self, app: usize) -> usize {
        self.windows
            .iter()
            .find(|w| w.app == app)
            .map(|w| w.id)
            .unwrap()
    }
    // Launcher app button geometry, matching apps/launcher:
    // side margin 16, top 12, rows 32 apart, height 24.
    fn launcher_button(&self, i: usize) -> Rect {
        let r = self.bounds(self.launcher_id().unwrap());
        Rect(r.0 + BORDER + 16, r.1 + TITLE + 12 + 32 * i as i32, 200, 24)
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
        // Enumeration holds exactly idle, init, the RTC driver
        // and the desktop.
        let mut pids = [0; 5];
        for (index, slot) in pids.iter_mut().enumerate() {
            *slot = call(GET_PROCESS_INFO, index as u64, 0).0;
        }
        // The RTC driver may have been unloaded and reloaded
        // during the check, so its PID and position vary.
        assert_eq!(pids[4], NO_PROCESS);
        for pid in [IDLE_PID, INIT_PID, DESKTOP] {
            assert!(pids.contains(&pid), "missing pid {pid}");
        }
        // The RTC driver publishes /dev/rtc: an HH:MM:SS line on
        // read, seconds and date on ioctl, writes refused. The
        // desktop is not a driver image, so registering a node
        // of its own is denied.
        assert_eq!(
            call(KDM_REGISTER_DEVICE, "mine".as_ptr() as u64, 4).0,
            DENIED
        );
        // The driver registers /dev/rtc asynchronously after
        // KDM_LOAD; poll until the node appears.
        let deadline = crate::now() + 5_000_000_000;
        let rtc = loop {
            match os::file_open(DEV_RTC) {
                Ok(fd) => break fd,
                Err(NOT_FOUND) => {
                    assert!(crate::now() < deadline, "rtc driver did not register");
                    call(WAIT_EVENT, 1_000_000, 0);
                }
                Err(e) => panic!("open /dev/rtc: {e}"),
            }
        };
        assert_eq!(os::file_info(rtc).unwrap().0, FILE_KIND_DEVICE);
        let mut line = [0; 16];
        let count = os::file_read(rtc, &mut line).unwrap();
        assert_eq!(count, 9);
        assert_eq!(line[2], b':');
        assert_eq!(line[5], b':');
        assert_eq!(line[8], b'\n');
        let (seconds, date) = os::file_ioctl(rtc, RTC_IOCTL_TIME, 0).unwrap();
        assert!(seconds < 86_400, "rtc seconds {seconds}");
        assert!((2026..2100).contains(&(date >> 32)), "rtc date {date:#x}");
        assert_eq!(os::file_write(rtc, b"x"), Err(READ_ONLY));
        assert_eq!(os::file_close(rtc), Ok(()));
        // /dev/klog: kernel log only, per-fd offsets, tailing.
        // Two opens each read from the start independently, app
        // LOG_WRITE text never appears, and reading past the end
        // picks up kernel lines logged after the first drain.
        let drain = |fd: u64| {
            let mut text = alloc::vec::Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let count = os::file_read(fd, &mut buf).unwrap();
                if count == 0 {
                    break;
                }
                text.extend_from_slice(&buf[..count]);
            }
            text
        };
        let klog = os::file_open(DEV_KLOG).unwrap();
        assert_eq!(os::file_info(klog).unwrap().0, FILE_KIND_DEVICE);
        assert_eq!(os::file_write(klog, b"x"), Err(READ_ONLY));
        let first = drain(klog);
        assert!(
            first.windows(9).any(|w| w == b"cmdline: "),
            "klog has no cmdline line"
        );
        assert!(first.windows(7).any(|w| w == b"[INFO] "));
        let marker = "klog-marker-must-not-appear";
        assert_eq!(
            call(LOG_WRITE, marker.as_ptr() as u64, marker.len() as u64).0,
            0
        );
        assert!(drain(klog).is_empty(), "app LOG_WRITE leaked into klog");
        let second = os::file_open(DEV_KLOG).unwrap();
        let again = drain(second);
        assert!(again.starts_with(&first[..64.min(first.len())]));
        assert!(!again.windows(marker.len()).any(|w| w == marker.as_bytes()));
        assert_eq!(os::file_close(second), Ok(()));
        // A duplicate KDM_LOAD logs a kernel WARN; the
        // still-open fd tails it without reopening.
        assert_eq!(call(KDM_LOAD, 0, 0).0, ALREADY_RUNNING);
        let tail = drain(klog);
        assert!(
            tail.windows(19).any(|w| w == b"kdm load 0: already"),
            "klog tail missed new kernel line"
        );

        assert_eq!(os::file_close(klog), Ok(()));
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
            let at = (y + row) * win.shown.0 as usize + x;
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
        // The real QMP input opened the launcher process from
        // the taskbar Start button and launched Notes from it;
        // there is no built-in launcher panel anymore.
        let bar = s.h as i32 - 20;
        let launcher_id = self.id_of(LAUNCHER_APP);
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
        // Close is not instant: STOP went out and the window
        // stays visible during the grace period until the app
        // exits itself, which start() waits for.
        let win = self.win(notes_id).unwrap();
        assert!(win.visible && win.closing_deadline.is_some());
        self.start();
        assert!(self.win(notes_id).is_none());
        // The Start button toggles the launcher closed.
        self.click(s, 20, bar);
        self.start();
        assert!(self.win(launcher_id).is_none());
        self.verify_idle();
        // And opens it again as a fresh process.
        self.click(s, 20, bar);
        self.start();
        let launcher_id = self.id_of(LAUNCHER_APP);
        assert_eq!(self.focus, Some(launcher_id));
        self.check_label(launcher_id, 24, 17, "Notes", 0xe6ebf0, 0x2d4b69);
        // Start is a plain button outside the window list: the
        // focused launcher does not light it, pressing it only
        // arms it, and releasing off it cancels the toggle.
        assert!(!self.start_hover && !self.start_pressed);
        self.move_to(s, 20, bar, 1);
        assert!(self.armed_start && self.start_pressed);
        assert!(self.win(launcher_id).is_some());
        self.move_to(s, 400, bar, 1);
        assert!(!self.start_pressed);
        self.move_to(s, 400, bar, 0);
        assert!(!self.armed_start && self.win(launcher_id).is_some());
        // Hover alone must ask for a redraw: it only invalidates
        // the dirty region, and without the redraw request the
        // highlight never reaches the screen until something
        // else happens to repaint.
        self.draw(s);
        assert!(self.event(s, Input::Mouse((20 - s.x) as i16, (bar - s.y) as i16, 0)));
        assert!(self.start_hover);
        self.draw(s);
        assert!(self.event(s, Input::Mouse((400 - s.x) as i16, (bar - s.y) as i16, 0)));
        assert!(!self.start_hover);
        // Single-instance, like Task Manager.
        assert_eq!(
            call(APP_LAUNCH, self.next_id as u64, LAUNCHER_APP as u64).0,
            ALREADY_RUNNING
        );

        // Releasing on a different button must not open either application.
        let notes = self.launcher_button(NOTES);
        let calc = self.launcher_button(CALCULATOR);
        self.move_to(s, notes.0 + 8, notes.1 + 8, 1);
        self.start();
        self.move_to(s, calc.0 + 8, calc.1 + 8, 0);
        self.start();
        assert_eq!(self.windows.len(), 1);
        self.click(s, notes.0 + 8, notes.1 + 8);
        self.start();
        let notes_id = self.id_of(NOTES);
        assert_eq!(self.focus, Some(notes_id));
        let second = self.pid_of(notes_id);
        assert!(second > first);
        assert_eq!(call(APP_TERMINATE, notes_id as u64, first).0, NO_PROCESS);
        assert_eq!(self.info_of(second).0, second);
        // Toggle the launcher closed and open again; the new
        // instance is the one that launches Calculator below.
        self.click(s, 20, bar);
        self.start();
        assert!(self.win(launcher_id).is_none());
        self.click(s, 20, bar);
        self.start();
        let launcher_id = self.id_of(LAUNCHER_APP);
        assert_eq!(self.focus, Some(launcher_id));
        let calc = self.launcher_button(CALCULATOR);
        self.click(s, calc.0 + 8, calc.1 + 8);
        self.start();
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
        // A captured drag outside the client area reports true
        // outside coordinates, not clamped edge coordinates, so
        // buttons un-press and an outside release does not fire.
        let client = self.win(calc_id).unwrap().client_rect(self.bounds(calc_id));
        self.move_to(s, client.0 + 20, client.1 + 16, 1);
        self.move_to(s, s.w as i32 - 1, s.h as i32 - 1, 1);
        let win = self.win(calc_id).unwrap();
        let last = win.queue[(win.head + win.len - 1) % QUEUE];
        let (px, py, pb) = coords(last);
        assert!(px >= win.size.0 && py >= win.size.1 && pb & 1 != 0);
        self.move_to(s, s.w as i32 - 1, s.h as i32 - 1, 0);
        assert_eq!(self.capture, None);
        let win = self.win(calc_id).unwrap();
        let last = win.queue[(win.head + win.len - 1) % QUEUE];
        let (px, py, pb) = coords(last);
        assert!(px >= win.size.0 && py >= win.size.1 && pb & 1 == 0);

        // Stable taskbar order: Start, Notes, Launcher, then
        // Calculator (the launcher was toggled closed and
        // reopened after Notes). Buttons are 136 px apart
        // starting at x=6, so centers sit at 73/209/345/481;
        // the exact window IDs do not matter.
        self.click(s, 481, bar);
        assert!(!self.visible(calc_id) && self.pid_of(calc_id) != 0);
        self.click(s, 481, bar);
        assert_eq!(self.focus, Some(calc_id));
        // Titlebar buttons: maximize fills the screen above the
        // taskbar, clicking again restores the previous bounds,
        // and minimize hides to the taskbar.
        let before = self.bounds(calc_id);
        let max_btn = shell::button_rect(before, WND_BTN_ALL, WND_BTN_MAX).unwrap();
        self.click(s, max_btn.0 + 5, max_btn.1 + 5);
        self.start();
        assert_eq!(
            self.bounds(calc_id),
            Rect(0, 0, s.w as i32, s.h as i32 - TASKBAR)
        );
        // Maximized is frameless: the client area runs to the
        // screen edges under the titlebar, and the edges offer
        // no resize cursor or drag.
        assert_eq!(
            self.win(calc_id).unwrap().size,
            (s.w as i32, s.h as i32 - TASKBAR - TITLE)
        );
        self.move_to(s, 1, TITLE + 50, 0);
        assert!(s.cursor == Cursor::Normal);
        self.move_to(s, 1, TITLE + 50, 1);
        assert!(self.drag.is_none());
        self.move_to(s, 1, TITLE + 50, 0);
        let max_btn = shell::button_rect(self.bounds(calc_id), WND_BTN_ALL, WND_BTN_MAX).unwrap();
        self.click(s, max_btn.0 + 5, max_btn.1 + 5);
        self.start();
        assert_eq!(self.bounds(calc_id), before);
        // Titlebar double click maximizes, and again restores.
        self.click(s, before.0 + 60, before.1 + 14);
        self.click(s, before.0 + 60, before.1 + 14);
        self.start();
        assert_eq!(
            self.bounds(calc_id),
            Rect(0, 0, s.w as i32, s.h as i32 - TASKBAR)
        );
        self.click(s, 60, 14);
        self.click(s, 60, 14);
        self.start();
        assert_eq!(self.bounds(calc_id), before);
        // Move drags start only on the titlebar: pressing the
        // bottom border of a non-resizable window starts no
        // drag and moving does not shift the window, while a
        // titlebar press drags it and back.
        self.win_mut(calc_id).unwrap().style.resizable = false;
        self.move_to(s, before.0 + 60, before.1 + before.3 - 2, 1);
        assert!(self.drag.is_none());
        self.move_to(s, before.0 + 80, before.1 + before.3 + 8, 1);
        self.move_to(s, before.0 + 80, before.1 + before.3 + 8, 0);
        assert_eq!(self.bounds(calc_id), before);
        self.win_mut(calc_id).unwrap().style.resizable = true;
        self.move_to(s, before.0 + 60, before.1 + 14, 1);
        assert!(matches!(self.drag, Some(Drag::Move(id, ..)) if id == calc_id));
        self.move_to(s, before.0 + 80, before.1 + 24, 1);
        self.move_to(s, before.0 + 80, before.1 + 24, 0);
        assert_eq!(
            self.bounds(calc_id),
            Rect(before.0 + 20, before.1 + 10, before.2, before.3)
        );
        self.move_to(s, before.0 + 80, before.1 + 24, 1);
        self.move_to(s, before.0 + 60, before.1 + 14, 1);
        self.move_to(s, before.0 + 60, before.1 + 14, 0);
        assert_eq!(self.bounds(calc_id), before);
        // Titlebar right-click menu: Minimize is item 1.
        self.move_to(s, before.0 + 60, before.1 + 14, BUTTON_RIGHT);
        self.move_to(s, before.0 + 60, before.1 + 14, 0);
        let menu = self.menu.expect("titlebar menu open");
        assert_eq!(menu.id, calc_id);
        self.click(
            s,
            menu.x + 20,
            menu.y + 1 + shell::MENU_ITEM_H + shell::MENU_ITEM_H / 2,
        );
        assert!(self.menu.is_none() && !self.visible(calc_id));
        self.click(s, 481, bar);
        assert_eq!(self.focus, Some(calc_id));
        let min_btn = shell::button_rect(before, WND_BTN_ALL, WND_BTN_MIN).unwrap();
        self.click(s, min_btn.0 + 5, min_btn.1 + 5);
        assert!(!self.visible(calc_id) && self.pid_of(calc_id) != 0);
        self.click(s, 481, bar);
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
        assert_eq!(self.focus, Some(launcher_id));
        self.draw(s);
        let r = self.bounds(launcher_id);
        assert_eq!(s.pixels[r.1 as usize * s.w + r.0 as usize], ACCENT | OPAQUE);
        self.event(s, Input::Key(56, false));
        let task = self.launcher_button(TASKMGR);
        self.click(s, task.0 + 6, task.1 + 6);
        self.start();
        // A plain PAINT, such as the launch or a resize PAINT, only
        // redraws existing Task Manager data. Only the flagged
        // timer PAINT refreshes it, so drive one tick explicitly.
        assert!(!paint_is_timer(paint(560, 400)));
        assert!(paint_is_timer(timer_paint(560, 400)));
        self.tick();
        self.start();
        let taskmgr_id = self.id_of(TASKMGR);
        assert_eq!(self.focus, Some(taskmgr_id));
        let manager = self.pid_of(taskmgr_id);
        for w in &self.windows {
            let (pid, data, ticks) = self.info_of(w.pid);
            let (bytes, image) = unpack_process(data);
            assert_eq!((pid, image), (w.pid, w.app));
            let (sw, sh) = SIZES[w.app];
            assert!(
                pid > DESKTOP && bytes > surface_pages(sw as u64, sh as u64) * 4096 && ticks > 0
            );
        }
        for (row, name) in [
            (0, "idle"),
            (1, "init"),
            (2, "rtc"),
            (3, "desktop"),
            (7, "paint"),
        ] {
            // Image column x matches COL_IMAGE in the task manager.
            self.check_label(taskmgr_id, 320, 53 + 16 * row, name, 0xe6ebf0, 0x161c26);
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
        // Protected rows (idle, init, rtc, desktop) must be harmless.
        for row in [0, 1, 2, 3] {
            self.click(s, x + 80, y + 60 + 16 * row);
            self.click(s, x + 460, y + 20);
            self.start();
            assert_eq!(self.info_of(manager).0, manager);
            assert_eq!(self.info_of(DESKTOP).0, DESKTOP);
        }
        // Task Manager is not protected: ending its own row closes
        // it through the same STOP and reclaim path, and the
        // singleton can be reacquired by relaunching.
        self.click(s, x + 80, y + 60 + 16 * 8);
        self.click(s, x + 460, y + 20);
        self.start();
        assert!(self.win(taskmgr_id).is_none());
        assert_eq!(
            os::ipc_open(&alloc::format!("win-{manager}")),
            Err(NOT_FOUND)
        );
        self.event(s, Input::Key(62, true));
        self.start();
        self.tick();
        self.start();
        let taskmgr_id = self.id_of(TASKMGR);
        assert_eq!(self.focus, Some(taskmgr_id));
        assert!(self.pid_of(taskmgr_id) > manager);
        let manager = self.pid_of(taskmgr_id);
        let Rect(x, y, _, _) = self.bounds(taskmgr_id);
        let (x, y) = (x + BORDER, y + TITLE);
        let paint = self.pid_of(paint_id);
        self.click(s, x + 80, y + 172);
        self.click(s, x + 460, y + 20);
        self.start();
        assert!(self.win(paint_id).is_none());
        assert_eq!(os::ipc_open(&alloc::format!("win-{paint}")), Err(NOT_FOUND));
        assert_eq!(self.focus, Some(taskmgr_id));
        // The close PAINT did not refresh the list. The next timer
        // tick drops the ended process from the rows.
        self.tick();
        self.start();
        self.check_label(taskmgr_id, 320, 165, "taskmgr", 0xe6ebf0, 0x161c26);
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
            // The frame paints only its border strips and the
            // titlebar, never the client area: a transparent
            // surface pixel shows what is below the window, not
            // a frame background color.
            {
                let mut pixels = alloc::vec![0x0011_2233; 64 * 64];
                let mut canvas = Canvas::new(&mut pixels, 64, 64);
                shell::frame(
                    &mut canvas,
                    Rect(0, 0, 64, 64),
                    true,
                    "T",
                    true,
                    WND_BTN_ALL,
                    None,
                    None,
                    false,
                    false,
                );
                assert_eq!(pixels[40 * 64 + 32], 0x0011_2233);
                assert_ne!(pixels[40 * 64 + 1], 0x0011_2233);
                assert_ne!(pixels[62 * 64 + 32], 0x0011_2233);
            }
            // Window styles: borderless has no insets, edge hit testing
            // picks resize cursors, and resizing changes the client
            // size with a plain min/max clamp.
            {
                assert_eq!(edge_at(Rect(100, 100, 200, 100), 102, 150), EDGE_L);
                assert_eq!(edge_at(Rect(100, 100, 200, 100), 298, 198), EDGE_R | EDGE_B);
                assert!(cursor_for(EDGE_L) == Cursor::Horizontal);
                assert!(cursor_for(EDGE_T) == Cursor::Vertical);
                assert!(cursor_for(EDGE_L | EDGE_T) == Cursor::DiagonalNwSe);
                assert!(cursor_for(EDGE_R | EDGE_T) == Cursor::DiagonalNeSw);
                // Plain per-dimension min/max: each dimension
                // clamps on its own, so widening at the limit
                // keeps the height and heightening keeps the
                // width. The kernel grows the surface to fit.
                assert_eq!(clamp_client_size((2000, 300), (1280, 760)), (1280, 300));
                assert_eq!(clamp_client_size((400, 2000), (1280, 760)), (400, 760));
                assert_eq!(clamp_client_size((2000, 2000), (1280, 760)), (1280, 760));
                assert_eq!(clamp_client_size((10, 10), (1280, 760)), (MIN_W, MIN_H));
                assert_eq!(clamp_client_size((464, 304), (1280, 760)), (464, 304));
                // Snapshot preparation reports failure instead of
                // aborting, and leaves the buffer untouched, so a
                // resize that cannot allocate keeps the old size.
                let mut buf = alloc::vec![1, 2, 3];
                assert!(!prepare_snapshot(&mut buf, usize::MAX / 4));
                assert_eq!(buf, [1, 2, 3]);
                assert!(prepare_snapshot(&mut buf, 5));
                assert_eq!(buf.len(), 5);
                for dw in (-200..1600).step_by(37) {
                    for dh in (-200..1200).step_by(41) {
                        assert_eq!(
                            clamp_client_size((dw, dh), (1280, 760)),
                            (dw.clamp(MIN_W, 1280), dh.clamp(MIN_H, 760))
                        );
                    }
                }
                // Button flags pack from the right: without
                // CLOSE, MIN and MAX shift right and no close
                // button is hit-testable.
                let r = Rect(100, 100, 400, 300);
                assert_eq!(
                    shell::button_at(r, WND_BTN_MIN | WND_BTN_MAX, 478, 110),
                    Some(WND_BTN_MAX)
                );
                assert_eq!(shell::button_rect(r, WND_BTN_MIN, WND_BTN_CLOSE), None);
                assert_eq!(
                    shell::button_at(r, WND_BTN_ALL, 478, 110),
                    Some(WND_BTN_CLOSE)
                );
                let win = self.win_mut(paint_id).unwrap();
                win.style = Style {
                    borderless: true,
                    titlebar: false,
                    movable: false,
                    resizable: false,
                    buttons: WND_BTN_ALL,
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
                // Dragging far past the maximum from the right
                // edge clamps the width to the maximum and keeps
                // the height exactly.
                let max_w = s.w as i32;
                let max_h = s.h as i32 - TASKBAR;
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, start, 5000, 0, s);
                let wide = self.win(paint_id).unwrap().size;
                assert_eq!(wide, (max_w, size.1));
                let wide_bounds = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, wide_bounds, size.0 - wide.0, 0, s);
                assert_eq!(self.win(paint_id).unwrap().size, size);
                // From the left edge the right side stays anchored.
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_L, start, -5000, 0, s);
                let grown = self.bounds(paint_id);
                assert_eq!(grown.0 + grown.2, start.0 + start.2);
                assert_eq!(self.win(paint_id).unwrap().size, (max_w, size.1));
                self.resize(paint_id, EDGE_L, grown, start.0 - grown.0, 0, s);
                assert_eq!(self.bounds(paint_id), start);
                // A corner drag reaches the full maximum size. The
                // kernel grows the surface to back it, which the
                // grant byte count reports, and the client then
                // commits a frame at that size.
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R | EDGE_B, start, 5000, 5000, s);
                assert_eq!(self.win(paint_id).unwrap().size, (max_w, max_h));
                let (status, _, packed) = call(SURFACE_INFO, paint_id as u64, 0);
                assert_eq!(status, 0);
                assert!(packed >> 1 >= (max_w * max_h) as u64 * 4);
                self.start();
                let big = self.bounds(paint_id);
                self.resize(
                    paint_id,
                    EDGE_R | EDGE_B,
                    big,
                    size.0 - max_w,
                    size.1 - max_h,
                    s,
                );
                assert_eq!(self.win(paint_id).unwrap().size, size);
                self.win_mut(paint_id).unwrap().enqueue_paint();
                self.start();
                assert_eq!(self.win(paint_id).unwrap().shown, size);
                // A frame drawn before a resize commits at its own
                // size. Dispatch a paint, resize before the reply
                // is processed, and the displayed frame must stay
                // at the old size until the new size commits.
                {
                    let win = self.win_mut(paint_id).unwrap();
                    win.enqueue_paint();
                    win.dispatch();
                    assert!(win.busy && win.client_size == size);
                }
                let start = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, start, 40, 0, s);
                let win = self.win(paint_id).unwrap();
                assert_eq!(win.size, (size.0 + 40, size.1));
                assert_eq!(win.shown, size);
                assert_eq!(win.snapshot.len(), (size.0 * size.1) as usize);
                self.start();
                let win = self.win(paint_id).unwrap();
                assert_eq!(win.shown, (size.0 + 40, size.1));
                assert_eq!(win.snapshot.len(), ((size.0 + 40) * size.1) as usize);
                let grown = self.bounds(paint_id);
                self.resize(paint_id, EDGE_R, grown, -40, 0, s);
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
        // Files opens from the launcher process, not F5. It lists the
        // root, enters /bin on a double click, launches a catalog
        // binary from the right-click menu, and returns with the
        // Back button. Row geometry matches apps/files: list top
        // 62, row height 18, name column 12.
        self.event(s, Input::Key(63, true));
        self.start();
        assert!(self.windows.iter().all(|w| w.app != FILES));
        self.event(s, Input::Key(0x15b, true));
        self.start();
        assert_eq!(self.focus, self.launcher_id());
        let files_button = self.launcher_button(FILES);
        self.click(s, files_button.0 + 6, files_button.1 + 6);
        self.start();
        let files_id = self.id_of(FILES);
        assert_eq!(self.focus, Some(files_id));
        self.check_label(files_id, 12, 64, "bin/", 0xe6ebf0, 0x161c26);
        let Rect(x, y, _, _) = self.bounds(files_id);
        let (x, y) = (x + BORDER, y + TITLE);
        // Holding the button and dragging across rows is one
        // press, not a stream of clicks: the directory must not
        // open and the selection must stay on the pressed row.
        self.move_to(s, x + 40, y + 71, 1);
        self.move_to(s, x + 40, y + 89, 1);
        self.move_to(s, x + 40, y + 107, 1);
        self.move_to(s, x + 40, y + 71, 1);
        self.move_to(s, x + 40, y + 71, 0);
        self.start();
        self.check_label(files_id, 12, 64, "bin/", 0xe6ebf0, 0x2d4b69);
        self.check_label(files_id, 12, 82, "dev/", 0xe6ebf0, 0x161c26);
        // A single click only selects. The second click of a
        // double click enters the directory.
        self.click(s, x + 40, y + 89);
        self.start();
        self.check_label(files_id, 12, 64, "bin/", 0xe6ebf0, 0x161c26);
        self.check_label(files_id, 12, 82, "dev/", 0xe6ebf0, 0x2d4b69);
        self.click(s, x + 40, y + 71);
        self.click(s, x + 40, y + 71);
        self.start();
        self.check_label(files_id, 12, 118, "files.kxe", 0xe6ebf0, 0x161c26);
        // Right click on /bin/calculator.kxe opens the context menu
        // with Launch first; choosing it launches exactly one
        // new Calculator through the compositor.
        let calculators = self.windows.iter().filter(|w| w.app == CALCULATOR).count();
        self.move_to(s, x + 40, y + 89, 2);
        self.move_to(s, x + 40, y + 89, 0);
        self.start();
        self.check_label(files_id, 50, 93, "Launch", 0xe6ebf0, 0x2d4b69);
        // Hover follows the mouse with no buttons held: moving
        // to Info highlights it and un-highlights Launch. The
        // compositor must deliver hover pointer events for this.
        self.move_to(s, x + 60, y + 120, 0);
        self.start();
        self.check_label(files_id, 50, 93, "Launch", 0xe6ebf0, 0x202938);
        self.check_label(files_id, 50, 115, "Info", 0xe6ebf0, 0x2d4b69);
        // Pressing Launch shows the pressed shade and does not
        // run it yet. Dragging off and releasing cancels the
        // press, launches nothing, and leaves the menu open.
        self.move_to(s, x + 60, y + 100, 1);
        self.start();
        self.check_label(files_id, 51, 94, "Launch", 0xe6ebf0, 0x1d3550);
        assert_eq!(
            self.windows.iter().filter(|w| w.app == CALCULATOR).count(),
            calculators
        );
        self.move_to(s, x + 60, y + 190, 1);
        self.move_to(s, x + 60, y + 190, 0);
        self.start();
        assert_eq!(
            self.windows.iter().filter(|w| w.app == CALCULATOR).count(),
            calculators
        );
        self.check_label(files_id, 50, 93, "Launch", 0xe6ebf0, 0x202938);
        // A plain click (press and release on the item) runs it.
        self.click(s, x + 60, y + 100);
        self.start();
        assert_eq!(
            self.windows.iter().filter(|w| w.app == CALCULATOR).count(),
            calculators + 1
        );
        let launched = self.focus.unwrap();
        assert_eq!(self.win(launched).unwrap().app, CALCULATOR);
        self.hide(launched, true);
        self.raise(files_id);
        self.start();
        self.click(s, x + 40, y + 21);
        self.start();
        self.check_label(files_id, 12, 64, "bin/", 0xe6ebf0, 0x161c26);
        self.hide(files_id, true);
        // Kernel Log Viewer opens from the launcher and shows
        // the follow toggle over the tailed /dev/klog text.
        self.raise(self.launcher_id().unwrap());
        self.start();
        let klog_button = self.launcher_button(KLOGVIEWER);
        self.click(s, klog_button.0 + 6, klog_button.1 + 6);
        self.start();
        let klog_id = self.id_of(KLOGVIEWER);
        assert_eq!(self.focus, Some(klog_id));
        self.check_label(klog_id, 16, 13, "Follow: On", 0xe6ebf0, 0x2d4b69);
        self.hide(klog_id, true);
        // Force close: a closing window whose grace deadline
        // passes is terminated and reclaimed even though the
        // window stayed visible for the whole period. Expiring
        // the deadline directly stands in for an app that never
        // answers STOP.
        self.event(s, Input::Key(60, true));
        self.start();
        let stuck_id = self.focus.unwrap();
        let stuck_pid = self.pid_of(stuck_id);
        self.request_close(stuck_id);
        let win = self.win(stuck_id).unwrap();
        assert!(win.visible && win.closing_deadline.is_some());
        self.win_mut(stuck_id).unwrap().closing_deadline = Some(0);
        self.replies();
        assert!(self.win(stuck_id).is_none());
        assert_eq!(self.info_of(stuck_pid).0, NO_PROCESS);
        // Driver load/unload: APP_LAUNCH cannot start a driver,
        // KDM_UNLOAD removes /dev/rtc, KDM_LOAD brings it back
        // under a fresh PID, and a second load is refused.
        assert_eq!(
            call(APP_LAUNCH, self.next_id as u64, RTC_IMAGE as u64).0,
            INVALID
        );
        assert_eq!(os::kdm_load(0), Err(ALREADY_RUNNING));
        assert_eq!(os::kdm_unload(99), Err(INVALID));
        assert_eq!(os::kdm_unload(0), Ok(()));
        assert_eq!(os::file_open(DEV_RTC), Err(NOT_FOUND));
        let driver_pid = os::kdm_load(0).unwrap();
        assert!(driver_pid > DESKTOP);
        // The driver registers /dev/rtc asynchronously; poll
        // until the node appears instead of assuming it is up.
        let deadline = crate::now() + 5_000_000_000;
        let rtc = loop {
            match os::file_open(DEV_RTC) {
                Ok(fd) => break fd,
                Err(NOT_FOUND) => {
                    assert!(crate::now() < deadline, "rtc driver did not register");
                    call(WAIT_EVENT, 1_000_000, 0);
                }
                Err(e) => panic!("open /dev/rtc: {e}"),
            }
        };
        let mut line = [0; 16];
        assert_eq!(os::file_read(rtc, &mut line), Ok(9));
        assert_eq!(os::file_close(rtc), Ok(()));
        self.check_instances(s);
        // At the minimum supported width, exercise the legacy page switcher
        // with more entries than fit on one page.
        let mut tasks = Tasks::new(640, 480);
        for i in 0..12 {
            tasks.open(i)
        }
        // The first slot is always Start; two task buttons fit
        // beside it at this width and the rest page.
        tasks.reveal(2);
        assert_eq!(tasks.click(20, 460), Some(START));
        assert_eq!(tasks.click(209, 460), Some(2));
        tasks.click(528, 450);
        assert_eq!(tasks.click(209, 460), Some(0));
        tasks.click(528, 470);
        assert_eq!(tasks.click(209, 460), Some(2));
        tasks.click(528, 470);
        assert_eq!(tasks.click(209, 460), Some(4));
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
        // Memory exhaustion has its own code, distinct from the
        // transient AGAIN the queues return. The launcher shows
        // it as Out of memory from LAUNCH_RESULT.
        assert_ne!(OUT_OF_MEMORY, AGAIN);
        // Open well past the old seven-client limit, the 33-window
        // desktop heap limit, and the 192 surface-slot layout limit:
        // two hundred client windows plus the task manager must all
        // coexist, bounded only by physical memory.
        while self.windows.len() < 200 {
            self.event(s, Input::Key(60, true));
            self.start();
            assert_eq!(self.win(self.focus.unwrap()).unwrap().app, CALCULATOR);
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
