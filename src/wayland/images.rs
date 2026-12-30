//! Draw directly into the existing SHM buffer after background conversion.
//! The parent compositor expects premultiplied ARGB on transparent surfaces.
use super::{Plan, Rect, Screen};
use trout::graphics::Layer;

fn clip(im: &Layer<'_>, area: Rect) -> Option<Rect> {
    let pad = trout::appearance().pad;
    let x = pad + im.x;
    let y = pad as isize + im.y;
    let r = Rect {
        x: x.max(area.x),
        y: ((y + im.visible_y.start as isize).max(0) as usize).max(area.y),
        right: (x + im.width).min(area.right),
        bottom: ((y + im.visible_y.end as isize).max(0) as usize).min(area.bottom),
    };
    (r.x < r.right && r.y < r.bottom).then_some(r)
}
fn grid(s: &Screen) -> Rect {
    let a = trout::appearance();
    Rect {
        x: a.pad,
        y: a.pad,
        right: a.pad + s.cols * a.width,
        bottom: a.pad + s.rows * a.pitch,
    }
}
pub(super) fn bounds(s: &Screen) -> Option<Rect> {
    #[cfg(feature = "desktop")]
    if s.modal {
        return None;
    }
    let grid = grid(s);
    s.images
        .layers()
        .filter_map(|im| clip(&im, grid))
        .reduce(Rect::join)
}

// Only a single fully opaque placement is a witness. Joining bounds
// would incorrectly hide the holes between independent placements.
pub(super) fn opaque(s: &Screen) -> impl Iterator<Item = Rect> + '_ {
    let g = grid(s);
    s.images
        .layers()
        .filter(|im| im.solid)
        .filter_map(move |im| clip(&im, g))
        .take(8)
}
pub(super) fn damage(
    s: &mut Screen,
    old: &mut Option<Rect>,
    plan: &mut Plan,
    size: (u32, u32),
    separate: bool,
) {
    let next = if separate { None } else { bounds(s) };
    let repaint = std::mem::take(&mut s.images.changed) | std::mem::take(&mut s.images.moved);
    if let Some(spans) = s.images.stripe.take()
        && repaint
        && *old == next
        && let Some(r) = next
        && r.right <= size.0 as usize
        && r.bottom <= size.1 as usize
    {
        for (first, end) in spans {
            let mut r = r;
            r.bottom = r.bottom.min(r.y + end);
            r.y += first;
            if r.y < r.bottom {
                plan.add(r)
            }
        }
        return;
    }
    if repaint || *old != next {
        // Include both footprints when a placement moves or disappears.
        for mut r in [*old, next].into_iter().flatten() {
            r.right = r.right.min(size.0 as usize);
            r.bottom = r.bottom.min(size.1 as usize);
            if r.x < r.right && r.y < r.bottom {
                plan.add(r)
            }
        }
        *old = next;
    }
}
pub(super) fn over(dst: u32, src: &[u8], alpha: bool) -> u32 {
    let a = u32::from(src[3]);
    if a == 0 {
        return dst;
    }
    let rgb = (u32::from(src[0]) << 16) | (u32::from(src[1]) << 8) | u32::from(src[2]);
    if a == 255 {
        return 0xff000000 | rgb;
    }
    let dst = if alpha { dst } else { dst | 0xff000000 };
    // Two independent 16-bit lanes. The rounded numerator fits in each.
    let mix = |src: u32, bg: u32| {
        let mask = 0x00ff00ff;
        let t = (src & mask) * a + (bg & mask) * (255 - a) + 0x00800080;
        ((t + ((t >> 8) & mask)) >> 8) & mask
    };
    mix(rgb, dst) | (mix((rgb >> 8) | 0xff0000, dst >> 8) << 8)
}
fn blend_row(out: &mut [u32], src: &[u8], alpha: bool, solid: bool) {
    let pixels = src.as_chunks::<4>().0;
    let rgb = |c: [u8; 4]| u32::from_be_bytes([255, c[0], c[1], c[2]]);
    if solid {
        for (d, &s) in out.iter_mut().zip(pixels) {
            *d = rgb(s)
        }
        return;
    }
    // Probe once per row. Photographs and gradients should not pay a
    // run-length test at every translucent pixel.
    let pixels = &pixels[..out.len()];
    #[cfg(feature = "image-runs")]
    if let Some(first) = pixels.first_chunk::<4>()
        && (1..255).contains(&first[0][3])
        && first[1..].iter().all(|p| *p == first[0])
    {
        return blend_alpha::<true>(out, pixels, alpha);
    }
    blend_alpha::<false>(out, pixels, alpha);
}

