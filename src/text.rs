#[cfg(feature = "shared-glyphs")]
#[path = "shared.rs"]
mod shared;
use crate::Result;
use std::{collections::HashMap, path::PathBuf};
use trout::{Cell, Screen, Style};
use ttf_parser::Face;

pub const W: usize = 10;
pub const H: usize = 20;
const SLOTS: usize = 2048;
#[cfg(test)]
const STRIDE: usize = 2 * W * H;
pub(crate) fn stride() -> usize {
    let ui = trout::appearance();
    (2 * ui.width * ui.height).next_multiple_of(4)
}
fn slots(s: &Screen) -> usize {
    // One blank slot plus at most one mask per visible cell. Round
    // to a cache group so small changes of geometry can reuse storage.
    (s.cols * s.rows + 1).next_multiple_of(64).min(SLOTS)
}
pub fn atlas_bytes(s: &Screen) -> usize {
    let bytes = slots(s) * stride();
    #[cfg(feature = "color-emoji")]
    let bytes = bytes + crate::emoji::bytes();
    bytes
}
pub fn font_path(path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = path {
        return Ok(path);
    }
    #[cfg(feature = "font-cache")]
    return crate::font_cache::resolve(discover);
    #[cfg(not(feature = "font-cache"))]
    discover()
}
fn discover() -> Result<PathBuf> {
    #[cfg(feature = "fontconfig")]
    {
        let out = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", "monospace"])
            .output()
            .map_err(|e| format!("install fontconfig or pass --font FILE: {e}"))?;
        if out.status.success() && !out.stdout.is_empty() {
            use std::os::unix::ffi::OsStringExt;
            return Ok(std::ffi::OsString::from_vec(out.stdout).into());
        }
    }
    Err("supply a monospace font via --font FILE or TROUT_FONT".into())
}

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct Glyph(char, char, bool, u8, bool, Option<(u16, u16)>, u16);

