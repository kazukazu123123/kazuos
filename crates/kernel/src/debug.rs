use crate::{arch::interrupts, hal::serial};
use core::{
    fmt::{self, Write},
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering::Relaxed},
};
use font8x8::{BASIC_FONTS, UnicodeFonts};
use kazuos_boot_protocol::{Framebuffer, RGB};

static DISPLAY: AtomicPtr<Framebuffer> = AtomicPtr::new(ptr::null_mut());
static CURSOR: AtomicUsize = AtomicUsize::new(0);
static PHASE: AtomicUsize = AtomicUsize::new(0);
// While the desktop session owns the framebuffer, kernel logs go to
// serial only. Drawing them on the GOP would flash log text over the
// session whenever a log line is emitted, for example on window launch.
static SESSION: AtomicBool = AtomicBool::new(false);
// Kernel log ring buffer behind /dev/klog. Only kernel log!
// lines and serial_line markers land here; app LOG_WRITE text
// is serial-only and never enters the ring. total counts every
// byte ever written, so a reader offset stays meaningful after
// the ring wraps: bytes older than total - KLOG_CAP are gone.
pub const KLOG_CAP: usize = 32 * 1024;
struct Klog {
    buf: [u8; KLOG_CAP],
    total: u64,
}
static KLOG: crate::bsp::Cell<Klog> = crate::bsp::Cell::new(Klog {
    buf: [0; KLOG_CAP],
    total: 0,
});
fn klog_push(byte: u8) {
    KLOG.with(|k| {
        k.buf[(k.total % KLOG_CAP as u64) as usize] = byte;
        k.total += 1;
    });
}
// Oldest readable offset, for a fresh /dev/klog open.
pub fn klog_start() -> u64 {
    KLOG.with(|k| k.total.saturating_sub(KLOG_CAP as u64))
}
pub fn klog_len() -> u64 {
    KLOG.with(|k| k.total.min(KLOG_CAP as u64))
}
// Copy ring bytes from offset into out, advancing offset past
// what was copied. An offset that fell behind the ring jumps
// to the oldest byte still held. Returns the byte count; 0
// means caught up, and a later call picks up newer lines.
pub fn klog_read(offset: &mut u64, out: &mut [u8]) -> usize {
    KLOG.with(|k| {
        let oldest = k.total.saturating_sub(KLOG_CAP as u64);
        if *offset < oldest {
            *offset = oldest;
        }
        if *offset > k.total {
            *offset = k.total;
        }
        let count = ((k.total - *offset) as usize).min(out.len());
        for (i, slot) in out[..count].iter_mut().enumerate() {
            *slot = k.buf[((*offset + i as u64) % KLOG_CAP as u64) as usize];
        }
        *offset += count as u64;
        count
    })
}
const STAGES: [&str; 11] = [
    "boot", "cpu", "frames", "paging", "heap", "platform", "threads", "sync", "process", "input",
    "idle",
];

pub fn set_session(active: bool) {
    SESSION.store(active, Relaxed);
}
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
    let byte = if c.is_ascii() { c as u8 } else { b'?' };
    serial::put(byte);
    klog_push(byte);
    if SESSION.load(Relaxed) {
        return;
    }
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
    glyph_color(f, x, y, c, fg, 0x101010)
}
fn glyph_color(f: &Framebuffer, x: u32, y: u32, c: char, fg: u32, bg: u32) {
    for (dy, row) in BASIC_FONTS.get(c).unwrap_or([0; 8]).iter().enumerate() {
        for dx in 0..8 {
            let color = if row & (1 << dx) != 0 { fg } else { bg };
            pixel(f, x + dx, y + dy as u32 * 2, color);
            pixel(f, x + dx, y + dy as u32 * 2 + 1, color);
        }
    }
}
struct Screen {
    f: &'static Framebuffer,
    x: u32,
    y: u32,
    fg: u32,
    bg: u32,
}
impl Screen {
    fn put(&mut self, c: char) {
        if c == '\n' || self.x + 8 > self.f.width.saturating_sub(32) {
            self.x = 32;
            self.y += 20;
            if c == '\n' {
                return;
            }
        }
        if self.y + 16 <= self.f.height {
            glyph_color(self.f, self.x, self.y, c, self.fg, self.bg);
        }
        self.x += 8;
    }
}
impl Write for Screen {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            self.put(if c.is_ascii() { c } else { '?' })
        }
        Ok(())
    }
}
// Dedicated panic screen. The desktop may own the visible framebuffer, so
// clear it first instead of overlaying error text on the session. Before
// debug::init publishes a framebuffer there is nothing to draw on, and the
// serial log remains the only output.
pub fn panic_screen(stage: &str, info: &core::panic::PanicInfo, rip: u64, rsp: u64, flags: u64) {
    let Some(f) = (unsafe { DISPLAY.load(Relaxed).as_ref() }) else {
        return;
    };
    let bg = if f.format == RGB { 0xaa0000 } else { 0x0000aa };
    for y in 0..f.height {
        for x in 0..f.width {
            pixel(f, x, y, bg)
        }
    }
    let mut screen = Screen {
        f,
        x: 32,
        y: 32,
        fg: 0xffffff,
        bg,
    };
    let _ = writeln!(screen, "KazuOS PANIC\n");
    let _ = writeln!(screen, "panic during {stage}: {info}\n");
    let _ = writeln!(
        screen,
        "diagnostic RIP={rip:#x} RSP={rsp:#x} RFLAGS={flags:#x}"
    );
    CURSOR.store(0, Relaxed);
}
pub fn serial_line(s: &str) {
    // One whole line at a time: without this, timer preemption
    // lets another thread log in the middle of a line and the
    // two lines interleave byte by byte in serial and klog.
    interrupts::without_interrupts(|| {
        for b in s.bytes() {
            serial::put(b);
            klog_push(b);
        }
        serial::put(b'\r');
        serial::put(b'\n');
        klog_push(b'\n');
    });
}
// App LOG_WRITE output: serial only, never the klog ring and
// never the GOP, so app text cannot masquerade as kernel log.
struct SerialOnly;
impl Write for SerialOnly {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for c in s.chars() {
            if c == '\n' {
                serial::put(b'\r')
            }
            serial::put(if c.is_ascii() { c as u8 } else { b'?' });
        }
        Ok(())
    }
}
pub fn user_line(args: fmt::Arguments<'_>) {
    interrupts::without_interrupts(|| {
        let _ = SerialOnly.write_fmt(args);
    });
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
    // Emit the whole formatted line with interrupts off, so a
    // preempted log line cannot interleave with another thread's
    // line (seen as "pid=" followed by a foreign log line and
    // the value alone on the next line). Formatting here does
    // not allocate, block, or borrow any bsp::Cell other than
    // the klog ring itself.
    interrupts::without_interrupts(|| Console.write_fmt(args).expect("console formatting"));
}

macro_rules! log {
    ($level:literal, $($arg:tt)*) => {
        crate::debug::print(format_args!("[{}] {}\n", $level, format_args!($($arg)*)))
    };
}
