use crate::hal::serial;
use core::{
    fmt::{self, Write},
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed},
};
use font8x8::{BASIC_FONTS, UnicodeFonts};
use kazuos_boot_protocol::{Framebuffer, RGB};

static DISPLAY: AtomicPtr<Framebuffer> = AtomicPtr::new(ptr::null_mut());
static CURSOR: AtomicUsize = AtomicUsize::new(0);
static PHASE: AtomicUsize = AtomicUsize::new(0);
const STAGES: [&str; 11] = [
    "boot", "cpu", "frames", "paging", "heap", "platform", "threads", "sync", "process", "input",
    "idle",
];

pub fn phase(n: usize) {
    PHASE.store(n, Relaxed)
}
pub fn stage() -> &'static str {
    STAGES[PHASE.load(Relaxed)]
}

pub fn init(f: &'static Framebuffer) {
    DISPLAY.store(ptr::from_ref(f).cast_mut(), Relaxed);
    for y in 0..f.height {
        for x in 0..f.width {
            pixel(f, x, y, 0x101010)
        }
    }
}

fn pixel(f: &Framebuffer, x: u32, y: u32, color: u32) {
    let offset = y as usize * f.stride as usize + x as usize;
    // Boot validation bounds every visible pixel in the 32-bit GOP aperture.
    unsafe {
        (f.memory.start as *mut u32)
            .add(offset)
            .write_volatile(color)
    }
}

fn put(c: char) {
    if c == '\n' {
        serial::put(b'\r')
    }
    serial::put(if c.is_ascii() { c as u8 } else { b'?' });
    // Only static, immutable, validated descriptors are published here.
    let Some(f) = (unsafe { DISPLAY.load(Relaxed).as_ref() }) else {
        return;
    };
    let cols = (f.width / 8) as usize;
    let rows = (f.height / 16) as usize;
    if c == '\n' {
        CURSOR
            .try_update(Relaxed, Relaxed, |p| Some(((p / cols + 1) % rows) * cols))
            .unwrap();
        return;
    }
    let pos = CURSOR.fetch_add(1, Relaxed) % (cols * rows);
    let x = (pos % cols) as u32 * 8;
    let y = (pos / cols) as u32 * 16;
    glyph(f, x, y, c);
}

fn glyph(f: &Framebuffer, x: u32, y: u32, c: char) {
    let fg = if f.format == RGB { 0xffe595 } else { 0x95e5ff };
    for (dy, row) in BASIC_FONTS.get(c).unwrap_or([0; 8]).iter().enumerate() {
        for dx in 0..8 {
            let color = if row & (1 << dx) != 0 { fg } else { 0x101010 };
            pixel(f, x + dx, y + dy as u32 * 2, color);
            pixel(f, x + dx, y + dy as u32 * 2 + 1, color);
        }
    }
}
pub fn serial_line(s: &str) {
    for b in s.bytes().chain(*b"\r\n") {
        serial::put(b)
    }
}
struct Console;
impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            put(c)
        }
        Ok(())
    }
}
pub fn print(args: fmt::Arguments<'_>) {
    Console.write_fmt(args).expect("console formatting")
}

macro_rules! log {
    ($level:literal, $($arg:tt)*) => {
        crate::debug::print(format_args!("[{}] {}\n", $level, format_args!($($arg)*)))
    };
}