// Keep ordinary ASCII masks out of the hash table. Zero is reserved for
// blanks, so a lookup needs neither a presence bitmap nor a hash.
struct Slots {
    ascii: [u32; 94],
    used: usize,
    other: HashMap<Glyph, u32>,
    free: Vec<u16>,
}
impl Default for Slots {
    fn default() -> Self {
        Self {
            ascii: [0; 94],
            used: 0,
            other: HashMap::new(),
            free: Vec::new(),
        }
    }
}
impl Slots {
    fn ascii(key: &Glyph) -> Option<usize> {
        let Glyph(ch, '\0', false, 0, false, None, 0) = *key else {
            return None;
        };
        ch.is_ascii_graphic().then(|| ch as usize - 33)
    }
    fn get(&self, key: &Glyph) -> Option<u32> {
        if let Some(i) = Self::ascii(key) {
            let addr = self.ascii[i];
            (addr != 0).then_some(addr)
        } else {
            self.other.get(key).copied()
        }
    }
    fn insert(&mut self, key: Glyph, value: u32) {
        if let Some(i) = Self::ascii(&key) {
            self.used += usize::from(self.ascii[i] == 0);
            self.ascii[i] = value;
        } else {
            self.other.insert(key, value);
        }
    }
    fn clear(&mut self) {
        self.ascii.fill(0);
        self.used = 0;
        self.other.clear();
        self.free.clear();
    }
    #[cold]
    fn sweep(&mut self, cells: &[u8], stride: usize) {
        let mut live = [0u64; SLOTS / 64];
        for cell in cells.chunks_exact(12) {
            let word = u32::from_ne_bytes(cell[..4].try_into().unwrap());
            if word & (1 << 30) != 0 {
                continue;
            }
            let addr = (word & 0x1fff_ffff) as usize * 4;
            let i = addr.saturating_sub(cells.len()) / stride;
            if i < SLOTS {
                live[i / 64] |= 1 << (i % 64);
            }
        }
        let free = &mut self.free;
        let mut keep = |addr: u32| {
            let i = (addr & 0x1fff_ffff) as usize * 4 / stride;
            if live[i / 64] & (1 << (i % 64)) != 0 {
                return true;
            }
            free.push(i as u16);
            false
        };
        self.other.retain(|_, addr| keep(*addr));
        for addr in &mut self.ascii {
            if *addr != 0 && !keep(*addr) {
                *addr = 0;
                self.used -= 1;
            }
        }
    }
    fn allocate(
        &mut self,
        cells: &[u8],
        stride: usize,
        limit: usize,
        swept: &mut bool,
    ) -> Option<usize> {
        if self.len() + 1 >= limit && !*swept {
            self.sweep(cells, stride);
            *swept = true;
        }
        self.free
            .pop()
            .map(usize::from)
            .or_else(|| (self.len() + 1 < limit).then_some(self.len() + 1))
    }
    fn len(&self) -> usize {
        self.used + self.other.len()
    }
}
#[cfg(feature = "metrics")]
#[derive(Default)]
pub struct Metrics {
    pub frames: u64,
    cell_bytes: u64,
    masks: u64,
    mask_bytes: u64,
}
#[cfg(feature = "metrics")]
impl Drop for Metrics {
    fn drop(&mut self) {
        eprintln!(
            "trout-metrics frames={} cell_bytes={} masks={} mask_bytes={}",
            self.frames, self.cell_bytes, self.masks, self.mask_bytes
        );
    }
}
pub struct Text<'a> {
    #[cfg(feature = "ink-bounds")]
    pub(crate) ink: Vec<[u8; 3]>,
    #[cfg(feature = "desktop")]
    pub ui: crate::ui::Ui,
    #[cfg(feature = "metrics")]
    pub metrics: Metrics,
    font: Face<'a>,
    #[cfg(feature = "mono-advance")]
    common_advance: Option<u16>,
    #[cfg(any(feature = "shared-glyphs", feature = "mono-advance"))]
    cache_pending: bool,
    #[cfg(feature = "shared-glyphs")]
    shared: Option<shared::Cache>,
    #[cfg(feature = "font-metadata")]
    ascii_map: [u8; 12],
    pub soft: bool,
    #[cfg(feature = "bold-font")]
    bold: Option<Box<Face<'a>>>,
    #[cfg(feature = "shaping")]
    shape: crate::shape::Shaper<'a>,
    #[cfg(feature = "color-emoji")]
    emoji: crate::emoji::Emoji,
    #[cfg(feature = "fallback")]
    fallback: crate::fallback::Fallback,
    invalid: bool,
    slots: Slots,
    // Screen-local cluster IDs can be reused after a reset or alternate screen.
    #[cfg(feature = "graphemes")]
    run: Option<Box<crate::scaled::Run>>,
    marks: Vec<(Box<str>, u16)>,
}
impl<'a> Text<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        let font = Face::parse(bytes, 0).map_err(|e| format!("invalid font: {e:?}"))?;
        Ok(Self {
            #[cfg(feature = "desktop")]
            ui: Default::default(),
            #[cfg(feature = "ink-bounds")]
            ink: Vec::new(),
            #[cfg(feature = "mono-advance")]
            common_advance: None,
            #[cfg(any(feature = "shared-glyphs", feature = "mono-advance"))]
            cache_pending: true,
            font,
            #[cfg(feature = "shared-glyphs")]
            shared: None,
            #[cfg(feature = "font-metadata")]
            ascii_map: [0; 12],
            soft: true,
            #[cfg(feature = "bold-font")]
            bold: None,
            #[cfg(feature = "metrics")]
            metrics: Default::default(),
            #[cfg(feature = "shaping")]
            shape: crate::shape::Shaper::new(bytes),
            #[cfg(feature = "color-emoji")]
            emoji: Default::default(),
            #[cfg(feature = "fallback")]
            fallback: Default::default(),
            invalid: true,
            slots: Slots::default(),
            #[cfg(feature = "graphemes")]
            run: None,
            marks: Vec::new(),
        })
    }
    #[cfg(feature = "bold-font")]
    pub fn with_bold(mut self, bytes: Option<&'a [u8]>) -> Result<Self> {
        if let Some(bytes) = bytes {
            self.bold = Some(Box::new(
                Face::parse(bytes, 0).map_err(|e| format!("invalid bold font: {e:?}"))?,
            ));
            #[cfg(feature = "shaping")]
            self.shape.set_bold(bytes);
        }
        Ok(self)
    }
    pub fn invalidate(&mut self) {
        self.invalid = true;
        self.slots.clear();
        self.marks.clear();
        #[cfg(feature = "graphemes")]
        {
            self.run = None;
        }
        #[cfg(feature = "color-emoji")]
        self.emoji.invalidate();
    }
    // No font scan or cache file is needed for a blank first frame.
    #[cfg(any(feature = "shared-glyphs", feature = "mono-advance"))]
    fn prepare_cache(&mut self) {
        self.cache_pending = false;
        #[cfg(feature = "shared-glyphs")]
        let shared = shared::Cache::open(self.font.raw_face().data);
        #[cfg(feature = "font-metadata")]
        let ascii_map = shared.as_ref().map_or([0; 12], |c| c.coverage(&self.font));
        #[cfg(feature = "mono-advance")]
        {
            self.common_advance = {
                let measure = || {
                    let w = self.font.glyph_hor_advance(self.font.glyph_index('!')?)?;
                    (34..=126u8)
                        .all(|c| {
                            self.font
                                .glyph_index(c as char)
                                .and_then(|id| self.font.glyph_hor_advance(id))
                                == Some(w)
                        })
                        .then_some(w)
                };
                #[cfg(feature = "shared-glyphs")]
                if let Some(cache) = &shared {
                    cache.advance(measure)
                } else {
                    measure()
                }
                #[cfg(not(feature = "shared-glyphs"))]
                measure()
            }
        }
        #[cfg(feature = "shared-glyphs")]
        {
            self.shared = shared
        }
        #[cfg(feature = "font-metadata")]
        {
            self.ascii_map = ascii_map
        }
    }
    // Keep the common 16 px path on a 400-byte scratch tile. Larger tiles
    // live in a separate frame.
    #[inline(never)]
    fn cache_tile<const CAP: usize>(&mut self, key: Glyph, dst: &mut [u8]) -> bool {
        #[cfg(any(feature = "shared-glyphs", feature = "mono-advance"))]
        if self.cache_pending {
            self.prepare_cache()
        }
        let mut scratch = [0; CAP];
        let mask = &mut scratch[..dst.len()];
        #[cfg(feature = "shared-glyphs")]
        let index = self.shared.as_ref().and_then(|_| {
            let ui = trout::appearance();
            (key.0.is_ascii_graphic()
                && key == Glyph(key.0, '\0', false, 0, false, None, 0)
                && self.soft
                && (ui.width, ui.height, ui.half_px) == (10, 20, 32)
                && mask.len() == 400
                && {
                    #[cfg(feature = "font-metadata")]
                    {
                        let i = key.0 as usize - 33;
                        self.ascii_map[i / 8] & (1 << (i % 8)) != 0
                    }
                    #[cfg(not(feature = "font-metadata"))]
                    {
                        self.font.glyph_index(key.0).is_some()
                    }
                })
            .then_some(key.0 as u8)
        });
        #[cfg(feature = "shared-glyphs")]
        if let (Some(cache), Some(ch)) = (&self.shared, index)
            && cache.read(ch, mask)
        {
            dst.copy_from_slice(mask);
            return false;
        }
        let tiled = self.raster(key, mask);
        #[cfg(feature = "shared-glyphs")]
        if let (Some(cache), Some(ch)) = (&self.shared, index)
            && !tiled
        {
            cache.write(ch, mask)
        }
        dst.copy_from_slice(mask);
        tiled
    }
    fn raster(
        &mut self,
        Glyph(ch, mark, bold, mask, wide, shaped, _layout): Glyph,
        dst: &mut [u8],
    ) -> bool {
        dst.fill(0);
        #[cfg(feature = "images")]
        if ch == '\u{10eeee}' {
            return false;
        }
        let width = trout::appearance().width * if wide { 2 } else { 1 };
        #[cfg(feature = "symbols")]
        if _layout == 0 && mark == '\0' && !wide && shaped.is_none() && crate::symbols::supports(ch)
        {
            let ui = trout::appearance();
            let rows = ui.pitch.min(2 * ui.height);
            crate::symbols::draw(ch, dst, width, rows, ui.height);
            decorate(dst, width, width, rows, mask);
            return true;
        }
        #[cfg(not(feature = "symbols"))]
        // Horizontal rules span the cell exactly. Font outlines can leave
        // partially covered rows on both sides of an otherwise solid bar.
        if _layout == 0 && matches!(ch, '─' | '━') && mark == '\0' && !wide && shaped.is_none()
        {
            horizontal_rule(dst, width, trout::appearance().height, ch == '━');
            finish_mask(dst, width, mask & !Style::ITALIC, false);
            return false;
        }
        #[cfg(feature = "graphemes")]
        let original_bold = bold;
        let font = &self.font;
        #[cfg(feature = "bold-font")]
        let (font, bold) = match (bold, self.bold.as_deref()) {
            (true, Some(face)) if shaped.is_some() || face.glyph_index(ch).is_some() => {
                (face, false)
            }
            _ => (font, bold),
        };
        #[cfg(feature = "graphemes")]
        if _layout != 0 {
            #[cfg(feature = "fallback")]
            let fallback = if font.glyph_index(ch).is_none() {
                self.fallback.face(ch)
            } else {
                None
            };
            #[cfg(feature = "fallback")]
            let font = fallback.as_ref().unwrap_or(font);
            let mut single = [0; 4];
            let (suffix, frac) = match self.marks.get((mark as usize).wrapping_sub(0xf0000)) {
                Some((v, f)) => (v.as_ref(), *f),
                None if mark != '\0' => (&*mark.encode_utf8(&mut single), 0),
                _ => ("", 0),
            };
            let run = (!suffix.is_empty()).then(|| {
                crate::scaled::Run::get(&mut self.run, font, (ch, mark, original_bold), suffix)
            });
            crate::raster::scaled(font, ch, _layout, bold, dst, frac, run);
            return true;
        }
        if let Some((id, slice)) = shaped {
            crate::raster::glyph(
                font,
                ttf_parser::GlyphId(id),
                -(slice as f32) * trout::appearance().width as f32,
                width,
                bold,
                dst,
            );
        } else {
            let suffix = self.marks.get((mark as usize).wrapping_sub(0xf0000));
            let mut single = [0; 4];
            let marks = suffix.map_or_else(|| &*mark.encode_utf8(&mut single), |(s, _)| s.as_ref());
            for c in std::iter::once(ch).chain(marks.chars().filter(|&c| {
                !matches!(c,'\u{200c}'|'\u{200d}'|'\u{fe00}'..='\u{fe0f}'|'\u{e0000}'..='\u{e01ef}')
                    && unicode_width::UnicodeWidthChar::width(c) == Some(0)
            })) {
                if c == '\0' || c == ' ' {
                    continue;
                }
                #[cfg(feature = "fallback")]
                if font.glyph_index(c).is_none()
                    && let Some(face) = self.fallback.face(c)
                {
                    crate::raster::draw(&face, c, true, width, bold, dst);
                    continue;
                }
                #[cfg(feature = "mono-advance")]
                if c != mark
                    && c.is_ascii_graphic()
                    && let Some(adv) = self.common_advance
                    && std::ptr::eq(font, &self.font)
                    && let Some(id) = font.glyph_index(c)
                {
                    let scale =
                        trout::appearance().half_px as f32 * 0.5 / font.units_per_em() as f32;
                    let left = ((width as f32 - adv as f32 * scale) * 0.5).clamp(-0.5, 0.5);
                    crate::raster::glyph(font, id, left, width, bold, dst);
                    continue;
                }
                crate::raster::draw(font, c, c == mark, width, bold, dst);
            }
        }
        let soft = self.soft && !matches!(ch,'\u{2500}'..='\u{259f}'|'\u{2800}'..='\u{28ff}');
        finish_mask(dst, width, mask, soft);
        !cfg!(feature = "symbols") && matches!(ch, '\u{2502}'..='\u{259f}')
    }
    // The fence protects this entire mapping. Atlas offsets follow the cell array.
    #[cfg(test)]
    pub fn update(&mut self, s: &mut Screen, data: &mut [u8]) -> bool {
        self.update_spans(
            s,
            data,
            false,
            #[cfg(feature = "clip-rows")]
            usize::MAX,
            &[],
            |_, _, _| {},
        )
    }
    pub fn update_spans(
        &mut self,
        s: &mut Screen,
        data: &mut [u8],
        compare: bool,
        #[cfg(feature = "clip-rows")] visible: usize,
        _hidden: &[crate::damage::Rect],
        mut changed: impl FnMut(usize, usize, usize),
    ) -> bool {
        let invalid = std::mem::take(&mut self.invalid);
        let compare = compare && !invalid;
        // Mask addresses are stable for the lifetime of this mapping.
        let stride = stride();
        let slots = slots(s);
        let base = data.len() - atlas_bytes(s);
        let (cells, atlas) = data.split_at_mut(base);
        let origin = s.view_origin();
        let mut rebuilt = false;
        'retry: loop {
            if rebuilt {
                self.slots.clear();
                self.marks.clear();
                #[cfg(feature = "graphemes")]
                {
                    self.run = None;
                }

                s.dirty.fill(true);
            }
            let mut swept = rebuilt;
            let mut word = 0;
            while let Some(p) = s.dirty.pop(&mut word) {
                let y = (p + s.rows - origin) % s.rows;
                #[cfg(feature = "clip-rows")]
                if y >= visible {
                    // No stale references in the atlas sweep. The renderer
                    // invalidates when the visible range or its origin changes.
                    cells[p * s.cols * 12..(p + 1) * s.cols * 12].fill(0);
                    continue;
                }
                let row = s.view_row(y);
                #[cfg(feature = "ime")]
                let row = s.compose_row(y, row);
                let selected = s.selected_span(y, &row);
                #[cfg(feature = "shaping")]
                self.shape.row(&row);
                // Erased tails must overwrite stale atlas addresses, but
                // have no glyphs to resolve. UI and IME can extend past them.
                #[cfg(feature = "desktop")]
                let plain = self.ui.plain();
                #[cfg(not(feature = "desktop"))]
                let plain = true;
                let stop = if plain && !cfg!(feature = "ime") {
                    s.view_used(y).max(selected.end)
                } else {
                    s.cols
                };
                let (mut lo, mut hi) = (s.cols, 0);
                let mut put = |x: usize, dst: &mut [u8], words: [u32; 3]| {
                    if compare && !rebuilt {
                        if dst == words.map(u32::to_ne_bytes).as_flattened() {
                            return;
                        }
                        lo = lo.min(x);
                        hi = hi.max(x + 1);
                    }
                    store(dst, words)
                };
                if stop < s.cols {
                    for (x, dst) in cells[(p * s.cols + stop) * 12..(p + 1) * s.cols * 12]
                        .as_chunks_mut::<12>()
                        .0
                        .iter_mut()
                        .enumerate()
                    {
                        put(stop + x, dst, [0, trout::FG, trout::BG]);
                    }
                    #[cfg(feature = "metrics")]
                    {
                        self.metrics.cell_bytes += ((s.cols - stop) * 12) as u64;
                    }
                }
                #[cfg(feature = "palette-tracking")]
                let mut pair = None;
                #[cfg(feature = "palette-tracking")]
                let mut dim = None;
                for x in 0..stop {
                    #[cfg(feature = "clip-rows")]
                    if _hidden
                        .iter()
                        .any(|r| r.y <= y && y < r.bottom && r.x <= x && x < r.right)
                    {
                        // Do not pin stale glyph references in the atlas.
                        let at = 12 * (p * s.cols + x);
                        put(x, &mut cells[at..at + 12], [0, trout::FG, trout::BG]);
                        continue;
                    }
                    #[cfg(feature = "desktop")]
                    let closing = self.ui.closing() && self.ui.dialog.contains(x, y);
                    #[cfg(not(feature = "desktop"))]
                    let closing = false;
                    #[cfg(feature = "shaping")]
                    let shaped = if closing {
                        None
                    } else {
                        self.shape.glyphs.get(x).copied().flatten()
                    };
                    #[cfg(not(feature = "shaping"))]
                    let shaped = None;
                    let cell = row.get(x).copied().unwrap_or_default();
                    #[cfg(not(any(
                        feature = "palette-tracking",
                        feature = "shaping",
                        feature = "metrics"
                    )))]
                    if plain
                        && selected.is_empty()
                        && cell.ch.is_ascii_graphic()
                        && cell.mark == '\0'
                        && !cell.wide
                        && !cell.bold
                        && !cell.underline
                        && cell.style == Cell::default().style
                        && cell.layout() == 0
                    {
                        let addr = self.slots.ascii[cell.ch as usize - 33];
                        if addr != 0 {
                            let start = (p * s.cols + x) * 12;
                            put(
                                x,
                                &mut cells[start..start + 12],
                                [addr + (base / 4) as u32, cell.fg, cell.bg],
                            );
                            continue;
                        }
                    }
                    #[cfg(feature = "palette-tracking")]
                    let cell = {
                        let key = (cell.fg, cell.bg);
                        if let Some((prev, fg, bg)) = pair
                            && prev == key
                        {
                            Cell { fg, bg, ..cell }
                        } else {
                            let c = cell.resolved();
                            pair = Some((key, c.fg, c.bg));
                            c
                        }
                    };
                    #[cfg(feature = "desktop")]
                    let cell = if plain {
                        cell
                    } else {
                        self.ui.paint(s, x, y, cell)
                    };
                    let layout = if closing { 0 } else { cell.layout() & 0x7fff };
                    let Cell {
                        ch,
                        mark,
                        bold,
                        underline,
                        style,
                        wide,
                        mut fg,
                        mut bg,
                        ..
                    } = cell;
                    if !closing && selected.contains(&x) {
                        (fg, bg) = trout::appearance().selection;
                    } else if style.has(Style::FAINT) {
                        #[cfg(not(feature = "palette-tracking"))]
                        {
                            fg = faint(fg, bg);
                        }
                        #[cfg(feature = "palette-tracking")]
                        {
                            fg = if let Some((f, b, v)) = dim
                                && (fg, bg) == (f, b)
                            {
                                v
                            } else {
                                let v = faint(fg, bg);
                                dim = Some((fg, bg, v));
                                v
                            };
                        }
                    }
                    let tail = ch == '\0' && x > 0;
                    let key = if tail {
                        let prev = row[x - 1];
                        Glyph(
                            prev.ch,
                            s.display_mark(prev.mark),
                            prev.bold,
                            prev.style.mask(prev.underline),
                            true,
                            None,
                            0,
                        )
                    } else {
                        Glyph(
                            ch,
                            s.display_mark(mark),
                            bold,
                            style.mask(underline),
                            wide,
                            if layout != 0 { None } else { shaped },
                            layout,
                        )
                    };
                    #[cfg(feature = "metrics")]
                    {
                        self.metrics.cell_bytes += 12;
                    }
                    let start = (p * s.cols + x) * 12;
                    if style.has(Style::CONCEAL) {
                        put(x, &mut cells[start..start + 12], [0, fg, bg]);
                        continue;
                    }
                    #[cfg(feature = "color-emoji")]
                    if layout == 0
                        && (key.4 || key.1 == '\u{fe0f}')
                        && matches!(key.0 as u32,0x1f000..=0x1faff|0x2600..=0x27bf)
                        && let Some(offset) = self.emoji.offset(
                            key.0,
                            s.suffix(if tail { row[x - 1].mark } else { mark })
                                .unwrap_or(""),
                            &mut atlas[slots * stride..],
                        )
                    {
                        let address = ((base + slots * stride + offset) / 4) as u32;
                        put(
                            x,
                            &mut cells[start..start + 12],
                            [address | 1 << 30 | (tail as u32) << 31, fg, bg],
                        );
                        continue;
                    }
                    let mut key = key;
                    let raw = if tail { row[x - 1].mark } else { mark };
                    if let Some(suffix) = s.suffix(raw) {
                        let fraction = s.fraction(raw);
                        let id = self
                            .marks
                            .iter()
                            .position(|(v, f)| *f == fraction && **v == *suffix)
                            .unwrap_or_else(|| {
                                if self.marks.len() >= slots {
                                    return slots;
                                }
                                self.marks.push((suffix.into(), fraction));
                                self.marks.len() - 1
                            });
                        key.1 = if id == slots {
                            '\0'
                        } else {
                            char::from_u32(0xf0000 + id as u32).unwrap()
                        };
                    }
                    let relative = if layout == 0
                        && matches!(ch, ' ' | '\t' | Cell::TAB_PAD)
                        && mark == '\0'
                        && key.3 & !Style::ITALIC == 0
                    {
                        0
                    } else if let Some(slot) = self.slots.get(&key) {
                        slot
                    } else if let Some(slot) = self.slots.allocate(cells, stride, slots, &mut swept)
                    {
                        let tile = &mut atlas[slot * stride..(slot + 1) * stride];
                        let tiled = if stride <= 400 {
                            self.cache_tile::<400>(key, tile)
                        } else if stride <= 1600 {
                            self.cache_tile::<1600>(key, tile)
                        } else {
                            self.cache_tile::<8100>(key, tile)
                        };
                        #[cfg(feature = "metrics")]
                        {
                            self.metrics.masks += 1;
                            self.metrics.mask_bytes += stride as u64;
                        }
                        #[cfg(feature = "ink-bounds")]
                        if !tiled {
                            let a = trout::appearance();
                            let h = a.height;
                            let w = a.width;
                            let end = (slot + 1) * 2 * h;
                            if self.ink.len() < end {
                                self.ink.resize(end, [0; 3]);
                            }
                            for half in 0..2 {
                                let mut last = None;
                                for y in 0..h {
                                    let at = (2 * y + half) * w;
                                    let row = &tile[at..at + w];
                                    let l = row.iter().position(|&a| a != 0).unwrap_or(w);
                                    let r = row.iter().rposition(|&a| a != 0).map_or(l, |i| i + 1);
                                    let binary = row[l..r].iter().all(|&a| a == 0 || a == 255);
                                    self.ink[(2 * slot + half) * h + y] = [
                                        l as u8,
                                        r as u8,
                                        u8::from(binary) | (u8::from(last == Some(row)) << 1),
                                    ];
                                    last = Some(row);
                                }
                            }
                        }
                        // Cache a relative word address with its layout flag. The
                        // cell array can change length while the atlas stays valid.
                        let relative = ((slot * stride / 4) as u32) | (u32::from(tiled) << 29);
                        self.slots.insert(key, relative);
                        relative
                    } else if !rebuilt {
                        rebuilt = true;
                        continue 'retry;
                    } else {
                        0
                    };

                    let address = if relative == 0 {
                        0
                    } else {
                        relative + (base / 4) as u32
                    };
                    let words = [address | ((tail as u32) << 31), fg, bg];
                    put(x, &mut cells[start..start + 12], words);
                }
                if lo < hi {
                    changed(y, lo, hi);
                }
            }
            #[cfg(feature = "fallback")]
            self.fallback.finish_batch();
            return rebuilt || invalid;
        }
    }
}

