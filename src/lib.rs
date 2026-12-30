//! Deterministic VT state. The renderer consumes dirty physical rows in place.
#[cfg(any(feature = "desktop", feature = "images"))]
mod base64;
mod color;
#[cfg(feature = "palette-tracking")]
pub use color::track_palette;
#[cfg(feature = "desktop")]
mod desktop;
mod dirty;
#[cfg(feature = "desktop")]
pub use desktop::{QueryPlan, decode_uri};
#[cfg(feature = "images")]
pub mod graphics;
mod modes;
#[cfg(any(feature = "images", feature = "wallpaper"))]
mod optional;
#[cfg(any(feature = "images", feature = "wallpaper"))]
pub mod png;
#[cfg(feature = "ime")]
mod preedit;
mod sizing;
mod spacing;
mod unicode;
mod view;
mod vt;
use unicode_width::UnicodeWidthChar;
mod parser;
use parser::Params;
pub use parser::Parser;

#[derive(Default, Clone, Copy)]
struct Extent(u32);
impl Extent {
    // Grid size is capped at 2^18 cells. Share one word across both fields.
    const FLAGS: u32 = 0xff00_0000;
    const WRAP: u32 = 1 << 31;
    // A one-column row can retain one complete double-width glyph.
    const SQUEEZED: u32 = 1 << 26;
    fn end(self) -> usize {
        (self.0 & !Self::FLAGS) as usize
    }
    fn wrapped(self) -> bool {
        self.0 & Self::WRAP != 0
    }
    fn set(&mut self, end: usize) {
        self.0 = (self.0 & Self::FLAGS & !Self::SQUEEZED) | end as u32;
    }
    fn write(&mut self, end: usize) {
        self.set(end.max(self.end()))
    }
}

pub const BG: u32 = 0x111111;
pub const FG: u32 = 0xe5e5e5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Style(pub(crate) u8);
impl Style {
    pub const FAINT: u8 = 1;
    pub const ITALIC: u8 = 2;
    pub const CONCEAL: u8 = 4;
    pub const STRIKE: u8 = 8;
    pub const OVERLINE: u8 = 16;
    pub fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }
    pub(crate) fn set(&mut self, flag: u8, on: bool) {
        if on { self.0 |= flag } else { self.0 &= !flag }
    }
    pub(crate) fn underline(&mut self, kind: u8) {
        self.0 = self.0 & 31 | (kind.saturating_sub(1) << 5);
    }
    // Faint and conceal affect the cell, never the cached glyph shape.
    pub fn mask(self, underline: bool) -> u8 {
        self.0 & (Self::ITALIC | Self::STRIKE | Self::OVERLINE)
            | if underline {
                ((self.0 >> 5) + 1) << 5
            } else {
                0
            }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub mark: char,
    pub fg: u32,
    pub bg: u32,
    pub style: Style,
    pub bold: bool,
    pub underline: bool,
    pub wide: bool,
    #[cfg(feature = "graphemes")]
    pub sizing: u16,
    #[cfg(feature = "links")]
    pub link: u16,
}
impl Cell {
    pub fn fixed(self) -> bool {
        self.layout() & 0x8000 != 0
    }
    pub fn layout(self) -> u16 {
        #[cfg(feature = "graphemes")]
        return self.sizing;
        #[cfg(not(feature = "graphemes"))]
        0
    }
}
impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            mark: '\0',
            fg: FG,
            bg: BG,
            style: Style(0),
            bold: false,
            underline: false,
            wide: false,
            #[cfg(feature = "graphemes")]
            sizing: 0,
            #[cfg(feature = "links")]
            link: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    Outline,
}

#[derive(Clone, Copy)]
pub enum Scrollbar {
    Left,
    Right,
    Off,
}