fn blend_alpha<const RUNS: bool>(out: &mut [u32], pixels: &[[u8; 4]], alpha: bool) {
    let rgb = |c: [u8; 4]| u32::from_be_bytes([255, c[0], c[1], c[2]]);
    let mut i = 0;
    while i < out.len() {
        let a = pixels[i][3];
        if a == 0 || a == 255 {
            let start = i;
            i += 1;
            while i < out.len() && pixels[i][3] == a {
                i += 1
            }
            if a == 255 {
                for (d, &s) in out[start..i].iter_mut().zip(&pixels[start..i]) {
                    *d = rgb(s)
                }
            }
        } else {
            #[cfg(feature = "image-runs")]
            if RUNS && i + 4 <= pixels.len() && pixels[i + 1..i + 4].iter().all(|&v| v == pixels[i])
            {
                let start = i;
                i += 4;
                while i < pixels.len() && pixels[i] == pixels[start] {
                    i += 1
                }
                let [r, g, b, a] = pixels[start].map(u32::from);
                let mask = 0xff00ff;
                let rb = ((r << 16) | b) * a + 0x00800080;
                let ag = (0xff0000 | g) * a + 0x00800080;
                let mix = |p: u32, d: u32| {
                    let v = p + (d & mask) * (255 - a);
                    ((v + ((v >> 8) & mask)) >> 8) & mask
                };
                for d in &mut out[start..i] {
                    let old = if alpha { *d } else { *d | 0xff000000 };
                    *d = mix(rb, old) | (mix(ag, old >> 8) << 8)
                }
                continue;
            }
            out[i] = over(out[i], &pixels[i], alpha);
            i += 1
        }
    }
}
pub(super) fn composite(s: &Screen, dst: &mut [u32], stride: usize, plan: &Plan, alpha: bool) {
    let grid = grid(s);
    for im in s.images.layers() {
        for &area in plan.rects() {
            let Some(mut r) = clip(&im, area) else {
                continue;
            };
            r.y = r.y.max(grid.y);
            r.right = r.right.min(grid.right);
            r.bottom = r.bottom.min(grid.bottom);
            if r.x >= r.right || r.y >= r.bottom {
                continue;
            }
            let x0 = r.x - grid.x - im.x;
            #[cfg(feature = "image-tiles")]
            if im.sample_tiles(
                x0,
                (r.y as isize - grid.y as isize - im.y) as usize,
                r.width(),
                r.height(),
                |x, y, src| {
                    let at = (r.y + y) * stride + r.x + x;
                    for (p, c) in dst[at..at + src.len()].iter_mut().zip(src) {
                        *p = over(*p, c, alpha)
                    }
                },
            ) {
                continue;
            }
            let xstart = (2 * x0 + 1) * im.source_width;
            let den = 2 * im.width;
            let (step, extra) = (im.source_width / im.width, 2 * (im.source_width % im.width));
            let mut previous = None;
            let repeat = if im.width == 2 * im.source_width {
                2
            } else if im.width == 3 * im.source_width {
                3
            } else {
                0
            };
            let mut map = [0u32; 512];
            let use_map = im.width != im.source_width
                && !(repeat != 0 && im.solid)
                && r.height() >= 4
                && r.width() <= map.len();
            if use_map {
                let (mut sx, mut rem) = (xstart / den, xstart % den);
                for v in &mut map[..r.width()] {
                    *v = sx as u32;
                    rem += extra;
                    sx += step + usize::from(rem >= den);
                    if rem >= den {
                        rem -= den
                    }
                }
            }
            let dy = (r.y as isize - grid.y as isize - im.y) as usize;
            let ystart = (2 * dy + 1) * im.source_height;
            let yd = 2 * im.height;
            let (mut next, mut carry) = (ystart / yd, ystart % yd);
            let (inc, frac) = (
                im.source_height / im.height,
                2 * (im.source_height % im.height),
            );
            let mut occupied = 0..im.source_width;
            for y in r.y..r.bottom {
                let sy = next;
                carry += frac;
                next += inc;
                if carry >= yd {
                    next += 1;
                    carry -= yd
                }
                if use_map {
                    let row = &im.rgba[sy * im.stride * 4..][..4 * im.source_width];
                    // Amortize the alpha scan only for enlarged scanlines.
                    if !im.solid && im.source_width < r.width() && previous != Some(sy) {
                        let mut it = row.chunks_exact(4);
                        let l = it.position(|p| p[3] != 0).unwrap_or(im.source_width);
                        let end = it
                            .rposition(|p| p[3] != 0)
                            .map_or((l + 1).min(im.source_width), |j| l + 2 + j);
                        occupied = l..end;
                    }
                    previous = Some(sy);
                    let idx = &map[..r.width()];
                    let l = idx.partition_point(|&x| x < occupied.start as u32);
                    let end = idx.partition_point(|&x| x < occupied.end as u32);
                    let out = &mut dst[y * stride + r.x..y * stride + r.right];
                    for (pixel, &sx) in out[l..end].iter_mut().zip(&idx[l..end]) {
                        *pixel = over(*pixel, &row[4 * sx as usize..], alpha)
                    }
                    continue;
                }
                if im.solid && previous == Some(sy) {
                    let at = y * stride + r.x;
                    dst.copy_within(at - stride..at - stride + r.width(), at);
                    continue;
                }
                previous = Some(sy);
                let row = &im.rgba[sy * im.stride * 4..];
                if repeat != 0 && im.solid {
                    let out = &mut dst[y * stride + r.x..y * stride + r.right];
                    let mut x = 0;
                    while x < out.len() {
                        let sx = (x + x0) / repeat;
                        let end = ((sx + 1) * repeat - x0).min(out.len());
                        let c = &row[4 * sx..];
                        out[x..end].fill(u32::from_be_bytes([255, c[0], c[1], c[2]]));
                        x = end
                    }
                    continue;
                }
                // Unit horizontal scale maps directly to contiguous source
                // pixels, even after clipping or cropping the placement.
                if im.source_width == im.width {
                    let out = &mut dst[y * stride + r.x..y * stride + r.right];
                    let pixels = &row[4 * x0..4 * (x0 + out.len())];
                    blend_row(out, pixels, alpha, im.solid);
                    continue;
                }
                let (mut sx, mut rem) = (xstart / den, xstart % den);
                for pixel in &mut dst[y * stride + r.x..y * stride + r.right] {
                    *pixel = over(*pixel, &row[4 * sx..4 * sx + 4], alpha);
                    // Advance the exact pixel-center quotient without per-pixel division.
                    rem += extra;
                    sx += step;
                    if rem >= den {
                        rem -= den;
                        sx += 1
                    }
                }
            }
        }
    }
}

