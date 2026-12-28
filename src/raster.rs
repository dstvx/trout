//! Integrate flattened outlines over pixel rows. Each row stores signed
//! coverage differences, so an edge never walks its entire right suffix.
use crate::text::{H, W};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

const WIDTH: usize = 2 * W;
type Point = (f32, f32);

struct Mask<const N: usize = { WIDTH + 1 }, const M: usize = H> {
    diff: [[f32; N]; M],
    scale: f32,
    left: f32,
    baseline: f32,
    anchors: (f32, f32),
    pen: Point,
    start: Point,
}
impl<const N: usize, const M: usize> Mask<N, M> {
    fn point(&self, x: f32, y: f32) -> Point {
        let h = y * self.scale;
        let (lower, upper) = self.anchors;
        // At 16 ppem a small optical overshoot can tint an entire extra
        // row. Fit only the outside of the three alignment zones.
        let h = if lower == 0. {
            h
        } else if (-0.25..0.).contains(&h) {
            0.
        } else if h <= 0. {
            h
        } else if h <= lower {
            h * (lower.round() / lower)
        } else if h <= lower + 0.25 {
            lower.round()
        } else if h < upper {
            lower.round() + (h - lower) * ((upper.round() - lower.round()) / (upper - lower))
        } else {
            upper.round() + if h <= upper + 0.25 { 0. } else { h - upper }
        };
        (self.left + x * self.scale, self.baseline - h)
    }
    fn edge(&mut self, end: Point) {
        let (mut a, mut b) = (self.pen, end);
        self.pen = end;
        let sign = if a.1 > b.1 {
            std::mem::swap(&mut a, &mut b);
            -1.
        } else {
            1.
        };
        let top = a.1.max(0.);
        let bottom = b.1.min(M as f32);
        if top >= bottom {
            return;
        }
        let slope = (b.0 - a.0) / (b.1 - a.1);
        let mut y = top;
        let mut x = a.0 + (top - a.1) * slope;
        let event = top as usize..bottom.ceil() as usize;
        for j in event {
            let next = bottom.min((j + 1) as f32);
            let end = if next == b.1 {
                b.0
            } else {
                a.0 + (next - a.1) * slope
            };
            strip(&mut self.diff[j], x.min(end), x.max(end), sign * (next - y));
            // The final difference is beyond the visible samples. Reuse
            // that sentinel as the event flag for the integration pass.
            self.diff[j][N - 1] = 1.;
            x = end;
            y = next;
        }
    }
    fn finish(&self, out: &mut [u8], width: usize, bold: bool) {
        self.finish_stride(out, width, bold, 2 * trout::appearance().width);
    }
    fn finish_stride(&self, out: &mut [u8], width: usize, bold: bool, stride: usize) {
        for (line, dst) in self.diff.iter().zip(out.chunks_exact_mut(stride)) {
            debug_assert!(width < N);
            if line[N - 1] == 0. {
                continue;
            }
            let mut sum = 0f32;
            for x in 0..width {
                sum += line[x];
                let a = (sum.abs() * 255. + 0.5) as u8;
                dst[x] = dst[x].max(a);
                if bold && x + 1 < width {
                    dst[x + 1] = dst[x + 1].max(((u16::from(a) * 2 + 1) / 3) as u8)
                }
            }
        }
    }
}
// For a pixel [i,i+1], the area to the right of a sloping edge is
// a full-height plateau up to x=i followed by a linear ramp down to zero.
// Integrate both pieces before differencing. Negative x matters for slices.
fn strip(row: &mut [f32], lo: f32, hi: f32, dy: f32) {
    let first = lo as usize;
    if first >= row.len() - 1 {
        return;
    }
    if hi <= 0. {
        row[0] += dy;
        return;
    }
    if lo >= 0. && hi <= (first + 1) as f32 {
        let right = dy * ((lo - first as f32) + (hi - first as f32)) * 0.5;
        row[first] += dy - right;
        row[first + 1] += right;
        return;
    }
    let stop = (hi.ceil() as usize).min(row.len() - 1);
    let scale = dy / (hi - lo);
    let mut prev = 0.;
    for (i, delta) in row.iter_mut().enumerate().take(stop).skip(first) {
        let left = i as f32;
        let a = lo.max(left);
        let b = hi.min(left + 1.);
        let area = scale * ((a - lo) + (b - a) * ((left + 1. - a) + (left + 1. - b)) * 0.5);
        *delta += area - prev;
        prev = area;
    }
    row[stop] += dy - prev;
}

