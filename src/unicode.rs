//! Batch printable scalars from a single physical row. A partial or invalid
//! sequence is left untouched for the streaming parser and its recovery rules.
use super::{Cell, Screen};
#[cfg(any(not(feature = "width-pages"), test))]
use unicode_width::UnicodeWidthChar;
#[inline]
fn cell_width(c: char) -> usize {
    #[cfg(feature = "width-pages")]
    {
        let data = include_bytes!(concat!(env!("OUT_DIR"), "/widths.bin"));
        let u = c as usize;
        let base = 0x1100 + 64 * data[u >> 8] as usize;
        ((data[base + (u & 255) / 4] >> (2 * (u % 4))) & 3) as usize
    }
    #[cfg(not(feature = "width-pages"))]
    c.width().unwrap_or(0)
}
#[cfg(all(test, feature = "width-pages"))]
#[test]
fn width_domain() {
    for c in (0..=0x10ffff).filter_map(char::from_u32) {
        assert_eq!(cell_width(c), c.width().unwrap_or(0))
    }
}

#[inline]
fn scalar(bytes: &[u8]) -> Option<(char, usize)> {
    let a = u32::from(*bytes.first()?);
    match a {
        32..=126 => Some((a as u8 as char, 1)),
        0xc2..=0xdf => {
            let b = u32::from(*bytes.get(1)?);
            if b & 0xc0 != 0x80 {
                return None;
            }
            Some((char::from_u32((a - 192) * 64 + (b - 128))?, 2))
        }
        0xe0..=0xef => {
            let [_, b, c, ..] = *bytes else { return None };
            if b & 0xc0 != 0x80 || c & 0xc0 != 0x80 || (a == 224 && b < 160) {
                return None;
            }
            // from_u32 also rejects encoded surrogate code points.
            let n = (a - 224) * 4096 + u32::from(b - 128) * 64 + u32::from(c - 128);
            Some((char::from_u32(n)?, 3))
        }
        0xf0..=0xf4 => Some((
            std::str::from_utf8(bytes.get(..4)?).ok()?.chars().next()?,
            4,
        )),
        _ => None,
    }
}

#[inline]
fn simple_wide(u: u32) -> bool {
    matches!(u, 0x3000..=0x3002 | 0x3041..=0x3096 | 0x30a1..=0x30ff | 0x3400..=0x9fff)
}

impl Screen {
    // After CRLF at the bottom margin every full-screen scroll supplies
    // a fresh row. Keep the previous physical row as a decoded template
    // only inside this call. No pointer or cache survives arbitrary edits.
    pub(super) fn repeat_rows(&mut self, bytes: &[u8]) -> usize {
        if bytes.len() < 16
            || self.rows < 2
            || self.y + 1 != self.rows
            || self.top != 0
            || self.bottom != self.rows
            || self.used[self.physical(self.y)] != 0
            || self.blank() != Cell::default()
        {
            return 0;
        }
        let Some(len) = bytes[..bytes.len().min(1024)].iter().position(|&b| b < 32) else {
            return 0;
        };
        let stride = len + 2;
        if len < 6 || bytes.len() < 2 * stride || &bytes[len..stride] != b"\r\n" {
            return 0;
        }
        let pattern = &bytes[..stride];
        let second = &bytes[stride..2 * stride];
        // A fixed printable ASCII byte isolates a variable printable ASCII field from
        // combining marks and guarantees the last graphic is invariant.
        let prefix = if second == pattern {
            0
        } else {
            let n = if pattern[0].is_ascii_digit() {
                pattern.iter().take_while(|b| b.is_ascii_digit()).count()
            } else {
                pattern.iter().take_while(|b| b.is_ascii_graphic()).count()
            };
            if n == 0
                || !(32..127).contains(&pattern[n])
                || second[n..] != pattern[n..]
                || !second[..n].iter().all(u8::is_ascii_graphic)
            {
                return 0;
            }
            n
        };
        // Only the ordinary decoder can certify a complete single-row run.
        // Return its exact progress if it meets a control, error or wrap.
        let done = self.unicode(&bytes[..len]);
        if done != len {
            return done;
        }
        // Copy from the original row until its slot comes around. This avoids
        // a chain of reads from the previous destination on short PTY reads.
        let template = self.physical(self.y);
        let src = template * self.cols;
        let extent = self.lines[template];
        let used = self.used[template];
        self.x = 0;
        self.pending = false;
        self.clear_tail();
        let tag = if cfg!(feature = "history")
            && !self.alternate()
            && prefix < 255
            && (prefix == 0 || self.styled() == Cell::default())
        {
            self.history.copies.resize(self.rows, 0);
            prefix as u8 + 1
        } else {
            0
        };
        let mut consumed = stride;
        for (index, line) in bytes[stride..].chunks_exact(stride).enumerate() {
            if index != 0
                && (line[prefix..] != pattern[prefix..]
                    || !line[..prefix].iter().all(u8::is_ascii_graphic))
            {
                break;
            }
            // The next template is complete and the margins cover the grid.
            // Save the outgoing row first. No observer can see a half-written row.
            let p = self.origin;
            self.move_prompt(0, false, 1);
            let reset = self.rotate_grid(false, 1);
            debug_assert!(!reset && self.physical(self.y) == p);
            let dst = p * self.cols;
            // After a full rotation every slot already contains this
            // batch's suffix. Still save history and update the prefix.
            if index + 1 < self.rows {
                self.prepare_row(p);
                if self.used[p] > used {
                    self.cells[dst + used..dst + self.used[p]].fill(Cell::default())
                }
                self.cells.copy_within(src..src + used, dst);
            }
            for (cell, &b) in self.cells[dst..dst + prefix].iter_mut().zip(line) {
                cell.ch = b as char;
            }
            self.lines[p] = extent;
            self.used[p] = used;
            self.changed(p);
            if tag != 0 {
                self.history.copies[p] = tag;
            }
            consumed += stride;
        }
        self.lf();
        consumed
    }

