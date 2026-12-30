// Static diamond lattice from kazuos-legacy/userspace/programs/gui.rs.
// Pixels stay in logical RGB until Screen::put converts them for GOP.
fn desktop_px(x: i32, y: i32, sw: i32, sh: i32) -> u32 {
    let span = (sw + sh).max(1);
    let t = (x + y) * 255 / span;
    let u = (x - y + sh) * 255 / span;
    let mut r = 0x12 + t * 0x22 / 255;
    let mut g = 0x1E + u * 0x2C / 255;
    let mut b = 0x42 + t * 0x26 / 255;
    let d1 = (x + y).rem_euclid(72);
    let d2 = (x - y).rem_euclid(72);
    if d1 < 2 || d2 < 2 {
        r += 0x18;
        g += 0x20;
        b += 0x26;
    } else if d1 < 4 || d2 < 4 {
        r += 0x09;
        g += 0x0D;
        b += 0x11;
    }
    ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

pub fn draw(pixels: &mut [u32], w: usize, h: usize) {
    for (y, row) in pixels.chunks_exact_mut(w).enumerate() {
        for (x, pixel) in row.iter_mut().enumerate() {
            *pixel = desktop_px(x as i32, y as i32, w as i32, h as i32);
        }
    }
}