#[cfg(not(feature = "symbols"))]
fn horizontal_rule(dst: &mut [u8], width: usize, height: usize, heavy: bool) {
    let weight = if heavy { 3 } else { 1 };
    let thickness = ((height * weight + 10) / 20).max(1);
    let top = (height - thickness).div_ceil(2);
    for y in top..top + thickness {
        dst[y * 2 * width..y * 2 * width + width].fill(255);
    }
}

#[cfg(not(feature = "symbols"))]
#[test]
fn horizontal_rules_have_solid_edges_at_every_zoom() {
    for half_px in 12..=144 {
        let w = (10 * half_px + 16) / 32;
        let h = (20 * half_px + 16) / 32;
        for heavy in [false, true] {
            let mut dst = vec![0; 2 * w * h];
            horizontal_rule(&mut dst, w, h, heavy);
            let mut rows = 0;
            for line in dst.chunks_exact(2 * w) {
                assert!(line[w..].iter().all(|&v| v == 0));
                assert!(line[..w].iter().all(|&v| v == line[0]));
                assert!(matches!(line[0], 0 | 255));
                rows += usize::from(line[0] == 255);
            }
            assert!((1..h).contains(&rows));
            if half_px == 32 {
                assert_eq!(rows, if heavy { 3 } else { 1 });
            }
        }
    }
}