#[derive(Clone, Copy)]
pub struct Appearance {
    pub scrollbar: Scrollbar,
    pub pad: usize,
    pub pitch: usize,
    pub width: usize,
    pub height: usize,
    pub half_px: usize,
    pub cursor: CursorShape,
    pub stroke: Option<u32>,
    pub selection: (u32, u32),
}
pub const COMPACT: Appearance = Appearance {
    scrollbar: Scrollbar::Left,
    pad: 4,
    pitch: 20,
    width: 10,
    height: 20,
    half_px: 32,
    cursor: CursorShape::Block,
    stroke: None,
    selection: (BG, 0xd5d5d5),
};
pub static APPEARANCE: std::sync::OnceLock<Appearance> = std::sync::OnceLock::new();
// One Wayland event/render thread. Derive every size from the initial metrics
// so repeated zoom cycles never accumulate rounding error.
thread_local! {
    static CURRENT: std::cell::Cell<Appearance> = std::cell::Cell::new(*APPEARANCE.get().unwrap_or(&COMPACT));
}
#[inline]
pub fn appearance() -> Appearance {
    CURRENT.get()
}
#[cfg(feature = "desktop")]
pub static FIXED_COLORS: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
#[cfg(feature = "desktop")]
pub fn reload_colors(colors: &str) {
    let mut base = COMPACT;
    base.load_colors(colors);
    let mut ui = appearance();
    let fixed = *FIXED_COLORS.get().unwrap_or(&0);
    if fixed & 1 == 0 {
        ui.selection.0 = base.selection.0
    }
    if fixed & 2 == 0 {
        ui.selection.1 = base.selection.1
    }
    if fixed & 4 == 0 {
        ui.stroke = base.stroke
    }
    CURRENT.set(ui);
}
thread_local! {
    static USER_ZOOM:std::cell::Cell<usize>=const{std::cell::Cell::new(32)};
    static SCALE:std::cell::Cell<usize>=const{std::cell::Cell::new(120)};
}
pub fn user_zoom() -> usize {
    USER_ZOOM.get()
}
pub fn logical_px(n: usize) -> i32 {
    ((n * 120 + SCALE.get() / 2) / SCALE.get()) as i32
}
#[cfg(feature = "fractional-scale")]
pub fn set_scale(scale: usize) {
    SCALE.set(scale.clamp(120, 480));
    zoom(user_zoom());
}
pub fn zoom(half_px: usize) {
    let base = *APPEARANCE.get().unwrap_or(&COMPACT);
    USER_ZOOM.set(half_px.clamp(12, 144));
    let half_px = ((user_zoom() * SCALE.get() + 60) / 120).min(144);
    let scale = |n: usize| (n * half_px + 16) / 32;
    let height = scale(20);
    CURRENT.set(Appearance {
        pad: (base.pad * SCALE.get() + 60) / 120,
        width: scale(10),
        height,
        half_px,
        pitch: height + scale(base.pitch - 20),
        selection: appearance().selection,
        stroke: appearance().stroke,
        ..base
    });
}
impl Screen {
    pub fn cursor_visible(&self) -> bool {
        #[cfg(feature = "desktop")]
        if self.modal {
            return false;
        }
        #[cfg(feature = "ime")]
        if self.preedit.is_some() {
            return false;
        }
        self.visible
    }
    #[inline]
    pub fn cursor_pixels(&self) -> (usize, usize) {
        #[cfg(feature = "desktop")]
        if let Some(p) = self.glide {
            return p;
        }
        let a = appearance();
        (self.x * a.width, self.y * a.pitch)
    }
    pub fn cursor(&self) -> CursorShape {
        if self.unfocused {
            CursorShape::Outline
        } else {
            self.cursor_shape
        }
    }
}
pub struct Screen {
    #[cfg(feature = "ime")]
    preedit: Option<Box<preedit::Preedit>>,
    pub cols: usize,
    pub rows: usize,
    pub x: usize,
    pub y: usize,
    pub origin: usize,
    pub dirty: dirty::Dirty,
    pub visible: bool,
    pub blink: bool,
    pub unfocused: bool,
    #[cfg(feature = "desktop")]
    pub overlay: (usize, usize),
    #[cfg(feature = "desktop")]
    pub modal: bool,
    /// Transient visual position in pixels relative to the grid.
    #[cfg(feature = "desktop")]
    pub glide: Option<(usize, usize)>,
    #[cfg(feature = "history")]
    pub scrollbar_hover: bool,
    pub cursor_shape: CursorShape,
    saved_pending: bool,
    last_graphic: Option<(char, char)>,
    // A following VS15 can reduce a two-column insertion to one.
    insert_edge: Option<Cell>,
    #[cfg(feature = "blink")]
    saved_blink: Option<bool>,
    pub application: bool,
    pub replies: Vec<u8>,
    #[cfg(feature = "images")]
    pub images: graphics::Graphics,
    modes: modes::Modes,
    history: view::History,
    primary: Option<Box<Screen>>,
    pub selection: Option<(usize, usize)>,
    pub bracketed: bool,
    pub mouse: u16,
    pub sgr_mouse: bool,
    // Every physical row is default-filled from used[p] onward.
    used: Vec<usize>,
    // Printed extent and soft continuation, independent of repaint bounds.
    lines: Vec<Extent>,
    rectangle: bool,
    clusters: Vec<(Box<str>, u16)>,
    cells: Vec<Cell>,
    pen: Cell,
    inverse: bool,
    saved: (usize, usize),
    pending: bool,
    wrap: bool,
    top: usize,
    bottom: usize,
}
impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        assert!(cols > 0 && rows > 0);
        Self {
            cols,
            rows,
            x: 0,
            y: 0,
            origin: 0,
            #[cfg(feature = "ime")]
            preedit: None,
            dirty: dirty::Dirty::new(rows),
            visible: true,
            unfocused: false,
            #[cfg(feature = "desktop")]
            overlay: (0, 0),
            #[cfg(feature = "desktop")]
            modal: false,
            #[cfg(feature = "desktop")]
            glide: None,
            #[cfg(feature = "history")]
            scrollbar_hover: false,
            cursor_shape: appearance().cursor,
            saved_pending: false,
            last_graphic: None,
            insert_edge: None,
            #[cfg(feature = "blink")]
            saved_blink: None,
            blink: cfg!(feature = "blink"),
            application: false,
            replies: vec![],
            #[cfg(feature = "images")]
            images: Default::default(),
            modes: Default::default(),
            history: Default::default(),
            primary: None,
            selection: None,
            bracketed: false,
            mouse: 0,
            sgr_mouse: false,
            used: vec![0; rows],
            lines: vec![Extent::default(); rows],
            rectangle: false,
            clusters: Vec::new(),
            cells: {
                let mut cells = Vec::with_capacity(cols * rows);
                cells.resize(cols, Cell::default());
                cells
            },
            pen: Cell::default(),
            inverse: false,
            saved: (0, 0),
            pending: false,
            wrap: true,
            top: 0,
            bottom: rows,
        }
    }
    /// Conservative grid rectangle containing all potentially non-background
    /// cells. The renderer adds the cursor separately.
    #[cfg(feature = "compact-shm")]
    pub fn occupied(&self) -> (usize, usize) {
        if self.offset() != 0 {
            return (self.cols, self.rows);
        }
        let mut extent = (0, 0);
        #[cfg(feature = "ime")]
        if let Some(p) = &self.preedit {
            extent = (p.left + p.cells.len(), p.y + 1);
        }

        for y in 0..self.rows {
            let n = self.used[self.physical(y)];
            if n > 0 {
                extent = (extent.0.max(n), extent.1.max(y + 1));
            }
        }
        #[cfg(feature = "desktop")]
        {
            extent.0 = extent.0.max(self.overlay.0);
            extent.1 = extent.1.max(self.overlay.1);
        }
        extent
    }
    pub fn wrap_pending(&self) -> bool {
        self.pending
    }
    fn physical(&self, y: usize) -> usize {
        let p = self.origin + y;
        if p >= self.rows { p - self.rows } else { p }
    }
    /// End of potentially non-default cells, exclusive. Scrolled rows
    /// may be decoded from history rather than the live grid.
    pub fn view_used(&self, y: usize) -> usize {
        if self.offset() == 0 {
            self.used[self.physical(y)]
        } else {
            self.cols
        }
    }
    pub fn physical_row(&self, p: usize) -> &[Cell] {
        // Until the grid is fully initialized its last allocated row is
        // always blank. All untouched rows can borrow that same slice.
        let start = (p * self.cols).min(self.cells.len() - self.cols);
        &self.cells[start..start + self.cols]
    }
    #[inline]
    fn prepare_row(&mut self, p: usize) {
        if (p + 1) * self.cols >= self.cells.len() {
            self.cells
                .resize(((p + 2).min(self.rows)) * self.cols, Cell::default());
        }
    }
    pub fn row(&self, y: usize) -> &[Cell] {
        self.physical_row(self.physical(y))
    }
    fn edit(&mut self, y: usize) -> &mut [Cell] {
        self.touch(y, self.cols)
    }
    fn changed(&mut self, p: usize) {
        self.dirty.mark(p);
        if cfg!(feature = "history") {
            // Both incident equality edges expire on any edit.
            if !self.history.copies.is_empty() {
                let next = if p + 1 == self.rows { 0 } else { p + 1 };
                self.history.copies[p] = 0;
                self.history.copies[next] = 0;
            }
            if matches!(self.history.matching, Some((q, _)) if q == p) {
                self.history.matching = None;
            }
        }
    }
    fn touch(&mut self, y: usize, stop: usize) -> &mut [Cell] {
        let p = self.physical(y);
        self.prepare_row(p);
        self.used[p] = self.used[p].max(stop.min(self.cols));
        self.changed(p);
        &mut self.cells[p * self.cols..(p + 1) * self.cols]
    }
    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.zoom_grid(cols, rows)
    }
    fn resize_clipped(&mut self, cols: usize, rows: usize) {
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        let mut next = Self::new(cols, rows);
        let skip = (self.y + 1).saturating_sub(rows);
        let width = cols.min(self.cols);
        for y in 0..rows.min(self.rows - skip) {
            next.lines[y] = self.lines[self.physical(y + skip)];
            let len = next.lines[y].end().min(cols);
            next.lines[y].set(len);
            let used = self.used[self.physical(y + skip)];
            if used == 0 {
                continue;
            }
            let line = next.touch(y, used);
            line[..width].copy_from_slice(&self.row(y + skip)[..width]);
            if line[width - 1].wide {
                line[width - 1] = Cell::default();
                next.lines[y].set(width - 1)
            }
        }
        self.remember(skip);
        next.clusters = std::mem::take(&mut self.clusters);
        next.rectangle = self.rectangle;
        let lost = if self.alternate() || !cfg!(feature = "history") {
            skip
        } else {
            0
        };
        let remap = |i: usize| {
            let y = (i / self.cols).checked_sub(lost)?;
            (y < self.history_len() + rows).then_some(y * cols + (i % self.cols).min(cols - 1))
        };
        // Intersect with retained rows before translating the endpoints.
        next.selection = self.selection.and_then(|(a, b)| {
            let lo = a.max(lost * self.cols);
            let hi = b.min((lost + self.history_len() + rows) * self.cols - 1);
            if lo > hi {
                return None;
            }
            Some((remap(lo)?, remap(hi)?))
        });
        #[cfg(feature = "images")]
        {
            next.images = std::mem::take(&mut self.images);
            next.images.scroll(-(skip as i32), self.history_len());
        }
        next.modes = std::mem::take(&mut self.modes);
        next.modes.prompt = next
            .modes
            .prompt
            .and_then(|y| y.checked_sub(skip))
            .filter(|&y| y < rows);
        next.modes.redraw_prompt = next.modes.prompt.is_some();
        next.history = std::mem::take(&mut self.history);
        next.history.matching = None;
        next.history.copies.clear();
        next.primary = self.primary.take();
        next.bracketed = self.bracketed;
        next.mouse = self.mouse;
        next.sgr_mouse = self.sgr_mouse;
        next.x = (self.x + usize::from(self.pending)).min(cols - 1);
        // Widening moves a pending cursor just past its original row.
        // Restore the right-edge state if a subsequent resize closes that gap.
        let at_edge = |x: usize, y: usize, pending: bool| {
            (pending && cols <= self.cols)
                || (self.wrap
                    && x == cols
                    && cols < self.cols
                    && self.row(y)[cols - 1] != Cell::default())
        };
        next.pending = at_edge(self.x, self.y, self.pending);
        next.y = self.y - skip;
        next.saved = (
            (self.saved.0 + usize::from(self.saved_pending)).min(cols - 1),
            self.saved.1.saturating_sub(skip).min(rows - 1),
        );
        next.visible = self.visible;
        next.blink = self.blink;
        next.unfocused = self.unfocused;
        next.cursor_shape = self.cursor_shape;
        next.saved_pending = at_edge(self.saved.0, self.saved.1, self.saved_pending);
        #[cfg(feature = "blink")]
        {
            next.saved_blink = self.saved_blink;
        }
        next.application = self.application;
        next.wrap = self.wrap;
        next.pen = self.pen;
        next.last_graphic = self.last_graphic;
        next.inverse = self.inverse;
        next.replies = std::mem::take(&mut self.replies);
        *self = next;
    }
    fn blank(&self) -> Cell {
        Cell {
            // Reverse video is a glyph attribute. Erasure uses the SGR background.
            bg: self.pen.bg,
            ..Cell::default()
        }
    }
    fn erase(&mut self, y: usize, mut start: usize, mut end: usize) {
        #[cfg(feature = "graphemes")]
        if self.has_tiles(y) {
            self.clear_tiles(y, start, end);
        }
        let blank = self.blank();
        let p = self.physical(y);
        let extent = &mut self.lines[p];
        if end >= extent.end() {
            let marks = if start == 0 && end == self.cols {
                0
            } else {
                extent.0 & Extent::FLAGS & !Extent::WRAP
            };
            *extent = Extent(marks | extent.end().min(start) as u32);
        }
        if start == 0 && end == self.cols && blank == Cell::default() {
            let p = self.physical(y);
            let n = std::mem::take(&mut self.used[p]);
            self.changed(p);
            if n != 0 {
                self.cells[p * self.cols..p * self.cols + n].fill(blank);
            }
            return;
        }
        let row = if blank == Cell::default() {
            // Extent metadata above must be updated even when the entire
            // erased range is past the materialized prefix.
            end = end.min(self.used[p]);
            if start >= end {
                self.changed(p);
                return;
            }
            self.touch(y, end)
        } else {
            self.edit(y)
        };
        if start > 0 && row[start - 1].wide {
            start -= 1
        }
        if end < row.len() && row[end].ch == '\0' {
            end += 1
        }
        row[start..end].fill(blank);
    }
    fn reset_page(&mut self) {
        // All unmaterialized rows share the final blank row. The next
        // write grows the initialized prefix again through prepare_row.
        self.cells.truncate(self.cols);
        self.cells.fill(Cell::default());
        self.used.fill(0);
        self.lines.fill(Extent::default());
        self.history.matching = None;
        self.history.copies.fill(0);
        self.dirty.fill(true);
    }
    fn move_prompt(&mut self, top: usize, down: bool, n: usize) {
        if let Some(y) = self.modes.prompt
            && (top..self.bottom).contains(&y)
        {
            self.modes.prompt = if down {
                (y + n < self.bottom).then_some(y + n)
            } else {
                y.checked_sub(n).filter(|&v| v >= top)
            };
        }
    }
    // True when a complete page transfer also cleared every recycled slot.
    fn rotate_grid(&mut self, down: bool, n: usize) -> bool {
        let top = 0;
        if !down && cfg!(feature = "history") && !self.alternate() {
            #[cfg(feature = "page-transfer")]
            if n == self.rows && self.transfer_page() {
                #[cfg(feature = "images")]
                self.images.scroll(-(n as i32), self.history_len());
                return true;
            }
            self.remember(n)
        } else {
            self.scroll_selection(top, down, n)
        }
        if self.offset() != 0 {
            self.dirty.fill(true)
        }
        #[cfg(feature = "images")]
        self.images.scroll(
            if down { n as i32 } else { -(n as i32) },
            self.history_len(),
        );
        // A full-screen scroll moves at most one turn around the row ring.
        debug_assert!(n <= self.rows);
        self.origin = self.physical(if down { self.rows - n } else { n });

        false
    }
    // Insert/delete lines share the text mover but do not index images.
    fn scroll_region(&mut self, down: bool, count: usize) {
        self.scroll_rows(self.top, down, count, true);
    }
    fn break_wrap(&mut self, y: usize) {
        let p = self.physical(y);
        self.lines[p].0 &= !Extent::WRAP;
    }
    fn scroll(&mut self, top: usize, down: bool, count: usize) {
        self.scroll_rows(top, down, count, false);
    }
    fn scroll_rows(&mut self, top: usize, down: bool, count: usize, index: bool) {
        if top >= self.bottom {
            return;
        }
        let n = count.min(self.bottom - top);
        // A wrap joins adjacent rows. Only rows moved together retain
        // that relationship. An upward autowrap joins the new blank row.
        if top != 0 {
            self.break_wrap(top - 1);
        }
        if down && top + n < self.bottom {
            self.break_wrap(self.bottom - n - 1);
        }
        self.move_prompt(top, down, n);
        // Render.Ring.stationary: a retained row keeps its physical slot.
        if top == 0 && self.bottom == self.rows {
            if self.rotate_grid(down, n) {
                return;
            }
        } else {
            // Output above a pinned footer leaves the screen at row zero.
            // Its absolute positions stay put, but the footer moves forward
            // with the history base. Do not record explicit line deletions.
            let retain =
                index && top == 0 && !down && cfg!(feature = "history") && !self.alternate();
            if retain {
                let footer = (self.history_len() + self.bottom) * self.cols;
                let selected = self.selection.is_some();
                self.selection = self.selection.and_then(|(a, b)| {
                    if a >= footer {
                        Some((a + n * self.cols, b + n * self.cols))
                    } else {
                        (b < footer).then_some((a, b))
                    }
                });
                self.remember(n);
                if self.offset() != 0 || (selected && self.selection.is_none()) {
                    self.dirty.fill(true);
                }
            } else {
                self.scroll_selection(top, down, n);
            }
            #[cfg(feature = "images")]
            if index {
                self.images.scroll_region(
                    top,
                    self.bottom,
                    down,
                    n,
                    retain.then(|| self.history_len()),
                );
            }
            for i in 0..self.bottom - top - n {
                let dst = if down { self.bottom - 1 - i } else { top + i };
                let src = if down { dst - n } else { dst + n };
                let a = self.physical(src) * self.cols;
                let b = self.physical(dst);
                if self.used[self.physical(src)] != 0 || self.used[b] != 0 {
                    self.prepare_row(b);
                    let a = a.min(self.cells.len() - self.cols);
                    self.cells.copy_within(a..a + self.cols, b * self.cols);
                }
                self.lines[b] = self.lines[self.physical(src)];
                self.used[b] = self.used[self.physical(src)];
                self.changed(b);
            }
        }
        let start = if down { top } else { self.bottom - n };
        for y in start..start + n {
            // The ring slot now belongs to an empty row. Its previous tiles
            // can already be in history, and must not erase surviving rows.
            let p = self.physical(y);
            self.lines[p].0 &= !sizing::TILES;
            self.erase(y, 0, self.cols)
        }
    }
    fn lf(&mut self) {
        self.pending = false;
        if self.y + 1 == self.bottom {
            if self.bottom == self.rows && self.top == 0 {
                self.clear_tail()
            }
            self.scroll_region(false, 1)
        } else {
            self.y = (self.y + 1).min(self.rows - 1)
        }
    }
    // Relative motion stops at the margin ahead unless already beyond it.
    // Both batched and fragmented CSI input must use the same bounds.
    fn vertical(&mut self, x: usize, count: usize, down: bool) {
        let y = self.y;
        let row = if down {
            let end = if y >= self.bottom {
                self.rows
            } else {
                self.bottom
            };
            y.saturating_add(count).min(end - 1)
        } else {
            y.saturating_sub(count)
                .max(if y < self.top { 0 } else { self.top })
        };
        self.goto(x, row);
    }
    fn goto(&mut self, x: usize, y: usize) {
        self.x = x.min(self.cols - 1);
        self.y = if self.modes.vt.relative {
            y.clamp(self.top, self.bottom - 1)
        } else {
            y.min(self.rows - 1)
        };
        self.pending = false;
    }
    fn shift(&mut self, insert: bool, n: usize) {
        #[cfg(feature = "graphemes")]
        if self.has_tiles(self.y) {
            self.clear_tiles(self.y, self.x, self.cols);
        }
        let (x, y, w) = (self.x, self.y, self.cols);
        let n = n.min(w - x);
        let p = self.physical(y);
        let e = &mut self.lines[p];
        // Shifting a row displaces the right edge that owned its wrap.
        e.0 &= !Extent::WRAP;
        if e.end() > x {
            e.set(if insert {
                (e.end() + n).min(w)
            } else {
                e.end().saturating_sub(n).max(x)
            });
        }
        let blank = self.blank();
        let row = self.edit(y);
        if insert {
            row.copy_within(x..w - n, x + n);
            row[x..x + n].fill(blank)
        } else {
            row.copy_within(x + n.., x);
            row[w - n..].fill(blank)
        }
        // The moved interval preserves every interior pair. Only the
        // left cut, the first moved cell and the right cut can be orphaned.
        if x > 0 && row[x - 1].wide {
            row[x - 1] = blank;
        }
        let first = if insert { x + n } else { x };
        if first < w && row[first].ch == '\0' {
            row[first] = blank;
        }
        if insert && row[w - 1].wide {
            row[w - 1] = blank;
        }
    }
}
impl Screen {
    fn styled(&self) -> Cell {
        let mut c = self.pen;

        #[cfg(feature = "links")]
        {
            c.link = self.modes.link;
            c.underline |= c.link != 0;
        }

        if self.inverse {
            std::mem::swap(&mut c.fg, &mut c.bg)
        }
        c
    }
    fn ascii(&mut self, mut bytes: &[u8]) {
        if let Some(&last) = bytes.last() {
            self.last_graphic = Some((last as char, '\0'));
        }
        let mut cell = self.styled();
        let blank = self.blank();
        while !bytes.is_empty() {
            if self.pending {
                let p = self.physical(self.y);
                self.lines[p].0 |= Extent::WRAP;
                self.x = 0;
                self.lf()
            }
            if self.has_tiles(self.y) {
                self.print(bytes[0] as char);
                bytes = &bytes[1..];
                continue;
            }
            let x = self.x;
            let n = bytes.len().min(self.cols - x);
            if self.modes.vt.insert {
                self.insert_edge = None;
                self.shift(true, n)
            }
            let end = x + n;
            let p = self.physical(self.y);
            self.lines[p].write(end);
            let row = self.touch(self.y, end + 1);
            // Only the boundary cells of a contiguous overwrite can split a pair.
            if x > 0 && row[x - 1].wide {
                row[x - 1] = blank
            }
            if row[end - 1].wide {
                row[end] = blank
            }
            for (dst, &byte) in row[x..end].iter_mut().zip(bytes) {
                cell.ch = byte as char;
                *dst = cell
            }
            self.pending = end == self.cols && self.wrap;
            self.x = end.min(self.cols - 1);
            bytes = &bytes[n..];
        }
    }
    // Keep the terminal's existing text fallback for pictographs. For other
    // bases use the same Unicode data as explicitly sized clusters.
    fn presentation_width(ch: char, selector: char) -> usize {
        use unicode_width::UnicodeWidthStr;
        if selector == '\u{fe0e}' && Self::emoji(ch) {
            return 1;
        }
        let mut buf = [0; 8];
        let n = ch.encode_utf8(&mut buf).len();
        let end = n + selector.encode_utf8(&mut buf[n..]).len();
        std::str::from_utf8(&buf[..end]).unwrap().width()
    }
    fn emoji(ch: char) -> bool {
        matches!(ch,'\u{1f000}'..='\u{1faff}'|'\u{2600}'..='\u{27ff}')
    }
    // Plane 15 private-use scalars have positive width, so never occur as combining marks.
    pub fn suffix(&self, mark: char) -> Option<&str> {
        self.clusters
            .get((mark as usize).wrapping_sub(0xf0000))
            .map(|(text, _)| text.as_ref())
    }
    pub fn fraction(&self, mark: char) -> u16 {
        self.clusters
            .get((mark as usize).wrapping_sub(0xf0000))
            .map_or(0, |c| c.1)
    }
    pub fn display_mark(&self, mark: char) -> char {
        let m = self
            .suffix(mark)
            .and_then(|s| s.chars().next())
            .unwrap_or(mark);
        if matches!(m,'\u{200d}'|'\u{fe0e}'|'\u{fe0f}'|'🏻'..='🏿'|'🇦'..='🇿') {
            '\0'
        } else {
            m
        }
    }
    // ASCII, common alphabetic scripts and unified ideographs use the row
    // fast path. Complex-script boundaries consult Unicode's break tables.
    fn complex(ch: char) -> bool {
        cfg!(feature = "graphemes")
            && !matches!(ch as u32,0..=0x2ff|0x370..=0x482|0x490..=0x52f|0x3400..=0x9fff|0x20000..=0x323af)
    }
    #[cfg(feature = "graphemes")]
    fn joins(&self, base: Cell, ch: char) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        // GB12/13. A regional indicator pair is a single cluster, the
        // third begins the next one. Non-RI suffixes still use the oracle.
        let ri = |c| matches!(c, '🇦'..='🇿');
        if ri(base.ch) && ri(ch) {
            if base.mark == '\0' {
                return true;
            }
            if ri(base.mark) {
                return false;
            }
        }
        let mut data = [0u8; 104];
        let mut n = base.ch.encode_utf8(&mut data).len();
        if let Some(s) = self.suffix(base.mark) {
            data[n..n + s.len()].copy_from_slice(s.as_bytes());
            n += s.len();
        } else if base.mark != '\0' {
            n += base.mark.encode_utf8(&mut data[n..]).len()
        }
        n += ch.encode_utf8(&mut data[n..]).len();
        std::str::from_utf8(&data[..n])
            .unwrap()
            .graphemes(true)
            .nth(1)
            .is_none()
    }
    // Build a lookup key on the stack. Only a new suffix needs a heap allocation.
    fn append_mark(&mut self, mark: char, ch: char) -> Option<char> {
        let mut buf = [0; 96];
        let mut n = if let Some(t) = self.suffix(mark) {
            buf[..t.len()].copy_from_slice(t.as_bytes());
            t.len()
        } else if mark != '\0' {
            mark.encode_utf8(&mut buf).len()
        } else {
            0
        };
        if n + ch.len_utf8() > buf.len() {
            return None;
        }
        n += ch.encode_utf8(&mut buf[n..]).len();
        self.intern_run(std::str::from_utf8(&buf[..n]).ok()?, self.fraction(mark))
    }
    fn intern_run(&mut self, text: &str, fraction: u16) -> Option<char> {
        let index = if let Some(i) = self
            .clusters
            .iter()
            .position(|(v, f)| *f == fraction && &**v == text)
        {
            i
        } else if self.clusters.len() < 1024 && text.len() <= 96 {
            self.clusters.push((text.into(), fraction));
            self.clusters.len() - 1
        } else {
            return None;
        };
        char::from_u32(0xf0000 + index as u32)
    }
    #[cfg(not(feature = "graphemes"))]
    fn joins(&self, _: Cell, _: char) -> bool {
        false
    }
    fn print(&mut self, ch: char) {
        let spacing = if Self::complex(ch) {
            spacing::columns(ch)
        } else {
            0
        };
        let mut width = if matches!(ch, '🇦'..='🇿' | 'ஔ') {
            2
        } else if spacing != 0 {
            spacing
        } else if ch.is_ascii_graphic() || ch == ' ' {
            1
        } else {
            ch.width().unwrap_or(0)
        };
        // At the start of a continuation, attach marks to the last
        // written cell, skipping any gap left by a wide glyph wrapping.
        if width == 0 && !ch.is_control() && self.x == 0 && !self.pending && self.y > 0 {
            let prev = self.lines[self.physical(self.y - 1)];
            if prev.wrapped() && prev.end() != 0 {
                let y = self.y;
                self.y -= 1;
                self.x = prev.end().min(self.cols - 1);
                self.pending = prev.end() >= self.cols;
                self.print(ch);
                self.x = 0;
                self.y = y;
                self.pending = false;
                return;
            }
        }
        if (width == 0 || Self::emoji(ch) || Self::complex(ch)) && (self.x > 0 || self.pending) {
            let mut x = if self.pending { self.x } else { self.x - 1 };
            #[cfg(feature = "graphemes")]
            if self.has_tiles(self.y) && self.scaled_mark(x, ch, width) {
                return;
            }
            if self.row(self.y)[x].ch == '\0' {
                x = x.saturating_sub(1)
            }
            let c = self.row(self.y)[x];
            // A spacing mark can occupy a separate glyph pair. Walk back
            // through only this cluster, bounded by its four-column limit.
            let mut full = false;
            let connects = width != 0 && self.joins(c, ch);

            if spacing != 0 && !c.fixed() && c.ch != ' ' && connects {
                let row = self.row(self.y);
                let end = x + 1 + usize::from(c.wide);
                let mut start = x;
                while start > 0 && end - start < 4 && spacing::columns(row[start].ch) != 0 {
                    let mut prev = start - 1;
                    if row[prev].ch == '\0' && prev > 0 {
                        prev -= 1;
                    }
                    let base = row[prev];
                    if base.ch == ' '
                        || base.fixed()
                        || end - prev > 4
                        || !self.joins(base, row[start].ch)
                    {
                        break;
                    }
                    start = prev;
                }
                let occupied = end - start;
                full = occupied == 4;
                let target = (occupied + spacing).min(4);
                width = target - occupied;
                if self.wrap && !full && start + target > self.cols {
                    let mut saved = [Cell::default(); 3];
                    saved[..occupied].copy_from_slice(&row[start..end]);
                    self.erase(self.y, start, end);
                    self.goto(start, self.y);
                    if target <= self.cols {
                        self.pending = true;
                        for &part in &saved[..occupied] {
                            if part.ch != '\0' {
                                self.put_cell(part, 1 + usize::from(part.wide));
                            }
                        }
                        self.print(ch);
                    }
                    return;
                }
            }
            #[cfg(not(feature = "graphemes"))]
            let suffix = self.suffix(c.mark);
            let regional = |c: char| matches!(c, '🇦'..='🇿');
            #[cfg(feature = "graphemes")]
            let joined = connects
                && (full || c.fixed() || spacing == 0 || (spacing == 1 && !c.wide && c.ch != ' '));
            #[cfg(not(feature = "graphemes"))]
            let joined = c.mark == '\u{200d}' || suffix.is_some_and(|s| s.ends_with('\u{200d}'));
            let flag = regional(ch) && regional(c.ch) && c.mark == '\0';
            if width == 0 || joined || flag || (matches!(ch, '🏻'..='🏿') && Self::emoji(c.ch))
            {
                let first_selector = c.mark == '\0';
                let mark = if c.mark == '\0' && width == 0 {
                    ch
                } else {
                    let Some(mark) = self.append_mark(c.mark, ch) else {
                        return;
                    };
                    mark
                };
                self.touch(self.y, x + 1)[x].mark = mark;
                self.last_graphic = Some((c.ch, mark));
                if full || c.fixed() {
                    return;
                }
                if first_selector
                    && ch == '\u{fe0e}'
                    && c.wide
                    && Self::presentation_width(c.ch, ch) == 1
                {
                    self.touch(self.y, x + 1)[x].wide = false;
                    if self.modes.vt.insert {
                        // The base inserted two cells. Close the extra gap.
                        self.goto(x + 1, self.y);
                        self.shift(false, 1);
                        if let Some(edge) = self.insert_edge.take() {
                            let end = self.cols;
                            let row = self.edit(self.y);
                            row[end - 1 - usize::from(edge.wide)] = edge;
                            if edge.wide {
                                row[end - 1] = Cell {
                                    ch: '\0',
                                    mark: '\0',
                                    wide: false,
                                    ..edge
                                };
                            }
                            let p = self.physical(self.y);
                            self.lines[p].write(end);
                        }
                        return;
                    }
                    self.touch(self.y, x + 2)[x + 1] = Cell::default();
                    let p = self.physical(self.y);
                    if self.lines[p].end() == x + 2 {
                        self.lines[p].set(x + 1);
                    }
                    self.goto(x + 1, self.y);
                    return;
                }
                if !c.wide
                    && self.cols >= 2
                    && (flag
                        || spacing == 1
                        || ch == '\u{20e3}'
                        || (first_selector
                            && ch == '\u{fe0f}'
                            && Self::presentation_width(c.ch, ch) == 2))
                {
                    if x + 1 == self.cols {
                        if self.wrap {
                            self.erase(self.y, x, self.cols);
                            let cell = Cell {
                                wide: true,
                                mark,
                                ..c
                            };
                            self.x = x;
                            self.pending = true;
                            self.put_cell(cell, 2);
                        }
                        return;
                    }
                    if self.modes.vt.insert {
                        // Make room for the continuation without overwriting
                        // the first character of the displaced suffix.
                        self.x = x + 1;
                        self.shift(true, 1);
                    }
                    let row = self.touch(self.y, x + 3);
                    if row[x + 1].wide {
                        row[x + 2] = Cell::default()
                    }
                    row[x].wide = true;
                    row[x + 1] = Cell {
                        ch: '\0',
                        mark: '\0',
                        ..c
                    };
                    let p = self.physical(self.y);
                    self.lines[p].write(x + 2);
                    self.x = (x + 2).min(self.cols - 1);
                    self.pending = x + 2 == self.cols && self.wrap;
                }
                return;
            }
        }
        if width == 0 {
            return;
        }
        if width > self.cols {
            return;
        }
        self.last_graphic = Some((ch, '\0'));
        self.put_cell(
            Cell {
                ch,
                wide: width == 2,
                ..self.styled()
            },
            width,
        );
    }
    fn put_cell(&mut self, c: Cell, width: usize) {
        if self.pending || self.x + width > self.cols {
            if self.wrap {
                let p = self.physical(self.y);
                self.lines[p].0 |= Extent::WRAP;
                self.x = 0;
                self.lf()
            } else if width == 2 {
                return;
            }
        }
        #[cfg(feature = "graphemes")]
        if self.has_tiles(self.y) && !self.room(width, 1, false) {
            return;
        }
        if self.modes.vt.insert {
            // Only the glyph ending at the penultimate column can fit
            // after a one-cell shift but disappear after a two-cell shift.
            self.insert_edge = if width == 2
                && self.lines[self.physical(self.y)].end() >= self.cols - 1
                && !self.has_tiles(self.y)
            {
                let cut = self.cols - 2;
                let row = self.row(self.y);
                match row[cut] {
                    Cell { wide: true, .. } => None,
                    Cell { ch: '\0', .. } => (cut > self.x).then(|| row[cut - 1]),
                    cell => Some(cell),
                }
            } else {
                None
            };
            self.shift(true, width)
        }
        let x = self.x;
        let blank = self.blank();
        let p = self.physical(self.y);
        self.lines[p].write(x + width);
        let row = self.touch(self.y, x + width + 1);
        if x > 0 && row[x - 1].wide {
            row[x - 1] = blank
        }
        if row[x + width - 1].wide {
            row[x + width] = blank
        }
        row[x] = c;
        if width == 2 {
            row[x + 1] = Cell {
                ch: '\0',
                mark: '\0',
                wide: false,
                ..c
            }
        }
        self.pending = x + width == self.cols && self.wrap;
        self.x = (x + width).min(self.cols - 1);
    }
    fn execute(&mut self, b: u8) {
        match b {
            8 if self.wrap
                && self.x == 0
                && !self.pending
                && self.y > self.top
                && self.lines[self.physical(self.y - 1)].wrapped() =>
            {
                self.goto(self.cols - 1, self.y - 1)
            }
            8 => self.goto(self.x.saturating_sub(1), self.y),
            9 if !self.pending => self.horizontal_tab(),
            14 | 15 => self.modes.vt.charset.bank = usize::from(b == 14),
            10..=12 => {
                if self.newline_mode() {
                    self.x = 0;
                }
                self.lf()
            }
            13 => self.goto(0, self.y),
            _ => (),
        }
    }
    fn soft_reset(&mut self) {
        self.modes.prompt = None;
        self.pending = false;
        self.saved_pending = false;
        self.saved = (0, 0);
        self.modes.vt.relative = false;
        self.modes.vt.insert = false;
        self.modes.vt.newline = false;
        self.modes.vt.charset = Default::default();
        self.modes.vt.saved = Default::default();
        self.wrap = true;
        self.pen = Cell::default();
        self.inverse = false;
        self.visible = true;
        self.application = false;
        self.top = 0;
        self.bottom = self.rows;
        self.last_graphic = None;
    }
    fn cursor_style(&mut self, style: u16) {
        self.cursor_shape = match style {
            0 => appearance().cursor,
            1..=2 => CursorShape::Block,
            3 | 4 => CursorShape::Underline,
            5 | 6 => CursorShape::Beam,
            _ => return,
        };
        self.blink = cfg!(feature = "blink") && matches!(style, 0 | 1 | 3 | 5);
    }
    fn save_position(&mut self) {
        self.saved = (self.x, self.y);
        self.saved_pending = self.pending;
        self.modes.vt.saved = vt::Saved {
            charset: self.modes.vt.charset,
            relative: self.modes.vt.relative,
            pen: self.pen,
            inverse: self.inverse,
            nowrap: !self.wrap,
        };
    }
    fn restore_position(&mut self) {
        let saved = self.modes.vt.saved;
        self.modes.vt.charset = saved.charset;
        self.modes.vt.relative = saved.relative;
        self.pen = saved.pen;
        self.inverse = saved.inverse;
        self.wrap = !saved.nowrap;
        self.goto(self.saved.0, self.saved.1);
        self.pending = self.saved_pending && self.wrap && self.x + 1 == self.cols;
    }
    fn escape(&mut self, b: u8) {
        match b {
            b'7' => self.save_position(),
            b'8' => self.restore_position(),
            b'D' => self.lf(),
            b'H' => self.tab_set(true),
            b'E' => {
                self.x = 0;
                self.lf()
            }
            b'M' => {
                if self.y == self.top {
                    // RI at the margin scrolls in place, like SD.
                    self.scroll_region(true, 1)
                } else {
                    self.pending = false;
                    self.y = self.y.saturating_sub(1)
                }
            }
            b'c' => {
                // RIS resets terminal state, including modes. Earlier replies
                // belong to the PTY even when we read both in one batch.
                let replies = std::mem::take(&mut self.replies);
                *self = Self::new(self.cols, self.rows);
                self.replies = replies;
            }
            _ => (),
        }
    }
    fn query_mode(&mut self, mode: u16, private: bool) {
        if !private {
            let status = match mode {
                4 => 2 - u8::from(self.modes.vt.insert),
                20 => 2 - u8::from(self.newline_mode()),
                _ => 0,
            };
            self.replies
                .extend(format!("\x1b[{mode};{status}$y").bytes());
            return;
        }
        let enabled = match mode {
            1 => self.application,
            6 => self.modes.vt.relative,
            7 => self.wrap,
            #[cfg(feature = "blink")]
            12 => self.blink,
            25 => self.visible,
            47 | 1047 | 1049 => self.alternate(),
            1000 | 1002 | 1003 => self.mouse == mode,
            1004 => self.modes.focus,
            1006 => self.sgr_mouse,
            2004 => self.bracketed,
            2026 => self.modes.sync,
            _ => {
                self.replies.extend(format!("\x1b[?{mode};0$y").bytes());
                return;
            }
        };
        self.replies
            .extend(format!("\x1b[?{mode};{}$y", if enabled { 1 } else { 2 }).bytes());
    }
    fn csi(&mut self, params: &Params, private: u8, action: char) {
        #[cfg(feature = "kitty-keyboard")]
        if private != 0 && action == 'u' {
            self.keyboard_mode(private, params);
            return;
        }
        #[cfg(feature = "blink")]
        if private == b'?' && matches!(action, 's' | 'r') {
            for p in params.iter() {
                if p == [12] {
                    if action == 's' {
                        self.saved_blink = Some(self.blink);
                    } else if let Some(saved) = self.saved_blink {
                        self.blink = saved;
                    }
                }
            }
            return;
        }
        if private == b'?' && matches!(action, 'h' | 'l') {
            for p in params.iter() {
                match p[0] {
                    1 => self.application = action == 'h',
                    3 => {
                        self.top = 0;
                        self.bottom = self.rows;
                        self.home();
                        for y in 0..self.rows {
                            self.erase(y, 0, self.cols)
                        }
                    }
                    6 => {
                        self.modes.vt.relative = action == 'h';
                        self.home()
                    }
                    1048 => {
                        if action == 'h' {
                            self.save_position()
                        } else {
                            self.restore_position()
                        }
                    }
                    7 => {
                        self.wrap = action == 'h';
                        self.pending = false
                    }
                    47 | 1047 | 1049 => {
                        let enter = action == 'h';
                        if enter && p[0] == 1049 && !self.alternate() {
                            self.save_position()
                        }
                        self.switch(enter)
                    }
                    2026 => self.modes.sync = action == 'h',
                    2004 => self.bracketed = action == 'h',
                    1000 | 1002 | 1003 => self.mouse = if action == 'h' { p[0] } else { 0 },
                    1004 => self.modes.focus = action == 'h',
                    1006 => self.sgr_mouse = action == 'h',
                    #[cfg(feature = "blink")]
                    12 => self.blink = action == 'h',
                    25 => self.visible = action == 'h',
                    _ => (),
                }
            }
            return;
        }
        if private != 0 {
            return;
        }
        if action == 'm' {
            self.sgr(params);
            return;
        }
        let mut it = params.iter();
        let a = it.next().map_or(0, |p| p[0] as usize);
        let b = it.next().map_or(0, |p| p[0] as usize);
        let n = a.max(1);
        let (x, y, w, h) = (self.x, self.y, self.cols, self.rows);
        match action {
            'h' | 'l' => {
                for p in params.iter() {
                    match p {
                        [4] => self.modes.vt.insert = action == 'h',
                        [20] => self.modes.vt.newline = action == 'h',
                        _ => (),
                    }
                }
            }
            'g' => match a {
                0 => self.tab_set(false),
                3 => self.clear_tabs(),
                _ => (),
            },
            'A' | 'F' => self.vertical(if action == 'F' { 0 } else { x }, n, false),
            // VPR is page-relative. Only origin mode limits it to the margins.
            'e' => self.goto(x, y + n),
            'B' | 'E' => self.vertical(if action == 'E' { 0 } else { x }, n, true),
            'C' | 'a' => self.goto(x + n, y),
            'D' => self.goto(x.saturating_sub(n), y),
            'I' if !self.pending => self.tab(n, false),
            'b' => {
                if let Some((ch, mark)) = self.last_graphic {
                    if mark == '\0'
                        && (ch.is_ascii_graphic() || ch == ' ')
                        && !self.modes.vt.insert
                        && self.wrap
                        && !self.has_tiles(self.y)
                    {
                        let mut count = n.min(w * h);
                        let run = [ch as u8; 128];
                        while count != 0 {
                            let len = count.min(run.len());
                            self.ascii(&run[..len]);
                            count -= len
                        }
                        return;
                    }
                    // Stream repetitions without constructing a second input buffer.
                    for _ in 0..n.min(w * h) {
                        self.print(ch);
                        if mark != '\0' {
                            if let Some(t) = self.suffix(mark) {
                                // Replay through the same width rules, including flag pairs.
                                let mut buf = [0; 96];
                                let n = t.len();
                                buf[..n].copy_from_slice(t.as_bytes());
                                for scalar in std::str::from_utf8(&buf[..n]).unwrap().chars() {
                                    self.print(scalar)
                                }
                            } else {
                                self.print(mark);
                            }
                        }
                    }
                }
            }
            'Z' => self.tab(n, true),
            'G' | '`' => self.goto(n - 1, y),
            'd' => self.goto(x, self.base_row() + n - 1),
            'H' | 'f' => self.goto(b.saturating_sub(1), self.base_row() + n - 1),
            'J' => match a {
                3 => {
                    if self.history_len() != 0 {
                        let shift = self.history_len() * self.cols;
                        self.selection = self
                            .selection
                            .and_then(|(a, b)| Some((a.checked_sub(shift)?, b - shift)));
                    }
                    self.history = Default::default();
                    #[cfg(feature = "images")]
                    self.images.scroll(0, 0);
                    self.dirty.fill(true)
                }
                0 => {
                    if (x, y) == (0, 0) {
                        self.detach_history_wrap();
                    }
                    self.clear_tail();
                    self.erase(y, x, w);
                    for r in y + 1..h {
                        self.erase(r, 0, w)
                    }
                }
                1 => {
                    for r in 0..y {
                        self.erase(r, 0, w)
                    }
                    self.erase(y, 0, x + 1)
                }
                2 => {
                    #[cfg(feature = "images")]
                    self.images.clear();
                    self.detach_history_wrap();
                    self.clear_tail();
                    self.modes.prompt = None;
                    if self.blank() == Cell::default() {
                        self.reset_page()
                    } else {
                        for r in 0..h {
                            self.erase(r, 0, w)
                        }
                    }
                }
                _ => (),
            },
            'K' => match a {
                0 if !self.pending => {
                    // Fish clears its transient end-of-line marker between OSC 133 D and A.
                    let p = self.physical(y);
                    let flags = self.lines[p].0 & Extent::FLAGS & !Extent::WRAP;
                    self.erase(y, x, w);
                    self.lines[p].0 |= flags;
                }
                1 => self.erase(y, 0, x + 1),
                2 => self.erase(y, 0, w),
                _ => (),
            },
            // At delayed wrap the insertion point is past the last cell.
            'X' if !self.pending => self.erase(y, x, (x + n).min(w)),
            '@' | 'P' if !self.pending => self.shift(action == '@', n),
            'L' | 'M' if (self.top..self.bottom).contains(&y) => {
                if action == 'M' {
                    self.break_wrap(self.bottom - 1);
                }
                self.scroll(y, action == 'L', n);
                self.goto(0, y);
            }
            'S' | 'T' => {
                if action == 'S' {
                    self.break_wrap(self.bottom - 1);
                }
                self.scroll_region(action == 'T', n)
            }
            'r' => {
                let end = if b == 0 { h } else { b.min(h) };
                if n < end {
                    self.top = n - 1;
                    self.bottom = end;
                    self.home()
                }
            }
            's' => self.save_position(),
            'u' => self.restore_position(),
            // Report the text grid, excluding padding, in the same
            // units as the PTY. Only answer single-parameter queries.
            't' if matches!(a, 14 | 16 | 18) && params.single() => {
                let ui = appearance();
                let (kind, rows, cols) = match a {
                    14 => (4, h * ui.pitch, w * ui.width),
                    16 => (6, ui.pitch, ui.width),
                    _ => (8, h, w),
                };
                self.replies
                    .extend(format!("\x1b[{kind};{rows};{cols}t").bytes());
            }
            'n' if a == 5 => self.replies.extend(b"\x1b[0n"),
            'n' if a == 6 => self.replies.extend(
                format!("\x1b[{};{}R", y.saturating_sub(self.base_row()) + 1, x + 1).bytes(),
            ),
            'c' if a == 0 => self.replies.extend(b"\x1b[?1;0c"),
            _ => (),
        }
    }
}

