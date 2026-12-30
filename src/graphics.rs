//! Direct Kitty graphics transport. No filesystem or shared-memory access.
use crate::Screen;
#[cfg(feature = "image-tiles")]
#[path = "tiles.rs"]
mod tiles;
use std::sync::Arc;

const LIMIT: usize = 8 << 20;
const MAX: usize = 64;

#[cfg(feature = "cold-images")]
#[path = "frozen.rs"]
mod frozen;
#[derive(Default)]
pub struct Graphics {
    pub decoded: usize,
    pending: Option<(Command, Vec<u8>)>,
    images: Vec<Image>,
    // Single unscaled replacement. Half-open source row interval.
    pub stripe: Option<[(usize, usize); 2]>,
    pub moved: bool,
    pub released: bool,
    pub release_bytes: usize,
    placements: Vec<Placement>,
    virtuals: Vec<Placement>,
    viewport: i32,
    pub changed: bool,
}
struct Image {
    #[cfg(feature = "cold-images")]
    frozen: Option<Box<frozen::Frozen>>,
    #[cfg(feature = "cold-images")]
    tried: bool,
    #[cfg(feature = "image-tiles")]
    cache: std::cell::RefCell<Option<Box<tiles::Pyramid>>>,
    id: u32,
    transient: bool,
    width: u32,
    height: u32,
    solid: bool,
    rgba: Arc<Vec<u8>>,
    png: Option<Arc<Vec<u8>>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Placement {
    // Half-open row limits relative to the original placement anchor.
    // Retain the original source and scale even for a subpixel source crop.
    clip_rows: [u32; 2],
    pid: u32,
    z: i32,
    crop: [u32; 4],
    generated: bool,
    id: u32,
    col: u32,
    row: i32,
    x: u32,
    y: i32,
    cols: u32,
    rows: u32,
}
#[derive(Default)]
struct Command {
    action: u8,
    pid: u32,
    z: i32,
    crop: [u32; 4],
    virtual_image: bool,
    id: u32,
    width: u32,
    height: u32,
    cols: u32,
    rows: u32,
    x: u32,
    y: u32,
    size: u32,
    format: u32,
    quiet: u32,
    more: bool,
    stay: bool,
    delete: u8,
    unsupported: bool,
    compressed: bool,
    candidate: Option<Arc<Vec<u8>>>,
    matched: usize,
    expanded: bool,
    alpha: Option<bool>,
}
type Outcome<T> = Result<T, &'static str>;
fn decode(c: &mut Command, payload: &[u8], out: &mut Vec<u8>) -> Outcome<()> {
    // Reject impossible raw frames before retaining the first chunk.
    // Compressed transfers and PNG have different wire and decoded sizes.
    if c.unsupported {
        return Err("ENOTSUP:option");
    }
    let limit = if matches!(c.action, b't' | b'T' | b'q') && c.format != 100 {
        if !matches!(c.format, 24 | 32) {
            return Err("EINVAL:format");
        }
        let expected = pixels(c.width, c.height)? * (c.format / 8) as usize;
        if c.compressed { LIMIT } else { expected }
    } else {
        LIMIT
    };
    if !c.compressed && c.candidate.is_none() && matches!(c.action, b't' | b'T' | b'q') {
        if c.format == 24 && (out.is_empty() || c.expanded) {
            if payload.len() % 4 == 0 && !payload.ends_with(b"=") {
                c.expanded = true;
                return crate::base64::rgb(payload, out, limit / 3 * 4);
            }
            if c.expanded {
                // A packet boundary splits an RGB triple. Restore wire layout.
                let n = out.len() / 4;
                for i in 0..n {
                    out.copy_within(i * 4..i * 4 + 3, i * 3)
                }
                out.truncate(n * 3);
                c.expanded = false;
            }
        }
        if c.format == 32 && (out.is_empty() || c.alpha.is_some()) {
            let start = out.len();
            crate::base64::decode(payload, out, limit, 4096)?;
            c.alpha = Some(
                c.alpha == Some(true)
                    || out[start..]
                        .iter()
                        .skip(3 - start % 4)
                        .step_by(4)
                        .any(|&v| v != 255),
            );
            return Ok(());
        }
    }
    crate::base64::decode(payload, out, limit, 4096)
}
fn parse(header: &str) -> Command {
    let mut c = Command {
        format: 32,
        action: b't',
        ..Default::default()
    };
    for kv in header.split(',').filter(|s| !s.is_empty()) {
        let Some((key, val)) = kv.split_once('=') else {
            c.unsupported = true;
            continue;
        };
        // Never alias a malformed image or placement ID to ID zero.
        let value = match key {
            "a" | "d" | "t" | "o" | "z" => 0,
            _ => match val.parse::<u32>() {
                Ok(n) => n,
                Err(_) => {
                    c.unsupported = true;
                    continue;
                }
            },
        };
        match key {
            "a" if val.len() == 1 && val.as_bytes()[0].is_ascii_alphabetic() => {
                c.action = val.as_bytes()[0]
            }
            "i" => c.id = value,
            "s" => c.width = value,
            "v" => c.height = value,
            "X" => c.x = value.min(9),
            "Y" => c.y = value.min(19),
            "S" => c.size = value,
            "c" => c.cols = value,
            "r" => c.rows = value,
            "q" => c.quiet = value,
            "m" => c.more = value == 1,
            "C" => c.stay = value == 1,
            "d" if val.len() == 1 && val.as_bytes()[0].is_ascii_alphabetic() => {
                c.delete = val.as_bytes()[0]
            }
            "f" => c.format = value,
            "t" if val == "d" => (),
            "o" if val == "z" => c.compressed = true,
            "p" => c.pid = value,
            "z" => match val.parse::<i32>() {
                Ok(z) => c.z = z,
                Err(_) => c.unsupported = true,
            },
            "U" if matches!(val, "0" | "1") => c.virtual_image = value == 1,
            "x" | "y" | "w" | "h" => {
                let index = match key {
                    "x" => 0,
                    "y" => 1,
                    "w" => 2,
                    _ => 3,
                };
                if let Ok(n) = val.parse() {
                    c.crop[index] = n
                } else {
                    c.unsupported = true
                }
            }
            _ => c.unsupported = true,
        }
    }
    c
}
fn pixels(w: u32, h: u32) -> Outcome<usize> {
    if w == 0 || h == 0 || w as u64 * h as u64 > (LIMIT / 4) as u64 {
        return Err("EINVAL:dimensions");
    }
    Ok(w as usize * h as usize)
}
impl Command {
    // Compare only against the most recent image. While the prefix matches,
    // data is a reusable packet buffer. Once it differs, materialize the
    // prefix exactly once and resume ordinary streaming.
    fn compare_packet(&mut self, data: &mut Vec<u8>) -> Outcome<()> {
        let Some(previous) = &self.candidate else {
            return Ok(());
        };
        let rgb = self.format == 24;
        let stride = if rgb { 3 } else { 4 };
        let size = previous.len() / 4 * stride;
        if data.len() > size - self.matched {
            return Err("ENOSPC:upload");
        }
        // RGBA packets can end between channels. Only an RGB match
        // requires an aligned prefix, since it synthesizes the alpha byte.
        let prefix = if rgb {
            self.matched / stride * 4
        } else {
            self.matched
        };
        let matches = if rgb {
            data.len().is_multiple_of(3)
                && data
                    .chunks_exact(3)
                    .zip(previous[prefix..].chunks_exact(4))
                    .all(|(a, b)| b == [a[0], a[1], a[2], 255])
        } else {
            data[..] == previous[prefix..prefix + data.len()]
        };
        if matches {
            self.matched += data.len();
            data.clear();
        } else {
            if prefix != 0 {
                let mut joined = Vec::with_capacity(self.matched + data.len());
                if rgb {
                    for pixel in previous[..prefix].chunks_exact(4) {
                        joined.extend_from_slice(&pixel[..3]);
                    }
                } else {
                    joined.extend_from_slice(&previous[..prefix]);
                }
                joined.extend_from_slice(data);
                *data = joined;
            }
            self.matched = 0;
            self.candidate = None;
        }
        Ok(())
    }
}

impl Screen {
    pub(crate) fn abort_graphics(&mut self) {
        if let Some((_, buf)) = self.images.pending.take() {
            self.images.release_bytes = self.images.release_bytes.saturating_add(buf.capacity());
            self.images.released = true;
        }
    }
    pub(crate) fn graphics(&mut self, bytes: &[u8]) {
        let mut fields = bytes.splitn(2, |&b| b == b';');
        let Ok(header) = std::str::from_utf8(fields.next().unwrap_or(&[])) else {
            self.abort_graphics();
            return;
        };
        let mut part = parse(header);
        let more = part.more;
        let invalid_part = part.unsupported;
        if part.action == b'd' {
            self.abort_graphics()
        }
        let (mut c, mut data) = if let Some(p) = self.images.pending.take() {
            p
        } else {
            if matches!(part.action, b'T' | b't')
                && !part.compressed
                && matches!(part.format, 24 | 32)
                && let Some(last) = self.images.images.last()
                && last.rgba.len() >= 65536
                && (last.width, last.height) == (part.width, part.height)
            {
                part.candidate = Some(Arc::clone(&last.rgba));
            }
            (part, vec![])
        };
        c.unsupported |= invalid_part;
        let result = decode(&mut c, fields.next().unwrap_or(&[]), &mut data).and_then(|()| {
            c.compare_packet(&mut data)?;
            if more {
                return Ok(());
            }
            self.image_command(&mut c, std::mem::take(&mut data))
        });
        if more && result.is_ok() {
            self.images.pending = Some((c, data));
            return;
        }
        if c.quiet >= 2 || (c.quiet == 1 && result.is_ok()) || c.id == 0 {
            return;
        }
        let msg = result.err().unwrap_or("OK");
        use std::io::Write;
        if c.pid == 0 {
            write!(self.replies, "\x1b_Gi={};{msg}\x1b\\", c.id).unwrap();
        } else {
            write!(self.replies, "\x1b_Gi={},p={};{msg}\x1b\\", c.id, c.pid).unwrap();
        }
    }
    fn image_command(&mut self, c: &mut Command, mut data: Vec<u8>) -> Outcome<()> {
        let g = &mut self.images;
        g.stripe = None;
        let mut patch = None;
        if c.action == b'd' {
            let all = matches!(c.delete, 0 | b'a' | b'A');
            if !all && !matches!(c.delete, b'i' | b'I') {
                return Err("ENOTSUP:delete");
            }
            // A visible delete is relative to the live grid even while the
            // user browses history. Virtual placements belong to their text.
            let ui = crate::appearance();
            let mut removed = [0; MAX];
            let mut count = 0;
            if all {
                g.placements.retain(|p| {
                    if p.generated || !p.intersects_grid(self.cols * ui.width, self.rows * ui.pitch)
                    {
                        return true;
                    }
                    removed[count] = p.id;
                    count += 1;
                    false
                });
            } else {
                let keep = |p: &Placement| p.id != c.id || (c.pid != 0 && c.pid != p.pid);
                let before = g.placements.len() + g.virtuals.len();
                g.placements.retain(keep);
                g.virtuals.retain(keep);
                // Only an unqualified ID delete can drop unplaced image data.
                if c.pid == 0 || g.placements.len() + g.virtuals.len() < before {
                    removed[0] = c.id;
                    count = 1;
                }
            }
            if count == 0 {
                return Ok(());
            }
            if c.delete.is_ascii_uppercase() {
                g.images.retain(|im| {
                    if !removed[..count].contains(&im.id)
                        || g.placements
                            .iter()
                            .chain(&g.virtuals)
                            .any(|p| p.id == im.id)
                    {
                        return true;
                    }
                    g.release_bytes = g.release_bytes.saturating_add(im.rgba.capacity());
                    g.released = true;
                    false
                });
            }
            g.collect_preview();
            g.changed = true;
            self.dirty.mark(self.origin);
            return Ok(());
        }
        if matches!(c.action, b'T' | b't' | b'q') {
            if c.compressed {
                let bound = match c.format {
                    24 => pixels(c.width, c.height)? * 3,
                    32 => pixels(c.width, c.height)? * 4,
                    100 => LIMIT,
                    _ => return Err("EINVAL:format"),
                };
                data = inflate(&data, bound)?
            }
            let received = c.matched
                + if c.expanded {
                    data.len() / 4 * 3
                } else {
                    data.len()
                };
            if c.size != 0 && c.size as usize != received {
                return Err("EINVAL:payload size");
            }
            let (width, height, rgba, png) = if c.format == 100 {
                if let Some(last) = g.images.last()
                    && !last.rgba.is_empty()
                    && last.png.as_deref() == Some(&data)
                {
                    (
                        last.width,
                        last.height,
                        Arc::clone(&last.rgba),
                        last.png.clone(),
                    )
                } else {
                    let image = crate::png::decode(&data, LIMIT)?;
                    pixels(image.width, image.height)?;
                    // Retain exact bytes only for very compact PNGs. Charge
                    // at most 1/64 of the logical decoded cache in total.
                    let png = (data.capacity() <= image.rgba.len() / 64).then(|| Arc::new(data));
                    (image.width, image.height, Arc::new(image.rgba), png)
                }
            } else {
                let n = pixels(c.width, c.height)?;
                if !matches!(c.format, 24 | 32) || received != n * (c.format / 8) as usize {
                    return Err("EINVAL:pixel count");
                }
                let rgba = if let Some(pixels) = c.candidate.take() {
                    pixels
                } else {
                    if c.format == 24 && !c.expanded {
                        data.reserve_exact(n);
                        data.resize(n * 4, 255);
                        for i in (0..n).rev() {
                            data.copy_within(3 * i..3 * i + 3, 4 * i);
                            data[4 * i + 3] = 255;
                        }
                    }
                    if data.capacity() > data.len() + 4096 {
                        data.shrink_to_fit();
                    }
                    Arc::new(data)
                };
                (c.width, c.height, rgba, None)
            };
            g.decoded = g.decoded.wrapping_add(rgba.len());
            let mut image = Image {
                #[cfg(feature = "cold-images")]
                frozen: None,
                #[cfg(feature = "cold-images")]
                tried: false,
                #[cfg(feature = "image-tiles")]
                cache: Default::default(),
                id: c.id,
                transient: c.id == 0 && c.action == b'T',
                width,
                height,
                solid: c.format == 24
                    || (c.format == 32
                        && c.alpha.map_or_else(
                            || rgba.chunks_exact(4).all(|p| p[3] == 255),
                            |alpha| !alpha,
                        )),
                rgba,
                png,
            };
            if c.action == b'q' {
                return Ok(());
            }
            if c.action == b'T' {
                crop(c.crop, &image)?;
            }
            let used = g
                .images
                .iter()
                .filter(|v| v.id != c.id)
                .map(|v| (v.width as usize * v.height as usize * 4).max(v.rgba.capacity()))
                .sum::<usize>();
            if used + image.rgba.capacity() > LIMIT
                && used + image.rgba.len() <= LIMIT
                && let Some(bytes) = Arc::get_mut(&mut image.rgba)
            {
                bytes.shrink_to_fit();
            }
            if used + image.rgba.capacity() > LIMIT
                || (g.images.len() >= MAX && g.get(c.id).is_none())
            {
                return Err("ENOSPC:cache");
            }
            if !g.changed
                && !g.moved
                && c.action == b'T'
                && c.stay
                && !c.virtual_image
                && g.virtuals.is_empty()
                && g.viewport == 0
                && let [old] = g.placements.as_slice()
                && old.id == c.id
                && old.cols == 0
                && old.rows == 0
                && old.row >= 0
                && old.crop == [0, 0, width, height]
                && let Some(previous) = g.get(c.id)
                && previous.width == width
                && previous.height == height
                && previous.rgba.len() == image.rgba.len()
            {
                let rows = height as usize;
                let stride = width as usize * 4;
                let pair = || {
                    previous
                        .rgba
                        .chunks_exact(stride)
                        .zip(image.rgba.chunks_exact(stride))
                };
                let first = if Arc::ptr_eq(&previous.rgba, &image.rgba) {
                    rows
                } else {
                    pair().take_while(|(a, b)| a == b).count()
                };
                let tail = pair()
                    .rev()
                    .take(rows - first)
                    .take_while(|(a, b)| a == b)
                    .count();
                let end = rows - tail;
                let mut spans = [(first, end), (end, end)];
                // Split once at an unchanged interior gap. More islands
                // degrade to conservative coverage of the remainder.
                if end > first + 2 {
                    let gap = first
                        + pair()
                            .skip(first)
                            .take(end - first)
                            .take_while(|(a, b)| a != b)
                            .count();
                    if gap < end {
                        let resume = gap
                            + pair()
                                .skip(gap)
                                .take(end - gap)
                                .take_while(|(a, b)| a == b)
                                .count();
                        spans = [(first, gap), (resume, end)];
                    }
                }
                patch = Some((*old, spans));
            }
            g.placements.retain(|p| p.id != c.id);
            g.virtuals.retain(|p| p.id != c.id);
            if let Some(old) = g.get(c.id) {
                g.release_bytes = g.release_bytes.saturating_add(old.rgba.capacity());
                g.released = true
            }
            g.images.retain(|im| im.id != c.id);
            g.images.push(image);
            g.changed = true;
            self.dirty.mark(self.origin);
            if c.action == b't' {
                return Ok(());
            }
        } else if c.action != b'p' {
            return Err("ENOTSUP:action");
        }
        let image = g.get(c.id).ok_or("ENOENT:image")?;
        let region = crop(c.crop, image)?;
        let replace = |p: &Placement| c.pid != 0 && p.id == c.id && p.pid == c.pid;
        let list = if c.virtual_image {
            &g.virtuals
        } else {
            &g.placements
        };
        if list.iter().filter(|p| !p.generated && !replace(p)).count() >= MAX {
            return Err("ENOSPC:placements");
        }
        g.moved = true;
        let placement = Placement {
            clip_rows: [0, u32::MAX],
            crop: region,
            z: c.z,
            pid: c.pid,
            generated: false,
            id: c.id,
            col: self.x as u32,
            row: self.y as i32,
            x: c.x,
            y: c.y as i32,
            cols: c.cols.min(65535),
            rows: c.rows.min(65535),
        };
        if let Some((prior, rows)) = patch
            && prior == placement
        {
            g.stripe = Some(rows);
        }
        let list = if c.virtual_image {
            &mut g.virtuals
        } else {
            &mut g.placements
        };
        list.retain(|p| !p.generated && !replace(p));
        placement.insert_into(list);
        self.dirty.mark(self.origin);
        if !c.stay && !c.virtual_image {
            let (_, _, w, h) = placement.rect(0);
            let x =
                (self.x + w.div_ceil(crate::appearance().width as u32) as usize).min(self.cols - 1);
            for _ in 1..h
                .div_ceil(crate::appearance().pitch as u32)
                .min(self.rows as u32)
            {
                self.lf()
            }
            self.goto(x, self.y);
        }
        Ok(())
    }
}
fn crop([x, y, w, h]: [u32; 4], im: &Image) -> Outcome<[u32; 4]> {
    if x >= im.width || y >= im.height {
        return Err("EINVAL:crop");
    }
    let length = |limit: u32, n: u32| if n == 0 { limit } else { limit.min(n) };
    Ok([x, y, length(im.width - x, w), length(im.height - y, h)])
}

impl Placement {
    fn insert_into(self, list: &mut Vec<Self>) {
        let index = list.partition_point(|p| (p.z, p.id) <= (self.z, self.id));
        list.insert(index, self);
    }

