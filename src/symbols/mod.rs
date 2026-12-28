//! Cell-sized geometry. A narrow mask can use both halves of one atlas slot.
mod legacy;
mod tables;
use tables::ARMS;

pub fn supports(ch: char) -> bool {
    matches!(ch as u32, 0x2500..=0x259f | 0x2800..=0x28ff | 0xe0b0..=0xe0bf | 0xe0d6..=0xe0d7 |
        0x1fb00..=0x1fb92 | 0x1fb94..=0x1fbaf | 0x1fbce..=0x1fbef |
        0x1cc1b..=0x1cc2f | 0x1cd00..=0x1cde5 | 0x1ce16..=0x1ce19)
}

struct Tile<'a> {
    pixels: &'a mut [u8],
    w: usize,
    h: usize,
    light: usize,
    heavy: usize,
}

pub fn draw(ch: char, pixels: &mut [u8], width: usize, height: usize, ink: usize) {
    let mut t = Tile {
        pixels: &mut pixels[..width * height],
        w: width,
        h: height,
        light: ((ink + 10) / 20).max(1),
        heavy: ((3 * ink + 10) / 20).max(1),
    };
    let n = ch as u32;
    match n {
        0x2500..=0x257f => t.box_lines(n as usize - 0x2500),
        0x2580..=0x259f => t.blocks(n as usize - 0x2580),
        0x2800..=0x28ff => t.braille(n as u8),
        0xe0b0..=0xe0bf | 0xe0d6..=0xe0d7 => t.powerline(n - 0xe0b0),
        _ => t.legacy(n),
    }
}