    pub(super) fn unicode(&mut self, bytes: &[u8]) -> usize {
        let x = self.x;
        let mut end = x;
        let mut n = 0;
        let mut pen = self.styled();
        let blank = self.blank();
        let cols = self.cols;
        let mut last = None;
        // Do not advance a pending wrap until the width of the next scalar
        // is known. A combining mark can still modify the last column.
        if !self.pending && !self.has_tiles(self.y) {
            let p = self.physical(self.y);
            self.prepare_row(p);
            let row = &mut self.cells[p * cols..(p + 1) * cols];
            let mut split = false;
            // Check for a Latin run once at entry. Mixed rows retain the scalar loop.
            #[cfg(all(feature = "vector-parser", target_arch = "x86_64"))]
            while cols - end >= 8
                && let Some(chunk) = bytes[n..].first_chunk::<16>()
                && (195..=203).contains(&chunk[0])
                && let Some(codes) = latin_pairs(chunk)
            {
                split = row[end + 7].wide;
                pen.wide = false;
                for (cell, code) in row[end..end + 8].iter_mut().zip(codes) {
                    pen.ch = char::from_u32(code.into()).unwrap();
                    *cell = pen;
                }
                last = Some((pen.ch, '\0'));
                n += 16;
                end += 8;
            }
            // Common CJK runs use three input bytes and two cells per scalar.
            // Leave marks, exceptions, short reads and the right margin to the
            // general loop, with the preceding base still available for marks.
            while cols - end >= 2
                && let Some(&[a @ 0xe3..=0xe9, b, c]) = bytes[n..].first_chunk::<3>()
                && b & 0xc0 == 0x80
                && c & 0xc0 == 0x80
            {
                let u = u32::from(a - 224) * 4096 + u32::from(b - 128) * 64 + u32::from(c - 128);
                if !simple_wide(u) {
                    break;
                }
                split = row[end + 1].wide;
                pen.ch = char::from_u32(u).unwrap();
                pen.wide = true;
                row[end] = pen;
                row[end + 1] = Cell {
                    ch: '\0',
                    wide: false,
                    ..pen
                };
                last = Some((pen.ch, '\0'));
                n += 3;
                end += 2;
            }
            while end < cols {
                let Some((ch, size)) = scalar(&bytes[n..]) else {
                    break;
                };
                // Split interior printable ASCII from exception scalars.
                // The first byte has already been validated by scalar().
                let width = if size == 1 {
                    if end + 4 <= cols
                        && let Some(chunk) = bytes[n..].first_chunk::<4>()
                        && chunk[1..].iter().all(|&v| (32..127).contains(&v))
                    {
                        split = row[end + 3].wide;
                        pen.wide = false;
                        for (cell, &byte) in row[end..end + 4].iter_mut().zip(chunk) {
                            pen.ch = byte as char;
                            *cell = pen;
                        }
                        last = Some((pen.ch, '\0'));
                        end += 4;
                        n += 4;
                        continue;
                    }
                    1
                } else if matches!(ch as u32,0xc0..=0x2ff|0x391..=0x482|0x2200..=0x22ff) {
                    1
                } else if simple_wide(ch as u32) {
                    2
                } else if matches!(ch, '가'..='힣')
                    && ((end == 0 && self.y == 0)
                        || (end > 0 && row[end - 1].ch.is_ascii_graphic())
                        || (end >= 2
                            && row[end - 2].wide
                            && matches!(row[end - 2].ch, '가'..='힣')))
                {
                    // A Jamo leading consonant can join the first syllable.
                    // Only the interior of a known syllable run is unconditional.
                    2
                } else {
                    let width = cell_width(ch);
                    if ch as u32 >= 0x300
                        && (Self::emoji(ch)
                            || matches!(ch as u32, 0x200d | 0xfe0e | 0xfe0f | 0x20e3)
                            || Self::complex(ch)
                                && (width != 0 || super::spacing::columns(ch) != 0))
                    {
                        break;
                    }
                    width
                };
                if width == 0 && end > x {
                    let base = end - 1 - usize::from(row[end - 1].ch == '\0');
                    if row[base].mark != '\0' {
                        break;
                    }
                    row[base].mark = ch;
                    last = Some((row[base].ch, ch));
                    n += size;
                    continue;
                }
                if width == 0 || end + width > cols {
                    break;
                }
                pen.ch = ch;
                pen.wide = width == 2;
                split = row[end + width - 1].wide;
                row[end] = pen;
                if width == 2 {
                    row[end + 1] = Cell {
                        ch: '\0',
                        wide: false,
                        ..pen
                    };
                }
                end += width;
                n += size;
                last = Some((ch, '\0'));
            }
            if n != 0 {
                if x > 0 && row[x - 1].wide {
                    row[x - 1] = blank;
                }
                if split {
                    row[end] = blank;
                }
                self.lines[p].write(end);
                self.used[p] = self.used[p].max((end + 1).min(cols));
                self.changed(p);
                self.x = end.min(cols - 1);
                self.pending = self.wrap && end == cols;
                self.last_graphic = last;
                return n;
            }
        }
        if let Some((ch, size)) = scalar(bytes) {
            self.print(ch);
            size
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Parser;

    #[test]
    fn complete_and_partial_scalars() {
        for ch in (' '..=char::MAX).filter(|&ch| ch != '\u{7f}') {
            let mut buf = [0; 4];
            let bytes = ch.encode_utf8(&mut buf).as_bytes();
            assert_eq!(scalar(bytes), Some((ch, bytes.len())));
            for split in 0..bytes.len() {
                assert_eq!(scalar(&bytes[..split]), None);
            }
        }
        for b in 0..=255 {
            for c in [0x20, 0x7f, 0x80, 0x90, 0x9f, 0xa0, 0xbf, 0xc0, 0xff] {
                for d in [0, 0x80, 0xbf, 0xf0] {
                    let bytes = [b, c, d, 0x80];
                    let expected = (1..=4).find_map(|length| {
                        let ch = std::str::from_utf8(&bytes[..length]).ok()?.chars().next()?;
                        (ch >= ' ' && ch != '\u{7f}').then_some((ch, length))
                    });
                    assert_eq!(scalar(&bytes), expected, "{bytes:?}");
                }
            }
        }
    }

    fn check(a: &Screen, b: &Screen) {
        assert_eq!(a.cells, b.cells);
        assert_eq!(a.dirty, b.dirty);
        assert_eq!(a.used, b.used);
        assert_eq!(a.last_graphic, b.last_graphic);
        assert_eq!(
            (a.x, a.y, a.pending, a.origin),
            (b.x, b.y, b.pending, b.origin)
        );
        assert_eq!(a.replies, b.replies);
    }

    #[test]
    fn short_templates_replace_styled_rows_without_stale_tails() {
        for rows in [2, 3, 9] {
            let (mut a, mut b) = (Screen::new(32, rows), Screen::new(32, rows));
            let (mut fast, mut slow) = (Parser::new(), Parser::new());
            let old = "\x1b[44mold text 界e\u{301} trailing cells\x1b[m\r\n".repeat(rows - 1);
            let new = "0001 界\r\n0002 界\r\n0003 界\r\n".repeat(rows);
            for part in [old.as_str(), &new, "\x1b[6n\x1b[3b"] {
                fast.advance(&mut a, part.as_bytes());
                for byte in part.as_bytes() {
                    slow.advance(&mut b, std::slice::from_ref(byte));
                }
                check(&a, &b);
                assert!(a.lines.iter().zip(&b.lines).all(|(x, y)| x.0 == y.0));
            }
            for _ in 0..4 * rows {
                a.browse(1);
                b.browse(1);
                assert_eq!(a.view_row(0), b.view_row(0));
            }
        }
    }

    #[test]
    fn templates_and_edits_match_streaming() {
        for cols in [1, 6, 9, 24, 81] {
            for rows in [1, 2, 5, 65] {
                let (mut a, mut b) = (Screen::new(cols, rows), Screen::new(cols, rows));
                let (mut fast, mut slow) = (Parser::new(), Parser::new());
                for sample in [
                    "0000 πΩa\u{301}",
                    "0000 aaaaa",
                    "0000 界界界",
                    "0000 \u{301}e\u{308}",
                    "abcxyz a\u{301}",
                    "日本語🇨🇱",
                    "a\u{308}l\u{309}o",
                    "0000\u{301}foo",
                    "ππ\x1b[32mabc",
                    "xx\t\x08xxyy",
                    "abcdef",
                    "0000 abcdefgh界",
                ] {
                    let mut data = format!(
                        "\x1b[m\x1b[999;1H\r\n{}",
                        format!("{sample}\r\n").repeat(rows + 4)
                    );
                    for i in 0..rows + 8 {
                        data.push_str(&sample.replace("0000", &format!("{i:04}")));
                        data.push_str("\r\n");
                    }
                    data.push_str("\x1b[2;2Hπ\x1b[H\x1b[P\x1b[6n\x1b[2b\x1b[999S");
                    for bytes in [data.as_bytes(), &b"\r\nabcdef\xff\r\nabcdef\xff\r\n"[..]] {
                        fast.advance(&mut a, bytes);
                        for byte in bytes {
                            slow.advance(&mut b, std::slice::from_ref(byte));
                        }
                        check(&a, &b);
                    }
                    for _ in 0..(rows * 4 + 32) {
                        a.browse(1);
                        b.browse(1);
                        assert_eq!(a.offset(), b.offset());
                        assert_eq!(a.view_row(0), b.view_row(0));
                    }
                    a.browse(-5000);
                    b.browse(-5000);
                }
            }
        }
    }

    #[test]
    fn operator_and_kana_batches_match_scalar() {
        for n in (0x2200..=0x22ff)
            .chain(0x3000..=0x3002)
            .chain(0x3041..=0x3096)
            .chain(0x30a1..=0x30ff)
        {
            let ch = char::from_u32(n).unwrap();
            let input = format!("π{ch}\u{3099}{ch}\u{301}Ω");
            let (mut fast, mut slow) = (Screen::new(12, 2), Screen::new(12, 2));
            assert_eq!(fast.unicode(input.as_bytes()), input.len(), "{ch}");
            for c in input.chars() {
                slow.print(c);
            }
            check(&fast, &slow);
        }
    }

    #[test]
    fn wide_run_boundaries_match_byte_stream() {
        for cols in 1..=12 {
            let (mut a, mut b) = (Screen::new(cols, 3), Screen::new(cols, 3));
            let (mut fast, mut slow) = (Parser::new(), Parser::new());
            for part in [
                "界語。か\u{3099}\u{30ff}町\u{301}\x1b[2b".as_bytes(),
                b"\x1b[H\x1b[1;34m",
                "魚\u{3003}花\u{3097}字\u{30a0}海".as_bytes(),
                b"\xe3\x80\x82\xe3\x80\x1b[m\xe9\xff\x80",
                "語\r\n界\r\n\x1b[2T\x1b[3S\x1b[6n".as_bytes(),
            ] {
                fast.advance(&mut a, part);
                for byte in part {
                    slow.advance(&mut b, std::slice::from_ref(byte));
                }
                check(&a, &b);
            }
            for _ in 0..a.history_len() {
                a.browse(1);
                b.browse(1);
                assert_eq!(a.view_row(0), b.view_row(0));
            }
        }
    }

    #[test]
    fn batches_match_byte_stream() {
        let mut input = concat!(
            "가각한글힣\u{11a8}ᄀ가나∀∃∄∅\u{301}\r\n界e\u{301}f\u{308}éé\u{301}🤔中",
            "\x1b[34mπABC\x1b[m\r\nxy\x1b[?7l語字a\u{308}☂\x1b[?7h\x1b[2b\x1b[6n"
        )
        .as_bytes()
        .to_vec();
        input.extend_from_slice(b"\xed\xa0\x80\xe0\x9f\x80\xf4\x90\x80\x80\xc2\x1b[H\xf0\x9f\r\n");
        input.extend_from_slice("鱼ΩかあπΩ\x1b[3D\x1b[7mèx\x1b[0m\r\n".as_bytes());
        for cols in 1..=15 {
            for chunk in [2, 3, 4, 5, 11, 29, 16384] {
                let (mut a, mut b) = (Screen::new(cols, 4), Screen::new(cols, 4));
                let (mut fast, mut slow) = (Parser::new(), Parser::new());
                for bytes in input.repeat(5).chunks(chunk) {
                    a.dirty.fill(false);
                    b.dirty.fill(false);
                    fast.advance(&mut a, bytes);
                    for byte in bytes {
                        slow.advance(&mut b, std::slice::from_ref(byte));
                    }
                    check(&a, &b);
                }
                for _ in 0..30 {
                    a.browse(1);
                    b.browse(1);
                    assert_eq!(a.offset(), b.offset());
                    assert_eq!(a.view_row(0), b.view_row(0));
                }
            }
        }
    }
}

#[cfg(all(feature = "vector-parser", target_arch = "x86_64"))]
#[inline]
fn latin_pairs(bytes: &[u8; 16]) -> Option<[u16; 8]> {
    use std::arch::x86_64::*;
    // Eight complete two-byte scalars U+00C0 through U+02FF.
    unsafe {
        let words = _mm_loadu_si128(bytes.as_ptr().cast());
        let low = _mm_and_si128(words, _mm_set1_epi16(255));
        let invalid = _mm_or_si128(
            _mm_cmpgt_epi16(low, _mm_set1_epi16(203)),
            _mm_cmplt_epi16(low, _mm_set1_epi16(195)),
        );
        let continuation = _mm_cmpeq_epi16(
            _mm_and_si128(words, _mm_set1_epi16(-16384)),
            _mm_set1_epi16(-32768),
        );
        if _mm_movemask_epi8(_mm_andnot_si128(invalid, continuation)) != 65535 {
            return None;
        }
        let codes = _mm_or_si128(
            _mm_slli_epi16::<6>(_mm_and_si128(low, _mm_set1_epi16(31))),
            _mm_and_si128(_mm_srli_epi16::<8>(words), _mm_set1_epi16(63)),
        );
        let mut out = [0u16; 8];
        _mm_storeu_si128(out.as_mut_ptr().cast(), codes);
        Some(out)
    }
}
#[test]
#[cfg(all(feature = "vector-parser", target_arch = "x86_64"))]
fn pair_exhaustive() {
    let mut bytes = [0; 16];
    for x in 0..=u16::MAX {
        for pair in bytes.chunks_exact_mut(2) {
            pair.copy_from_slice(&x.to_le_bytes());
        }
        let expected = scalar(&bytes)
            .filter(|(c, _)| (192..768).contains(&(*c as u32)))
            .map(|(c, _)| {
                assert_eq!(c.width(), Some(1));
                [c as u16; 8]
            });
        assert_eq!(latin_pairs(&bytes), expected)
    }
}

#[test]
fn split_widths_match_table() {
    for n in 0..=0xd7a3 {
        let width = match n {
            0xc0..=0x2ff | 0x391..=0x482 | 0x2200..=0x22ff => 1,
            0x3000..=0x3002
            | 0x3041..=0x3096
            | 0x30a1..=0x30ff
            | 0x3400..=0x9fff
            | 0xac00..=0xd7a3 => 2,
            _ => continue,
        };
        assert_eq!(cell_width(char::from_u32(n).unwrap()), width, "U+{n:x}")
    }
}