    fn intersects_grid(&self, width: usize, height: usize) -> bool {
        let (x, y, _, h) = self.rect(0);
        let span = self.visible(h);
        (x as usize) < width
            && !span.is_empty()
            && i64::from(y) + span.end as i64 > 0
            && i64::from(y) + (span.start as i64) < height as i64
    }

    fn visible(&self, height: u32) -> std::ops::Range<usize> {
        let pitch = crate::appearance().pitch as u32;
        let offset = |row: u32| {
            row.saturating_mul(pitch)
                .saturating_sub(self.y as u32)
                .min(height) as usize
        };
        offset(self.clip_rows[0])..offset(self.clip_rows[1])
    }

    fn rect(&self, viewport: i32) -> (u32, i32, u32, u32) {
        let ui = crate::appearance();
        let x = (self.col * ui.width as u32).saturating_add(self.x);
        let y = ((self.row + viewport) * ui.pitch as i32).saturating_add(self.y);
        let [_, _, sw, sh] = self.crop;
        let w = self.cols * ui.width as u32;
        let h = self.rows * ui.pitch as u32;
        // Infer a missing axis from the crop, with the same cell limit as
        // an explicit dimension. Recompute after a zoom or scale change.
        let scaled = |n: u32, src: u32, den: u32, cell: usize| {
            let num = u64::from(n) * u64::from(src) + u64::from(den / 2);
            (num / u64::from(den)).clamp(1, 65535 * cell as u64) as u32
        };
        let (w, h) = match (w, h) {
            (0, 0) => (sw, sh),
            (0, h) => (scaled(h, sw, sh, ui.width), h),
            (w, 0) => (w, scaled(w, sh, sw, ui.pitch)),
            size => size,
        };
        (x, y, w, h)
    }
}
impl Graphics {
    // At most 64 live records. A flat directory stays empty until the first upload.
    fn get(&self, id: u32) -> Option<&Image> {
        self.images.iter().find(|im| im.id == id)
    }

