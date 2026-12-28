//! Offscreen-only, lossless encodings. A cold image is charged at full
//! decoded size throughout. No serialized or externally supplied tokens.
pub(super) enum Frozen {
    Rgb(Box<[u8]>),
    Indexed(Box<[[u8; 4]]>, Box<[u8]>),
    Rows(Box<[u8]>),
}
impl Frozen {
    pub fn pack(data: &[u8], width: usize) -> Option<Self> {
        let n = data.len() / 4;
        let pixels = data.as_chunks::<4>().0;
        let mut palette = Vec::new();
        let mut indices = Vec::with_capacity(n);
        let mut lut = [None; 512];
        for &p in pixels {
            let slot = (u32::from_le_bytes(p).wrapping_mul(2654435761) >> 23) as usize;
            let i = match lut[slot] {
                Some(i) if palette[i as usize] == p => i,
                _ => {
                    let i = if let Some(i) = palette.iter().position(|v| *v == p) {
                        i
                    } else if palette.len() == 256 {
                        break;
                    } else {
                        palette.push(p);
                        palette.len() - 1
                    };
                    lut[slot] = Some(i as u8);
                    i as u8
                }
            };
            indices.push(i);
        }
        if indices.len() == n && n + palette.len() * 4 <= 3 * n {
            return Some(Self::Indexed(
                palette.into_boxed_slice(),
                indices.into_boxed_slice(),
            ));
        }
        // Row tag zero repeats the preceding row. Other rows encode runs
        // of equal horizontal RGBA differences. Abort on poor compression.
        let mut out = indices;
        out.clear();
        let mut last = None;
        'encode: {
            for row in pixels.chunks_exact(width) {
                if last == Some(row) {
                    out.push(0);
                    continue;
                }
                last = Some(row);
                out.push(1);
                let mut prev = [0; 4];
                let mut count = 0u8;
                let mut delta = [0; 4];
                for &c in row {
                    let d = std::array::from_fn(|j| c[j].wrapping_sub(prev[j]));
                    if count == 0 || count == 255 || d != delta {
                        if out.len() + 5 > 3 * n {
                            break 'encode;
                        }
                        delta = d;
                        count = 1;
                        out.push(count);
                        out.extend_from_slice(&d);
                    } else {
                        count += 1;
                        let i = out.len() - 5;
                        out[i] = count;
                    }
                    prev = c;
                }
            }
            if out.len() <= 3 * n {
                return Some(Self::Rows(out.into_boxed_slice()));
            }
        }
        if !pixels.iter().all(|c| c[3] == 255) {
            return None;
        }
        out.clear();
        out.reserve_exact(3 * n);
        for c in pixels {
            out.extend_from_slice(&c[..3])
        }
        Some(Self::Rgb(out.into_boxed_slice()))
    }
    pub fn thaw(self, width: usize, height: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(width * height * 4);
        match self {
            Self::Rgb(data) => {
                for p in data.chunks_exact(3) {
                    out.extend_from_slice(p);
                    out.push(255)
                }
            }
            Self::Indexed(palette, data) => {
                for &i in &data {
                    out.extend_from_slice(&palette[i as usize])
                }
            }
            Self::Rows(data) => {
                let mut s = &data[..];
                for y in 0..height {
                    let tag = s[0];
                    s = &s[1..];
                    if tag == 0 {
                        out.extend_from_within((y - 1) * 4 * width..);
                        continue;
                    }
                    let mut prev = [0u8; 4];
                    while out.len() < (y + 1) * width * 4 {
                        for _ in 0..s[0] {
                            for j in 0..4 {
                                prev[j] = prev[j].wrapping_add(s[1 + j])
                            }
                            out.extend_from_slice(&prev);
                        }
                        s = &s[5..];
                    }
                }
                debug_assert!(s.is_empty())
            }
        }
        debug_assert_eq!(out.len(), width * height * 4);
        out
    }
}
#[test]
fn roundtrip() {
    let mut x = 1u32;
    for w in [1, 17, 255, 256, 513] {
        for case in 0..4 {
            let mut bytes = vec![];
            for i in 0..w * 512 {
                x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                let p = match case {
                    0 => [x as u8 % 16; 4],
                    1 => [(i % w) as u8, (i % w / 256) as u8, 0, 255],
                    2 => [x as u8, (x >> 16) as u8, (x >> 24) as u8, 255],
                    _ => x.to_le_bytes(),
                };
                bytes.extend_from_slice(&p)
            }
            if let Some(f) = Frozen::pack(&bytes, w) {
                assert_eq!(bytes, f.thaw(w, 512))
            } else {
                assert_eq!(case, 3)
            }
        }
    }
}
