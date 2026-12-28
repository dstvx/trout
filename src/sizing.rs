//! OSC 66. Each tile records its offsets, so a clipped row never holds a
//! pointer into another row or into the history arena.
use super::{Cell, Screen};
#[cfg(feature = "graphemes")]
use super::{Extent, UnicodeWidthChar};
pub(super) const TILES: u32 = 1 << 27;
impl Cell {
    // Fixed width occupies bit 15. Zero scale denotes an ordinary cell.
    pub fn tile(self) -> Option<(usize, usize, usize, usize)> {
        let n = self.layout() as usize;
        let scale = n & 7;
        (scale != 0).then_some((scale, (n >> 3) & 7, (n >> 6) & 63, (n >> 12) & 7))
    }
    pub fn continuation(self) -> bool {
        self.layout() & 0x7fc0 != 0
    }
}
impl Screen {
    pub(super) fn has_tiles(&self, y: usize) -> bool {
        cfg!(feature = "graphemes") && self.lines[self.physical(y)].0 & TILES != 0
    }
}
#[cfg(feature = "graphemes")]
impl Screen {
    pub(super) fn explicit_text(&mut self, body: &[u8]) {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let Ok(body) = std::str::from_utf8(body) else {
            return;
        };
        let Some((params, text)) = body.split_once(';') else {
            return;
        };
        if text.is_empty() || text.len() > 4096 || text.chars().any(char::is_control) {
            return;
        }
        let (mut scale, mut width) = (None, None);
        let mut part = [None; 8];
        for item in params.split(':') {
            match item.as_bytes() {
                [b's', b'=', n @ b'1'..=b'7'] if scale.is_none() => {
                    scale = Some((n - b'0') as usize)
                }
                [b'w', b'=', n @ b'0'..=b'7'] if width.is_none() => {
                    width = Some((n - b'0') as usize)
                }
                b"" if params.is_empty() => (),
                [
                    k @ (b'x' | b'y' | b'c' | b'r' | b'n' | b'd' | b'h' | b'v'),
                    b'=',
                    digits @ ..,
                ] if (1..=2).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit) => {
                    let i = match k {
                        b'x' => 0,
                        b'y' => 1,
                        b'c' => 2,
                        b'r' => 3,
                        b'n' => 4,
                        b'd' => 5,
                        b'h' => 6,
                        _ => 7,
                    };
                    if part[i].is_some() {
                        return;
                    }
                    part[i] = Some(
                        digits
                            .iter()
                            .fold(0usize, |n, b| 10 * n + usize::from(b - b'0')),
                    );
                }

                _ => return,
            }
        }
        let scale = scale.unwrap_or(1);
        let fixed = width.unwrap_or(0);
        let partial = part[..4].iter().any(Option::is_some);
        if partial && fixed == 0 {
            return;
        }
        let [ox, oy, cw, rh, n, d, h, v] = part.map(Option::unwrap_or_default);
        if n > 15 || d > 15 || h > 2 || v > 2 || ((n != 0 || d != 0) && (n == 0 || n >= d)) {
            return;
        }
        // Only the interned run carries fractional data. Cell dimensions and
        // the number of atlas tiles are independent of its denominator.
        let fraction = if n == 0 {
            0
        } else {
            (n | d << 4 | h << 8 | v << 10) as u16
        };
        if fixed > 0 && text.len() > 96 {
            return;
        }
        if scale == 1 && fixed == 0 && fraction == 0 {
            for ch in text.chars() {
                self.print(ch)
            }
            return;
        }
        // A nonzero width describes the entire payload, even multiple
        // graphemes or ligatures. Natural runs retain independent cells.
        for cluster in text
            .graphemes(true)
            .take(if fixed == 0 { usize::MAX } else { 1 })
        {
            let cluster = if fixed != 0 { text } else { cluster };
            let mut chars = cluster.chars();
            let ch = chars.next().unwrap();
            if cluster.len() > 96 || ch.width().unwrap_or(0) == 0 {
                if fixed != 0 {
                    return;
                }
                continue;
            }
            let units = if fixed != 0 {
                fixed
            } else {
                cluster.width().clamp(1, 7)
            };
            if ox >= units * scale || oy >= scale {
                return;
            }
            let cols = if cw == 0 { units * scale - ox } else { cw };
            let rows = if rh == 0 { scale - oy } else { rh };
            if ox + cols > units * scale || oy + rows > scale {
                return;
            }
            if cols > self.cols || rows > self.rows {
                continue;
            }
            if !self.wrap {
                self.x = self.x.min(self.cols - cols);
            }
            let mark = if chars.as_str().is_empty() && fraction == 0 {
                '\0'
            } else if let Some(mark) = self.intern_run(chars.as_str(), fraction) {
                mark
            } else {
                continue;
            };
            let c = Cell {
                ch,
                mark,
                sizing: if fixed > 0 { 0x8000 } else { 0 },
                ..self.styled()
            };
            if !partial
                && fraction == 0
                && scale == 1
                && units <= 2
                && cluster.graphemes(true).nth(1).is_none()
            {
                self.put_cell(
                    Cell {
                        wide: units == 2,
                        ..c
                    },
                    units,
                );
            } else if self.room(cols, rows, partial) {
                self.place(c, scale, units, [ox, oy, cols, rows]);
            } else {
                continue;
            }
            self.last_graphic = Some((ch, mark));
        }
    }

    // Skip the lower slices of earlier glyphs. Each iteration advances at
    // least one column or wraps. A rectangular placement never crosses a margin.
    pub(super) fn room(&mut self, cols: usize, rows: usize, partial: bool) -> bool {
        let bottom = if self.y < self.bottom {
            self.bottom
        } else {
            self.rows
        };
        if rows > bottom || (self.y >= self.top && rows > bottom - self.top) {
            return false;
        }
        if self.y >= self.bottom && self.y + rows > self.rows {
            // A line feed below DECSTBM cannot scroll the physical last row.
            if !partial && self.row(self.y)[self.x].tile().is_some_and(|t| t.3 != 0) {
                self.x = self.cols - cols;
            }
            self.y = self.rows - rows;
        }
        for _ in 0..=8 * self.cols {
            if self.pending || self.x + cols > self.cols {
                if !self.wrap || (self.y + 1 == self.rows && self.bottom != self.rows) {
                    return false;
                }
                let p = self.physical(self.y);
                self.lines[p].0 |= Extent::WRAP;
                self.x = 0;
                self.lf();
            }
            if self.y + rows > bottom {
                let n = self.y + rows - bottom;
                if bottom != self.bottom || self.y < self.top + n {
                    return false;
                }
                self.scroll(self.top, false, n);
                self.y -= n;
            }
            let x = self.x;
            let y = self.y;
            if !partial
                && let Some(stop) =
                    self.row(y)[x..x + cols]
                        .iter()
                        .enumerate()
                        .find_map(|(i, c)| {
                            let (s, w, dx, dy) = c.tile()?;
                            (dy != 0).then(|| x + i + (s * w).saturating_sub(dx).max(1))
                        })
            {
                if stop >= self.cols {
                    if !self.wrap {
                        return false;
                    }
                    self.pending = true;
                    self.x = self.cols - 1;
                } else {
                    self.x = stop;
                }
                continue;
            }
            for line in y..y + rows {
                self.clear_tiles(line, x, x + cols);
            }
            return true;
        }
        false
    }
    pub(super) fn clear_tiles(&mut self, y: usize, start: usize, end: usize) {
        for x in start..end.min(self.cols) {
            let c = self.row(y)[x];
            let Some((s, w, dx, dy)) = c.tile() else {
                continue;
            };
            let left = x.saturating_sub(dx);
            let top = y.saturating_sub(dy);
            for line in top..(y + s - dy).min(self.rows) {
                let stop = (x + s * w - dx).min(self.cols);
                let p = self.physical(line);
                let mut complete = true;
                let row = self.touch(line, stop);
                for (i, tile) in row[left..stop].iter_mut().enumerate() {
                    if tile.tile() == Some((s, w, left + i + dx - x, line + dy - y)) {
                        *tile = Cell::default();
                    } else {
                        complete = false;
                    }
                }
                if complete && self.lines[p].end() == stop {
                    self.lines[p].set(left);
                    if left == 0 {
                        self.lines[p].0 &= !TILES;
                    }
                }
            }
        }
    }
    fn place(&mut self, c: Cell, scale: usize, units: usize, [ox, oy, cols, rows]: [usize; 4]) {
        let x = self.x;
        let end = x + cols;
        let blank = self.blank();
        for dy in 0..rows {
            let y = self.y + dy;
            let p = self.physical(y);
            self.lines[p].0 |= TILES;
            self.lines[p].write(end);
            let row = self.touch(y, end + 1);
            if x > 0 && row[x - 1].wide {
                row[x - 1] = blank;
            }
            if row[end - 1].wide {
                row[end] = blank;
            }
            for (dx, tile) in row[x..end].iter_mut().enumerate() {
                *tile = c;
                // Repeat the two scalars, not the mask. A clipped slice can
                // render even after the original anchor leaves scrollback.
                tile.sizing = (c.sizing & 0x8000)
                    | (scale | units << 3 | (ox + dx) << 6 | (oy + dy) << 12) as u16;
            }
        }
        self.pending = end == self.cols && self.wrap;
        self.x = end.min(self.cols - 1);
    }
    pub(super) fn scaled_mark(&mut self, x: usize, ch: char, width: usize) -> bool {
        let Some((s, w, dx, dy)) = self.row(self.y)[x].tile() else {
            return false;
        };
        if dy != 0 || dx > x {
            return false;
        }
        let start = x - dx;
        let mut c = self.row(self.y)[start];
        if c.tile() != Some((s, w, 0, 0)) || (width != 0 && !self.joins(c, ch)) {
            return false;
        }
        let Some(mark) = self.append_mark(c.mark, ch) else {
            return true;
        };
        let units = match ch {
            '\u{fe0e}' if !c.fixed() && w == 2 && Self::emoji(c.ch) => 1,
            '\u{fe0f}'
                if !c.fixed()
                    && w == 1
                    && (Self::emoji(c.ch) || matches!(c.ch, '▶' | '◀' | '©' | '®')) =>
            {
                2
            }
            _ => w,
        };
        c.mark = mark;
        if units == w {
            for dy in 0..s.min(self.rows - self.y) {
                let end = (start + s * w).min(self.cols);
                for (dx, part) in self.touch(self.y + dy, end)[start..end]
                    .iter_mut()
                    .enumerate()
                {
                    if part.tile() == Some((s, w, dx, dy)) && part.ch == c.ch {
                        part.mark = mark;
                    }
                }
            }
        } else if start + units * s <= self.cols && self.y + s <= self.rows {
            self.clear_tiles(self.y, start, start + units * s);
            self.x = start;
            self.place(c, s, units, [0, 0, s * units, s]);
            let p = self.physical(self.y);
            if self.lines[p].end() == start + w * s {
                self.lines[p].set(start + units * s);
            }
        }
        self.last_graphic = Some((c.ch, mark));
        true
    }
}