    fn collect_preview(&mut self) {
        if !self
            .placements
            .iter()
            .chain(&self.virtuals)
            .any(|p| p.id == 0)
        {
            let n = self.images.len();
            self.images.retain(|im| {
                if im.transient {
                    self.release_bytes = self.release_bytes.saturating_add(im.rgba.capacity())
                }
                !im.transient
            });
            if self.images.len() != n {
                self.released = true;
                self.changed = true;
            }
        }
    }
    pub(crate) fn scroll_region(
        &mut self,
        top: usize,
        bottom: usize,
        down: bool,
        count: usize,
        history: Option<usize>,
    ) {
        if self.placements.is_empty() {
            return;
        }
        let pitch = crate::appearance().pitch as i64;
        let delta = count.min(bottom - top) as i32 * if down { 1 } else { -1 };
        let mut moved = false;
        let before = self.placements.len();
        self.placements.retain_mut(|p| {
            // Placeholder placements are regenerated from their text cells.
            if p.generated {
                return false;
            }
            let (_, y, _, h) = p.rect(0);
            let visible = p.visible(h);
            if (history.is_none() && i64::from(y) + (visible.start as i64) < top as i64 * pitch)
                || i64::from(y) + visible.end as i64 > bottom as i64 * pitch
            {
                return true;
            }
            moved = true;
            p.row += delta;
            let limit = |edge: usize| (edge as i32 - p.row).max(0) as u32;
            if let Some(rows) = history {
                return i64::from(y)
                    + visible.end as i64
                    + (rows as i64 + i64::from(delta)) * pitch
                    > 0;
            }
            if down {
                p.clip_rows[1] = p.clip_rows[1].min(limit(bottom));
            } else {
                p.clip_rows[0] = p.clip_rows[0].max(limit(top));
            }
            !p.visible(h).is_empty()
        });
        if moved || self.placements.len() != before {
            self.moved = true;
            self.stripe = None;
            if self.placements.len() != before {
                self.collect_preview();
            }
        }
    }
    pub(crate) fn scroll(&mut self, dy: i32, history: usize) {
        if self.placements.is_empty() {
            return;
        }
        self.stripe = None;
        self.moved = true;
        for p in &mut self.placements {
            if !p.generated && (dy <= 0 || p.row >= 0) {
                p.row += dy
            }
        }
        let n = self.placements.len();
        self.placements.retain(|p| {
            let (_, y, _, h) = p.rect(history as i32);
            !p.generated && y as i64 + p.visible(h).end as i64 > 0 && p.row < 65536
        });
        if n != self.placements.len() {
            self.collect_preview()
        }
    }
    // Preserve logical cache charges and all placements. Only immutable,
    // already-validated PNGs have a reconstructible pixel allocation.
    #[cfg(feature = "idle-buffers")]
    fn residency(&mut self, rows: usize, idle: bool) {
        let bottom = rows as i64 * crate::appearance().pitch as i64;
        for im in &mut self.images {
            if idle == im.rgba.is_empty() {
                continue;
            }
            #[cfg(not(feature = "cold-images"))]
            if im.png.is_none() {
                continue;
            }
            if im.width as u64 * (im.height as u64) < 16384 {
                continue;
            }
            let visible = self.placements.iter().any(|p| {
                if p.id != im.id {
                    return false;
                }
                let (_, y, _, h) = p.rect(self.viewport);
                let span = p.visible(h);
                y as i64 + (span.start as i64) < bottom && y as i64 + span.end as i64 > 0
            });
            #[cfg(feature = "cold-images")]
            if im.png.is_none() {
                if idle
                    && !visible
                    && !im.tried
                    && im.rgba.len() <= 4 * 1024 * 1024
                    && Arc::strong_count(&im.rgba) == 1
                {
                    im.tried = true;
                    if let Some(f) = frozen::Frozen::pack(&im.rgba, im.width as usize) {
                        im.frozen = Some(Box::new(f));
                        im.rgba = Arc::default();
                        #[cfg(feature = "image-tiles")]
                        im.cache.take();
                    }
                } else if visible
                    && !idle
                    && let Some(f) = im.frozen.take()
                {
                    im.rgba = Arc::new(f.thaw(im.width as usize, im.height as usize));
                    im.tried = false;
                    self.changed = true;
                }
                continue;
            }
            let Some(png) = &im.png else { continue };
            if idle && !visible {
                #[cfg(feature = "image-tiles")]
                {
                    im.cache.take();
                }
                im.rgba = Arc::default();
            } else if !idle
                && visible
                && let Ok(decoded) = crate::png::decode(png, LIMIT)
                && (decoded.width, decoded.height) == (im.width, im.height)
            {
                im.rgba = Arc::new(decoded.rgba);
                self.changed = true;
            }
        }
    }