// Keep 40% of the foreground contrast, including on light backgrounds.
fn faint(fg: u32, bg: u32) -> u32 {
    let channel = |s: u32| ((2 * ((fg >> s) & 255) + 3 * ((bg >> s) & 255) + 2) / 5) << s;
    channel(16) | channel(8) | channel(0)
}

// Attenuate the smoothing kernel near zero and full coverage. In particular,
// a blank pixel must never acquire ink from an adjacent vertical stem.
fn soften(left: u16, mid: u16, right: u16) -> u8 {
    let weight = mid.min(255 - mid);
    ((u32::from(weight) * u32::from(left + right)
        + u32::from(2304 - 2 * weight) * u32::from(mid)
        + 1152)
        / 2304) as u8
}

// Filter each glyph once on atlas insertion. Decorations remain pixel sharp.
fn finish_mask(dst: &mut [u8], width: usize, mask: u8, soft: bool) {
    let ui = trout::appearance();
    let pitch = 2 * ui.width;
    let h = ui.height;
    let italic = mask & Style::ITALIC != 0;
    if soft || italic {
        for (y, line) in dst.chunks_exact_mut(pitch).enumerate() {
            if italic {
                // Fractional shear in eighths of a pixel around the midline.
                let mut source = [0; 90];
                source[..pitch].copy_from_slice(line);
                for (x, out) in line[..width].iter_mut().enumerate() {
                    let u = 8 * x as i32 + y as i32 - (h / 2) as i32;
                    let i = u.div_euclid(8);
                    let t = u.rem_euclid(8) as u16;
                    let at = |j: i32| u16::from(source.get(j as usize).copied().unwrap_or(0));
                    *out = ((at(i) * (8 - t) + at(i + 1) * t + 4) / 8) as u8;
                }
            }
            if soft {
                let mut left = 0u16;
                for x in 0..width {
                    let mid = u16::from(line[x]);
                    let right = u16::from(line[(x + 1).min(width - 1)]);
                    if x == 0 {
                        left = mid;
                    }
                    line[x] = soften(left, mid, right);
                    left = mid;
                }
            }
        }
    }
    decorate(dst, width, pitch, h, mask);
}

