//! A transient one-row overlay. PTY rows, history and copied text remain unchanged.
use super::{Cell, Screen, UnicodeWidthChar};
use std::borrow::Cow;

pub(super) struct Preedit {
    pub left: usize,
    pub y: usize,
    pub cells: Vec<Cell>,
    slot: usize,
    anchor: usize,
    text: String,
    range: (i32, i32),
    caret: usize,
}
impl Screen {
    pub fn set_preedit(&mut self, text: &str, range: (i32, i32)) -> bool {
        let text = if self.offset() == 0 { text } else { "" };
        if let Some(p) = &self.preedit {
            if (p.anchor, p.y, p.range) == (self.x, self.y, range)
                && p.text == text
                && p.slot == self.physical(self.y)
            {
                return false;
            }
            self.dirty.mark(p.slot);
        } else if text.is_empty() {
            return false;
        }
        self.preedit = None;
        if text.is_empty() {
            return true;
        }
        let (a, b) = (range.0.min(range.1), range.0.max(range.1));
        let mut cells: Vec<Cell> = Vec::new();
        let mut caret = 0;
        for (i, ch) in text.char_indices() {
            if ch.is_control() {
                continue;
            }
            let width = ch.width().unwrap_or(0);
            if width == 0 {
                if let Some(prev) = cells.iter_mut().rev().find(|c| c.ch != '\0') {
                    prev.mark = ch;
                }
                continue;
            }
            if cells.len() + width > self.cols {
                break;
            }
            let mut cell = Cell {
                ch,
                underline: true,
                wide: width == 2,
                ..Cell::default()
            };
            let i = i as i32;
            if i < a {
                caret = cells.len() + width
            }
            if i >= a && (i < b || (i == a && a == b)) {
                (cell.fg, cell.bg) = (cell.bg, cell.fg)
            }
            cells.push(cell);
            if width == 2 {
                cells.push(Cell {
                    ch: '\0',
                    wide: false,
                    ..cell
                });
            }
        }
        if a == text.len() as i32 && cells.len() < self.cols {
            cells.push(Cell {
                fg: crate::BG,
                bg: crate::FG,
                ..Cell::default()
            })
        }
        let left = self.x.min(self.cols - cells.len());
        self.preedit = Some(Box::new(Preedit {
            left,
            y: self.y,
            cells,
            slot: self.physical(self.y),
            anchor: self.x,
            text: text.into(),
            range,
            caret,
        }));
        let p = self.physical(self.y);
        self.dirty.mark(p);
        true
    }
    pub fn ime_column(&self) -> usize {
        self.preedit
            .as_ref()
            .map_or(self.x, |p| (p.left + p.caret).min(self.cols - 1))
    }
    pub fn compose_row<'a>(&self, y: usize, mut row: Cow<'a, [Cell]>) -> Cow<'a, [Cell]> {
        if let Some(p) = &self.preedit
            && p.y == y
            && self.offset() == 0
        {
            let end = p.left + p.cells.len();
            let line = row.to_mut();
            if p.left > 0 && line[p.left - 1].wide {
                line[p.left - 1] = Cell::default()
            }
            if end < line.len() && line[end].ch == '\0' {
                line[end] = Cell::default()
            }
            line[p.left..end].copy_from_slice(&p.cells);
        }
        row
    }
}

#[test]
fn overlay_does_not_mutate_text() {
    let mut s = Screen::new(7, 2);
    crate::Parser::new().advance(&mut s, b"draft");
    s.select(Some((0, 6)));
    assert!(s.set_preedit("漢字", (3, 6)));
    assert_eq!(s.ime_column(), 5);
    assert_eq!(s.compose_row(0, s.view_row(0))[3].ch, '漢');
    assert_eq!(s.selected(), "draft");
    #[cfg(feature = "compact-shm")]
    assert_eq!(s.occupied(), (7, 1));
    assert!(!s.cursor_visible());
    assert!(!s.set_preedit("漢字", (3, 6)));
    assert!(s.set_preedit("", (0, 0)));
    assert!(s.cursor_visible());
    assert_eq!(s.row(0)[3].ch, 'f');
}

#[test]
fn preedit_wide_boundaries() {
    for cols in 1..=10 {
        let mut s = Screen::new(cols, 2);
        s.x = cols - 1;
        s.set_preedit("漢字語あいう", (0, 3));
        let row = s.compose_row(0, s.view_row(0));
        assert_eq!(row.iter().filter(|c| c.wide).count(), cols / 2);
        assert!(
            row.iter()
                .enumerate()
                .all(|(x, c)| !c.wide || row.get(x + 1).is_some_and(|n| n.ch == '\0'))
        );
        assert!(s.ime_column() < cols);
    }
}