    pub(crate) fn reclaim(&mut self) {
        if self.images.is_empty() {
            self.images = Vec::new();
            self.placements = Vec::new();
            self.virtuals = Vec::new();
        }
    }
    pub(crate) fn anchors(&self, hist: usize) -> Vec<(usize, usize, Option<(usize, usize)>)> {
        self.placements
            .iter()
            .map(|p| {
                (
                    hist.saturating_add_signed(p.row as isize + p.clip_rows[0] as isize),
                    p.col as usize,
                    None,
                )
            })
            .collect()
    }
    pub(crate) fn reanchor(
        &mut self,
        positions: &[(usize, usize, Option<(usize, usize)>)],
        top: usize,
        history: usize,
    ) {
        for (p, (_, _, pos)) in self.placements.iter_mut().zip(positions) {
            if let Some((row, col)) = pos {
                p.row = *row as i32 - top as i32 - p.clip_rows[0] as i32;
                p.col = *col as u32;
            }
        }
        self.scroll(0, history);
    }
    pub(crate) fn clear(&mut self) {
        self.moved |= !self.placements.is_empty();
        self.placements.retain(|p| {
            let (_, y, _, h) = p.rect(0);
            !p.generated && y as i64 + p.visible(h).end as i64 <= 0
        });
        self.collect_preview()
    }
    pub fn layers(&self) -> impl Iterator<Item = Layer<'_>> {
        self.placements.iter().filter_map(|p| {
            let (x, y, w, h) = p.rect(self.viewport);
            let im = self.get(p.id).unwrap();
            if im.rgba.is_empty() {
                return None;
            }
            Some(Layer {
                #[cfg(feature = "tile-budget")]
                quota: (64 / self.images.len().max(1)).clamp(1, 16),
                #[cfg(feature = "image-tiles")]
                cache: (p.crop == [0, 0, im.width, im.height]).then_some(&im.cache),
                solid: im.solid,
                x: x as usize,
                y: y as isize,
                width: w as usize,
                height: h as usize,
                visible_y: p.visible(h),
                source_width: p.crop[2] as usize,
                source_height: p.crop[3] as usize,
                stride: im.width as usize,
                rgba: &im.rgba[((p.crop[1] * im.width + p.crop[0]) * 4) as usize..],
            })
        })
    }
}

