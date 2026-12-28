use super::{
    Tile,
    tables::{OCTANTS, SLOPES},
};

impl Tile<'_> {
    fn normalized(&mut self, f: impl Fn(i32, i32) -> bool) {
        let (w, h) = (self.w as i32, self.h as i32);
        self.sample(&|x, y| f((x * 32 + w / 2) / w - 128, (y * 32 + h / 2) / h - 128));
    }

    pub(super) fn powerline(&mut self, code: u32) {
        let line = (128 * self.light / self.w) as i32;
        self.normalized(|x, y| {
            let x = if code & 2 == 0 { x } else { -x };
            match code {
                0..=3 => {
                    let d = x + 2 * y.abs() - 128;
                    if code & 1 == 0 {
                        d <= 0
                    } else {
                        d.abs() <= line
                    }
                }
                4..=7 => {
                    let d = (128 + x).pow(2) + 4 * y * y;
                    if code & 1 == 0 {
                        d <= 256 * 256
                    } else {
                        d <= (256 + line).pow(2) && d >= (256 - line).pow(2)
                    }
                }
                8..=15 => {
                    let d = if code & 4 == 0 { x - y } else { x + y };
                    if code & 1 == 0 {
                        d <= 0
                    } else {
                        d.abs() <= line
                    }
                }
                _ => (if code == 38 { -x } else { x }) + 2 * y.abs() >= 128,
            }
        });
    }

    pub(super) fn legacy(&mut self, n: u32) {
        let i = n as usize & 255;
        let (w, h) = (self.w, self.h);
        match n {
            0x1cc1b..=0x1cc1e | 0x1ce16..=0x1ce19 => {
                let upper = matches!(n, 0x1cc1b | 0x1cc1d | 0x1ce16 | 0x1ce18);
                let half = self.light / 2;
                let far = self.light - half;
                let y = if upper { h / 4 } else { 3 * h / 4 };
                if n <= 0x1cc1c {
                    self.axis(5, false);
                    let x = 3 * w / 4;
                    let (a, b) = if upper { (0, h / 2) } else { (h / 2, h) };
                    self.rect(x - half, a, x + far, b, 255);
                } else {
                    let (a, b) = if n >= 0x1ce16 {
                        (0, h)
                    } else if upper {
                        (0, y + far)
                    } else {
                        (y - half, h)
                    };
                    self.rect(w / 2 - half, a, w / 2 + far, b, 255);
                    let (a, b) = if matches!(n, 0x1ce16 | 0x1ce17) {
                        (w / 2, w)
                    } else {
                        (0, w / 2)
                    };
                    self.rect(a, y - half, b, y + far, 255);
                }
            }
            0x1cc1f..=0x1cc20 => {
                let line = (128 * self.light / w) as i32;
                self.normalized(|x, y| {
                    let d = if n == 0x1cc1f { x + y } else { x - y };
                    (d.abs() - 2 * line).abs() <= line
                });
            }
            0x1cc21..=0x1cc2f => self.grid(i as u8 - 32, 2, true),
            0x1cd00..=0x1cde5 => self.grid(OCTANTS[n as usize - 0x1cd00], 4, false),
            0x1fb00..=0x1fb3b => {
                // The left and right half blocks already exist in U+2580.
                let bits = i + 1 + usize::from(i >= 20) + usize::from(i >= 40);
                self.grid(bits as u8, 3, false);
            }
            0x1fb3c..=0x1fb67 => {
                let edge = SLOPES[(i - 0x3c) % 22];
                let point = |p: u8| (i32::from(p % 3) * 128 - 128, i32::from(p / 3) * 256 - 384);
                let (a, b) = point(edge >> 4);
                let (c, d) = point(edge & 15);
                // The second 22 characters are exact complements.
                self.normalized(|x, y| (3 * y - b) * (c - a) >= (x - a) * (d - b));
                if i >= 0x52 {
                    for p in &mut *self.pixels {
                        *p = 255 - *p;
                    }
                }
            }
            0x1fb68..=0x1fb6f => self.normalized(|x, y| {
                let (u, v) = rotate(x, y, i - 0x68);
                (u <= -v.abs()) ^ (i < 0x6c)
            }),
            0x1fb70..=0x1fb81 => {
                let (cols, rows) = match i {
                    0x70..=0x75 => (2 << (i - 0x70), 0),
                    0x76..=0x7b => (0, 2 << (i - 0x76)),
                    0x7c => (1, 128),
                    0x7d => (1, 1),
                    0x7e => (128, 1),
                    0x7f => (128, 128),
                    0x80 => (0, 129),
                    _ => (0, 149),
                };
                for k in 0..8 {
                    if cols & (1 << k) != 0 {
                        let a = w * k / 8;
                        self.rect(a, 0, (w * (k + 1) / 8).max(a + 1), h, 255);
                    }
                    if rows & (1 << k) != 0 {
                        self.rect(0, h * k / 8, w, h * (k + 1) / 8, 255);
                    }
                }
            }
            0x1fb82..=0x1fb8b => {
                let m = [2, 3, 5, 6, 7][(i - 0x82) % 5];
                if i < 0x87 {
                    self.rect(0, 0, w, h * m / 8, 255);
                } else {
                    self.rect(w * (8 - m) / 8, 0, w, h, 255);
                }
            }
            0x1fb8c..=0x1fb94 => match i {
                0x8c => self.rect(0, 0, w / 2, h, 128),
                0x8d => self.rect(w / 2, 0, w, h, 128),
                0x8e => self.rect(0, 0, w, h / 2, 128),
                0x8f => self.rect(0, h / 2, w, h, 128),
                _ => {
                    self.pixels.fill(128);
                    match i {
                        0x91 => self.rect(0, 0, w, h / 2, 255),
                        0x92 => self.rect(0, h / 2, w, h, 255),
                        0x94 => self.rect(w / 2, 0, w, h, 255),
                        _ => (),
                    }
                }
            },
            0x1fb95..=0x1fb99 => {
                for (j, p) in self.pixels.iter_mut().enumerate() {
                    let (x, y) = (j % w, j / w);
                    let on = match i {
                        0x95 | 0x96 => (x * 4 / w + y * 4 / h + i) % 2 == 1,
                        0x97 => y * 4 / h % 2 == 0,
                        _ => {
                            (y + if i == 0x98 { w - 1 - x } else { x }) % (4 * self.light)
                                < self.light
                        }
                    };
                    *p = if on { 255 } else { 0 };
                }
            }
            0x1fb9a..=0x1fb9b => self.normalized(|x, y| (x.abs() <= y.abs()) ^ (i == 0x9b)),
            0x1fb9c..=0x1fb9f => {
                self.normalized(|x, y| {
                    let (a, b) = rotate(x, y, i);
                    a + b <= 0
                });
                for v in &mut *self.pixels {
                    *v = (*v).div_ceil(2);
                }
            }
            0x1fba0..=0x1fbae => {
                let edges = [1, 2, 4, 8, 5, 10, 12, 3, 9, 6, 14, 13, 11, 7, 15][i - 0xa0];
                let stroke = (128 * self.light / w) as i32;
                self.normalized(|x, y| {
                    let bit = usize::from(x >= 0) + 2 * usize::from(y >= 0);
                    edges & (1 << bit) != 0 && (x.abs() + y.abs() - 128).abs() <= stroke
                });
            }
            0x1fbaf => {
                self.axis(5, false);
                self.rect(
                    w / 2 - self.light / 2,
                    h / 4,
                    w / 2 + self.light.div_ceil(2),
                    h - h / 4,
                    255,
                );
            }
            0x1fbce..=0x1fbcf => self.rect(0, 0, w * (0xd0 - i) / 3, h, 255),
            0x1fbd0..=0x1fbdf => {
                let line = (128 * self.light / w) as i32;
                self.normalized(|x, y| {
                    let u = if i & 2 == 0 { x } else { -x };
                    let sign = if i & 1 == 0 { 128 } else { -128 };
                    let d = match i {
                        0xd0..=0xd3 => 2 * y + u - if i & 2 == 0 { sign } else { -sign },
                        0xd4..=0xd7 => 2 * u - y + sign,
                        _ => {
                            let (a, b) = rotate(x, y, i + 1);
                            if i < 0xdc {
                                a + b.abs()
                            } else {
                                a + 2 * b.abs() - 128
                            }
                        }
                    };
                    d.abs() <= line
                });
            }
            0x1fbe4..=0x1fbe7 => match i {
                0xe4 => self.rect(w / 4, 0, w * 3 / 4, h / 2, 255),
                0xe5 => self.rect(w / 4, h / 2, w * 3 / 4, h, 255),
                0xe6 => self.rect(0, h / 4, w / 2, h * 3 / 4, 255),
                _ => self.rect(w / 2, h / 4, w, h * 3 / 4, 255),
            },
            0x1fbe0..=0x1fbef => {
                let r = if i >= 0xec { w.min(h) } else { w.min(h) / 2 } as i32 * 8;
                let inner = (r - 8 * self.light as i32).max(0);
                let (w, h) = (w as i32 * 8, h as i32 * 8);
                let (cx, cy) = match i {
                    0xec => (w, 0),
                    0xed => (0, h),
                    0xee => (w, h),
                    0xef => (0, 0),
                    _ => [(w / 2, 0), (w, h / 2), (w / 2, h), (0, h / 2)][i % 4],
                };
                self.sample(&|x, y| {
                    let d = (x - cx).pow(2) + (y - cy).pow(2);
                    d <= r * r && (i >= 0xe8 || d >= inner * inner)
                });
            }
            _ => unreachable!(),
        }
    }
}

fn rotate(x: i32, y: i32, i: usize) -> (i32, i32) {
    [(x, y), (y, -x), (-x, -y), (-y, x)][i % 4]
}