#[test]
fn ascii_runs_match_scalar_and_keep_blank_suffix() {
    for cols in 1..19 {
        let mut batch = Screen::new(cols, 4);
        let mut scalar = Screen::new(cols, 4);
        let mut random = 91u32;
        for j in 0..512 {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            for s in [&mut batch, &mut scalar] {
                match random % 10 {
                    0 => s.print('界'),
                    1 => s.lf(),
                    2 => s.scroll(1, true, 1),
                    3 => s.goto(random as usize % cols, j % 4),
                    4 => s.erase(j % 4, 0, cols),
                    5 => s.shift(false, 2),
                    6 => s.pen.bg = random & 0xffffff,
                    7 => s.pen.bg = BG,
                    8 => {
                        s.pending = false;
                        s.wrap = !s.wrap
                    }
                    _ => s.inverse = !s.inverse,
                }
            }
            let run = &b"Hello, world! 1234567890"[..random as usize % 25];
            batch.ascii(run);
            for &b in run {
                scalar.print(b as char)
            }
            assert_eq!(batch.cells, scalar.cells);
            assert_eq!(
                (batch.x, batch.y, batch.pending),
                (scalar.x, scalar.y, scalar.pending)
            );
            for (p, &len) in batch.used.iter().enumerate() {
                assert!(
                    batch.physical_row(p)[len..]
                        .iter()
                        .all(|c| *c == Cell::default())
                );
            }
        }
    }
}

#[test]
fn untouched_rows_share_only_until_write() {
    let mut s = Screen::new(188, 52);
    assert_eq!(s.cells.len(), 188);
    let mut p = Parser::new();
    p.advance(&mut s, b"X");
    assert_eq!(s.cells.len(), 376);
    assert_eq!(s.row(51)[0], Cell::default());
    p.advance(&mut s, b"\x1b[2;51r\x1b[2;1H\x1b[1M");
    assert_eq!(s.cells.len(), 376);
    p.advance(&mut s, b"\x1b[40;3Habc");
    assert_eq!(s.row(39)[2].ch, 'a');
    assert_eq!(s.row(40)[2], Cell::default());
    assert_eq!(s.row(51)[2], Cell::default());
    p.advance(&mut s, b"\x1b[52;1HZ");
    assert_eq!(s.row(51)[0].ch, 'Z');
    assert_eq!(s.row(50)[0], Cell::default());
}