pub struct Layer<'a> {
    #[cfg(feature = "tile-budget")]
    quota: usize,
    #[cfg(feature = "image-tiles")]
    cache: Option<&'a std::cell::RefCell<Option<Box<tiles::Pyramid>>>>,
    pub x: usize,
    pub y: isize,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    pub visible_y: std::ops::Range<usize>,
    pub source_width: usize,
    pub source_height: usize,
    pub solid: bool,
    pub rgba: &'a [u8],
}

crate::optional::library!(Zlib,c"libz.so.1",{
    uncompress:unsafe extern "C" fn(*mut u8,*mut libc::c_ulong,*const u8,libc::c_ulong)->i32,
});
fn inflate(bytes: &[u8], bound: usize) -> Outcome<Vec<u8>> {
    let z = Zlib::get().ok_or("ENOTSUP:zlib")?;
    let mut dst = vec![0; bound];
    let mut n = bound as libc::c_ulong;
    if unsafe { (z.uncompress)(dst.as_mut_ptr(), &mut n, bytes.as_ptr(), bytes.len() as _) } != 0 {
        return Err("EINVAL:zlib");
    }
    dst.truncate(n as usize);
    dst.shrink_to_fit();
    Ok(dst)
}

#[test]
fn direct_transport() {
    let mut s = Screen::new(10, 4);
    let mut p = crate::Parser::new();
    for packet in [
        "a=q,i=1,s=1,v=1,S=3,f=24;AP8A",
        "a=T,i=2,s=2,v=1,f=24,m=1;/wAA",
        "m=0;AP8A",
        "a=t,i=3,f=100;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg",
        "a=t,i=4,f=32,s=1,v=1,o=z;eJxj+M/wHwAEAAH/",
        "a=p,i=3",
    ] {
        for b in format!("\x1b_G{packet}\x1b\\").bytes() {
            p.advance(&mut s, &[b])
        }
    }
    assert_eq!(s.images.images.len(), 3);
    assert_eq!(s.images.placements.len(), 2);
    assert_eq!(
        s.images.get(2).unwrap().rgba.as_slice(),
        [255, 0, 0, 255, 0, 255, 0, 255]
    );
    assert_eq!(s.images.get(3).unwrap().rgba.as_slice(), [255, 0, 0, 255]);
    assert_eq!(s.images.get(4).unwrap().rgba.as_slice(), [0, 255, 0, 255]);
    assert!(s.replies.starts_with(b"\x1b_Gi=1;OK\x1b\\"));
    s.replies.clear();
    s.graphics(b"a=q,i=12,t=f;AAAA");
    assert!(s.replies.starts_with(b"\x1b_Gi=12;ENOTSUP"));
    assert!(pixels(u32::MAX, u32::MAX).is_err());
    assert!(decode(&mut parse("f=100"), b"====", &mut vec![]).is_err());
}

#[test]
fn anonymous_preview_drops_when_scrolled_away() {
    let mut s = Screen::new(12, 4);
    s.graphics(b"a=T,i=4,C=1,f=24,s=1,v=1;AP8A");
    s.graphics(b"a=T,C=1,f=24,s=1,v=1;/wAA");
    assert_eq!(s.images.images.len(), 2);
    s.images.scroll(-1, 0);
    assert!(s.images.get(0).is_none() && s.images.released);
    assert!(s.images.get(4).is_some());
}

include!("diacritics.rs");
impl Screen {
    // Reconstruct visible placeholder runs only when a virtual image exists.
    // Retain the same 64-draw ceiling as ordinary placements.
    #[cfg(feature = "idle-buffers")]
    pub(crate) fn trim_images(&mut self) {
        self.images.residency(self.rows, true);
    }
    pub fn prepare_images(&mut self) {
        #[cfg(feature = "tile-budget")]
        {
            // 64 KiB of sample payload across every cached image. Revoke
            // old grants before rendering when the number of images changes.
            let quota = (64 / self.images.images.len().max(1)).clamp(1, 16);
            for im in &mut self.images.images {
                if let Some(cache) = im.cache.get_mut() {
                    cache.limit(quota)
                }
            }
        }
        let offset = self.offset() as i32;
        let g = &mut self.images;
        if g.viewport != offset {
            g.stripe = None;
            g.viewport = offset;
            g.moved = true;
        }
        if g.virtuals.is_empty() {
            #[cfg(feature = "idle-buffers")]
            g.residency(self.rows, false);
            return;
        }
        g.placements.retain(|p| !p.generated);
        g.moved = true;
        let mut draws = std::mem::take(&mut g.placements);
        'rows: for y in 0..self.rows {
            let row = self.view_row(y);
            let mut x = 0;
            while x < row.len() {
                if draws.len() == MAX {
                    break 'rows;
                }
                let cell = &row[x];
                let start = x;
                x += 1;
                if cell.ch != '\u{10eeee}' {
                    continue;
                }
                let coordinates = |mark: char| {
                    let mut chars = self.suffix(mark).unwrap_or("").chars();
                    let index = |ch: char| MARKS.binary_search(&(ch as u32)).ok().map(|i| i as u32);
                    (
                        index(chars.next().unwrap_or(mark)),
                        chars.next().and_then(index),
                        chars.next().and_then(index),
                    )
                };
                let (r, c, hi) = coordinates(cell.mark);
                let id = cell.fg | (hi.unwrap_or(0) << 24);
                let Some(mut p) = self.images.virtuals.iter().find(|p| p.id == id).copied() else {
                    continue;
                };
                let r = r.unwrap_or(0);
                let c = c.unwrap_or(0);
                if r >= p.rows || c >= p.cols {
                    continue;
                }
                while x < row.len() && x - start < (p.cols - c) as usize {
                    let next = &row[x];
                    if next.ch != cell.ch || next.fg != cell.fg {
                        break;
                    }
                    let (nr, nc, nh) = coordinates(next.mark);
                    if nr.is_some_and(|n| n != r)
                        || nc.is_some_and(|n| n != c + (x - start) as u32)
                        || nh.is_some_and(|n| n != hi.unwrap_or(0))
                    {
                        break;
                    }
                    x += 1;
                }
                let slice = |size: u32, start: u32, len: u32, total: u32| {
                    let at = |n: u32| ((n as u64 * size as u64) / total as u64) as u32;
                    (at(start), (at(start + len) - at(start)).max(1))
                };
                let (dx, w) = slice(p.crop[2], c, (x - start) as u32, p.cols);
                let (dy, h) = slice(p.crop[3], r, 1, p.rows);
                p.crop = [p.crop[0] + dx, p.crop[1] + dy, w, h];
                p.col = start as u32;
                p.row = y as i32 - offset;
                p.cols = (x - start) as u32;
                p.rows = 1;
                p.generated = true;
                p.insert_into(&mut draws);
            }
        }
        self.images.placements = draws;
        #[cfg(feature = "idle-buffers")]
        self.images.residency(self.rows, false);
    }
}