#[test]
fn packed_channels_match_source_over() {
    for a in 0..=255u32 {
        for dst in [0, 0x80452f18, 0xffffffff, 0xff00ff00, 0xffe4aa75] {
            for src in [
                [255, 0, 191, a as u8],
                [0, 255, 0, a as u8],
                [1, 2, 3, a as u8],
            ] {
                let mut reference = 0;
                for (shift, c) in [src[2], src[1], src[0], 255].into_iter().enumerate() {
                    let b = (dst >> (shift * 8)) & 255;
                    let value = (u32::from(c) * a + b * (255 - a) + 127) / 255;
                    reference |= value << (shift * 8);
                }
                assert_eq!(over(dst, &src, true), reference);
            }
        }
    }
}

#[test]
fn scaled_layer_clips_to_damage_and_repairs_after_delete() {
    let mut s = Screen::new(12, 4);
    let mut parser = trout::Parser::new();
    let size = (128, 88);
    let mut old = None;
    let mut plan = Plan::default();
    parser.advance(
        &mut s,
        b"\x1b[2;3H\x1b_Ga=T,i=7,f=24,s=2,v=1,c=3,r=2,C=1;/wAAAP8A\x1b\\",
    );
    damage(&mut s, &mut old, &mut plan, size, false);
    let r = Rect {
        x: 24,
        y: 24,
        right: 54,
        bottom: 64,
    };
    assert_eq!(plan.rects(), &[r]);
    let mut dst = vec![0; 128 * 88];
    composite(&s, &mut dst, 128, &plan, true);
    for y in 0..88 {
        for x in 0..128 {
            let expected = if !(24..64).contains(&y) {
                0
            } else {
                match x {
                    24..39 => 0xffff0000,
                    39..54 => 0xff00ff00,
                    _ => 0,
                }
            };
            assert_eq!(dst[y * 128 + x], expected);
        }
    }
    let mut plan = Plan::default();
    damage(&mut s, &mut old, &mut plan, size, false);
    assert!(plan.rects().is_empty());
    let mut partial = vec![0; 128 * 88];
    composite(
        &s,
        &mut partial,
        128,
        &Plan::one(Rect {
            x: 38,
            y: 32,
            right: 41,
            bottom: 33,
        }),
        true,
    );
    assert_eq!(
        &partial[32 * 128 + 37..32 * 128 + 42],
        &[0, 0xffff0000, 0xff00ff00, 0xff00ff00, 0]
    );
    parser.advance(&mut s, b"\x1b_Ga=d,d=I,i=7\x1b\\");
    damage(&mut s, &mut old, &mut plan, size, false);
    assert_eq!(plan.rects(), &[r]);
    assert!(old.is_none());
}

