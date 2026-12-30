//! Stream logical lines through a new ring. Only one history row is decoded
//! at a time. Positions are tracked in output rows before history eviction.
use super::*;
use crate::Extent;

impl Screen {
    pub fn zoom_grid(&mut self, cols: usize, rows: usize) {
        self.reflow_grid(cols, rows, None);
    }
    pub fn reflow_grid(
        &mut self,
        cols: usize,
        rows: usize,
        anchor: Option<usize>,
    ) -> Option<usize> {
        #[cfg(feature = "page-transfer")]
        self.history.seal();
        let drag = anchor.unwrap_or_default();
        if let Some(main) = &mut self.primary {
            main.zoom_grid(cols, rows);
            self.resize_clipped(cols, rows);
            return None;
        }
        if (cols, rows) == (self.cols, self.rows) {
            return None;
        }
        self.insert_edge = None;
        if self.top != 0 || self.bottom != self.rows {
            self.resize_clipped(cols, rows);
            return None;
        }
        let mut next = Self::new(cols, rows);
        #[cfg(feature = "deferred-gaps")]
        self.history.flush_gaps();
        let hist = self.history_len();
        #[cfg(feature = "images")]
        let mut images = self.images.anchors(hist);
        let (a, b) = self.selection.unwrap_or_default();
        let anchors = [
            (hist + self.y, self.x + usize::from(self.pending)),
            (
                hist + self.saved.1,
                self.saved.0 + usize::from(self.saved_pending),
            ),
            (a / self.cols, a % self.cols),
            (b / self.cols, b % self.cols),
            (hist - self.offset(), 0),
            (hist + self.modes.prompt.unwrap_or(0), 0),
            (drag / self.cols, drag % self.cols),
        ];
        let mut mapped = [None; 7];
        let mut last = self.y;
        for y in (self.y + 1..self.rows).rev() {
            if self.used[self.physical(y)] != 0 {
                last = y;
                break;
            }
        }
        let (mut line, mut x) = (0usize, 0usize);
        let live_end = hist + last + 1;
        let total = live_end + self.history.tail.len();
        let mut overflow = false;
        let mut remaining = 16 * 1024 * 1024 / size_of::<Cell>();
        let mut live_start = 0;
        // Lower slices of an automatically wrapped heading occupy physical
        // rows but add no logical columns to its first row.
        let mut reserved = 0usize;
        // Leave enough complete logical lines to populate the new viewport.
        // Height-only resizes can transfer the entire older ring unchanged.
        #[cfg(feature = "geometry-index")]
        let indexed = self.history.bounds(rows, cols, cols == self.cols);
        #[cfg(not(feature = "geometry-index"))]
        let indexed = None;
        let (mut keep, _limit) = indexed.unwrap_or_else(|| {
            let mut limit = hist;
            let mut needed = rows;
            while limit > 0 && (needed != 0 || self.history.extents[limit - 1].wrapped()) {
                limit -= 1;
                if !self.history.extents[limit].wrapped() {
                    needed = needed.saturating_sub(1);
                }
            }
            let mut keep = limit;
            if cols != self.cols {
                let (cached, width) = self.history.fit;
                let start = if cols >= width { cached.min(limit) } else { 0 };
                keep = (start..limit)
                    .find(|&i| {
                        let e = self.history.extents[i];
                        e.wrapped()
                            || e.0 & crate::sizing::TILES != 0
                            || self.history.lines[i].len().max(e.end()) > cols
                    })
                    .unwrap_or(limit);
            }
            (keep, limit)
        });
        // Re-expand compressed pairs before using any cached line widths.
        if self.cols == 1 && cols > 1 {
            keep = 0;
        }
        // A wrapped line must start in the same stream as its continuation.
        while keep > 0 && self.history.extents[keep - 1].wrapped() {
            keep -= 1;
        }
        if keep > 0 {
            let h = &mut self.history;
            let dst = &mut next.history;
            dst.fit = if cols != self.cols {
                (keep, cols)
            } else {
                (h.fit.0.min(keep), h.fit.1)
            };
            #[cfg(feature = "geometry-index")]
            if let Some(mut index) = h.geometry.take() {
                index.truncate(keep);
                dst.geometry = Some(index);
            }
            dst.lines = std::mem::take(&mut h.lines);
            dst.extents = std::mem::take(&mut h.extents);
            h.lines = dst.lines.split_off(keep);
            h.extents = dst.extents.split_off(keep);
            let remaining = h.lines.iter().map(Line::len).sum::<usize>();
            dst.cells = h.cells - remaining;
            #[cfg(feature = "cold-history")]
            {
                dst.scanned = h.scanned.min(keep);
            }
            for (index, &(y, x)) in anchors.iter().enumerate() {
                if y < keep {
                    mapped[index] = Some((y, x.min(cols - 1)));
                }
            }
            #[cfg(feature = "images")]
            for (y, x, result) in &mut images {
                if *y < keep {
                    *result = Some((*y, (*x).min(cols - 1)));
                }
            }
            line = keep;
        }
        #[allow(unused_mut)]
        let mut first = keep;
        // A cold ASCII page can supply visual rows as ranges. No character
        // array is materialized until a row is viewed, copied or searched.
        #[cfg(feature = "cold-history")]
        while first < _limit && self.cols != 1 {
            let i = first - keep;
            let e = self.history.extents[i];
            let old = &self.history.lines[i];
            if e.0 & crate::sizing::TILES != 0 || e.end() != old.len() {
                break;
            }
            let mut end = first + 1;
            let mut length = old.len();
            #[allow(unused_mut)]
            let mut source = match old {
                Line::Cold(page, off, _) if !page.runs => Some((page.clone(), *off)),
                Line::Ascii(bytes) if length > cols && !e.wrapped() => {
                    cold::Block::single(bytes).map(|page| (page, 0))
                }
                _ => None,
            };
            // For short, already-wrapped ASCII, reconstruct the source
            // bytes once. Keep every output part as an immutable slice.
            #[cfg(feature = "frontier-reflow")]
            if let Line::Ascii(bytes) = old
                && e.wrapped()
                && length == self.cols
                && length < 512
            {
                let mut buf = [0; 512];
                buf[..length].copy_from_slice(bytes);
                let (mut pos, mut n) = (first + 1, length);
                while pos < _limit {
                    let Line::Ascii(next) = &self.history.lines[pos - keep] else {
                        break;
                    };
                    let ext = self.history.extents[pos - keep];
                    if ext.0 & (Extent::FLAGS & !Extent::WRAP) != 0
                        || ext.end() != next.len()
                        || next.is_empty()
                        || n + next.len() > 512
                        || ext.wrapped() && next.len() != self.cols
                    {
                        break;
                    }
                    buf[n..n + next.len()].copy_from_slice(next);
                    n += next.len();
                    pos += 1;
                    if !ext.wrapped() {
                        let bytes = Arc::from(&buf[..n]);
                        source = cold::Block::single(&bytes).map(|block| (block, 0));
                        end = pos;
                        length = n;
                        break;
                    }
                }
            }
            // Join only consecutive slices of one immutable source row.
            // Arbitrary wraps (and tiles) keep the full grapheme-aware path.
            if let Some((page, off)) = &source {
                while end < _limit && self.history.extents[end - 1 - keep].wrapped() {
                    let Line::Cold(other, next_off, len) = &self.history.lines[end - keep] else {
                        break;
                    };
                    let ext = self.history.extents[end - keep];
                    if !Arc::ptr_eq(page, other)
                        || *next_off != *off + length as u32
                        || !page.same_row(*off, *next_off)
                        || ext.end() != *len as usize
                        || ext.0 & (Extent::FLAGS & !Extent::WRAP) != 0
                    {
                        break;
                    }
                    length += *len as usize;
                    end += 1;
                }
            }
            if self.history.extents[end - 1 - keep].wrapped() || (length > cols && source.is_none())
            {
                break;
            }
            let count = length.div_ceil(cols).max(1);
            let map = |y: usize, x: usize| {
                let cell = (y - first) * self.cols + x;
                let part = (cell / cols).min(count - 1);
                (line + part, (cell - part * cols).min(cols - 1))
            };
            for (index, &(y, x)) in anchors.iter().enumerate() {
                if (first..end).contains(&y) {
                    mapped[index] = Some(map(y, x));
                }
            }
            #[cfg(feature = "images")]
            for (y, x, result) in &mut images {
                if (first..end).contains(y) {
                    *result = Some(map(*y, *x));
                }
            }
            for part in 0..count {
                let start = part * cols;
                let len = (length - start).min(cols);
                let row = match &source {
                    Some((page, off)) => Line::Cold(page.clone(), *off + start as u32, len as u32),
                    None => old.clone(),
                };
                let mut flags = if part == 0 {
                    e.0 & Extent::FLAGS & !Extent::WRAP
                } else {
                    0
                };
                if part + 1 < count {
                    flags |= Extent::WRAP;
                }
                next.history.push(row, Extent(flags | len as u32));
            }
            first = end;
            line += count;
        }
        for y in first..total {
            if y == hist {
                live_start = line;
            }
            let mut extent = if y < hist {
                self.history.extents[y - keep]
            } else if y < live_end {
                self.lines[self.physical(y - hist)]
            } else {
                self.history.tail[y - live_end].1
            };
            let row = if y >= live_end {
                self.history.tail[y - live_end].0.decode(usize::MAX)
            } else if y < hist {
                self.history.lines[y - keep].decode(usize::MAX)
            } else {
                Cow::Borrowed(self.row(y - hist))
            };
            let expand = extent.0 & Extent::SQUEEZED != 0 && extent.end() == 1 && !row.is_empty();
            let pair;
            let row = if expand {
                let lead = row[0];
                pair = [
                    Cell { wide: true, ..lead },
                    Cell {
                        ch: '\0',
                        mark: '\0',
                        ..lead
                    },
                ];
                extent.set(2);
                Cow::Borrowed(&pair[..])
            } else {
                row
            };
            let mut len = extent.end().min(row.len());
            // Retain background-only cells without making them copyable.
            let used = if y < hist || y >= live_end {
                row.len()
            } else {
                self.used[self.physical(y - hist)]
            };
            if !extent.wrapped() && len < used {
                len += row[len..used]
                    .iter()
                    .rposition(|c| *c != Cell::default())
                    .map_or(0, |i| i + 1);
            }
            if !overflow
                && extent.wrapped()
                && extent.0 & crate::sizing::TILES != 0
                && len != 0
                && len <= x
                && next.y + reserved + 1 < rows
                && row[..len].iter().enumerate().all(|(i, c)| {
                    let Some((scale, w, dx, dy)) = c.tile() else {
                        return false;
                    };
                    dy == reserved + 1
                        && next.row(next.y)[i].tile() == Some((scale, w, dx, 0))
                        && next.row(next.y)[i].ch == c.ch
                })
            {
                reserved += 1;
                let dest = next.y + reserved;
                let p = next.physical(dest);
                next.touch(dest, len)[..len].copy_from_slice(&row[..len]);
                next.lines[p] = Extent(crate::sizing::TILES | len as u32);
                for (index, &(old_y, old_x)) in anchors.iter().enumerate() {
                    if old_y == y {
                        mapped[index] = Some((line + reserved, old_x.min(cols - 1)));
                    }
                }
                #[cfg(feature = "images")]
                for (iy, ix, result) in &mut images {
                    if *iy == y {
                        *result = Some((line + reserved, (*ix).min(cols - 1)));
                    }
                }
                continue;
            }
            let mut save = |next: &mut Screen, skip: usize| {
                let cost = (len - skip).max(1);
                if cost > remaining || next.history.tail.len() >= 8192 {
                    remaining = 0;
                    return;
                }
                remaining -= cost;
                let flags = extent.0
                    & if skip == 0 {
                        Extent::FLAGS
                    } else {
                        Extent::WRAP
                    };
                let rest = Extent(flags | extent.end().saturating_sub(skip) as u32);
                next.history
                    .tail
                    .push((Line::save(&row[skip..len], None), rest));
            };
            if overflow {
                save(&mut next, 0);
                continue;
            }
            let mut start = 0;
            loop {
                if x == cols || (cols > 1 && x + 1 == cols && start < len && row[start].wide) {
                    if mapped[0].is_some_and(|(cy, _)| line + reserved + 1 >= cy + rows) {
                        let p = next.physical(next.y);
                        next.lines[p].0 |= Extent::WRAP;
                        save(&mut next, start);
                        overflow = true;
                        break;
                    }
                    let p = next.physical(next.y);
                    next.lines[p].0 |= Extent::WRAP;
                    for _ in 0..=reserved {
                        next.lf();
                        line += 1;
                    }
                    reserved = 0;
                    x = 0;
                }
                #[cfg(feature = "desktop")]
                if start == 0 {
                    let p = next.physical(next.y);
                    next.lines[p].0 |= extent.0 & Extent::FLAGS & !Extent::WRAP;
                }
                let mut end = len.min(start + cols - x);
                let squeeze = cols == 1 && end > start && row[start].wide;
                if squeeze {
                    end = (start + 2).min(len);
                } else if end > start && row[end - 1].wide {
                    end -= 1;
                }
                let done = end == len || (end + 1 == len && row[end].wide);
                #[cfg(feature = "images")]
                for (iy, ix, result) in &mut images {
                    if *iy == y && *ix >= start && (*ix < end || done) {
                        *result = Some((line, (x + *ix - start).min(cols - 1)));
                    }
                }
                for (index, &(old_y, old_x)) in anchors.iter().enumerate() {
                    if old_y == y && old_x >= start && (old_x < end || done) {
                        // A cursor explicitly positioned in trailing blank space
                        // must clamp to the last cell, without arming delayed wrap.
                        let limit = if index < 2 && old_x > len {
                            cols - 1
                        } else {
                            cols
                        };
                        let old_x = if expand && old_x == 1 { 2 } else { old_x };
                        let pos = (x + old_x - start).min(limit);
                        mapped[index] = Some((line, pos));
                    }
                }
                if squeeze {
                    let p = next.physical(next.y);
                    next.touch(next.y, 1)[0] = Cell {
                        wide: false,
                        ..row[start]
                    };
                    next.lines[p].write(1);
                    next.lines[p].0 |= Extent::SQUEEZED;
                    x = 1;
                } else if end > start {
                    let stop = x + end - start;
                    let p = next.physical(next.y);
                    next.touch(next.y, stop)[x..stop].copy_from_slice(&row[start..end]);
                    if extent.0 & crate::sizing::TILES != 0 {
                        next.lines[p].0 |= crate::sizing::TILES;
                    }
                    if start < extent.end() {
                        next.lines[p].write(x + extent.end().min(end) - start);
                    }
                    x = stop;
                }
                if done {
                    break;
                }
                start = end;
            }
            if !overflow && !extent.wrapped() && y + 1 < total {
                // Hard blank lines can coincide with the lower slices. Keep
                // the saved cursor on its blank row instead of skipping twice.
                if reserved > 0
                    && y + reserved < live_end
                    && (1..=reserved).all(|i| {
                        let y = y + i;
                        y >= hist
                            && self.lines[self.physical(y - hist)].end() == 0
                            && self.used[self.physical(y - hist)] == 0
                    })
                {
                    reserved = 0;
                }
                if mapped[0].is_some_and(|(cy, _)| line + reserved + 1 >= cy + rows) {
                    overflow = true;
                    continue;
                }
                for _ in 0..=reserved {
                    next.lf();
                    line += 1;
                }
                reserved = 0;
                x = 0;
            }
        }
        // Spare rows on shrink belong below the live grid. Pulling earlier
        // history into them moves every application row, even after CSI S.
        // Keep a cleared page empty on growth too, with its cursor at home.
        let cleared = last == 0 && self.lines[self.physical(0)].end() == 0;
        if cleared || (cols <= self.cols && rows <= self.rows) {
            let n = live_start.saturating_sub(line - next.y);
            if n > 0 {
                next.scroll(0, false, n);
                next.y -= n;
            }
        }
        let top = line - next.y;
        let lost = top - next.history_len();
        #[cfg(feature = "images")]
        self.images.reanchor(&images, top, next.history_len());
        let cursor = |pos: Option<(usize, usize)>| {
            let (y, x) = pos.unwrap_or((top, 0));
            (
                x.min(cols - 1),
                y.saturating_sub(top).min(rows - 1),
                self.wrap && x == cols,
            )
        };
        let (cx, cy, pending) = cursor(mapped[0]);
        let (sx, sy, saved_pending) = cursor(mapped[1]);
        let key = |i: usize| {
            let (y, x) = mapped[i]?;
            Some(y.checked_sub(lost)? * cols + x.min(cols - 1))
        };
        let mapped_drag = anchor.and_then(|_| key(6));
        self.selection = self
            .selection
            .and_then(|_| Some((key(2)?, key(3).unwrap_or((line - lost + 1) * cols - 1))));
        if self.offset() > 0 {
            next.history.offset = top
                .saturating_sub(mapped[4].unwrap_or_default().0)
                .min(next.history_len());
        }
        self.modes.prompt = self
            .modes
            .prompt
            .and_then(|_| mapped[5]?.0.checked_sub(top));
        self.modes.redraw_prompt = self.modes.prompt.is_some();
        self.x = cx;
        self.y = cy;
        self.pending = pending;
        self.saved = (sx, sy);
        self.saved_pending = saved_pending;
        self.cols = cols;
        self.rows = rows;
        self.bottom = rows;
        self.origin = next.origin;
        self.lines = next.lines;
        self.used = next.used;
        self.cells = next.cells;
        self.dirty = next.dirty;
        self.history = next.history;
        #[cfg(feature = "ime")]
        {
            self.preedit = None;
        }
        mapped_drag
    }
}