#[test]
fn clipped_layers_and_virtual_runs() {
    let mut s = Screen::new(12, 4);
    s.graphics(b"a=T,i=8,p=4,z=2,f=24,s=2,v=1,x=1,w=99,C=1;/wAAAP8A");
    s.graphics(b"a=p,i=8,p=1,z=1,C=1");
    assert_eq!(s.images.placements[0].pid, 1);
    assert_eq!(s.images.placements[1].crop, [1, 0, 1, 1]);
    s.graphics(b"a=p,i=8,p=1,z=3,C=1");
    assert_eq!(s.images.placements.len(), 2);
    assert_eq!(s.images.placements[1].pid, 1);
    s.graphics(b"a=p,i=8,x=2");
    assert_eq!(s.images.placements.len(), 2);
    s.graphics(b"a=d,d=i,i=8");
    s.graphics(b"a=p,i=8,U=1,c=2,r=1");
    crate::Parser::new().advance(
        &mut s,
        "\x1b[38;2;0;0;8m\u{10eeee}\u{305}\u{10eeee}".as_bytes(),
    );
    s.prepare_images();
    assert_eq!(s.images.placements.len(), 1);
    assert_eq!(s.images.placements[0].cols, 2);
    assert_eq!(s.images.placements[0].crop, [0, 0, 2, 1]);
}

#[cfg(feature = "history")]
#[test]
fn history_follows_placement() {
    let mut s = Screen::new(8, 2);
    s.graphics(b"a=T,C=1,f=24,s=1,v=1;/wAA");
    crate::Parser::new().advance(&mut s, b"one\r\ntwo\r\nthree");
    s.browse(1);
    s.prepare_images();
    assert_eq!(s.images.placements[0].rect(s.images.viewport).1, 0);
    crate::Parser::new().advance(&mut s, b"\x1b[3J");
    assert!(s.images.placements.is_empty() && s.images.images.is_empty());
}

#[test]
fn cancelled_image_drops_pending_bytes() {
    let mut s = Screen::new(8, 2);
    let mut p = crate::Parser::new();
    for bad in [vec![0xff], vec![b'x'; 8193], vec![0x18]] {
        p.advance(&mut s, b"\x1b_Ga=T,i=7,f=24,s=2,v=1,m=1;/wAA\x1b\\");
        assert!(s.images.pending.is_some());
        p.advance(&mut s, b"\x1b_G");
        p.advance(&mut s, &bad);
        p.advance(&mut s, b"\x1b\\");
        assert!(s.images.pending.is_none());
        assert!(s.images.images.is_empty());
    }
}

#[test]
fn synchronized_placeholder_insert_and_remove() {
    let mut s = Screen::new(12, 4);
    let mut p = crate::Parser::new();
    s.graphics(b"a=T,i=8,f=24,s=1,v=1,U=1,c=1,r=1,C=1;/wAA");
    for _ in 0..3 {
        p.advance(
            &mut s,
            "\x1b[?2026h\r\x1b[38;2;0;0;8m\u{10eeee}\u{305}".as_bytes(),
        );
        assert!(s.synchronized());
        p.advance(&mut s, b"\x1b[?2026l");
        s.prepare_images();
        assert_eq!(s.images.placements.len(), 1);
        assert!(s.images.placements[0].generated);
        p.advance(&mut s, b"\x1b[?2026h\x1b[2K\x1b[?2026l");
        s.prepare_images();
        assert!(s.images.placements.is_empty());
    }
}

#[test]
fn invalid_uploads_never_retain_payload() {
    let mut s = Screen::new(6, 3);
    for _ in 0..1024 {
        for header in ["s=0,v=1", "s=4294967295,v=4294967295", "s=1,v=1"] {
            s.graphics(format!("a=T,i=1,q=2,m=1,f=24,{header};AAAAAAAA").as_bytes());
            assert!(s.images.pending.is_none());
            assert!(s.images.images.is_empty() && s.images.placements.is_empty());
        }
    }
    s.graphics(b"a=T,i=1,f=24,s=1,v=1;/wAA");
    assert_eq!(s.images.images.len(), 1);
    s.graphics(b"a=d,d=A");
    s.reclaim();
    assert_eq!(
        s.images.images.capacity() + s.images.placements.capacity(),
        0
    );
}

#[test]
fn overflowing_id_cannot_alias_or_extend_a_transfer() {
    let mut s = Screen::new(8, 4);
    s.graphics(b"a=T,s=1,v=1,f=24,C=1;/wAA");
    assert_eq!(s.images.placements.len(), 1);
    s.graphics(b"a=p,i=10000000000;");
    s.graphics(b"a=d,d=I,i=10000000000;");
    assert_eq!(s.images.placements.len(), 1);
    assert!(s.images.get(0).is_some());
    s.graphics(b"a=T,i=7,s=2,v=1,f=24,m=1;/wAA");
    assert!(s.images.pending.is_some());
    s.graphics(b"i=10000000000,m=1;AP8A");
    assert!(s.images.pending.is_none());
    assert!(s.images.get(7).is_none());
}