#[test]
fn unscaled_source_keeps_horizontal_damage_offset() {
    let mut screen = Screen::new(12, 4);
    trout::Parser::new().advance(
        &mut screen,
        b"\x1b[2;3H\x1b_Ga=T,i=9,f=24,s=2,v=1,C=1;/wAAAP8A\x1b\\",
    );
    let mut pixels = vec![0; 128 * 88];
    composite(
        &screen,
        &mut pixels,
        128,
        &Plan::one(Rect {
            x: 25,
            y: 24,
            right: 26,
            bottom: 25,
        }),
        true,
    );
    assert_eq!(pixels[24 * 128 + 24], 0);
    assert_eq!(pixels[24 * 128 + 25], 0xff00ff00);
    assert_eq!(pixels.iter().filter(|&&p| p != 0).count(), 1);
}
#[test]
fn retained_image_replaces_only_changed_scanlines() {
    let mut s = Screen::new(10, 4);
    let mut p = trout::Parser::new();
    let mut old = None;
    for (data, expected) in [
        ("AAAAAAAAAAAA", 3),
        ("AAAA/wAAAAAA", 1),
        ("AAAA/wAAAAAA", 0),
        ("/wAA/wAA/wAA", 2),
    ] {
        p.advance(
            &mut s,
            format!("\x1b_Ga=T,i=3,C=1,f=24,s=1,v=3;{data}\x1b\\").as_bytes(),
        );
        let mut plan = Plan::default();
        damage(&mut s, &mut old, &mut plan, (108, 88), false);
        assert_eq!(
            plan.rects().iter().map(|r| r.height()).sum::<usize>(),
            expected
        );
        if expected == 1 {
            assert_eq!(plan.rects()[0].y, trout::appearance().pad + 1);
        }
    }
}

