use crate::{
    landscape,
    os::call,
    shell::{self, CLOCK_W, TASKBAR},
};
use kazuos_abi::*;
use kazuos_gui::{Canvas, GLYPH_H, Rect};

const CW: usize = 12;
const CH: usize = 16;
const CURSOR_ROWS: [&[u8]; CH] = [
    b"o           ",
    b"oo          ",
    b"owo         ",
    b"owwo        ",
    b"owwwo       ",
    b"owwwwo      ",
    b"owwwwwo     ",
    b"owwwwwwo    ",
    b"owwwwwwwo   ",
    b"owwwwwwwwo  ",
    b"owwwwooooo  ",
    b"owwowwo     ",
    b"owo owwo    ",
    b"oo  owwo    ",
    b"o    owwo   ",
    b"      ooo   ",
];

#[derive(Clone, Copy, PartialEq)]
pub enum Cursor {
    Normal,
    Move,
    Horizontal,
    Vertical,
    DiagonalNwSe,
    DiagonalNeSw,
}
const CURSOR_H: [&[u8]; 16] = [
    b"                ",
    b"                ",
    b"                ",
    b"  o          o  ",
    b" oo          oo ",
    b"ooo          ooo",
    b"owwoooooooooowwo",
    b"owwwwwwwwwwwwwwo",
    b"owwoooooooooowwo",
    b"ooo          ooo",
    b" oo          oo ",
    b"  o          o  ",
    b"                ",
    b"                ",
    b"                ",
    b"                ",
];
const CURSOR_V: [&[u8]; 16] = [
    b"       oo       ",
    b"      owwo      ",
    b"     owwwwo     ",
    b"    owwwwwwo    ",
    b"   oooooooooo   ",
    b"       owwo     ",
    b"       owwo     ",
    b"       owwo     ",
    b"       owwo     ",
    b"       owwo     ",
    b"       owwo     ",
    b"   oooooooooo   ",
    b"    owwwwwwo    ",
    b"     owwwwo     ",
    b"      owwo      ",
    b"       oo       ",
];
const CURSOR_NWSE: [&[u8]; 16] = [
    b"oooooo          ",
    b"owwwwo          ",
    b"owwwo           ",
    b"owwo  o         ",
    b"owo    o        ",
    b"oo      o       ",
    b"o        o      ",
    b"          o     ",
    b"           o    ",
    b"            o oo",
    b"             owo",
    b"            ooww",
    b"           owww ",
    b"          owwwwo",
    b"          owwwww",
    b"          oooooo",
];
const CURSOR_NESW: [&[u8]; 16] = [
    b"          oooooo",
    b"          owwwwo",
    b"           owwwo",
    b"         o  owwo",
    b"        o    owo",
    b"       o      oo",
    b"      o        o",
    b"     o          ",
    b"    o           ",
    b"oo o            ",
    b"owoo            ",
    b"wwoo            ",
    b"wwwo            ",
    b"owwwwo          ",
    b"wwwwwo          ",
    b"oooooo          ",
];
const CURSOR_MOVE: [&[u8]; 16] = [
    b"       oo       ",
    b"      owwo      ",
    b"     owwwwo     ",
    b"    owwwwwwo    ",
    b"   oooooooooo   ",
    b"       owwo     ",
    b"  o    owwo  o  ",
    b" oo oooooooo oo ",
    b"owwowwwwwwwwwwwo",
    b" oo oooooooo oo ",
    b"  o    owwo  o  ",
    b"       owwo     ",
    b"   oooooooooo   ",
    b"    owwwwwwo    ",
    b"     owwwwo     ",
    b"      owwo      ",
];

pub struct Screen {
    pub w: usize,
    pub h: usize,
    stride: usize,
    rgb: bool,
    pub wall: &'static mut [u32],
    pub pixels: &'static mut [u32],
    pub x: i32,
    pub y: i32,
    pub cursor: Cursor,
    last: (i32, i32),
    // Region of `pixels` not yet written to the scanout. A drag only
    // dirties the old and new window bounds, so presenting stays
    // proportional to the window instead of the whole screen.
    dirty: Option<Rect>,
    // The taskbar strip in `pixels` was just recomposed without the
    // clock, so its backdrop must be recaptured before drawing it.
    taskbar_fresh: bool,
    second: u64,
    clock_bg: [u32; (CLOCK_W * GLYPH_H) as usize],
}