fn steps(a: Point, b: Point, c: Point) -> usize {
    let bend = (a.0 - 2. * b.0 + c.0)
        .abs()
        .max((a.1 - 2. * b.1 + c.1).abs());
    (bend * 4.).sqrt().ceil().clamp(1., 32.) as usize
}
impl<const N: usize, const M: usize> OutlineBuilder for Mask<N, M> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.pen = self.point(x, y);
        self.start = self.pen
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.edge(self.point(x, y))
    }
    fn close(&mut self) {
        self.edge(self.start)
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.pen, self.point(x1, y1), self.point(x, y));
        // Test the actual stationary point only for an ambiguous
        // control hull. Keep a conservative margin for f32 flattening.
        #[cfg(feature = "curve-bounds")]
        if (a.1 < -1. && c.1 < -1.) || (a.1 > M as f32 + 1. && c.1 > M as f32 + 1.) {
            let (p, q, r) = (a.1 as f64, b.1 as f64, c.1 as f64);
            let t = (p - q) / (p - 2. * q + r);
            let mid = if t > 0. && t < 1. {
                (1. - t) * (1. - t) * p + 2. * t * (1. - t) * q + t * t * r
            } else {
                p
            };
            if p.abs().max(q.abs()).max(r.abs()) < 65536.
                && (p.max(r).max(mid) < -1. || p.min(r).min(mid) > M as f64 + 1.)
            {
                self.pen = c;
                return;
            }
        }
        let n = steps(a, b, c);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1. - t;
            let mix = |a, b, c| u * u * a + 2. * u * t * b + t * t * c;
            self.edge((mix(a.0, b.0, c.0), mix(a.1, b.1, c.1)));
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b, c, d) = (
            self.pen,
            self.point(x1, y1),
            self.point(x2, y2),
            self.point(x, y),
        );
        let n = steps(a, b, c) + steps(b, c, d);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1. - t;
            let mix = |a, b, c, d| {
                u * u * u * a + 3. * u * u * t * b + 3. * u * t * t * c + t * t * t * d
            };
            self.edge((mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1)));
        }
    }
}

pub fn draw(face: &Face<'_>, ch: char, center: bool, width: usize, bold: bool, out: &mut [u8]) {
    let id = face.glyph_index(ch).unwrap_or(GlyphId(0));
    let scale = trout::appearance().half_px as f32 * 0.5 / face.units_per_em() as f32;
    let left = if center {
        face.glyph_bounding_box(id).map_or(0., |r| {
            (width as f32 - (r.x_min as f32 + r.x_max as f32) * scale) * 0.5
        })
    } else {
        // Use the advance, preserving side bearings across the run.
        face.glyph_hor_advance(id).map_or(0., |adv| {
            ((width as f32 - adv as f32 * scale) * 0.5).clamp(-0.5, 0.5)
        })
    };
    glyph(face, id, left, width, bold, out)
}
pub fn glyph(face: &Face<'_>, id: GlyphId, left: f32, width: usize, bold: bool, out: &mut [u8]) {
    let ui = trout::appearance();
    match ui.half_px {
        12..=32 => rasterize::<21, 20>(face, id, left, width, bold, out),
        33..=64 => rasterize::<41, 40>(face, id, left, width, bold, out),
        _ => rasterize::<91, 90>(face, id, left, width, bold, out),
    }
}
#[inline(never)]
fn rasterize<const N: usize, const M: usize>(
    face: &Face<'_>,
    id: GlyphId,
    left: f32,
    width: usize,
    bold: bool,
    out: &mut [u8],
) {
    let height = trout::appearance().height as f32;
    let scale = trout::appearance().half_px as f32 * 0.5 / face.units_per_em() as f32;
    let mut mask = Mask {
        diff: [[0.; N]; M],
        scale,
        left,
        // Older monospace fonts can omit OS/2 height fields. Recover
        // alignment zones from the outline on cache misses only.
        anchors: match (
            face.x_height().filter(|h| *h > 0).or_else(|| {
                face.glyph_bounding_box(face.glyph_index('x')?)
                    .map(|r| r.y_max)
            }),
            face.capital_height().filter(|h| *h > 0).or_else(|| {
                face.glyph_bounding_box(face.glyph_index('H')?)
                    .map(|r| r.y_max)
            }),
        ) {
            (Some(x), Some(cap))
                if face
                    .glyph_bounding_box(id)
                    .is_some_and(|r| (r.y_max as f32 - r.y_min as f32) * scale >= 4.)
                    && x as f32 * scale >= 4.
                    && (cap as f32 - x as f32) * scale >= 2. =>
            {
                (x as f32 * scale, cap as f32 * scale)
            }
            _ => (0., 0.),
        },
        baseline: ((height + (face.ascender() as f32 + face.descender() as f32) * scale) * 0.5)
            .round()
            .clamp(height * 0.60, height * 0.85),
        pen: (0., 0.),
        start: (0., 0.),
    };
    if face.outline_glyph(id, &mut mask).is_some() {
        mask.finish(out, width, bold)
    }
}

