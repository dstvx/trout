#[cfg(feature = "cold-history")]
#[path = "cold.rs"]
mod cold;
#[cfg(feature = "geometry-index")]
#[path = "geometry.rs"]
mod geometry;
#[path = "reflow.rs"]
mod reflow;
use super::{Cell, Screen};
use std::{borrow::Cow, collections::VecDeque, sync::Arc};

#[derive(Clone)]
enum Line {
    Empty,
    #[cfg(feature = "page-transfer")]
    Bank(Arc<Vec<Cell>>, u32, u32),
    #[cfg(feature = "cold-history")]
    Cold(Arc<cold::Block>, u32, u32),
    Ascii(Arc<[u8]>),
    Repeat(Arc<Cell>, u32),
    Styled(Arc<[Cell]>),
    Runs(Arc<[u8]>, u32),
}
impl Line {
    // Other nonzero headers always set bit 7. In this form a NUL
    // certifies the previous scalar occupied a wide grid cell.
    const WIDE_PLAIN: u8 = 64;
    const PLAIN_CELLS: usize = 128;
    fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            #[cfg(feature = "page-transfer")]
            Self::Bank(_, _, n) => *n as usize,
            #[cfg(feature = "cold-history")]
            Self::Cold(_, _, len) => *len as usize,
            Self::Ascii(a) => a.len(),
            Self::Styled(a) => a.len(),
            Self::Repeat(_, n) | Self::Runs(_, n) => *n as usize,
        }
    }
    fn patch(&self, prefix: &[Cell]) -> Self {
        if prefix.is_empty() {
            return self.clone();
        }
        // The copy tag guarantees default style, single-byte cells and
        // an unchanged suffix. A default run starts with a 3-byte header.
        let (mut line, header) = match self {
            Self::Empty => unreachable!("nonempty prefix"),
            #[cfg(feature = "page-transfer")]
            Self::Bank(a, off, n) => {
                let mut row = a[*off as usize..][..*n as usize].to_vec();
                row[..prefix.len()].copy_from_slice(prefix);
                return Self::save(&row, None);
            }
            #[cfg(feature = "cold-history")]
            Self::Cold(..) => {
                let mut row = self.decode(usize::MAX).into_owned();
                row[..prefix.len()].copy_from_slice(prefix);
                return Self::save(&row, None);
            }
            Self::Repeat(c, n) => {
                let mut row = vec![**c; *n as usize];
                row[..prefix.len()].copy_from_slice(prefix);
                return Self::save(&row, None);
            }
            Self::Ascii(a) => (Arc::<[u8]>::from(a.as_ref()), 0),
            Self::Runs(a, _) => (Arc::<[u8]>::from(a.as_ref()), 3),
            Self::Styled(a) => {
                let mut line = Arc::<[Cell]>::from(a.as_ref());
                Arc::get_mut(&mut line).unwrap()[..prefix.len()].copy_from_slice(prefix);
                return Self::Styled(line);
            }
        };
        for (dst, cell) in Arc::get_mut(&mut line).unwrap()[header..]
            .iter_mut()
            .zip(prefix)
        {
            *dst = cell.ch as u8;
        }
        if header == 0 {
            Self::Ascii(line)
        } else {
            Self::Runs(line, self.len() as u32)
        }
    }
    fn save(row: &[Cell], last: Option<&Self>) -> Self {
        if row.is_empty() {
            return Self::Empty;
        }
        // Long separators and solid fills need only one complete styled cell.
        if row.len() >= 48 && row[0] == row[row.len() - 1] && row.iter().all(|c| *c == row[0]) {
            let cell = match last {
                Some(Self::Repeat(c, _)) if **c == row[0] => c.clone(),
                _ => Arc::new(row[0]),
            };
            return Self::Repeat(cell, row.len() as u32);
        }
        let mut same = match last {
            Some(Self::Ascii(a)) if a.len() == row.len() => Some(a.as_ref()),
            _ => None,
        };
        for (i, c) in row.iter().enumerate() {
            if !c.ch.is_ascii()
                || *c
                    != (Cell {
                        ch: c.ch,
                        ..Cell::default()
                    })
            {
                // Short default-style Unicode lines fit in one run. Encode
                // directly into a bounded temporary, then allocate only
                // the exact number of bytes that survive in history.
                if (!c.ch.is_ascii() || c.wide)
                    && row.len() <= Self::PLAIN_CELLS
                    && let Some(line) = Self::plain::<false>(row, i, last)
                {
                    return line;
                }
                return Self::pack(row, last);
            }
            if same.is_some_and(|a| a[i] != c.ch as u8) {
                same = None;
            }
        }
        if let Some(Self::Ascii(a)) = last
            && same.is_some()
        {
            return Self::Ascii(a.clone());
        }
        Self::Ascii(row.iter().map(|c| c.ch as u8).collect())
    }
    fn plain<const WIDE: bool>(row: &[Cell], prefix: usize, last: Option<&Self>) -> Option<Self> {
        let mut buf = [0u8; 3 + Self::PLAIN_CELLS * 4];
        for (slot, c) in buf[3..].iter_mut().zip(&row[..prefix]) {
            if WIDE && c.ch == '\0' {
                return None;
            }
            *slot = c.ch as u8;
        }
        let mut end = 3 + prefix;
        let mut tail = false;
        for &cell in &row[prefix..] {
            if cell
                != (Cell {
                    ch: cell.ch,
                    wide: WIDE && cell.wide,
                    ..Cell::default()
                })
                || WIDE && (cell.ch == '\0') != tail
                || (tail && cell.wide)
            {
                if !WIDE && cell.wide {
                    return Self::plain::<true>(row, prefix, last);
                }
                return None;
            }
            tail = WIDE && cell.wide;
            if tail {
                buf[2] = Self::WIDE_PLAIN;
            }
            end += cell.ch.encode_utf8(&mut buf[end..]).len();
        }
        if tail {
            return None;
        }
        buf[..2].copy_from_slice(&((end - 3) as u16).to_ne_bytes());
        let bytes = &buf[..end];
        if let Some(line @ Self::Runs(a, _)) = last
            && a.as_ref() == bytes
        {
            return Some(line.clone());
        }
        Some(Self::Runs(Arc::from(bytes), row.len() as u32))
    }
    // Equal styling makes each group one header and a UTF-8 string.
    // Width, continuation NUL, combining mark and link identity are exact.
    fn pack(row: &[Cell], last: Option<&Self>) -> Self {
        #[cfg(feature = "row-arena")]
        {
            thread_local! {static ARENA:std::cell::RefCell<Vec<u8>>=const{std::cell::RefCell::new(Vec::new())};}
            return ARENA.with_borrow_mut(|bytes| {
                bytes.clear();
                let saved = Self::pack_in(row, last, bytes);
                if bytes.capacity() > 8192 {
                    *bytes = Vec::new();
                }
                saved
            });
        }
        #[cfg(not(feature = "row-arena"))]
        {
            let cap = row.len() + 24;
            #[cfg(feature = "row-classes")]
            let cap = if cap <= 512 {
                (cap + 8).next_multiple_of(16) - 8
            } else {
                cap
            };
            Self::pack_in(row, last, &mut Vec::with_capacity(cap))
        }
    }
    fn pack_in(row: &[Cell], last: Option<&Self>, bytes: &mut Vec<u8>) -> Self {
        let mut styles = [Cell::default(); 8];
        let mut used = 0;
        for group in row.chunk_by(|a, b| Cell { ch: b.ch, ..*a } == *b) {
            for run in group.chunks(u16::MAX as usize / 4) {
                let c = run[0];
                let header = bytes.len();
                bytes.extend_from_slice(&[0, 0]);
                if c == (Cell {
                    ch: c.ch,
                    ..Cell::default()
                }) {
                    bytes.push(0);
                } else if let Some(slot) = styles[..used]
                    .iter()
                    .position(|a| Cell { ch: c.ch, ..*a } == c)
                {
                    bytes.push(1 + slot as u8);
                } else {
                    if used < styles.len() {
                        styles[used] = c;
                        used += 1;
                    }
                    bytes.push(
                        128 | c.bold as u8
                            | (c.underline as u8) << 1
                            | (c.wide as u8) << 2
                            | (u8::from(c.style.0 != 0) << 3)
                            | (u8::from(c.fixed()) << 4)
                            | (u8::from(c.layout() & 0x7fff != 0) << 5),
                    );
                    if c.style.0 != 0 {
                        bytes.push(c.style.0)
                    }
                    for word in [c.fg, c.bg, c.mark as u32] {
                        bytes.extend_from_slice(&word.to_ne_bytes());
                    }
                    #[cfg(feature = "links")]
                    bytes.extend_from_slice(&c.link.to_ne_bytes());
                    if c.layout() & 0x7fff != 0 {
                        bytes.extend_from_slice(&c.layout().to_ne_bytes());
                    }
                }
                let begin = bytes.len();
                for cell in run {
                    if cell.ch.is_ascii() {
                        bytes.push(cell.ch as u8);
                    } else {
                        bytes.extend_from_slice(cell.ch.encode_utf8(&mut [0; 4]).as_bytes());
                    }
                }
                let length = (bytes.len() - begin) as u16;
                bytes[header..header + 2].copy_from_slice(&length.to_ne_bytes());
            }
        }
        if bytes.len() >= size_of_val(row) || row.len() > u32::MAX as usize {
            return match last {
                Some(Self::Styled(a)) if a.as_ref() == row => Self::Styled(a.clone()),
                _ => Self::Styled(Arc::from(row)),
            };
        }
        if let Some(line @ Self::Runs(a, _)) = last
            && a.as_ref() == bytes
        {
            return line.clone();
        }
        Self::Runs(Arc::from(bytes.as_slice()), row.len() as u32)
    }

    fn unpack(mut data: &[u8], len: usize) -> Vec<Cell> {
        // Private in-memory data generated only by pack().
        fn take<const N: usize>(data: &mut &[u8]) -> [u8; N] {
            let (a, b) = data.split_first_chunk().unwrap();
            *data = b;
            *a
        }
        let mut styles = [Cell::default(); 8];
        let mut used = 0;
        let mut row = Vec::with_capacity(len);
        while row.len() < len {
            let size = u16::from_ne_bytes(take(&mut data)) as usize;
            let [flags] = take(&mut data);
            if flags == Self::WIDE_PLAIN {
                let (text, rest) = data.split_at(size);
                data = rest;
                let mut it = std::str::from_utf8(text).unwrap().chars().peekable();
                while let Some(ch) = it.next() {
                    if row.len() == len {
                        break;
                    }
                    row.push(Cell {
                        ch,
                        wide: it.peek() == Some(&'\0'),
                        ..Cell::default()
                    });
                }
                continue;
            }
            let style = if flags == 0 {
                Cell::default()
            } else if flags <= 8 {
                styles[flags as usize - 1]
            } else {
                Cell {
                    style: super::Style(if flags & 8 != 0 {
                        take::<1>(&mut data)[0]
                    } else {
                        0
                    }),
                    fg: u32::from_ne_bytes(take(&mut data)),
                    bg: u32::from_ne_bytes(take(&mut data)),
                    mark: char::from_u32(u32::from_ne_bytes(take(&mut data))).unwrap(),
                    #[cfg(feature = "links")]
                    link: u16::from_ne_bytes(take(&mut data)),
                    bold: flags & 1 != 0,
                    underline: flags & 2 != 0,
                    wide: flags & 4 != 0,
                    #[cfg(feature = "graphemes")]
                    sizing: if flags & 32 != 0 {
                        u16::from_ne_bytes(take(&mut data))
                    } else {
                        u16::from(flags & 16) << 11
                    },
                    ..Cell::default()
                }
            };
            if flags >= 128 && used < styles.len() {
                styles[used] = style;
                used += 1;
            }
            let (text, rest) = data.split_at(size);
            data = rest;
            row.extend(
                std::str::from_utf8(text)
                    .unwrap()
                    .chars()
                    .take(len - row.len())
                    .map(|ch| Cell { ch, ..style }),
            );
        }
        row
    }
    fn decode(&self, width: usize) -> Cow<'_, [Cell]> {
        let len = width.min(self.len());
        match self {
            Self::Empty => Cow::Borrowed(&[]),
            #[cfg(feature = "cold-history")]
            Self::Cold(block, off, _) => Cow::Owned(block.decode(*off as usize, len)),
            #[cfg(feature = "page-transfer")]
            Self::Bank(a, off, _) => Cow::Borrowed(&a[*off as usize..][..len]),
            Self::Repeat(c, _) => Cow::Owned(vec![**c; len]),
            Self::Ascii(a) => Cow::Owned(
                a[..len]
                    .iter()
                    .map(|&b| Cell {
                        ch: b as char,
                        ..Cell::default()
                    })
                    .collect(),
            ),
            Self::Runs(a, _) => Cow::Owned(Self::unpack(a, len)),
            Self::Styled(a) => Cow::Borrowed(&a[..len]),
        }
    }
    #[cfg(all(test, feature = "history"))]
    fn shared(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Repeat(a, _), Self::Repeat(b, _)) => Arc::ptr_eq(a, b),
            (Self::Ascii(a), Self::Ascii(b)) => Arc::ptr_eq(a, b),
            (Self::Runs(a, _), Self::Runs(b, _)) => Arc::ptr_eq(a, b),
            (Self::Styled(a), Self::Styled(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct History {
    #[cfg(feature = "desktop")]
    pub(super) identity: std::sync::OnceLock<Arc<()>>,
    #[cfg(feature = "desktop")]
    pub(super) removed: usize,
    #[cfg(feature = "deferred-gaps")]
    gaps: usize,
    #[cfg(feature = "page-transfer")]
    pending_bank: bool,
    #[cfg(feature = "geometry-index")]
    geometry: Option<Box<geometry::Geometry>>,
    lines: VecDeque<Line>,
    extents: VecDeque<crate::Extent>,
    // Temporarily hidden suffix when shrinking around a cursor above text.
    tail: Vec<(Line, crate::Extent)>,
    #[cfg(feature = "cold-history")]
    scanned: usize,
    // Immutable prefix known to fit this many columns without wraps.
    fit: (usize, usize),
    cells: usize,
    offset: usize,
    // Physical slot and number of initial ASCII cells to patch in the
    // most recent immutable history entry. Zero means an exact match.
    pub(super) matching: Option<(usize, usize)>,
    // Slot p duplicates its ring predecessor except for tag - 1 leading
    // plain ASCII cells. Tag zero means unknown. Allocated on first reuse.
    pub(super) copies: Vec<u8>,
}
impl History {
    fn length(&self) -> usize {
        #[cfg(feature = "deferred-gaps")]
        return self.lines.len() + self.gaps;
        #[cfg(not(feature = "deferred-gaps"))]
        self.lines.len()
    }
    #[cfg(feature = "deferred-gaps")]
    fn flush_gaps(&mut self) {
        if self.gaps == 0 {
            return;
        }
        self.lines.resize(self.length(), Line::Empty);
        self.extents
            .resize(self.lines.len(), crate::Extent::default());
        self.gaps = 0;
    }
    #[cfg(feature = "deferred-gaps")]
    fn append_empty(&mut self) -> usize {
        let removed = usize::from(self.length() == 8192);
        if removed > 0 {
            if let Some(line) = self.lines.pop_front() {
                self.cells -= line.len();
                self.extents.pop_front();
                self.fit.0 = self.fit.0.saturating_sub(1);
                #[cfg(feature = "cold-history")]
                {
                    self.scanned = self.scanned.saturating_sub(1)
                }
                #[cfg(feature = "geometry-index")]
                {
                    self.geometry = None
                }
            } else {
                self.gaps -= 1
            }
        }
        self.gaps += 1;
        removed
    }
    fn last_line(&self) -> Option<&Line> {
        #[cfg(feature = "deferred-gaps")]
        if self.gaps != 0 {
            return Some(&Line::Empty);
        }
        self.lines.back()
    }

    #[cfg(feature = "page-transfer")]
    fn seal(&mut self) {
        if !std::mem::take(&mut self.pending_bank) {
            return;
        }
        for entry in &mut self.lines {
            if let Line::Bank(a, off, n) = entry {
                *entry = Line::save(&a[*off as usize..][..*n as usize], None)
            }
        }
    }
    #[cold]
    fn evict_equal(&mut self, cost: usize) -> usize {
        // Large incoming rows can evict many equally priced lines.
        // Drain the same prefix from the metadata and payload rings.
        let excess = (self.cells + cost).saturating_sub(16 * 1024 * 1024 / size_of::<Cell>());
        if excess > 0
            && let Some(front) = self.lines.front()
            && front.len() < excess
        {
            let len = front.len();
            let max = if len == 0 {
                self.lines.len()
            } else {
                excess.div_ceil(len)
            };
            let n = self
                .lines
                .iter()
                .take(max)
                .take_while(|r| r.len() == len)
                .count();
            if n >= 2 {
                self.lines.drain(..n);
                self.extents.drain(..n);
                self.cells -= len * n;

                #[cfg(feature = "geometry-index")]
                {
                    self.geometry = None;
                }
                return n;
            }
        }
        0
    }
    // Evict before inserting. A full 8192-row ring never has to double.
    fn push(&mut self, line: Line, extent: crate::Extent) -> usize {
        let mut removed = 0;
        let cost = line.len();
        while self.lines.len() >= 8192 || self.cells + cost > 16 * 1024 * 1024 / size_of::<Cell>() {
            if self.cells + cost > 16 * 1024 * 1024 / size_of::<Cell>() {
                let n = self.evict_equal(cost);
                if n != 0 {
                    removed += n;
                    continue;
                }
            }
            let Some(old) = self.lines.pop_front() else {
                return removed + 1;
            };
            self.extents.pop_front();
            #[cfg(feature = "geometry-index")]
            {
                self.geometry = None;
            }
            self.cells -= old.len();
            removed += 1;
        }
        #[cfg(feature = "cold-history")]
        {
            self.scanned = self.scanned.saturating_sub(removed);
        }
        self.fit.0 = self.fit.0.saturating_sub(removed);
        self.lines.push_back(line);
        self.extents.push_back(extent);
        self.cells += cost;
        removed
    }
}

impl Screen {
    pub fn reclaim(&mut self) {
        #[cfg(feature = "images")]
        self.images.reclaim();
        #[cfg(all(feature = "images", feature = "idle-buffers"))]
        self.trim_images();
        let h = &mut self.history;
        #[cfg(feature = "page-transfer")]
        h.seal();
        // Release the uninitialized tail after large clears, only at idle.
        if self.cells.capacity().saturating_sub(self.cells.len()) * size_of::<Cell>() >= 256 * 1024
            && self.cells.capacity() / 4 >= self.cells.len()
        {
            self.cells.shrink_to_fit()
        }
        if h.lines.capacity() > 2 * h.lines.len() + 256 {
            h.lines.shrink_to_fit();
            h.extents.shrink_to_fit();
        }
        if h.tail.capacity() > 2 * h.tail.len() + 128 {
            h.tail.shrink_to_fit()
        }
        if self.replies.capacity() > 4096 {
            self.replies.shrink_to_fit()
        }
        if let Some(primary) = &mut self.primary {
            primary.reclaim()
        }
    }
    // A full-page erase disconnects the visible page from an unfinished
    // logical line in scrollback. Otherwise a resize joins the two again.
    pub(crate) fn detach_history_wrap(&mut self) {
        let h = &mut self.history;
        if h.length() == h.extents.len()
            && let Some(e) = h.extents.back_mut()
            && e.wrapped()
        {
            e.0 &= !crate::Extent::WRAP;
            #[cfg(feature = "geometry-index")]
            if let Some(index) = &mut h.geometry {
                index.truncate(h.extents.len() - 1);
            }
        }
    }
    pub(crate) fn clear_tail(&mut self) {
        self.history.tail = Vec::new()
    }
    pub fn alternate(&self) -> bool {
        self.primary.is_some()
    }
    // These modes belong to the terminal session. An application can
    // enable them before changing grids and reset them on either side.
    fn inherit_modes(&mut self, from: &Self) {
        self.unfocused = from.unfocused;
        self.visible = from.visible;
        self.application = from.application;
        self.mouse = from.mouse;
        self.sgr_mouse = from.sgr_mouse;
        self.bracketed = from.bracketed;
        self.modes.vt.insert = from.modes.vt.insert;
        self.modes.vt.newline = from.newline_mode();
        self.modes.focus = from.modes.focus;
        self.modes.sync = from.modes.sync;
    }
    pub(crate) fn switch(&mut self, on: bool) {
        if on == self.alternate() {
            return;
        }
        if on {
            let mut alt = Self::new(self.cols, self.rows);
            // A fresh alternate grid inherits the current cursor. Its
            // explicit DECSC slot survives leaving and re-entering the grid.
            alt.x = self.x;
            alt.y = self.y;
            alt.pending = self.pending;
            alt.pen = self.pen;
            alt.inverse = self.inverse;
            alt.wrap = self.wrap;
            alt.modes.vt.charset = self.modes.vt.charset;
            if let Some(saved) = self.modes.vt.alternate_save.take() {
                let ((x, y), pending, state) = *saved;
                alt.saved = (x.min(self.cols - 1), y.min(self.rows - 1));
                alt.saved_pending = pending && x + 1 == self.cols;
                alt.modes.vt.saved = state;
            }
            alt.inherit_modes(self);
            alt.blink = self.blink;
            alt.cursor_shape = self.cursor_shape;
            alt.replies = std::mem::take(&mut self.replies);
            let main = std::mem::replace(self, alt);
            self.primary = Some(Box::new(main));
        } else if let Some(mut main) = self.primary.take() {
            main.modes.vt.alternate_save = Some(Box::new((
                self.saved,
                self.saved_pending,
                self.modes.vt.saved,
            )));
            main.zoom_grid(self.cols, self.rows);
            main.inherit_modes(self);
            main.replies = std::mem::take(&mut self.replies);
            #[cfg(feature = "images")]
            {
                main.images.changed = true;
            }
            main.dirty.fill(true);
            *self = *main;
        }
    }
    // Only complete, materialized page scrolls may give away the grid.
    // No additional bank until the previous one has been sealed.
    #[cfg(feature = "page-transfer")]
    pub(crate) fn transfer_page(&mut self) -> bool {
        if self.rows < 2
            || self.history.pending_bank
            || self.cells.len() != self.cols * self.rows
            || self.cells.capacity() * size_of::<Cell>() > 256 * 1024
            || self.blank() != Cell::default()
        {
            return false;
        }
        let bank = Arc::new(std::mem::replace(
            &mut self.cells,
            vec![Cell::default(); self.cols],
        ));
        self.history.pending_bank = true;
        self.history.matching = None;
        for y in 0..self.rows {
            let p = self.physical(y);
            let entry = Line::Bank(bank.clone(), (p * self.cols) as u32, self.used[p] as u32);
            self.record(entry, self.lines[p]);
        }
        self.reset_page();
        true
    }
    pub(crate) fn remember(&mut self, n: usize) {
        if self.alternate() || !cfg!(feature = "history") {
            return;
        }
        for y in 0..n {
            let row = self.row(y);
            let len = self.used[self.physical(y)];
            let slice = &row[..len];
            let saved = match (self.history.last_line(), self.history.matching) {
                (Some(line), Some((p, prefix))) if p == self.physical(y) => {
                    line.patch(&slice[..prefix])
                }
                (last, _) => Line::save(slice, last),
            };
            // Inspect the edge before the old row is recycled.
            let matching = if y + 1 < self.rows {
                let next = self.physical(y + 1);
                match self.history.copies.get(next).copied().unwrap_or(0) {
                    0 => (!matches!(saved, Line::Ascii(_))
                        && self.used[next] == len
                        && self.physical_row(next)[..len] == *slice)
                        .then_some((next, 0)),
                    tag => Some((next, usize::from(tag - 1))),
                }
            } else {
                None
            };
            let extent = self.lines[self.physical(y)];
            self.history.matching = matching;
            self.record(saved, extent);
        }
    }
    fn record(&mut self, saved: Line, extent: crate::Extent) {
        let h = &mut self.history;
        #[cfg(feature = "deferred-gaps")]
        let removed = if matches!(saved, Line::Empty) && extent.0 == 0 {
            h.append_empty()
        } else {
            h.flush_gaps();
            h.push(saved, extent)
        };
        #[cfg(not(feature = "deferred-gaps"))]
        let removed = h.push(saved, extent);
        #[cfg(feature = "desktop")]
        {
            h.removed = h.removed.wrapping_add(removed);
        }
        for _ in 0..removed {
            self.selection = self
                .selection
                .and_then(|(a, b)| Some((a.checked_sub(self.cols)?, b - self.cols)));
        }
        if h.offset > 0 {
            h.offset = (h.offset + 1).min(h.length());
        }
    }
    pub fn offset(&self) -> usize {
        self.history.offset
    }
    // The live row at y moves to y + offset, keeping its physical slot.
    pub fn view_origin(&self) -> usize {
        if self.offset() == 0 {
            return self.origin;
        }
        (self.origin + self.rows - self.offset() % self.rows) % self.rows
    }
    pub fn browse(&mut self, delta: isize) {
        let value = self
            .offset()
            .saturating_add_signed(delta)
            .min(self.history.length());
        if value != self.offset() {
            let old = self.offset();
            self.history.offset = value;
            #[cfg(feature = "paged-history")]
            self.prefetch_history(self.history_len() - value);
            let count = value.abs_diff(old);
            if count >= self.rows {
                self.dirty.fill(true);
                return;
            }
            let start = if value > old { 0 } else { self.rows - count };
            let origin = self.view_origin();
            for y in start..start + count {
                self.dirty.mark((origin + y) % self.rows);
            }
        }
    }
    pub fn view_row(&self, y: usize) -> Cow<'_, [Cell]> {
        self.absolute_row(self.history_len() - self.offset() + y)
    }
    #[cfg(feature = "desktop")]
    pub fn view_wrapped(&self, y: usize) -> bool {
        y < self.rows
            && self
                .extent(self.history_len() - self.offset() + y)
                .wrapped()
    }
    pub fn history_len(&self) -> usize {
        self.history.length()
    }
    pub fn view_base(&self) -> usize {
        (self.history_len() - self.offset()) * self.cols
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn shared_ascii(&self, y: usize) -> Option<&Arc<[u8]>> {
        if let Line::Ascii(bytes) = self.history.lines.get(y)?
            && bytes.len() <= 512
            && bytes.len() <= self.cols
        {
            return Some(bytes);
        }
        None
    }
    #[cfg(feature = "desktop")]
    pub(crate) fn plain_bytes<'a>(&'a self, y: usize, _buf: &'a mut [u8; 512]) -> Option<&'a [u8]> {
        let line = self.history.lines.get(y)?;
        let n = self.cols.min(self.extent(y).end()).min(line.len());
        let bytes = match line {
            Line::Ascii(a) => &a[..n],
            #[cfg(feature = "cold-history")]
            Line::Cold(b, off, _) if !b.runs => {
                let offset = *off as usize;
                let row = b.row_bytes(offset, n, _buf);
                &row[offset % row.len()..][..n]
            }
            _ => return None,
        };
        bytes.iter().all(|&x| x >= 32).then_some(bytes)
    }
    // Compact a private styled stream to contiguous UTF-8. Abort before
    // emitting anything when the header requires cell-aware processing.
    #[cfg(feature = "desktop")]
    pub(crate) fn run_text<'a>(
        &self,
        y: usize,
        out: &'a mut [u8; 512],
    ) -> Option<(&'a str, usize)> {
        let line = self.history.lines.get(y)?;
        let n = self.cols.min(self.extent(y).end()).min(line.len());
        #[cfg(feature = "cold-history")]
        let mut scratch = [0; 512];
        let mut d = match line {
            Line::Runs(a, _) => a.as_ref(),
            #[cfg(feature = "cold-history")]
            Line::Cold(block, offset, _) if block.runs => {
                block.row_bytes(*offset as usize, n, &mut scratch)
            }
            _ => return None,
        };
        let mut used = 0;
        while !d.is_empty() {
            let len = u16::from_ne_bytes([d[0], d[1]]) as usize;
            let flags = d[2];
            d = &d[3..];
            if flags == Line::WIDE_PLAIN {
                return None;
            }
            if flags >= 128 {
                if flags & (4 | 16 | 32) != 0 {
                    return None;
                }
                d = &d[usize::from(flags & 8 != 0)..];
                if d[8..12] != [0; 4] {
                    return None;
                }
                d = &d[12 + 2 * usize::from(cfg!(feature = "links"))..];
            }
            let target = out.get_mut(used..used + len)?;
            target.copy_from_slice(&d[..len]);
            used += len;
            d = &d[len..];
        }
        let bytes = &out[..used];
        if bytes.iter().any(|&c| c < 32) {
            return None;
        }
        Some((std::str::from_utf8(bytes).ok()?, n))
    }
    pub(crate) fn absolute_row(&self, y: usize) -> Cow<'_, [Cell]> {
        if let Some(line) = self.history.lines.get(y) {
            line.decode(self.cols)
        } else if y < self.history_len() {
            Cow::Borrowed(&[])
        } else {
            Cow::Borrowed(self.row(y - self.history_len()))
        }
    }
    pub(crate) fn extent(&self, y: usize) -> crate::Extent {
        self.history.extents.get(y).copied().unwrap_or_else(|| {
            if y < self.history_len() {
                crate::Extent::default()
            } else {
                self.lines[self.physical(y - self.history_len())]
            }
        })
    }
    // A single contiguous selection cannot straddle two different motions.
    pub(crate) fn scroll_selection(&mut self, top: usize, down: bool, n: usize) {
        let Some((a, b)) = self.selection else {
            return;
        };
        let first = a / self.cols;
        let last = b / self.cols;
        let start = top + self.history_len();
        let end = self.bottom + self.history_len();
        if last < start || first >= end {
            return;
        }
        self.selection = if first < start || last >= end {
            None
        } else if down && last + n < end {
            Some((a + n * self.cols, b + n * self.cols))
        } else if !down && first >= start + n {
            Some((a - n * self.cols, b - n * self.cols))
        } else {
            None
        };
        self.dirty.fill(true);
    }
    pub fn select(&mut self, range: Option<(usize, usize)>) {
        let last = self.cols * self.rows - 1;
        let base = self.view_base();
        self.select_absolute(
            range.map(|(a, b)| (base + a.min(last), base + b.min(last))),
            false,
        )
    }
    /// Expand a click within a logical line. Decode each history row only once.
    pub fn unit(&self, i: usize, clicks: u8) -> (usize, usize) {
        // A queued click can outlive its grid after resize or eviction.
        let i = i.min((self.history_len() + self.rows) * self.cols - 1);
        if clicks < 2 {
            return (i, i);
        }
        let mut first = i / self.cols;
        let mut last = first;
        while first > 0 && self.extent(first - 1).wrapped() {
            first -= 1
        }
        while last + 1 < self.history_len() + self.rows && self.extent(last).wrapped() {
            last += 1
        }
        let base = first * self.cols;
        if clicks >= 3 {
            return (base, (last + 1) * self.cols - 1);
        }
        let mut chars = Vec::new();
        for y in first..=last {
            let row = self.absolute_row(y);
            for (x, c) in row.iter().take(self.extent(y).end()).enumerate() {
                if c.ch != '\0' {
                    chars.push((y * self.cols + x, c.ch))
                }
            }
        }
        let Some(j) = chars.iter().rposition(|&(pos, _)| pos <= i) else {
            return (i, i);
        };
        if i % self.cols >= self.extent(i / self.cols).end() {
            return (i, i);
        }
        let expand = |accept: &dyn Fn(char) -> bool| {
            let (mut a, mut b) = (j, j);
            while a > 0 && accept(chars[a - 1].1) {
                a -= 1
            }
            while b + 1 < chars.len() && accept(chars[b + 1].1) {
                b += 1
            }
            (a, b)
        };
        let (a, mut b) = expand(&|c| !c.is_whitespace() && !"<>\\\"`".contains(c));
        let token: String = chars[a..=b].iter().map(|v| v.1).collect();
        if let Some(begin) = ["https://", "http://", "ftp://", "file://", "www."]
            .iter()
            .filter_map(|p| token.find(p))
            .min()
        {
            let start = a + token[..begin].chars().count();
            let mut excess = [('(', ')'), ('[', ']'), ('{', '}')].map(|(l, r)| {
                let url = &token[begin..];
                (
                    r,
                    url.matches(r)
                        .count()
                        .saturating_sub(url.matches(l).count()),
                )
            });
            while b > start {
                let ch = chars[b].1;
                if let Some((_, count)) = excess.iter_mut().find(|(r, n)| *r == ch && *n > 0) {
                    *count -= 1
                } else if !".,;:!?'".contains(ch) {
                    break;
                }
                b -= 1;
            }
            if (start..=b).contains(&j) {
                return (chars[start].0, chars[b].0);
            }
        }
        let class = |c: char| {
            if c.is_whitespace() {
                0
            } else if c.is_alphanumeric() || c == '_' {
                1
            } else {
                c as u32 + 2
            }
        };
        let (a, b) = expand(&|c| class(c) == class(chars[j].1));
        (chars[a].0, chars[b].0)
    }
    pub fn rectangular(&self) -> bool {
        self.rectangle
    }
    pub fn select_absolute(&mut self, range: Option<(usize, usize)>, rectangle: bool) {
        let last = (self.history_len() + self.rows) * self.cols - 1;
        let next = range.map(|(a, b)| (a.min(b).min(last), a.max(b).min(last)));
        if self.selection == next && self.rectangle == rectangle {
            return;
        }
        if self.rectangle || rectangle {
            self.dirty.fill(true);
        }
        self.rectangle = rectangle;
        let base = self.view_base();
        let origin = self.view_origin();
        // While dragging, interior rows stay selected. Only the rows
        // swept by a moving endpoint can change, even on a reversed drag.
        let mut damage = |a: usize, b: usize| {
            if a.max(b) < base {
                return;
            }
            for y in a.min(b).saturating_sub(base) / self.cols
                ..=((a.max(b) - base) / self.cols).min(self.rows - 1)
            {
                self.dirty.mark((origin + y) % self.rows);
            }
        };
        match (self.selection, next) {
            (Some((a, b)), Some((c, d))) => {
                if a != c {
                    damage(a, c);
                }
                if b != d {
                    damage(b, d);
                }
            }
            (Some((a, b)), None) | (None, Some((a, b))) => damage(a, b),
            (None, None) => (),
        }
        self.selection = next;
    }

    /// The same half-open span drives painting and copying. A wide character
    /// is indivisible, even if a drag starts or ends on its second column.
    pub fn selected_span(&self, y: usize, row: &[Cell]) -> std::ops::Range<usize> {
        self.span(self.view_base() / self.cols + y, row)
    }
    fn span(&self, y: usize, row: &[Cell]) -> std::ops::Range<usize> {
        let Some((a, b)) = self.selection else {
            return 0..0;
        };
        let base = y * self.cols;
        let mut start = a.saturating_sub(base);
        let mut end = b.saturating_add(1).saturating_sub(base).min(row.len());
        if self.rectangle && y >= a / self.cols && y <= b / self.cols {
            start = (a % self.cols).min(b % self.cols);
            end = ((a % self.cols).max(b % self.cols) + 1).min(row.len());
        }
        end = end.min(self.extent(y).end());
        if start >= end {
            return 0..0;
        }
        if start > 0 && row[start - 1].wide {
            start -= 1;
        }
        if end < row.len() && row[end - 1].wide {
            end += 1;
        }
        if let Some((_, _, dx, 0)) = row[start].tile() {
            start = start.saturating_sub(dx);
        }
        if let Some((s, w, dx, 0)) = row[end - 1].tile() {
            end = (end - 1 + s * w - dx).min(row.len());
        }
        start..end
    }

    // Suppress only intact padding following a selected tab, including
    // across soft wraps. Overwritten or unselected tabs leave plain spaces.
    pub(crate) fn text_cells<'a>(
        row: &'a [Cell],
        span: std::ops::Range<usize>,
        tab: &'a mut bool,
    ) -> impl Iterator<Item = (usize, Cell)> + 'a {
        span.filter_map(move |x| {
            let mut c = row[x];
            if c.ch == Cell::TAB_PAD {
                if *tab {
                    return None;
                }
                c.ch = ' ';
            }
            *tab = c.ch == '\t';
            (!c.continuation()).then_some((x, c))
        })
    }

    pub fn selected(&self) -> String {
        let mut out = String::new();
        self.selection_chunks(|chunk| out.push_str(&chunk));
        out
    }
    pub fn selection_chunks(&self, mut emit: impl FnMut(String)) {
        let Some((start, end)) = self.selection else {
            return;
        };
        let mut text = String::new();
        let mut previous = None;
        let mut tab = false;
        for y in start / self.cols..=(end / self.cols).min(self.history_len() + self.rows - 1) {
            // Plain history has no wide continuations or tiles. Decode only
            // the selected byte interval, even on a very wide line.
            #[cfg(feature = "cold-history")]
            let mut scratch = [0; 512];
            let ascii = self.history.lines.get(y).and_then(|line| {
                let base = y * self.cols;
                let (a, b) = if self.rectangle {
                    (
                        (start % self.cols).min(end % self.cols),
                        (start % self.cols).max(end % self.cols) + 1,
                    )
                } else {
                    (start.saturating_sub(base), end.saturating_sub(base) + 1)
                };
                let b = b.min(line.len()).min(self.extent(y).end());
                let a = a.min(b);
                let bytes = match line {
                    Line::Ascii(line) => &line[a..b],
                    #[cfg(feature = "cold-history")]
                    Line::Cold(block, off, _) if !block.runs && a < b => {
                        let offset = *off as usize + a;
                        let buf = block.row_bytes(offset, b - a, &mut scratch);
                        &buf[offset % buf.len()..][..b - a]
                    }
                    _ => return None,
                };
                bytes.iter().all(|&x| x >= 32).then_some(bytes)
            });
            let row = if ascii.is_some() {
                Cow::Borrowed(&[][..])
            } else {
                self.absolute_row(y)
            };
            let span = ascii.map_or_else(|| self.span(y, &row), |v| 0..v.len());
            if span.is_empty() {
                tab = false;
                continue;
            }
            if let Some(last) = previous {
                for i in last..y {
                    if self.rectangle || !self.extent(i).wrapped() {
                        tab = false;
                        text.push('\n')
                    }
                }
            }
            previous = Some(y);
            if let Some(bytes) = ascii {
                tab = false;
                text.push_str(std::str::from_utf8(bytes).unwrap());
                if text.len() >= 16384 {
                    emit(std::mem::take(&mut text))
                }
                continue;
            }
            for (_, c) in Self::text_cells(&row, span, &mut tab) {
                if c.ch != '\0' {
                    text.push(c.ch);
                    if let Some(t) = self.suffix(c.mark) {
                        text.push_str(t)
                    } else if c.mark != '\0' {
                        text.push(c.mark)
                    }
                    if text.len() >= 16384 {
                        emit(std::mem::take(&mut text))
                    }
                }
            }
        }
        if !text.is_empty() {
            emit(text)
        }
    }
    pub fn paste(&self, bytes: &[u8], out: &mut Vec<u8>) {
        let start = out.len();
        if self.bracketed {
            out.extend(b"\x1b[200~")
        }
        let payload = out.len();
        let mut cr = false;
        for &b in bytes {
            match b {
                b'\n' if cr => (),
                b'\r' | b'\n' if self.newline_mode() && !self.bracketed => out.extend(b"\r\n"),
                b'\r' | b'\n' => out.push(b'\r'),
                b'\t' | 32..=126 | 128..=255 => out.push(b),
                _ => (),
            }
            cr = b == b'\r';
        }
        if out.len() == payload {
            out.truncate(start);
        } else if self.bracketed {
            out.extend(b"\x1b[201~")
        }
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn exact_sharing_and_eviction() {
    let mut s = Screen::new(80, 2);
    let mut p = crate::Parser::new();
    for _ in 0..9000 {
        p.advance(&mut s, b"same\r\n");
    }
    assert_eq!(s.history.lines.len(), 8192);
    assert!(
        s.history
            .lines
            .iter()
            .all(|line| line.shared(&s.history.lines[0]))
    );
    s.browse(isize::MAX);
    let mut linear = VecDeque::from(vec![s.history.lines[0].decode(80).into_owned(); 8192]);
    for i in 0..8296 {
        let expected = s.row(0)[..s.used[s.physical(0)]].to_vec();
        linear.pop_front();
        linear.push_back(expected);
        p.advance(
            &mut s,
            if i % 2 == 0 {
                b"\x1b[31msame\r\n"
            } else {
                b"\x1b[32msame\r\n"
            },
        );
        assert_eq!(s.view_row(0), linear[0]);
        assert_eq!(s.view_row(1), linear[1]);
    }
    assert_eq!(s.history.cells, linear.iter().map(Vec::len).sum::<usize>());
    for (saved, row) in s.history.lines.iter().zip(linear) {
        assert_eq!(saved.decode(80), row);
    }
    assert!(!s.history.lines[0].shared(&s.history.lines[1]));
}

#[test]
#[cfg(feature = "history")]
fn compact_rows_keep_all_attributes() {
    let plain: Vec<_> = (0u8..128)
        .map(|b| Cell {
            ch: b as char,
            ..Cell::default()
        })
        .collect();
    let line = Line::save(&plain, None);
    assert!(matches!(&line,Line::Ascii(a) if a.len()==128));
    assert_eq!(line.decode(70).as_ref(), &plain[..70]);
    for i in 0..9 {
        let mut row = plain.clone();
        let c = &mut row[64];
        match i {
            0 => c.bold = true,
            1 => c.underline = true,
            2 => c.wide = true,
            3 => c.ch = '界',
            4 => c.mark = '\u{301}',
            5 => c.fg = 0,
            6 => c.bg = 0,
            #[cfg(feature = "links")]
            7 => c.link = 1,
            #[cfg(feature = "graphemes")]
            8 => c.sizing = 0x8000,
            _ => continue,
        }
        let saved = Line::save(&row, Some(&line));
        assert!(matches!(saved, Line::Runs(..)));
        assert_eq!(saved.decode(128), row);
        assert!(saved.shared(&Line::save(&row, Some(&saved))));
    }
}

// Keep the concrete Lean example in sync with this target's layout.
#[test]
#[cfg(all(target_arch = "x86_64", feature = "links", feature = "history"))]
fn default_payload_model() {
    assert_eq!(size_of::<Cell>(), 24);
    assert_eq!(size_of::<Line>(), 24);
    assert_eq!(size_of::<bool>() + size_of::<usize>(), 9);
    let mut s = Screen::new(102, 50);
    let mut p = crate::Parser::new();
    for i in 0..8296 {
        p.advance(&mut s, format!("{i:080}\r\n").as_bytes());
    }
    assert_eq!(s.history.lines.len(), 8192);
    let mut payload = s.cells.len() * size_of::<Cell>() + 9 * s.rows;
    for l in &s.history.lines {
        let Line::Ascii(bytes) = l else {
            panic!("unexpected styled row")
        };
        payload += size_of::<Line>() + bytes.len();
    }
    assert_eq!(size_of::<crate::Extent>(), 4);
    payload += size_of::<crate::Extent>() * (s.lines.len() + s.history.extents.len());
    assert_eq!(payload, 1015978);
    assert!(s.history.copies.is_empty());
    let block: String = (0..8296).map(|i| format!("{i:08} {:071}\r\n", 0)).collect();
    p.advance(&mut s, block.as_bytes());
    assert_eq!(s.history.copies.len(), 50);
    assert_eq!(payload + s.history.copies.len(), 1016028);
    for (i, line) in s.history.lines.iter().enumerate() {
        let Line::Ascii(bytes) = line else {
            panic!("expected ASCII")
        };
        // 8296 records minus 49 live records and 8192 retained records.
        assert_eq!(&bytes[..8], format!("{:08}", i + 55).as_bytes());
        assert_eq!(bytes.len(), 81);
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn history_release() {
    let mut s = Screen::new(80, 2);
    assert_eq!(s.history.lines.capacity(), 0);
    let mut p = crate::Parser::new();
    for i in 0..9000 {
        p.advance(&mut s, format!("{i}\r\n").as_bytes());
    }
    let Line::Ascii(row) = &s.history.lines[0] else {
        panic!("expected compact history")
    };
    let weak = Arc::downgrade(row);
    p.advance(&mut s, b"\x1b[3J");
    assert_eq!(s.history.lines.capacity(), 0);
    assert!(weak.upgrade().is_none());
}

#[test]
#[cfg(feature = "history")]
fn style_run_roundtrip() {
    let mut row = vec![
        Cell {
            ch: '😀',
            ..Cell::default()
        };
        17000
    ];
    for i in 0..320 {
        let c = &mut row[i];
        c.ch = ['界', '\0', 'é', 'a'][i % 4];
        c.mark = if i % 3 == 0 { '\u{301}' } else { '\0' };
        c.wide = i % 4 == 0;
        c.fg = (i * 65537) as u32;
        c.bg = 0x123456;
        c.style.0 = (i % 160) as u8;
        c.bold = i % 2 == 0;
        c.underline = i % 5 == 0;
        #[cfg(feature = "links")]
        {
            c.link = i as u16;
        }
    }
    let saved = Line::save(&row, None);
    for n in [0, 1, 19, 321, 16999, 17000] {
        assert_eq!(saved.decode(n).as_ref(), &row[..n]);
    }
    assert!(saved.shared(&Line::save(&row, Some(&saved))));
}

#[cfg(all(test, feature = "history"))]
#[test]
fn neighbor_match_expires_on_edit() {
    for edit in [
        "Ω",
        "\x1b[31mπ",
        "\x1b[2K",
        "\x1b[P",
        "\x1b[2G\u{301}",
        "\x1b[2;3r\x1b[S\x1b[r",
        "\x1b[T",
        "\x1b[H",
    ] {
        let mut s = Screen::new(12, 4);
        let mut parser = crate::Parser::new();
        parser.advance(&mut s, "πabc\r\nπabc\r\nπabc\r\nxyz\r\n\x1b[H".as_bytes());
        assert_eq!(s.history.matching, Some((s.origin, 0)));
        parser.advance(&mut s, edit.as_bytes());
        let expected = s.row(0)[..s.used[s.origin]].to_vec();
        parser.advance(&mut s, b"\x1b[S");
        assert_eq!(
            s.absolute_row(s.history_len() - 1),
            expected,
            "logical {edit:?}"
        );
        #[cfg(feature = "deferred-gaps")]
        s.history.flush_gaps();
        assert_eq!(
            s.history.lines.back().unwrap().decode(12),
            expected,
            "{edit:?}"
        );
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn plain_unicode_run_matches_general_encoding() {
    for len in [1, 2, 63, 127, 128, 129] {
        for prefix in [0, len / 2, len - 1] {
            let mut row = vec![
                Cell {
                    ch: 'x',
                    ..Cell::default()
                };
                len
            ];
            for c in &mut row[prefix..] {
                c.ch = '𐀀';
            }
            let general = Line::pack(&row, None);
            let saved = Line::save(&row, Some(&general));
            if matches!(saved, Line::Repeat(..)) {
                assert!(saved.shared(&Line::save(&row, Some(&saved))))
            } else {
                assert!(saved.shared(&general))
            }
            assert_eq!(saved.decode(len), row);
            row[len - 1].bold = true;
            assert_eq!(Line::save(&row, Some(&saved)).decode(len), row);
        }
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn wide_history_respects_logical_budget_even_when_shared() {
    let mut s = Screen::new(202, 2);
    let mut p = crate::Parser::new();
    let record = format!("{}\r\n", "x".repeat(200));
    for _ in 0..5000 {
        p.advance(&mut s, record.as_bytes());
    }
    let limit = 16 * 1024 * 1024 / size_of::<Cell>();
    assert_eq!(s.history_len(), limit / 201);
    assert_eq!(s.history.cells, s.history_len() * 201);
}
#[test]
fn repeat_roundtrip_and_edit() {
    let c = Cell {
        ch: '─',
        fg: 0xabcdef,
        underline: true,
        ..Cell::default()
    };
    let mut row = vec![c; 500];
    let line = Line::save(&row, None);
    assert!(matches!(line, Line::Repeat(..)));
    assert_eq!(line.decode(100).as_ref(), &row[..100]);
    row[0] = Cell::default();
    assert_eq!(line.patch(&row[..1]).decode(500).as_ref(), &row);
}

#[test]
fn plain_wide_history_clipping_and_patch() {
    let mut s = Screen::new(20, 3);
    crate::Parser::new().advance(&mut s, "42 東京。a".as_bytes());
    let row = &s.row(0)[..10];
    let line = Line::save(row, None);
    let Line::Runs(bytes, _) = &line else {
        panic!()
    };
    assert_eq!(bytes[2], Line::WIDE_PLAIN);
    assert_eq!(bytes.len(), 3 + 4 + 3 * 4);
    for n in 0..=row.len() {
        assert_eq!(line.decode(n).as_ref(), &row[..n]);
    }
    let mut patched = row.to_vec();
    patched[0].ch = '7';
    assert_eq!(line.patch(&patched[..2]).decode(10), patched);
    for index in 0..row.len() {
        let mut special = row.to_vec();
        special[index].wide ^= true;
        assert_eq!(Line::save(&special, None).decode(10), special);
    }
}

#[cfg(all(test, feature = "page-transfer"))]
#[test]
fn transferred_ring() {
    let mut s = Screen::new(30, 5);
    let mut parser = crate::Parser::new();
    for i in 0..8 {
        parser.advance(&mut s, format!("row {i}\r\n").as_bytes());
    }
    let before: Vec<_> = (0..s.rows)
        .map(|y| s.row(y)[..s.used[s.physical(y)]].to_vec())
        .collect();
    let start = s.history_len();
    parser.advance(&mut s, b"\x1b[5Snew");
    assert!(s.history.pending_bank);
    for pass in 0..2 {
        for (i, row) in before.iter().enumerate() {
            assert_eq!(&*s.absolute_row(start + i), row.as_slice())
        }
        if pass == 0 {
            s.reclaim()
        }
    }
    assert!(!s.history.pending_bank)
}

#[cfg(all(test, feature = "deferred-gaps"))]
#[test]
fn gap_at_capacity() {
    let mut s = Screen::new(12, 3);
    let mut p = crate::Parser::new();
    p.advance(&mut s, b"before");
    p.advance(&mut s, &b"\r\n".repeat(8230));
    assert_eq!(s.history_len(), 8192);
    assert_eq!(s.history.gaps, 8192);
    assert!(s.history.lines.is_empty());
    s.browse(1024);
    assert!(s.view_row(0).is_empty());
    s.browse(-1024);
    p.advance(&mut s, b"after\r\n\r\n\r\n");
    assert_eq!(s.history.gaps, 0);
    assert_eq!(s.absolute_row(8191)[0].ch, 'a');
    s.zoom_grid(6, 3);
    s.zoom_grid(12, 3);
    assert!(s.history_len() <= 8192)
}