impl Tile<'_> {
    fn rect(&mut self, x: usize, y: usize, right: usize, bottom: usize, ink: u8) {
        for row in y..bottom {
            self.pixels[row * self.w + x..row * self.w + right].fill(ink);
        }
    }

    // Evaluate 4x4 subpixel centres only for oblique or curved geometry.
    // Coordinates are in eighths of a pixel. No supersampled buffer.
    #[inline(never)]
    fn sample(&mut self, inside: &dyn Fn(i32, i32) -> bool) {
        self.sample_symmetric(false, inside)
    }
    fn sample_symmetric(&mut self, mirror: bool, inside: &dyn Fn(i32, i32) -> bool) {
        for (y, row) in self.pixels.chunks_exact_mut(self.w).enumerate() {
            let count = if mirror { self.w.div_ceil(2) } else { self.w };
            for x in 0..count {
                let mut count = 0u16;
                for dy in [1, 3, 5, 7] {
                    for dx in [1, 3, 5, 7] {
                        count += u16::from(inside(x as i32 * 8 + dx, y as i32 * 8 + dy));
                    }
                }
                let a = ((255 * count + 8) / 16) as u8;
                row[x] = row[x].max(a);
                if mirror {
                    let i = self.w - 1 - x;
                    row[i] = row[i].max(a)
                }
            }
        }
    }

    fn box_lines(&mut self, code: usize) {
        let arms = ARMS[code];
        let w = self.w;
        let h = self.h;
        match code {
            4..=11 | 76..=79 => {
                let count = if code < 8 {
                    3
                } else if code < 12 {
                    4
                } else {
                    2
                };
                let vertical = code & 2 != 0;
                let (length, cross) = if vertical { (h, w) } else { (w, h) };
                let ink = if code & 1 == 0 {
                    self.light
                } else {
                    self.heavy
                };
                let start = cross / 2 - ink / 2;
                // At tiny zoom levels reduce the dash count before losing strokes.
                let count = count.min(length / 2);
                for i in 0..count {
                    let a = i * length / count;
                    let b = (i + 1) * length / count;
                    let end = b - ((b - a) / 4).max(1);
                    if vertical {
                        self.rect(start, a, start + ink, end, 255);
                    } else {
                        self.rect(a, start, end, start + ink, 255);
                    }
                }
            }
            0x6d..=0x70 if w >= 5 => {
                let (cx, cy) = ((w / 2) * 8, (h / 2) * 8);
                let offset = (self.light % 2) * 4;
                let r = (w / 3).min((w - 3) / 2) * 8;
                let (cx, cy, r) = ((cx + offset) as i32, (cy + offset) as i32, r as i32);
                let half = self.light as i32 * 4;
                self.sample(&|x, y| {
                    let x = if arms & 3 != 0 { cx - x } else { x - cx };
                    let y = if arms & 16 != 0 { cy - y } else { y - cy };
                    let d = (r - x).max(0).pow(2) + (r - y).max(0).pow(2);
                    d >= (r - half).max(0).pow(2) && d <= (r + half).pow(2)
                });
            }
            0x71..=0x73 => {
                let (w, h) = (w as i32, h as i32);
                let limit = ((4 * self.light as i32).pow(2) * (w * w + h * h)).isqrt();
                self.sample_symmetric(code == 0x73, &|x, y| {
                    (code != 0x71 && (x * h - y * w).abs() <= limit)
                        || (code != 0x72 && ((8 * w - x) * h - y * w).abs() <= limit)
                });
            }
            _ => {
                self.axis(arms, false);
                self.axis(arms.rotate_left(4), true);
            }
        }
    }

    // The low nibble encodes the two arms along this axis. The high nibble
    // determines how far a rail must extend to meet a perpendicular stroke.
    fn axis(&mut self, arms: u8, vertical: bool) {
        let (len, cross) = if vertical {
            (self.h, self.w)
        } else {
            (self.w, self.h)
        };
        let side = [arms >> 4 & 3, arms >> 6];
        let gap = (self.light + self.light.div_ceil(2))
            .min((self.w - 1) / 2 - self.light.div_ceil(2))
            .max(1);
        for end in 0..2 {
            let kind = arms >> (end * 2) & 3;
            if kind == 0 {
                continue;
            }
            let through = arms >> ((1 - end) * 2) & 3 != 0;
            let size = if kind == 2 { self.heavy } else { self.light };
            for lane in 0..if kind == 3 { 2 } else { 1 } {
                let offset = if kind == 3 { gap } else { 0 };
                let start =
                    (cross / 2 - size / 2 + 2 * lane * offset - offset).min(cross - size - 1);
                let mut join = len / 2;
                let mut overlap = 0;
                if side != [0, 0] {
                    overlap = if side.contains(&2) {
                        self.heavy
                    } else {
                        self.light
                    };
                    if side.contains(&3) {
                        // Two double strokes bend into paired corners. A
                        // through stroke on the outside of a T stays straight.
                        if kind == 3 && side[lane] == 3 || kind != 3 && !through && side == [3, 3] {
                            join = join + end * 2 * gap - gap;
                        } else if !through {
                            join = join + (1 - end) * 2 * gap - gap;
                        } else {
                            overlap = 0;
                        }
                    }
                }
                join = join.min(len - overlap.div_ceil(2) - 1);
                let (a, b) = if end == 0 {
                    (0, join + overlap.div_ceil(2))
                } else {
                    (join - overlap / 2, len)
                };
                if vertical {
                    self.rect(start, a, start + size, b, 255);
                } else {
                    self.rect(a, start, b, start + size, 255);
                }
            }
        }
    }

    fn grid(&mut self, bits: u8, rows: usize, separated: bool) {
        let gap = usize::from(separated);
        for i in 0..2 * rows {
            if bits & (1 << i) != 0 {
                let col = i % 2;
                let row = i / 2;
                self.rect(
                    col * self.w / 2,
                    row * self.h / rows,
                    (col + 1) * self.w / 2 - gap,
                    (row + 1) * self.h / rows - gap,
                    255,
                );
            }
        }
    }

    fn blocks(&mut self, i: usize) {
        let (w, h) = (self.w, self.h);
        match i {
            // Area in eighths of a pixel, with complementary halves
            // sharing the same rounding boundary.
            0..=8 | 20 => {
                let reverse = (1..=8).contains(&i);
                let edge = h * if i == 0 {
                    4
                } else if i == 20 {
                    1
                } else {
                    8 - i
                };
                for (y, line) in self.pixels.chunks_exact_mut(w).enumerate() {
                    let alpha = ((edge.saturating_sub(8 * y).min(8) * 255 + 4) / 8) as u8;
                    line.fill(if reverse { 255 - alpha } else { alpha });
                }
            }
            9..=16 | 21 => {
                let edge = w * if i == 21 {
                    7
                } else if i == 16 {
                    4
                } else {
                    16 - i
                };
                for (x, p) in self.pixels[..w].iter_mut().enumerate() {
                    let alpha = ((edge.saturating_sub(8 * x).min(8) * 255 + 4) / 8) as u8;
                    *p = if i >= 16 { 255 - alpha } else { alpha };
                }
                for y in 1..h {
                    self.pixels.copy_within(0..w, y * w)
                }
            }
            17..=19 => self.pixels.fill([64, 128, 191][i - 17]),

            _ => self.grid([4, 8, 1, 13, 9, 7, 11, 2, 6, 14][i - 22], 2, false),
        }
    }

    fn braille(&mut self, bits: u8) {
        let size = (self.w.min(self.h / 2) * 3 / 10).max(1);
        for (i, bit) in [0, 3, 1, 4, 2, 5, 6, 7].into_iter().enumerate() {
            if bits & (1 << bit) != 0 {
                let x = ((2 * (i % 2) + 1) * self.w / 2 - size) / 2;
                let y = ((2 * (i / 2) + 1) * self.h / 4 - size) / 2;
                self.rect(x, y, x + size, y + size, 255);
            }
        }
    }
}

#[cfg(test)]
mod tests;