#[cfg(feature = "desktop")]
thread_local! {pub static RULES:std::cell::Cell<(usize,bool)>=const{std::cell::Cell::new((0,false))};}
fn decorate(dst: &mut [u8], width: usize, pitch: usize, h: usize, mask: u8) {
    let thickness = (h + 10) / 20;
    let thickness = thickness.max(1);
    if mask & Style::OVERLINE != 0 {
        for y in thickness..2 * thickness {
            dst[y * pitch..y * pitch + width].fill(255)
        }
    }
    if mask & Style::STRIKE != 0 {
        for y in h / 2..h / 2 + thickness {
            dst[y * pitch..y * pitch + width].fill(255)
        }
    }
    let kind = mask >> 5;
    if kind == 0 {
        return;
    }
    #[cfg(feature = "desktop")]
    let (custom, exclude) = RULES.get();
    #[cfg(not(feature = "desktop"))]
    let (custom, exclude) = (0, false);
    let thickness = if custom == 0 {
        thickness
    } else {
        custom.min(h / 4).max(1)
    };
    let under = h - 3 * thickness;
    // Inspect the unmodified mask with a one-column lookahead.
    let ink = |buf: &[u8], x: usize| (under..under + thickness).any(|y| buf[y * pitch + x] >= 64);
    let mut prev = false;
    let mut here = exclude && ink(dst, 0);
    for x in 0..width {
        let next = exclude && x + 1 < width && ink(dst, x + 1);
        let skip = prev || here || next;
        prev = here;
        here = next;
        if skip {
            continue;
        }
        let unit = x / thickness;
        let dy = match kind {
            1 | 2 => 0,
            3 => [0, 0, 1, 2, 1][unit % 5] * thickness,
            4 if unit.is_multiple_of(2) => 0,
            5 if unit % 5 < 3 => 0,
            _ => continue,
        };
        for y in under + dy..under + dy + thickness {
            dst[y * pitch + x] = 255;
            if kind == 2 {
                dst[(y + 2 * thickness) * pitch + x] = 255
            }
        }
    }
}