#[test]
fn duplicate_packets_share_only_complete_identical_pixels() {
    let mut s = Screen::new(10, 4);
    let mut first = parse("a=t,i=1,f=32,s=128,v=128");
    let bytes = vec![255; 65536];
    s.image_command(&mut first, bytes.clone()).unwrap();
    let prior = s.images.get(1).unwrap().rgba.clone();
    for id in [2, 3] {
        let mut command = parse(&format!("a=t,i={id},f=24,s=128,v=128,m=1"));
        command.candidate = Some(prior.clone());
        let mut packet = vec![255; 3072];
        for _ in 0..15 {
            command.compare_packet(&mut packet).unwrap();
            assert!(packet.is_empty());
            packet.resize(3072, 255);
        }
        if id == 3 {
            packet[3071] = 42;
        }
        command.compare_packet(&mut packet).unwrap();
        s.image_command(&mut command, packet).unwrap();
        let pixels = &s.images.get(id).unwrap().rgba;
        assert_eq!(Arc::ptr_eq(pixels, &prior), id == 2);
        let mut expected = bytes.clone();
        if id == 3 {
            expected[65534] = 42
        }
        assert_eq!(pixels.as_slice(), expected);
    }
    s.graphics(b"a=d,d=I,i=1");
    assert_eq!(s.images.get(2).unwrap().rgba.as_slice(), bytes);
}

#[test]
fn candidate_packet_boundaries_and_failed_replacement() {
    let mut s = Screen::new(10, 4);
    let mut c = parse("a=t,i=1,f=32,s=128,v=128");
    s.image_command(&mut c, vec![255; 65536]).unwrap();
    let old = s.images.get(1).unwrap().rgba.clone();
    // A partial RGB pixel forces fallback. The packet can end mid-pixel.
    s.graphics(b"a=t,i=1,f=24,s=128,v=128,m=1;////");
    s.graphics(b"m=1;/w==");
    let (cmd, prefix) = s.images.pending.as_ref().unwrap();
    assert!(cmd.candidate.is_none());
    assert_eq!(prefix, &[255; 4]);
    s.graphics(b"m=0;");
    assert!(Arc::ptr_eq(&old, &s.images.get(1).unwrap().rgba));
    s.graphics(b"a=t,i=1,f=32,s=128,v=128,m=1;////");
    assert_eq!(s.images.pending.as_ref().unwrap().0.matched, 3);
    s.graphics(b"m=0;!!!!");
    assert!(s.images.pending.is_none());
    assert!(Arc::ptr_eq(&old, &s.images.get(1).unwrap().rgba));
    let mut cmd = Command {
        format: 32,
        candidate: Some(old),
        matched: 65535,
        ..Default::default()
    };
    assert!(cmd.compare_packet(&mut vec![255; 2]).is_err());
}

#[cfg(all(test, feature = "idle-buffers", feature = "history"))]
#[test]
fn offscreen_png_restores_from_retained_encoding() {
    let mut s = Screen::new(40, 10);
    s.graphics(b"a=T,f=100,i=4,C=1;iVBORw0KGgoAAAANSUhEUgAAAIAAAACACAYAAADDPmHLAAAAVklEQVR4nO3BMQEAAADCoPVPbQwfoAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAOBvAI8AAT4ZY7sAAAAASUVORK5CYII=");
    let pixels = s.images.get(4).unwrap().rgba.clone();
    crate::Parser::new().advance(&mut s, &[10; 29]);
    s.reclaim();
    assert!(s.images.get(4).unwrap().rgba.is_empty());
    assert_eq!(s.images.layers().count(), 0);
    s.browse(20);
    s.prepare_images();
    assert_eq!(s.images.get(4).unwrap().rgba, pixels);
    assert_eq!(s.images.layers().count(), 1);
}

#[cfg(feature = "cold-images")]
#[test]
fn frozen_placement_restores_with_crop() {
    let mut s = Screen::new(40, 10);
    let rgba = vec![195; 4 * 128 * 128];
    let mut c = Command {
        action: b'T',
        format: 32,
        id: 31,
        width: 128,
        height: 128,
        stay: true,
        crop: [7, 10, 64, 64],
        ..Default::default()
    };
    s.image_command(&mut c, rgba.clone()).unwrap();
    s.images.placements[0].row = -32;
    s.reclaim();
    assert!(s.images.images[0].rgba.is_empty());
    s.images.placements[0].row = 0;
    s.prepare_images();
    assert_eq!(*s.images.images[0].rgba, rgba);
    assert_eq!(s.images.layers().next().unwrap().source_width, 64);
}

#[test]
fn packet_splits_preserve_partial_pixels() {
    let mut s = Screen::new(12, 4);
    s.graphics(b"a=t,i=7,f=24,s=2,v=1,m=1;/wAA");
    s.graphics(b"m=1;AA==");
    s.graphics(b"m=0;/wA=");
    assert_eq!(
        &**s.images.get(7).unwrap().rgba,
        &[255, 0, 0, 255, 0, 255, 0, 255]
    );
    s.graphics(b"a=t,i=8,f=32,s=2,v=1,m=1;AAAA");
    s.graphics(b"m=0;/wAAAAA=");
    assert!(!s.images.get(8).unwrap().solid);
    let prior = Arc::new(vec![1, 2, 3, 4, 5, 6, 7, 8]);
    for split in 1..8 {
        let mut c = Command {
            candidate: Some(prior.clone()),
            format: 32,
            ..Default::default()
        };
        c.compare_packet(&mut prior[..split].to_vec()).unwrap();
        let mut suffix = prior[split..].to_vec();
        suffix[0] = 0;
        c.compare_packet(&mut suffix).unwrap();
        let mut want = prior.as_ref().clone();
        want[split] = 0;
        assert_eq!(suffix, want);
    }
}

#[test]
fn partial_scroll_keeps_crossing_and_outside_images_stationary() {
    let mut s = Screen::new(8, 8);
    let mut parser = crate::Parser::new();
    s.graphics(b"a=t,i=8,f=24,s=1,v=1;/wAA");
    for row in [1, 2, 4, 6, 8] {
        parser.advance(&mut s, format!("\x1b[{row};1H").as_bytes());
        s.graphics(b"a=p,i=8,c=1,r=2,C=1");
    }
    let rows = |s: &Screen| {
        s.images
            .placements
            .iter()
            .map(|p| p.row)
            .collect::<Vec<_>>()
    };
    parser.advance(&mut s, b"\x1b[3;6r\x1b[4;1H\x1b[L\x1b[M");
    assert_eq!(rows(&s), [0, 1, 3, 5, 7]);
    parser.advance(&mut s, b"\x1b[6;1H\x1bD");
    assert_eq!(rows(&s), [0, 1, 2, 5, 7]);
    parser.advance(&mut s, b"\x1b[99T");
    assert_eq!(rows(&s), [0, 1, 5, 7]);
}

#[cfg(feature = "history")]
#[test]
fn pinned_footer_and_scrolled_images_keep_their_anchors() {
    let mut s = Screen::new(8, 4);
    let mut p = crate::Parser::new();
    s.graphics(b"a=t,i=8,f=24,s=1,v=1;/wAA");
    for row in [1, 4] {
        p.advance(&mut s, format!("\x1b[{row};1H").as_bytes());
        s.graphics(b"a=p,i=8,c=1,r=1,C=1");
    }
    p.advance(&mut s, b"\x1b[1;3r\x1b[3;1H\n\n");
    assert_eq!(s.images.placements[0].row, -2);
    assert_eq!(s.images.placements[1].row, 3);
    s.browse(2);
    s.prepare_images();
    assert_eq!(s.images.placements[0].rect(s.images.viewport).1, 0);
    p.advance(&mut s, b"\x1b[3J");
    assert_eq!(s.images.placements.len(), 1);
    assert_eq!(s.images.placements[0].row, 3);
}