impl Screen {
    pub fn new() -> Self {
        let (status, geometry, mode) = call(DISPLAY_MODE, 0, 0);
        assert_eq!(status, 0);
        let w = geometry as u32 as usize;
        let h = (geometry >> 32) as usize;
        // The compositor exclusively owns two contiguous WB images of this size.
        let (wall, pixels) =
            unsafe { core::slice::from_raw_parts_mut(WORK as *mut u32, w * h * 2) }
                .split_at_mut(w * h);
        landscape::draw(wall, w, h);
        Self {
            w,
            h,
            wall,
            pixels,
            stride: mode as u32 as usize,
            rgb: mode >> 32 == 1,
            x: w as i32 / 2,
            y: h as i32 / 2,
            cursor: Cursor::Normal,
            last: (0, 0),
            dirty: None,
            taskbar_fresh: false,
            second: 0,
            clock_bg: [0; (CLOCK_W * GLYPH_H) as usize],
        }
    }
    pub fn full(&self) -> Rect {
        Rect(0, 0, self.w as i32, self.h as i32)
    }
    pub fn taskbar(&self) -> Rect {
        Rect(0, self.h as i32 - TASKBAR, self.w as i32, TASKBAR)
    }
    fn clamp(&self, r: Rect) -> Rect {
        r.intersect(self.full())
    }
    pub fn mark_dirty(&mut self, r: Rect) {
        let r = self.clamp(r);
        if !r.is_empty() {
            self.dirty = Some(self.dirty.map_or(r, |d| d.union(r)));
        }
    }
    pub fn mark_taskbar_fresh(&mut self) {
        self.taskbar_fresh = true;
    }
    // Restore the wallpaper under a region that is about to be
    // recomposed, and queue the region for presentation.
    pub fn compose_region(&mut self, r: Rect) {
        let r = self.clamp(r);
        for y in r.1..r.1 + r.3 {
            let at = (y as usize) * self.w + r.0 as usize;
            let n = r.2 as usize;
            self.pixels[at..at + n].copy_from_slice(&self.wall[at..at + n]);
        }
        self.mark_dirty(r);
    }
    pub fn motion(&mut self, dx: i16, dy: i16) {
        self.x = (self.x + i32::from(dx)).clamp(0, self.w as i32 - 1);
        self.y = (self.y + i32::from(dy)).clamp(0, self.h as i32 - 1);
    }
    fn put(&self, x: usize, y: usize, c: u32) {
        let c = if self.rgb { c.swap_bytes() >> 8 } else { c };
        // Only visible pixels in the mapped UC aperture, in the native GOP byte order.
        unsafe {
            (SCANOUT as *mut u32)
                .add(y * self.stride + x)
                .write_volatile(c)
        }
    }
    #[cfg(feature = "selftest")]
    pub fn verify(&self) {
        for (x, y) in [(10, 18), (100, 100), (self.w - 3, self.h - 10)] {
            // Confirm the first composed frame reached the native framebuffer.
            let actual = unsafe {
                (SCANOUT as *const u32)
                    .add(y * self.stride + x)
                    .read_volatile()
            };
            let expected = self.pixels[y * self.w + x];
            assert_eq!(
                actual & 0xffffff,
                if self.rgb {
                    expected.swap_bytes() >> 8
                } else {
                    expected & 0xffffff
                }
            );
        }
    }
    pub fn next_tick(&self) -> u64 {
        // Wake at the next 500 ms boundary for the Task Manager timer
        // and the per-second clock.
        let now = crate::now();
        ((now / 500_000_000 + 1) * 500_000_000).saturating_sub(now)
    }
    pub fn tick(&self) -> bool {
        crate::now() / 1_000_000_000 != self.second
    }

    // Save the blurred backdrop once per taskbar recompose. A tick
    // only changes the clock strip, which is queued as dirty.
    fn clock(&mut self) {
        self.second = crate::now() / 1_000_000_000;
        let w = CLOCK_W as usize;
        let y = self.h - ((TASKBAR + GLYPH_H) / 2) as usize;
        let start = (y + 1) * self.w - w;
        if self.taskbar_fresh {
            for (i, row) in self.clock_bg.chunks_exact_mut(w).enumerate() {
                let at = start + i * self.w;
                row.copy_from_slice(&self.pixels[at..at + w]);
            }
            self.taskbar_fresh = false;
        }
        let mut pixels = self.clock_bg;
        shell::clock(&mut Canvas::new(&mut pixels, CLOCK_W, GLYPH_H), self.second);
        for (i, row) in pixels.chunks_exact(w).enumerate() {
            let at = start + i * self.w;
            self.pixels[at..at + w].copy_from_slice(row);
        }
        self.mark_dirty(Rect(self.w as i32 - CLOCK_W, y as i32, CLOCK_W, GLYPH_H));
    }
    fn write_region(&self, r: Rect) {
        let r = self.clamp(r);
        for y in r.1..r.1 + r.3 {
            let at = (y as usize) * self.w + r.0 as usize;
            let n = r.2 as usize;
            if self.rgb {
                for (j, &color) in self.pixels[at..at + n].iter().enumerate() {
                    self.put(r.0 as usize + j, y as usize, color);
                }
            } else {
                // The compositor exclusively owns the scanout aperture
                // and the row lies inside it, in native GOP byte order,
                // so a row copy is a plain framebuffer write.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.pixels.as_ptr().add(at),
                        (SCANOUT as *mut u32).add(y as usize * self.stride + r.0 as usize),
                        n,
                    )
                }
            }
        }
    }
    pub fn present(&mut self) {
        if self.taskbar_fresh || self.tick() {
            self.clock();
        }
        let cursor = Rect(self.last.0 - 8, self.last.1 - 8, 24, 24);
        match self.dirty.take() {
            Some(r) => {
                self.write_region(r);
                // Erase the old cursor unless the region already did.
                if cursor.intersect(r) != self.clamp(cursor) {
                    self.write_region(cursor);
                }
            }
            None => self.write_region(cursor),
        }
        self.last = (self.x, self.y);
        // Resize and move cursors are centered on the pointer; the
        // normal arrow keeps its tip at the pointer.
        let (rows, ox, oy): (&[&[u8]], i32, i32) = match self.cursor {
            Cursor::Normal => (&CURSOR_ROWS, 0, 0),
            Cursor::Move => (&CURSOR_MOVE, -8, -8),
            Cursor::Horizontal => (&CURSOR_H, -8, -8),
            Cursor::Vertical => (&CURSOR_V, -8, -8),
            Cursor::DiagonalNwSe => (&CURSOR_NWSE, -8, -8),
            Cursor::DiagonalNeSw => (&CURSOR_NESW, -8, -8),
        };
        for (j, row) in rows.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                let (x, y) = (self.x + ox + i as i32, self.y + oy + j as i32);
                if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
                    let (x, y) = (x as usize, y as usize);
                    match cell {
                        b'o' => self.put(x, y, 0),
                        b'w' => self.put(x, y, 0xffffff),
                        _ => {}
                    }
                }
            }
        }
    }
}