#[test]
fn fractional_edges_and_hole() {
    let mut m = Mask {
        diff: [[0.; WIDTH + 1]; H],
        scale: 1.,
        left: 0.,
        baseline: 15.,
        anchors: (0., 0.),
        pen: (0., 0.),
        start: (0., 0.),
    };
    for x in [0.5, 3., 5.5, 2.] {
        let (y, end) = if x == 0.5 || x == 3. {
            (0., 1.)
        } else {
            (1., 0.)
        };
        m.pen = (x, y);
        m.edge((x, end));
    }
    let mut pixels = [0; WIDTH * H];
    m.finish(&mut pixels, WIDTH, false);
    assert_eq!(&pixels[..7], &[128, 255, 0, 255, 255, 128, 0]);
}

#[test]
fn integrated_strips_match_clamped_ramp() {
    // Independent antiderivative of clamp(x,0,1), evaluated at both ends.
    fn integral(x: f64) -> f64 {
        if x <= 0. {
            0.
        } else if x <= 1. {
            x * x / 2.
        } else {
            x - 0.5
        }
    }
    for a in -9..=89 {
        for b in a..=89 {
            let (lo, hi) = (a as f64 / 4., b as f64 / 4.);
            let mut row = [0.; WIDTH + 1];
            strip(&mut row, lo as f32, hi as f32, -0.75);
            let mut sum = 0.;
            for (i, delta) in row[..WIDTH].iter().enumerate() {
                sum += f64::from(*delta);
                let r = (i + 1) as f64;
                let avg = if a == b {
                    (r - lo).clamp(0., 1.)
                } else {
                    (integral(r - lo) - integral(r - hi)) / (hi - lo)
                };
                assert!((sum + 0.75 * avg).abs() < 1e-6, "{a} {b} {i}");
            }
        }
    }
}

#[test]
fn thin_stem_and_scratch_payload() {
    assert_eq!(size_of::<Mask>() + WIDTH * H, 2116);
    let mut m = Mask {
        diff: [[0.; WIDTH + 1]; H],
        scale: 1.,
        left: 0.,
        baseline: 15.,
        anchors: (0., 0.),
        pen: (0., 0.),
        start: (0., 0.),
    };
    // A band above the first old sample at 1/16 of a row.
    m.edge((0., 1. / 32.));
    m.pen = (1., 1. / 32.);
    m.edge((1., 0.));
    let mut pixels = [0; WIDTH * H];
    m.finish(&mut pixels, WIDTH, false);
    assert_eq!(pixels[0], 8);
    assert!(pixels[1..].iter().all(|&x| x == 0));
}

#[test]
fn grid_fit_limits_overshoot() {
    let m = Mask {
        diff: [[0.; WIDTH + 1]; H],
        scale: 1.,
        left: 0.,
        baseline: 15.,
        anchors: (8.8, 11.36),
        pen: (0., 0.),
        start: (0., 0.),
    };
    assert_eq!(m.point(2., -0.15), (2., 15.));
    assert_eq!(m.point(2., -3.), (2., 18.));
    assert_eq!(m.point(2., 8.95), (2., 6.));
    assert_eq!(m.point(2., 11.5), (2., 4.));
    assert!(m.point(2., 14.).1 < 2.);
}