#[test]
fn placement_replies_identify_the_request_across_packet_boundaries() {
    let data = b"\x1b_Ga=T,i=7,p=3,s=1,v=1,f=24,C=1;/wAA\x1b\\\x1b_Ga=p,i=8,p=4\x1b\\\x1b_Ga=p,i=7,p=5,q=1,C=1\x1b\\";
    for split in 0..=data.len() {
        let mut s = Screen::new(20, 5);
        let mut parser = crate::Parser::new();
        parser.advance(&mut s, &data[..split]);
        parser.advance(&mut s, &data[split..]);
        assert_eq!(
            s.replies,
            b"\x1b_Gi=7,p=3;OK\x1b\\\x1b_Gi=8,p=4;ENOENT:image\x1b\\"
        );
    }
}

#[test]
fn invalid_delete_selectors_cannot_clear_images() {
    let mut s = Screen::new(20, 5);
    s.graphics(b"a=T,i=7,s=1,v=1,f=24,C=1;/wAA");
    for bad in ["a=d,d=All", "a=d,d=", "a=delete,d=A"] {
        s.graphics(bad.as_bytes());
        assert_eq!(s.images.layers().count(), 1, "{bad}");
    }
}

#[test]
fn equal_depth_images_stack_by_id_across_virtual_and_direct_placements() {
    let mut s = Screen::new(20, 5);
    s.graphics(b"a=T,i=9,s=1,v=1,f=24,C=1;/wAA");
    s.graphics(b"a=T,i=3,s=1,v=1,f=24,C=1;/wAA");
    s.graphics(b"a=T,i=7,s=1,v=1,f=24,U=1,c=1,r=1;/wAA");
    s.graphics(b"a=T,i=12,s=1,v=1,f=24,z=-1,C=1;/wAA");
    crate::Parser::new().advance(&mut s, "\x1b[38;2;0;0;7m\u{10eeee}".as_bytes());
    s.prepare_images();
    let order: Vec<_> = s.images.placements.iter().map(|p| p.id).collect();
    assert_eq!(order, [12, 3, 7, 9]);
}

#[test]
fn single_axis_placement_preserves_cropped_aspect_ratio_and_cursor() {
    let mut s = Screen::new(30, 10);
    s.graphics(b"a=t,i=9,s=2,v=1,f=24;/wAAAP8A");
    s.graphics(b"a=p,i=9,c=8");
    let first = s.images.layers().next().unwrap();
    assert_eq!((first.width, first.height), (80, 40));
    assert_eq!((s.x, s.y), (8, 1));
    s.graphics(b"a=p,i=9,r=2,x=1");
    let second = s.images.layers().last().unwrap();
    assert_eq!((second.width, second.height), (40, 40));
    assert_eq!((s.x, s.y), (12, 2));
    crate::zoom(64);
    let first = s.images.layers().next().unwrap();
    assert_eq!((first.width, first.height), (160, 80));
    crate::zoom(32);
}

#[test]
fn deleting_an_unknown_placement_keeps_stored_pixels() {
    let mut s = Screen::new(8, 3);
    s.graphics(b"a=t,i=7,f=24,s=1,v=1;/wAA");
    s.graphics(b"a=d,d=I,i=7,p=9");
    s.graphics(b"a=p,i=7,p=2,C=1");
    assert_eq!(s.images.layers().count(), 1);
    s.graphics(b"a=p,i=7,p=3,C=1");
    s.graphics(b"a=d,d=I,i=7,p=2");
    assert_eq!(s.images.layers().count(), 1);
    s.graphics(b"a=d,d=I,i=7,p=3");
    assert!(s.images.get(7).is_none());
}

#[test]
fn visible_delete_keeps_unplaced_and_virtual_images() {
    let mut s = Screen::new(8, 3);
    s.graphics(b"a=t,i=1,f=24,s=1,v=1;/wAA");
    s.graphics(b"a=T,i=2,f=24,s=1,v=1,U=1,c=1,r=1;/wAA");
    s.graphics(b"a=T,i=3,f=24,s=1,v=1,C=1;/wAA");
    s.graphics(b"a=d,d=A");
    assert!(s.images.get(3).is_none());
    assert!(s.images.get(1).is_some());
    assert_eq!(s.images.virtuals.len(), 1);
    s.graphics(b"a=d,d=I,i=1");
    assert!(s.images.get(1).is_none());
}

#[cfg(feature = "history")]
#[test]
fn visible_delete_preserves_offscreen_history_even_when_browsing() {
    let mut s = Screen::new(8, 2);
    s.graphics(b"a=T,i=7,p=1,C=1,f=24,s=1,v=1;/wAA");
    crate::Parser::new().advance(&mut s, b"one\r\ntwo\r\nthree");
    s.graphics(b"a=p,i=7,p=2,C=1");
    s.browse(1);
    s.prepare_images();
    s.graphics(b"a=d,d=A");
    assert_eq!(s.images.placements.len(), 1);
    assert_eq!(s.images.placements[0].pid, 1);
    assert_eq!(s.images.layers().next().unwrap().y, 0);
    s.graphics(b"a=d,d=I,i=7");
    assert!(s.images.get(7).is_none());
}

#[test]
fn visible_delete_uses_clipped_bounds_and_releases_only_the_last_reference() {
    let mut s = Screen::new(8, 3);
    s.graphics(b"a=T,i=1,p=1,f=24,s=1,v=1,C=1;/wAA");
    s.images.placements[0].row = -1;
    s.graphics(b"a=p,i=1,p=2,r=2,c=1,C=1");
    s.images.placements[1].row = -1;
    s.graphics(b"a=d,d=A");
    assert_eq!(s.images.placements.len(), 1);
    assert_eq!(s.images.placements[0].pid, 1);
    assert!(!s.images.released);
    s.graphics(b"a=d,d=I,i=1");
    assert!(s.images.released && s.images.release_bytes >= 4);
}

#[test]
fn visible_delete_at_capacity_keeps_pixels_for_later_put() {
    let mut s = Screen::new(8, 3);
    s.graphics(b"a=t,i=7,f=24,s=1,v=1;/wAA");
    for _ in 0..MAX {
        s.graphics(b"a=p,i=7,C=1");
    }
    assert_eq!(s.images.placements.len(), MAX);
    s.graphics(b"a=d,d=a");
    assert!(s.images.placements.is_empty());
    s.graphics(b"a=p,i=7,C=1");
    assert_eq!(s.images.layers().count(), 1);
}