fn store(cell: &mut [u8], words: [u32; 3]) {
    for (dst, value) in cell.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        dst.copy_from_slice(&value.to_ne_bytes())
    }
}

#[test]
#[ignore = "uses a monospace font"]
fn incremental_matches_rebuild() -> Result<()> {
    let bytes = std::fs::read(font_path(std::env::var_os("TROUT_FONT").map(Into::into))?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(32, 9);
    let mut p = trout::Parser::new();
    let mut data = vec![0; 32 * 12 * 10 + atlas_bytes(&s)];
    for i in 0..80 {
        p.advance(&mut s, format!("{i} abc\r\n").as_bytes());
    }
    text.update(&mut s, &mut data);
    // Force a real mask miss after the cache is full.
    for n in 0..slots(&s) - 1 - text.slots.len() {
        text.slots.insert(
            Glyph(
                char::from_u32(0x4000 + n as u32).unwrap(),
                '\0',
                false,
                0,
                false,
                None,
                0,
            ),
            1,
        );
    }
    p.advance(&mut s, b"Z");
    text.update(&mut s, &mut data);
    assert!(text.slots.len() < slots(&s) - 1);
    let mut expected = data.clone();
    for i in 0..240 {
        match i % 40 {
            25 => s.select(Some((2, 67))),
            26 => s.resize(29, 10),
            27 => s.resize(32, 9),
            28 => p.advance(&mut s, b"\x1b[2;6r\x1b[S\x1b[r"),
            29 => p.advance(&mut s, b"\x1b[T"),
            30 => p.advance(&mut s, b"\x1b[?1049hother\x1b[?1049l"),
            31 => s.browse(isize::MIN),
            32..=39 => p.advance(&mut s, b"\r\nhello\r\nworld\r\n"),
            _ => s.browse(if i % 4 == 3 { -2 } else { 1 }),
        }
        if cfg!(feature = "history") && i == 0 {
            assert_eq!(s.dirty.iter().filter(|&&d| d).count(), 1);
        }
        #[cfg(all(feature = "metrics", feature = "history"))]
        let before = text.metrics.cell_bytes;
        text.update(&mut s, &mut data);
        #[cfg(all(feature = "metrics", feature = "history"))]
        if i == 0 {
            assert_eq!(text.metrics.cell_bytes - before, 32 * 12);
        }
        expected.copy_from_slice(&data);
        s.dirty.fill(true);
        text.update(&mut s, &mut data);
        assert!(data == expected, "batch {i}");
    }
    Ok(())
}

#[cfg(all(test, feature = "bold-font"))]
#[test]
#[ignore = "requires two distinct fonts, TROUT_FONT and TROUT_LIGATURE_FONT"]
fn bold_face_masks() -> Result<()> {
    let bytes = std::fs::read(std::env::var_os("TROUT_FONT").unwrap())?;
    let other = std::fs::read(std::env::var_os("TROUT_LIGATURE_FONT").unwrap())?;
    let mut text = Text::new(&bytes)?.with_bold(Some(&other))?;
    let mut expected = Text::new(&other)?;
    let mut regular = [0; STRIDE];
    let mut bold = [0; STRIDE];
    let mut reference = [0; STRIDE];
    let key = |b| Glyph('M', '\0', b, 0, false, None, 0);
    text.raster(key(false), &mut regular);
    text.raster(key(true), &mut bold);
    expected.raster(key(false), &mut reference);
    assert_ne!(regular, bold);
    assert_eq!(reference, bold);
    assert_eq!(SLOTS * STRIDE, 819200);
    Ok(())
}

#[test]
fn contrast_and_mask_styles() {
    assert_eq!(faint(0xffffff, 0), 0x666666);
    assert_eq!(faint(0, 0xffffff), 0x999999);
    assert_eq!(faint(0xa583fe, 0xa583fe), 0xa583fe);
    let mut dst = [0; STRIDE];
    dst[4] = 255;
    finish_mask(&mut dst, W, 0, true);
    assert_eq!(&dst[3..6], &[0, 255, 0]);
    assert_eq!(soften(0, 128, 0), 114);
    for mid in 0..=255 {
        assert_eq!(soften(mid, mid, mid), mid as u8);
        for side in 0..=255 {
            assert_eq!(soften(side, 0, 255), 0);
            assert_eq!(soften(side, 255, 0), 255);
            assert_eq!(soften(side, mid, 0), soften(0, mid, side));
        }
    }
    for kind in 1..=5 {
        dst.fill(0);
        finish_mask(
            &mut dst,
            2 * W,
            (kind << 5) | Style::STRIKE | Style::OVERLINE,
            true,
        );
        for line in [1, 10] {
            assert!(dst[line * 20..line * 20 + 20].iter().all(|v| *v == 255));
        }
        let n = dst[17 * 20..].iter().filter(|&&v| v == 255).count();
        assert_eq!(n, [0, 20, 40, 20, 10, 12][kind as usize]);
    }
    dst.fill(0);
    dst[3] = 255;
    finish_mask(&mut dst, W, Style::ITALIC, false);
    assert_eq!(&dst[3..6], &[0, 191, 64]);
}

#[test]
#[ignore = "requires a monospace font"]
fn selection_colors_are_uniform_and_reversible() -> Result<()> {
    let bytes = std::fs::read(font_path(std::env::var_os("TROUT_FONT").map(Into::into))?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(8, 3);
    trout::Parser::new().advance(&mut s, b"\x1b[2;31ma \x1b[0;44;7mb\x1b[m\r\nq");
    let mut data = vec![0; 8 * 3 * 12 + atlas_bytes(&s)];
    text.update(&mut s, &mut data);
    let before = data.clone();
    s.select(Some((0, 23)));
    text.update(&mut s, &mut data);
    for (i, c) in data[..8 * 3 * 12].as_chunks::<12>().0.iter().enumerate() {
        if matches!(i, 0..=2 | 8) {
            assert_eq!(&c[4..8], &0x111111u32.to_ne_bytes());
            assert_eq!(&c[8..], &0xd5d5d5u32.to_ne_bytes());
        } else {
            assert_eq!(c, &before[12 * i..12 * i + 12]);
        }
    }
    s.select(None);
    text.update(&mut s, &mut data);
    assert!(data == before);
    Ok(())
}

#[test]
#[ignore = "requires a monospace font"]
fn zoom_raster_bounds_all_half_steps() -> Result<()> {
    let bytes = std::fs::read(font_path(std::env::var_os("TROUT_FONT").map(Into::into))?)?;
    let mut text = Text::new(&bytes)?;
    for half in 12..=144 {
        trout::zoom(half);
        let ui = trout::appearance();
        let len = stride();
        assert!(len.is_multiple_of(4) && len <= 8100 && 2 * ui.width * ui.height <= len);
        let mut buf = vec![0; len];
        for wide in [false, true] {
            text.raster(Glyph('A', '\0', false, 0, wide, None, 0), &mut buf);
            assert!(buf.iter().any(|v| *v != 0));
            for kind in 1..=5 {
                text.raster(
                    Glyph(
                        'g',
                        '\u{301}',
                        true,
                        (kind << 5) | Style::ITALIC | Style::STRIKE | Style::OVERLINE,
                        wide,
                        None,
                        0,
                    ),
                    &mut buf,
                );
            }
        }
    }
    trout::zoom(32);
    Ok(())
}

#[cfg(feature = "desktop")]
#[test]
fn underline_skips_descenders_without_erasing_ink() {
    RULES.set((2, true));
    let mut dst = [0u8; 200];
    dst[145] = 125;
    decorate(&mut dst, 10, 10, 20, 32);
    RULES.set((0, false));
    assert_eq!(
        &dst[140..150],
        &[255, 255, 255, 255, 0, 125, 0, 255, 255, 255]
    );
    assert_eq!(
        &dst[150..160],
        &[255, 255, 255, 255, 0, 0, 0, 255, 255, 255]
    );
    assert_eq!(dst[160], 0);
}

#[cfg(all(test, feature = "graphemes"))]
#[test]
#[ignore = "requires a monospace font"]
fn scaled_outline_atlas_and_damage() -> Result<()> {
    let bytes = std::fs::read(font_path(std::env::var_os("TROUT_FONT").map(Into::into))?)?;
    let mut text = Text::new(&bytes)?;
    for half in [12, 32, 33, 64, 65, 144] {
        trout::zoom(half);
        text.invalidate();
        let mut s = Screen::new(10, 8);
        let mut p = trout::Parser::new();
        p.advance(&mut s, b"\x1b]66;s=2;X\x07");
        let mut buf = vec![0; s.cols * s.rows * 12 + atlas_bytes(&s)];
        text.update(&mut s, &mut buf);
        for i in [0, 1, 10, 11] {
            let word = u32::from_ne_bytes(buf[i * 12..i * 12 + 4].try_into().unwrap());
            assert_ne!(word & (1 << 29), 0);
            let offset = (word & 0x1fff_ffff) as usize * 4;
            assert!(
                buf[offset..offset + stride()].iter().any(|&v| v != 0),
                "{half}/{i}"
            );
        }
        // Drawing just the bottom right corner must use precisely the mask
        // of that slice of the full glyph, at an unrelated grid position.
        p.advance(&mut s, b"\x1b[4;1H\x1b]66;s=2:w=1:x=1:y=1;X\x07");
        text.update(&mut s, &mut buf);
        assert_eq!(&buf[30 * 12..30 * 12 + 4], &buf[11 * 12..11 * 12 + 4]);
        p.advance(&mut s, b"\x1b[H ");
        text.update(&mut s, &mut buf);
        for i in [0, 1, 10, 11] {
            assert_eq!(&buf[i * 12..i * 12 + 4], &[0; 4]);
        }
    }
    trout::zoom(32);
    Ok(())
}
#[cfg(all(test, feature = "graphemes"))]
#[test]
#[ignore = "requires a monospace font"]
fn fractional_ink_alignment() -> Result<()> {
    let bytes = std::fs::read(font_path(std::env::var_os("TROUT_FONT").map(Into::into))?)?;
    let mut text = Text::new(&bytes)?;
    trout::zoom(32);
    let mut s = Screen::new(12, 4);
    let mut p = trout::Parser::new();
    p.advance(&mut s,b"\x1b]66;n=1:d=2;X\x07\x1b]66;n=1:d=2:h=2:v=2;X\x07\x1b]66;n=1:d=2:h=1:v=1;X\x07\x1b]66;n=1:d=2:w=1;ab\x07");
    let mut buf = vec![0; s.cols * s.rows * 12 + atlas_bytes(&s)];
    text.update(&mut s, &mut buf);
    let ui = trout::appearance();
    let pitch = if cfg!(feature = "symbols") {
        ui.width
    } else {
        2 * ui.width
    };
    let ink = |i: usize| {
        let word = u32::from_ne_bytes(buf[i * 12..i * 12 + 4].try_into().unwrap());
        let offset = (word & 0x1fff_ffff) as usize * 4;
        buf[offset..offset + stride()]
            .iter()
            .enumerate()
            .filter(|(_, v)| **v > 16)
            .fold((usize::MAX, usize::MAX, 0), |(x, y, r), (j, _)| {
                (x.min(j % pitch), y.min(j / pitch), r.max(j % pitch))
            })
    };
    let (a, b, c) = (ink(0), ink(1), ink(2));
    assert!(
        a.0 < b.0 && b.0 < c.0 && a.1 < b.1 && b.1 < c.1,
        "{a:?} {b:?} {c:?}"
    );
    assert!(ink(3).0 < ui.width / 2 && ink(3).2 >= ui.width / 2);

    // A cropped request must share the matching full tile, even after
    // rebuilding the screen's run table in a different order.
    let old = buf[..4].to_vec();
    p.advance(&mut s,b"\x1bc\x1b]66;n=1:d=2:h=1:v=1;X\x07\x1b]66;s=2:w=1:n=1:d=2:v=1;ab\x07\x1b[4;1H\x1b]66;s=2:w=1:n=1:d=2:v=1:x=1:y=1;ab\x07");
    text.update(&mut s, &mut buf);
    assert_ne!(&buf[..4], old.as_slice());
    assert_eq!(&buf[14 * 12..14 * 12 + 4], &buf[36 * 12..36 * 12 + 4]);
    assert_ne!(&buf[14 * 12..14 * 12 + 4], &[0; 4]);
    Ok(())
}
#[test]
fn sweep_preserves_referenced_tiles() {
    let mut cache = Slots::default();
    let glyph = |ch| Glyph(ch, '\0', false, 0, false, None, 0);
    for (i, ch) in ['a', 'b', '界'].into_iter().enumerate() {
        cache.insert(glyph(ch), ((i + 1) * 100) as u32);
    }
    let mut cells = [0; 24];
    store(&mut cells[..12], [106, 0, 0]);
    store(&mut cells[12..], [306 | (1 << 31) | (1 << 29), 0, 0]);
    assert_eq!(cache.allocate(&cells, 400, 4, &mut false), Some(2));
    assert_eq!(cache.get(&glyph('b')), None);
    assert_eq!(cache.get(&glyph('a')), Some(100));
    assert_eq!(cache.get(&glyph('界')), Some(300));
}