// Rasterize a window into the full outline, never a scale²-sized bitmap.
#[cfg(feature = "graphemes")]
pub fn scaled(
    face: &Face<'_>,
    ch: char,
    layout: u16,
    bold: bool,
    dst: &mut [u8],
    frac: u16,
    run: Option<&crate::scaled::Run>,
) {
    let ui = trout::appearance();
    let (s, w, dx, dy) = trout::Cell {
        sizing: layout,
        ..Default::default()
    }
    .tile()
    .unwrap();
    let id = face.glyph_index(ch).unwrap_or(GlyphId(0));
    let rows = if cfg!(feature = "symbols") {
        ui.pitch.min(2 * ui.height)
    } else {
        ui.height
    };
    let stride = if cfg!(feature = "symbols") {
        ui.width
    } else {
        2 * ui.width
    };

    let ratio = if frac == 0 {
        1.
    } else {
        (frac & 15) as f32 / ((frac >> 4) & 15) as f32
    };
    let align = |gap: f32, shift: u32| match (frac >> shift) & 3 {
        1 => gap,
        2 => gap * 0.5,
        _ => 0.,
    };
    let single = [(id, 0., 0.)];
    let (glyphs, advance) = if let Some(run) = run {
        (run.glyphs.as_slice(), run.advance)
    } else {
        (&single[..], face.glyph_hor_advance(id).unwrap_or(0) as f32)
    };
    let full = (ui.width * w * s) as f32;
    let height = (rows * s) as f32;
    let scale = (ui.half_px as f32 * 0.5 * s as f32 * ratio / face.units_per_em() as f32)
        .min(full / advance.max(1.));
    let area = (full * ratio).max(advance * scale).min(full);
    let origin = align(full - area, 8) + (area - advance * scale) * 0.5 - (dx * ui.width) as f32;
    let base = (align(height * (1. - ratio), 10)
        + (height * ratio + (face.ascender() as f32 + face.descender() as f32) * scale) * 0.5)
        .round()
        - (dy * rows) as f32;
    for &(id, x, y) in glyphs {
        let left = origin + x * scale;
        let baseline = base - y * scale;
        // Cull before zeroing a mask or walking any outline. Allow one pixel
        // on either side for antialiasing and synthetic bold.
        if let Some(b) = face.glyph_bounding_box(id)
            && (left + b.x_max as f32 * scale < -1.
                || left + b.x_min as f32 * scale > ui.width as f32 + 1.
                || baseline - b.y_min as f32 * scale < -1.
                || baseline - b.y_max as f32 * scale > rows as f32 + 1.)
        {
            continue;
        }
        let mut region = Region {
            scale,
            left,
            baseline,
            rows,
            stride,
            width: ui.width,
            bold,
            dst,
        };
        match ui.half_px {
            12..=32 => region.render::<11, 40>(face, id),
            33..=64 => region.render::<21, 80>(face, id),
            _ => region.render::<46, 180>(face, id),
        }
    }
}
#[cfg(feature = "graphemes")]
struct Region<'a> {
    scale: f32,
    left: f32,
    baseline: f32,
    rows: usize,
    stride: usize,
    width: usize,
    bold: bool,
    dst: &'a mut [u8],
}
#[cfg(feature = "graphemes")]
impl Region<'_> {
    #[inline(never)]
    fn render<const N: usize, const M: usize>(&mut self, face: &Face<'_>, id: GlyphId) {
        let mut mask = Mask {
            diff: [[0.; N]; M],
            scale: self.scale,
            left: self.left,
            baseline: self.baseline,
            anchors: (0., 0.),
            pen: (0., 0.),
            start: (0., 0.),
        };
        if face.outline_glyph(id, &mut mask).is_some() {
            mask.finish_stride(
                &mut self.dst[..self.stride * self.rows],
                self.width,
                self.bold,
                self.stride,
            );
        }
    }
}