#[test]
fn runs_match_over() {
    for alpha in [true, false] {
        for solid in [true, false] {
            let bytes: Vec<_> = (0..1024)
                .flat_map(|i| {
                    [
                        i as u8,
                        43,
                        137,
                        if solid {
                            255
                        } else {
                            [255, 0, 93, 0, 255, 255, 0][i % 7]
                        },
                    ]
                })
                .collect();
            let mut output = vec![0x20304050; 1024];
            blend_row(&mut output, &bytes, alpha, solid);
            for (p, c) in output.into_iter().zip(bytes.chunks_exact(4)) {
                assert_eq!(p, over(0x20304050, c, alpha))
            }
        }
    }
}

#[test]
fn run_prefix_and_tail_match_individual_pixels() {
    for len in 0..=41 {
        let src: Vec<_> = (0..len + 5)
            .flat_map(|i| [56, 20, 37, [1, 255, 0, 127, 254][i / 7 % 5]])
            .collect();
        for alpha in [true, false] {
            let mut dst: Vec<u32> = (0..len as u32)
                .map(|i| i.wrapping_mul(0x69173a51))
                .collect();
            let expected: Vec<_> = dst
                .iter()
                .zip(src.chunks_exact(4))
                .map(|(&p, c)| over(p, c, alpha))
                .collect();
            blend_row(&mut dst, &src, alpha, false);
            assert_eq!(dst, expected);
        }
    }
}

#[test]
fn uniform_mixed_run() {
    for a in 0..=255 {
        let row = [134, 231, 78, a].repeat(17);
        for alpha in [false, true] {
            let mut d = vec![0x23168793; 17];
            blend_row(&mut d, &row, alpha, false);
            assert_eq!(d, vec![over(0x23168793, &row[..4], alpha); 17]);
        }
    }
}

#[test]
fn sparse_scaled_alpha_matches_center_sampling() {
    let mut s = Screen::new(12, 4);
    trout::Parser::new().advance(
        &mut s,
        b"\x1b_Ga=T,i=9,f=32,s=3,v=2,c=4,r=3,C=1;AAAAAP8AAP8AAAAAAAAAAAAAAAAAAAAA\x1b\\",
    );
    let layer = s.images.layers().next().unwrap();
    let area = Rect {
        x: 7,
        y: 9,
        right: 41,
        bottom: 51,
    };
    let mut dst = vec![0x80808080; 128 * 88];
    composite(&s, &mut dst, 128, &Plan::one(area), true);
    for y in area.y..area.bottom {
        for x in area.x..area.right {
            let sx = (2 * (x - 4) + 1) * 3 / (2 * layer.width);
            let sy = (2 * (y - 4) + 1) * 2 / (2 * layer.height);
            let i = 4 * (3 * sy + sx);
            assert_eq!(dst[y * 128 + x], over(0x80808080, &layer.rgba[i..], true));
        }
    }
}

// Keep an image's original sampling grid when a scroll
// clips off half of it, including on the next scroll in reverse.
#[test]
fn scroll_region_clips_scaled_picture() {
    let mut s = Screen::new(8, 6);
    let mut parser = trout::Parser::new();
    parser.advance(
        &mut s,
        b"\x1b[2;5r\x1b[2;1H\x1b_Ga=T,i=7,f=24,s=1,v=2,c=1,r=2,C=1;/wAAAP8A\x1b\\",
    );
    let check = |s: &Screen, rows: std::ops::Range<usize>, color| {
        let mut pixels = vec![0; 88 * 128];
        composite(s, &mut pixels, 88, &Plan::one(grid(s)), true);
        for y in 0..128 {
            assert_eq!(
                pixels[y * 88 + 4],
                if rows.contains(&y) { color } else { 0 },
                "y={y}"
            );
        }
    };
    parser.advance(&mut s, b"\x1b[5;1H\n");
    check(&s, 24..44, 0xff00ff00);
    parser.advance(&mut s, b"\x1b[2;1H\x1bM");
    check(&s, 44..64, 0xff00ff00);
    parser.advance(&mut s, b"\x1b[99S");
    assert_eq!(s.images.layers().count(), 0);
    parser.advance(
        &mut s,
        b"\x1b[4;1H\x1b_Ga=p,i=7,c=1,r=2,C=1\x1b\\\x1b[2;1H\x1bM",
    );
    check(&s, 84..104, 0xffff0000);
}
