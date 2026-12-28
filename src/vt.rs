//! Infrequent VT modes. Default tab stops need no heap storage.
use super::{Cell, Extent, Screen};

#[derive(Default, Clone, Copy)]
pub(super) struct Charset {
    sets: [u8; 2],
    pub(super) bank: usize,
}

impl Charset {
    pub(super) fn active(self) -> u8 {
        self.sets[self.bank]
    }
    pub(super) fn map(self, b: u8) -> char {
        match (self.active(), b) {
            (b'A', b'#') => '£',
            (b'0', b'_'..=b'~') => [
                '\u{a0}', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└',
                '┼', '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£',
                '·',
            ][usize::from(b - b'_')],
            _ => b as char,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Saved {
    pub(super) charset: Charset,
    pub(super) relative: bool,
    pub(super) pen: Cell,
    pub(super) inverse: bool,
    pub(super) nowrap: bool,
}

#[derive(Default)]
pub(super) struct Vt {
    pub(super) relative: bool,
    pub(super) insert: bool,
    pub(super) newline: bool,
    pub(super) charset: Charset,
    pub(super) saved: Saved,
    pub(super) alternate_save: Option<Box<((usize, usize), bool, Saved)>>,
    tabs: Vec<u64>,
    cleared: bool,
}

impl Cell {
    // VT is executed as a control and never printed. Like HT, this
    // marker fits in the ASCII history codec without widening a cell.
    pub const TAB_PAD: char = '\x0b';
}
impl Screen {
    pub fn newline_mode(&self) -> bool {
        self.modes.vt.newline
    }
    pub(super) fn intermediate(&mut self, prefix: u8, b: u8) {
        match (prefix, b) {
            (b'(' | b')', b'A' | b'B' | b'0') => {
                self.modes.vt.charset.sets[(prefix - b'(') as usize] = if b == b'B' { 0 } else { b }
            }
            (b'#', b'8') => {
                let cols = self.cols;
                for y in 0..self.rows {
                    self.edit(y).fill(Cell {
                        ch: 'E',
                        ..Cell::default()
                    });
                    let p = self.physical(y);
                    self.lines[p] = Extent(cols as u32);
                }
            }
            _ => (),
        }
    }

    pub(super) fn base_row(&self) -> usize {
        if self.modes.vt.relative { self.top } else { 0 }
    }
    pub(super) fn home(&mut self) {
        self.goto(0, self.base_row())
    }
    pub(super) fn tab_set(&mut self, set: bool) {
        let vt = &mut self.modes.vt;
        let word = self.x / 64;
        if word >= vt.tabs.len() {
            vt.tabs
                .resize(word + 1, if vt.cleared { 0 } else { 0x0101010101010101 });
        }
        let bit = 1u64 << (self.x % 64);
        if set {
            vt.tabs[word] |= bit
        } else {
            vt.tabs[word] &= !bit
        }
    }
    pub(super) fn clear_tabs(&mut self) {
        self.modes.vt.tabs.clear();
        self.modes.vt.cleared = true;
    }
    // HT can be recovered as a literal tab only in untouched columns.
    // Cursor motion over existing content (including explicit spaces) is lossless.
    pub(super) fn horizontal_tab(&mut self) {
        let x = self.x;
        self.tab(1, false);
        let p = self.physical(self.y);
        if self.x > x && x >= self.lines[p].end() && self.row(self.y)[x] == Cell::default() {
            self.lines[p].write(x + 1);
            let end = self.x;
            let row = self.touch(self.y, end);
            row[x].ch = '\t';
            for cell in &mut row[x + 1..end] {
                if *cell != Cell::default() {
                    break;
                }
                cell.ch = Cell::TAB_PAD;
            }
        }
    }
    pub(super) fn tab(&mut self, count: usize, back: bool) {
        self.goto(self.tab_target(self.x, count, back), self.y);
    }
    pub(crate) fn tab_target(&self, x: usize, mut count: usize, back: bool) -> usize {
        let vt = &self.modes.vt;
        let edge = if back { 0 } else { self.cols - 1 };
        if vt.tabs.is_empty() {
            let x = if vt.cleared {
                edge
            } else if back {
                x.div_ceil(8).saturating_sub(count) * 8
            } else {
                (x / 8 + count) * 8
            };
            return x.min(self.cols - 1);
        }
        let mut start = x;
        while start != edge {
            let i = if back { start - 1 } else { start + 1 };
            let base = i / 64 * 64;
            let mask = if back {
                u64::MAX >> (63 - i % 64)
            } else {
                u64::MAX << (i % 64)
            };
            let default = if vt.cleared { 0 } else { 0x0101010101010101 };
            let mut bits = vt.tabs.get(i / 64).copied().unwrap_or(default) & mask;
            let stops = bits.count_ones() as usize;
            if count <= stops {
                for _ in 1..count {
                    if back {
                        bits ^= 1 << (63 - bits.leading_zeros())
                    } else {
                        bits &= bits - 1
                    }
                }
                let delta = if back {
                    63 - bits.leading_zeros()
                } else {
                    bits.trailing_zeros()
                };
                return (base + delta as usize).min(self.cols - 1);
            }
            count -= stops;
            start = if back { base } else { (base + 63).min(edge) };
        }
        edge
    }
}
