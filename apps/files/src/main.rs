#![no_std]
#![no_main]
extern crate alloc;
use alloc::string::String;
use alloc::vec::Vec;
use kazuos_abi::*;
use kazuos_gui::*;
use kazuos_runtime::{dir_read, file_close, file_open, file_read};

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
        } else {
            self.show_info();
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
        if kind != FILE_KIND_FILE {
            return;
        }
        // Preview the first bytes when they look like text. Binary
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
            POINTER => {
                let (x, y, b) = coords(event);
                if self.back.update(BACK, x, y, b) && self.path != "/" {
                    self.parent();
                }
                let bar = Self::bar(c);
                if b & 1 != 0 && bar.contains(x, y) && self.max_scroll(c) > 0 {
                    self.dragging = true;
                }
                if self.dragging {
                    if b & 1 != 0 {
                        self.scroll_to(c, y);
                    } else {
                        self.dragging = false;
                    }
                } else if b & 1 != 0
                    && (8..bar.0 - 4).contains(&x)
                    && (TOP..c.h - FOOTER).contains(&y)
                {
                    let row = self.scroll + ((y - TOP) / ROW) as usize;
                    if row < self.entries.len() {
                        self.selected = Some(row);
                        // Clicking a directory enters it. Clicking a
                        // file only selects it and shows its info.
                        if self.entries[row].kind == FILE_KIND_DIR {
                            self.open_selected();
                        } else {
                            self.show_info();
                        }
                    }
                }
            }
            KEY if event & (1 << 24) != 0 => {
                // PS/2 set 1 codes with the E0 prefix in bit 8.
                let page = Self::visible_rows(c);
                match (event >> 8) & 0x1ff {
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
                    28 | 0x11c => self.open_selected(),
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
        if self.path == "/" {
            c.framed(BACK, 0x465466, 0x202938);
            c.text(BACK.0 + 8, BACK.1 + 6, DIM, "Back");
        } else {
            c.button(BACK, "Back", self.back.pressed);
        }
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
    kazuos_runtime::client::run(FILES, |event, c| files.frame(event, c))
}
