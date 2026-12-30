use crate::{
    landscape,
    os::call,
    shell::{self, CLOCK_W, TASKBAR},
};
use kazuos_abi::*;
use kazuos_gui::{Canvas, GLYPH_H};

const CW: usize = 12;
const CH: usize = 16;
const CURSOR_ROWS: [&[u8; CW]; CH] = [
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

pub struct Screen {
    pub w: usize,
    pub h: usize,
    stride: usize,
    rgb: bool,
    pub wall: &'static mut [u32],
    pub pixels: &'static mut [u32],
    pub x: i32,
    pub y: i32,
    last: (i32, i32),
    dirty: bool,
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
            last: (0, 0),
            dirty: true,
            second: 0,
            clock_bg: [0; (CLOCK_W * GLYPH_H) as usize],
        }
    }
    pub fn compose(&mut self) {
        self.pixels.copy_from_slice(self.wall);
        self.dirty = true;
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
                    expected
                }
            );
        }
    }
    pub fn next_tick(&self) -> u64 {
        ((self.second + 1) * 1_000_000_000).saturating_sub(crate::now())
    }
    pub fn tick(&self) -> bool {
        crate::now() / 1_000_000_000 != self.second
    }

    // Save the blurred backdrop once per scene. A tick only changes the clock strip.
    fn clock(&mut self) {
        self.second = crate::now() / 1_000_000_000;
        let w = CLOCK_W as usize;
        let y = self.h - ((TASKBAR + GLYPH_H) / 2) as usize;
        let start = (y + 1) * self.w - w;
        if self.dirty {
            for (i, row) in self.clock_bg.chunks_exact_mut(w).enumerate() {
                let at = start + i * self.w;
                row.copy_from_slice(&self.pixels[at..at + w]);
            }
        }
        let mut pixels = self.clock_bg;
        shell::clock(&mut Canvas::new(&mut pixels, CLOCK_W, GLYPH_H), self.second);
        for (i, row) in pixels.chunks_exact(w).enumerate() {
            let at = start + i * self.w;
            self.pixels[at..at + w].copy_from_slice(row);
            if !self.dirty {
                for (j, &color) in row.iter().enumerate() {
                    self.put(self.w - w + j, y + i, color);
                }
            }
        }
    }
    pub fn present(&mut self) {
        if self.dirty || self.tick() {
            self.clock();
        }
        if self.dirty {
            for y in 0..self.h {
                for x in 0..self.w {
                    self.put(x, y, self.pixels[y * self.w + x])
                }
            }
            self.dirty = false
        } else {
            for y in self.last.1 as usize..self.h.min(self.last.1 as usize + CH) {
                for x in self.last.0 as usize..self.w.min(self.last.0 as usize + CW) {
                    self.put(x, y, self.pixels[y * self.w + x])
                }
            }
        }
        self.last = (self.x, self.y);
        for (j, row) in CURSOR_ROWS.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                let (x, y) = (self.x as usize + i, self.y as usize + j);
                if x < self.w && y < self.h {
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
