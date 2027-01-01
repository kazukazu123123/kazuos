#![no_std]
#![no_main]
extern crate alloc;
use alloc::string::String;
use alloc::vec::Vec;
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::client::desktop_fd;
use kazuos_runtime::{call, dir_read, file_close, file_open, file_read, ipc_send};

// Read-only file manager over the file syscalls. The initramfs is
// the root and /dev is a virtual tree, so one listing covers both.
const BACK: Rect = Rect(8, 8, 64, 26);
const TOP: i32 = 62;
const ROW: i32 = 18;
const FOOTER: i32 = 58;
const FG: u32 = 0xe6ebf0;
const DIM: u32 = 0x96a5b4;
const COL_NAME: i32 = 12;
const COL_KIND: i32 = 300;
const COL_SIZE: i32 = 380;
const BAR_W: i32 = 10;
const MENU_W: i32 = 160;
const MENU_ROW: i32 = 22;
// A second click on the same row within this window opens it.
const DOUBLE_CLICK_NS: u64 = 500_000_000;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Open,
    Launch(usize),
    Info,
    Refresh,
    Back,
}
struct Menu {
    rect: Rect,
    items: Vec<(&'static str, Action)>,
    // Item the left press started on. It runs only when the
    // button is released over the same item; releasing elsewhere
    // cancels the press and leaves the menu open.
    pressed: Option<usize>,
}

struct Entry {
    name: String,
    kind: u64,
    size: u64,
}

#[derive(Default)]
struct Files {
    path: String,
    entries: Vec<Entry>,
    selected: Option<usize>,
    scroll: usize,
    back: Button,
    dragging: bool,
    // Button levels from the previous pointer event. Clicks fire
    // on the press edge only: POINTER repeats with the button held
    // for every mouse packet while dragging, and treating the
    // level as a click spammed directory entries open.
    held_left: bool,
    held_right: bool,
    last_click: Option<(usize, u64)>,
    menu: Option<Menu>,
    pointer: (i32, i32),
    status: String,
    preview: String,
    loaded: bool,
}

impl Files {
    fn load(&mut self) {
        if self.path.is_empty() {
            self.path = String::from("/");
        }
        self.entries.clear();
        self.selected = None;
        self.menu = None;
        self.last_click = None;
        self.scroll = 0;
        self.preview.clear();
        if self.path != "/" {
            self.entries.push(Entry {
                name: String::from(".."),
                kind: FILE_KIND_DIR,
                size: 0,
            });
        }
        match file_open(&self.path) {
            Ok(fd) => {
                let mut buf = [0u8; 128];
                loop {
                    match dir_read(fd, &mut buf) {
                        Ok(Some((len, kind, size))) => {
                            let name = core::str::from_utf8(&buf[..len]).unwrap_or("?").into();
                            self.entries.push(Entry { name, kind, size });
                        }
                        Ok(None) => break,
                        Err(error) => {
                            self.status = alloc::format!("Cannot list: {}", error_name(error));
                            break;
                        }
                    }
                }
                let _ = file_close(fd);
                if self.status.is_empty() || self.loaded {
                    self.status = alloc::format!("{} entries", self.entries.len());
                }
            }
            Err(error) => {
                self.status = alloc::format!("Cannot open {}: {}", self.path, error_name(error));
            }
        }
        // Directories first, then files, each by name. The parent
        // entry stays at the top.
        let skip = usize::from(self.path != "/");
        self.entries[skip..].sort_by(|a, b| {
            (b.kind == FILE_KIND_DIR)
                .cmp(&(a.kind == FILE_KIND_DIR))
                .then_with(|| a.name.cmp(&b.name))
        });
        self.loaded = true;
    }
    fn join(&self, name: &str) -> String {
        if self.path == "/" {
            alloc::format!("/{name}")
        } else {
            alloc::format!("{}/{name}", self.path)
        }
    }
    fn parent(&mut self) {
        if let Some(at) = self.path.rfind('/') {
            self.path.truncate(if at == 0 { 1 } else { at });
            self.status.clear();
            self.load();
        }
    }
    // The launchable app index for an entry, when it is one of
    // the fixed catalog binaries in /bin. Other files, including
    // /bin/init.kxe, /bin/desktop.kxe and every .kdm driver in
    // /drv, cannot be launched from here.
    fn launchable(&self, entry: &Entry) -> Option<usize> {
        if self.path != "/bin" || entry.kind != FILE_KIND_FILE {
            return None;
        }
        let name = entry.name.strip_suffix(".kxe")?;
        APPS.iter().position(|app| *app == name)
    }
    fn launch(&mut self, app: usize) {
        // The compositor is the launch authority and answers with
        // LAUNCH_RESULT; APP_LAUNCH itself stays desktop-only.
        let _ = ipc_send(desktop_fd(), LAUNCH_REQUEST | (app as u64) << 8);
        self.status = alloc::format!("Launching {}...", APPS[app]);
    }
    fn open_selected(&mut self) {
        let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) else {
            return;
        };
        if entry.name == ".." {
            self.parent();
        } else if entry.kind == FILE_KIND_DIR {
            let name = entry.name.clone();
            self.path = self.join(&name);
            self.status.clear();
            self.load();
        } else if let Some(app) = self.launchable(entry) {
            self.launch(app);
        } else {
            self.show_info();
        }
    }
    fn row_at(&self, c: &Canvas, x: i32, y: i32) -> Option<usize> {
        let bar = Self::bar(c);
        if !(8..bar.0 - 4).contains(&x) || !(TOP..c.h - FOOTER).contains(&y) {
            return None;
        }
        let row = self.scroll + ((y - TOP) / ROW) as usize;
        (row < self.entries.len()).then_some(row)
    }
    fn open_menu(&mut self, c: &Canvas, x: i32, y: i32) {
        let mut items: Vec<(&'static str, Action)> = Vec::new();
        if let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) {
            if entry.kind == FILE_KIND_DIR {
                items.push(("Open", Action::Open));
            } else if let Some(app) = self.launchable(entry) {
                items.push(("Launch", Action::Launch(app)));
            }
            items.push(("Info", Action::Info));
        }
        items.push(("Refresh", Action::Refresh));
        if self.path != "/" {
            items.push(("Back", Action::Back));
        }
        let height = MENU_ROW * items.len() as i32;
        let rect = Rect(
            x.clamp(0, (c.w - MENU_W).max(0)),
            y.clamp(0, (c.h - height).max(0)),
            MENU_W,
            height,
        );
        self.menu = Some(Menu {
            rect,
            items,
            pressed: None,
        });
    }
    fn run_action(&mut self, action: Action) {
        match action {
            Action::Open => self.open_selected(),
            Action::Launch(app) => self.launch(app),
            Action::Info => self.show_info(),
            Action::Refresh => {
                self.status.clear();
                self.load();
            }
            Action::Back => self.parent(),
        }
    }
    fn show_info(&mut self) {
        let Some(entry) = self.selected.and_then(|i| self.entries.get(i)) else {
            return;
        };
        let (name, kind, size) = (entry.name.clone(), entry.kind, entry.size);
        self.status = alloc::format!(
            "{}  {}  {}",
            self.join(&name),
            kind_name(kind),
            size_label(size).text()
        );
        self.preview.clear();
        if kind != FILE_KIND_FILE && kind != FILE_KIND_DEVICE {
            return;
        }
        // Preview the first bytes when they look like text, which
        // covers /dev/klog. Binary
        // files such as the ELFs in /bin only get the info line.
        let path = self.join(&name);
        if let Ok(fd) = file_open(&path) {
            let mut buf = [0u8; 512];
            if let Ok(n) = file_read(fd, &mut buf) {
                let bytes = &buf[..n];
                let printable = bytes
                    .iter()
                    .filter(|&&b| b == b'\n' || b == b'\t' || (32..127).contains(&b))
                    .count();
                if n > 0 && printable * 10 >= n * 9 {
                    self.preview = String::from_utf8_lossy(bytes).into_owned();
                }
            }
            let _ = file_close(fd);
        }
    }
    fn visible_rows(c: &Canvas) -> usize {
        ((c.h - FOOTER - TOP) / ROW).max(1) as usize
    }
    fn max_scroll(&self, c: &Canvas) -> usize {
        self.entries.len().saturating_sub(Self::visible_rows(c))
    }
    fn bar(c: &Canvas) -> Rect {
        Rect(c.w - 8 - BAR_W, TOP, BAR_W, c.h - FOOTER - TOP)
    }
    fn thumb(&self, c: &Canvas) -> Rect {
        let bar = Self::bar(c);
        let total = self.entries.len().max(1);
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
        let bar = Self::bar(c);
        let thumb = self.thumb(c);
        let span = (bar.3 - thumb.3).max(1);
        let at = (y - bar.1 - thumb.3 / 2).clamp(0, span);
        self.scroll = (at as usize * self.max_scroll(c)).div_ceil(span as usize);
        self.scroll = self.scroll.min(self.max_scroll(c));
    }
    fn ensure_visible(&mut self, c: &Canvas) {
        if let Some(i) = self.selected {
            let visible = Self::visible_rows(c);
            if i < self.scroll {
                self.scroll = i;
            } else if i >= self.scroll + visible {
                self.scroll = i + 1 - visible;
            }
        }
    }
    fn frame(&mut self, event: u64, c: &mut Canvas) {
        if !self.loaded {
            self.load();
        }
        match event & 255 {
            LAUNCH_RESULT => {
                let code = event >> 8;
                self.status = if code == 0 {
                    String::from("Launched")
                } else if code == OUT_OF_MEMORY {
                    String::from("Out of memory")
                } else {
                    String::from("Cannot start application")
                };
            }
            POINTER => {
                let (x, y, b) = coords(event);
                self.pointer = (x, y);
                // Press edges only. The held levels repeat on every
                // mouse packet during a drag, so acting on the
                // level turned one drag into a stream of clicks.
                let left = b & BUTTON_LEFT != 0;
                let right = b & BUTTON_RIGHT != 0;
                let press_left = left && !self.held_left;
                let release_left = !left && self.held_left;
                let press_right = right && !self.held_right;
                self.held_left = left;
                self.held_right = right;
                // Back is disabled at the root; the widget
                // then neither hovers nor fires.
                self.back.enabled = self.path != "/";
                if press_right {
                    // Right click selects the row under the cursor
                    // and opens the context menu there. On empty
                    // space the menu offers Refresh and Back.
                    if let Some(row) = self.row_at(c, x, y) {
                        self.selected = Some(row);
                        self.show_info();
                    }
                    self.open_menu(c, x, y);
                } else if press_left {
                    if self.menu.is_some() {
                        // Pressing a menu item only arms it and
                        // shows the pressed shade. It runs on
                        // release over the same item, below. A
                        // press anywhere else closes the menu.
                        let menu = self.menu.as_mut().unwrap();
                        if menu.rect.contains(x, y) {
                            let at = ((y - menu.rect.1) / MENU_ROW) as usize;
                            menu.pressed = (at < menu.items.len()).then_some(at);
                        } else {
                            self.menu = None;
                        }
                    } else if self.back.update(BACK, x, y, b) {
                        self.parent();
                    } else {
                        // Keep the Back button state in sync even
                        // when the press lands elsewhere.
                        self.back.update(BACK, x, y, b);
                        let bar = Self::bar(c);
                        if bar.contains(x, y) && self.max_scroll(c) > 0 {
                            self.dragging = true;
                            self.scroll_to(c, y);
                        } else if let Some(row) = self.row_at(c, x, y) {
                            self.selected = Some(row);
                            self.show_info();
                            // Double click opens: a directory is
                            // entered, a /bin catalog binary is
                            // launched. A single click only selects.
                            let now = call(MONOTONIC_NS, 0, 0).0;
                            let double = matches!(self.last_click,
                                Some((at, when)) if at == row
                                    && now.saturating_sub(when) <= DOUBLE_CLICK_NS);
                            self.last_click = Some((row, now));
                            if double {
                                self.last_click = None;
                                self.open_selected();
                            }
                        }
                    }
                } else {
                    if release_left
                        && let Some(menu) = self.menu.as_mut()
                        && let Some(at) = menu.pressed.take()
                    {
                        // Release over the armed item runs it.
                        // Release anywhere else cancels the press
                        // and leaves the menu open for another try.
                        let row = Rect(
                            menu.rect.0,
                            menu.rect.1 + at as i32 * MENU_ROW,
                            MENU_W,
                            MENU_ROW,
                        );
                        if row.contains(x, y) {
                            let action = menu.items[at].1;
                            self.menu = None;
                            self.run_action(action);
                        }
                    }
                    // Drag and release only feed the scrollbar and
                    // the Back button release check.
                    if self.dragging {
                        if left {
                            self.scroll_to(c, y);
                        } else {
                            self.dragging = false;
                        }
                    }
                    if self.back.update(BACK, x, y, b) {
                        self.parent();
                    }
                }
            }
            KEY if event & (1 << 24) != 0 => {
                // PS/2 set 1 codes with the E0 prefix in bit 8.
                let page = Self::visible_rows(c);
                match (event >> 8) & 0x1ff {
                    1 => self.menu = None,
                    0x148 => {
                        self.selected = Some(
                            self.selected
                                .map_or(0, |i| i.saturating_sub(1))
                                .min(self.entries.len().saturating_sub(1)),
                        )
                    }
                    0x150 => {
                        self.selected = Some(
                            self.selected
                                .map_or(0, |i| i + 1)
                                .min(self.entries.len().saturating_sub(1)),
                        )
                    }
                    0x149 => self.scroll = self.scroll.saturating_sub(page),
                    0x151 => self.scroll += page,
                    28 | 0x11c => {
                        self.menu = None;
                        self.open_selected();
                    }
                    14 | 0x14b if self.path != "/" => self.parent(),
                    _ => {}
                }
                if !self.entries.is_empty() {
                    self.ensure_visible(c);
                }
            }
            _ => {}
        }
        self.scroll = self.scroll.min(self.max_scroll(c));
        self.draw(c);
    }
    fn draw(&mut self, c: &mut Canvas) {
        c.fill(0x161c26);
        self.back.enabled = self.path != "/";
        self.back.draw(c, BACK, "Back");
        c.framed(Rect(80, 8, c.w - 88, 26), 0x465466, 0x10151f);
        c.text(88, 14, FG, &self.path);
        for (x, s) in [(COL_NAME, "Name"), (COL_KIND, "Kind"), (COL_SIZE, "Size")] {
            c.text(x, 44, FG, s);
        }
        let visible = Self::visible_rows(c);
        for (i, entry) in self
            .entries
            .iter()
            .skip(self.scroll)
            .take(visible)
            .enumerate()
        {
            let index = self.scroll + i;
            let y = TOP + i as i32 * ROW;
            if Some(index) == self.selected {
                c.rect(Rect(8, y, c.w - 16 - BAR_W - 4, ROW), 0x2d4b69);
            }
            let label = if entry.kind == FILE_KIND_DIR && entry.name != ".." {
                alloc::format!("{}/", entry.name)
            } else {
                entry.name.clone()
            };
            c.text(COL_NAME, y + 2, FG, &label);
            c.text(COL_KIND, y + 2, DIM, kind_name(entry.kind));
            if entry.kind == FILE_KIND_FILE {
                c.text(COL_SIZE, y + 2, DIM, size_label(entry.size).text());
            }
        }
        if self.entries.len() > visible {
            c.rect(Self::bar(c), 0x202938);
            c.framed(self.thumb(c), 0x465466, 0x2d4b69);
        }
        c.rect(Rect(8, c.h - FOOTER, c.w - 16, 1), 0x465466);
        c.text(12, c.h - FOOTER + 6, DIM, &self.status);
        // Two preview lines at most, so the footer never grows.
        for (i, line) in self.preview.lines().take(2).enumerate() {
            let shown: String = line
                .chars()
                .take(((c.w - 24) / ADVANCE).max(0) as usize)
                .collect();
            c.text(12, c.h - FOOTER + 24 + i as i32 * 16, FG, &shown);
        }
        if let Some(menu) = &self.menu {
            c.framed(menu.rect, 0x7d93ad, 0x202938);
            for (i, (label, _)) in menu.items.iter().enumerate() {
                let y = menu.rect.1 + i as i32 * MENU_ROW;
                let hover =
                    Rect(menu.rect.0, y, MENU_W, MENU_ROW).contains(self.pointer.0, self.pointer.1);
                // Pressed is darker than hover and the label
                // shifts a pixel, like a physical button going
                // down. Dragging off the armed item drops the
                // shade; dragging back restores it.
                let pressed = hover && self.held_left && menu.pressed == Some(i);
                if pressed || hover {
                    c.rect(
                        Rect(menu.rect.0 + 1, y + 1, MENU_W - 2, MENU_ROW - 2),
                        if pressed { 0x1d3550 } else { 0x2d4b69 },
                    );
                }
                let shift = i32::from(pressed);
                c.text(menu.rect.0 + 10 + shift, y + 4 + shift, FG, label);
            }
        }
    }
}

fn kind_name(kind: u64) -> &'static str {
    match kind {
        FILE_KIND_DIR => "dir",
        FILE_KIND_DEVICE => "device",
        _ => "file",
    }
}
fn size_label(size: u64) -> Label<24> {
    if size < 1024 {
        Label::format(format_args!("{size} B"))
    } else if size < 1024 * 1024 {
        Label::format(format_args!("{} KiB", size / 1024))
    } else {
        Label::format(format_args!("{} MiB", size / (1024 * 1024)))
    }
}
fn error_name(error: u64) -> &'static str {
    match error {
        NOT_FOUND => "not found",
        DENIED => "denied",
        IS_DIRECTORY => "is a directory",
        NOT_DIRECTORY => "not a directory",
        TOO_MANY_FILES => "too many open files",
        OUT_OF_MEMORY => "out of memory",
        _ => "error",
    }
}

#[unsafe(no_mangle)]
pub extern "sysv64" fn _start(_: u64) -> ! {
    let mut files = Files::default();
    kazuos_runtime::client::run(FILES, |event, c| {
        files.frame(event, c);
        true
    })
}
