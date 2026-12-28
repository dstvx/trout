//! Immutable history pages. Constant byte columns are stored just once.
//! A slice names cells in the original page, even after another resize.
use super::*;
#[cfg(feature = "entropy-history")]
#[path = "entropy.rs"]
mod entropy;
#[cfg(feature = "paged-history")]
#[path = "paged.rs"]
mod paged;

const PAGE: usize = 128;
const WIDTH: usize = 512;
// A single Roaring-style container covers at most 512 changed columns.
// Dense rank gives the payload offset of a partial reflow slice.
#[cfg(feature = "indexed-history")]
struct Index {
    tags: u64,
    count: usize,
}
#[cfg(feature = "indexed-history")]
fn tags(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0, |mask, c| mask | 1u64 << (c.to_ascii_lowercase() & 63))
}
#[cfg(feature = "indexed-history")]
impl Screen {
    pub(crate) fn absent(&self, y: usize, required: u64) -> bool {
        if let Some(Line::Cold(block, ..)) = self.history.lines.get(y) {
            !block.runs && block.index.tags & required != required
        } else {
            false
        }
    }
}
#[cfg(feature = "indexed-history")]
impl Block {
    fn restore(&self, buf: &mut [u8], row: usize, lo: usize, hi: usize) {
        let count = self.index.count;
        let payload = &self.bytes[row * count..][..count];
        if self.changed.len() == count {
            let rank = self.changed.partition_point(|&col| usize::from(col) < lo);
            for (&col, &v) in self.changed[rank..].iter().zip(&payload[rank..]) {
                if col as usize >= hi {
                    break;
                }
                buf[col as usize] = v;
            }
        } else {
            let mut rank = 0;
            for (i, &word) in self.changed.iter().enumerate() {
                if i * 16 >= hi {
                    break;
                }
                if (i + 1) * 16 <= lo {
                    rank += word.count_ones() as usize;
                    continue;
                }
                let mut bits = word;
                while bits != 0 {
                    let col = i * 16 + bits.trailing_zeros() as usize;
                    buf[col] = payload[rank];
                    rank += 1;
                    bits &= bits - 1;
                }
            }
        }
    }
}

pub(super) struct Block {
    #[cfg(feature = "entropy-history")]
    packed: Option<Box<entropy::Packed>>,
    #[cfg(feature = "indexed-history")]
    index: Index,
    base: Arc<[u8]>,
    changed: Box<[u16]>,
    #[cfg(feature = "paged-history")]
    bytes: paged::Payload,
    #[cfg(not(feature = "paged-history"))]
    bytes: Box<[u8]>,
    pub(super) runs: bool,
}

impl Block {
    pub(super) fn single(bytes: &Arc<[u8]>) -> Option<Arc<Self>> {
        (bytes.len() <= WIDTH).then(|| {
            Arc::new(Self {
                #[cfg(feature = "entropy-history")]
                packed: None,
                #[cfg(feature = "indexed-history")]
                index: Index {
                    tags: tags(bytes),
                    count: 0,
                },
                base: bytes.clone(),
                changed: Box::default(),
                bytes: Default::default(),
                runs: false,
            })
        })
    }

    pub(super) fn same_row(&self, start: u32, end: u32) -> bool {
        start as usize / self.base.len() == end as usize / self.base.len()
    }

    pub(super) fn decode(&self, offset: usize, len: usize) -> Vec<Cell> {
        let mut buf = [0; WIDTH];
        let bytes = self.row_bytes(offset, len, &mut buf);
        self.expand(bytes, offset % self.base.len(), len)
    }
    pub(super) fn row_bytes<'a>(
        &self,
        offset: usize,
        _len: usize,
        buf: &'a mut [u8; WIDTH],
    ) -> &'a [u8] {
        let width = self.base.len();
        let index = offset / width;

        #[cfg(feature = "entropy-history")]
        if let Some(packed) = &self.packed {
            packed.read(index, &mut buf[..width]);
            return &buf[..width];
        }
        buf[..width].copy_from_slice(&self.base);
        #[cfg(feature = "indexed-history")]
        if self.runs {
            self.restore(buf, index, 0, width)
        } else {
            self.restore(buf, index, offset % width, offset % width + _len)
        }
        #[cfg(not(feature = "indexed-history"))]
        {
            let start = index * self.changed.len();
            for (&col, &b) in self.changed.iter().zip(&self.bytes[start..]) {
                buf[col as usize] = b;
            }
        }
        &buf[..width]
    }
    fn expand(&self, buf: &[u8], x: usize, len: usize) -> Vec<Cell> {
        if self.runs {
            return Line::unpack(buf, len);
        }
        buf[x..x + len]
            .iter()
            .map(|&b| Cell {
                ch: b as char,
                ..Cell::default()
            })
            .collect()
    }
}

fn payload(line: &Line) -> Option<(&[u8], bool)> {
    match line {
        Line::Ascii(a) | Line::Runs(a, _)
            if (8..=WIDTH).contains(&a.len()) && Arc::strong_count(a) == 1 =>
        {
            Some((a, matches!(line, Line::Runs(..))))
        }
        _ => None,
    }
}

impl History {
    // Inspect at most one page per event loop turn. Leave the newest page
    // alone so template and numbered-prefix reuse need no decompression.
    fn compact_page(&mut self) -> bool {
        let stop = self.lines.len().saturating_sub(PAGE);
        #[cfg(feature = "history-dictionary")]
        let begin = self.scanned;
        let end = (self.scanned + PAGE).min(stop);
        while self.scanned < end {
            let start = self.scanned;
            self.scanned += 1;
            let Some((base, runs)) = payload(&self.lines[start]) else {
                continue;
            };
            let width = base.len();
            let mut diff = [0u8; WIDTH];
            while self.scanned < end {
                let Some((bytes, kind)) = payload(&self.lines[self.scanned]) else {
                    break;
                };
                if bytes.len() != width || kind != runs {
                    break;
                }
                for ((flag, &a), &b) in diff.iter_mut().zip(base).zip(bytes) {
                    *flag |= a ^ b;
                }
                self.scanned += 1;
                #[cfg(feature = "history-dictionary")]
                if self.scanned - start >= 64
                    && end - self.scanned >= 16
                    && (gear(bytes) >> 58) == 0
                {
                    break;
                }
            }
            let count = self.scanned - start;
            if count < 8 {
                continue;
            }
            // Keep the linear path for homogeneous pages. On mixed logs,
            // minimize charged payload over boundaries spaced 16 rows apart.
            let cols = diff[..width].iter().filter(|&&b| b != 0).count();
            if !cfg!(feature = "entropy-history")
                && 4 * (width + size_of::<Block>() + 16) > 3 * width * count
            {
                continue;
            }
            if count >= 32 && cols * 4 > width {
                self.partition(start, count, width, runs);
            } else {
                self.encode_block(start, count, width, runs, &diff);
            }
        }
        #[cfg(feature = "history-dictionary")]
        self.intern_remaining(begin, end);
        self.scanned < stop
    }
    fn partition(&mut self, start: usize, count: usize, width: usize, runs: bool) {
        const STEP: usize = 16;
        const MAX: usize = PAGE / STEP;
        let n = count / STEP;
        let mut costs = [0usize; MAX + 1];
        let mut next = [0usize; MAX];
        let edge = |i: usize| if i == n { count } else { i * STEP };
        for i in (0..n).rev() {
            let at = edge(i);
            costs[i] = (edge(i + 1) - at) * width + costs[i + 1];
            next[i] = i + 1;
            let base = payload(&self.lines[start + at]).unwrap().0;
            let mut diff = [0u8; WIDTH];
            for j in i + 1..=n {
                for k in edge(j - 1)..edge(j) {
                    let row = payload(&self.lines[start + k]).unwrap().0;
                    for ((d, a), b) in diff.iter_mut().zip(base).zip(row) {
                        *d |= a ^ b;
                    }
                }
                let cols = diff[..width].iter().filter(|&&b| b != 0).count();
                // Additional rows cannot decrease the number of differing columns.
                if 4 * cols > 3 * width {
                    break;
                }
                let len = edge(j) - at;
                let charge = width + cols * (len + 2) + size_of::<Block>() + 16;
                if len >= 8 && 4 * charge <= 3 * len * width && charge + costs[j] < costs[i] {
                    costs[i] = charge + costs[j];
                    next[i] = j;
                }
            }
        }
        let mut i = 0;
        while i < n {
            let j = next[i];
            let first = start + edge(i);
            let base = payload(&self.lines[first]).unwrap().0;
            let mut diff = [0u8; WIDTH];
            for k in first + 1..start + edge(j) {
                let row = payload(&self.lines[k]).unwrap().0;
                for ((d, a), b) in diff.iter_mut().zip(base).zip(row) {
                    *d |= a ^ b;
                }
            }
            self.encode_block(first, edge(j) - edge(i), width, runs, &diff);
            i = j;
        }
    }
    fn encode_block(&mut self, start: usize, count: usize, width: usize, runs: bool, diff: &[u8]) {
        if count < 8 {
            return;
        }
        let base = payload(&self.lines[start]).unwrap().0;
        let cols = diff[..width].iter().filter(|&&b| b != 0).count();
        // Require a quarter saved, including the block header and offsets.
        if (width + cols * (count + 2) + size_of::<Block>() + 16) * 4 > 3 * width * count {
            #[cfg(feature = "entropy-history")]
            if count * width >= 1024 {
                let mut raw = Vec::with_capacity(count * width);
                for i in start..start + count {
                    raw.extend_from_slice(payload(&self.lines[i]).unwrap().0);
                }
                if let Some(packed) =
                    entropy::Packed::choose(&raw, width, size_of::<Block>() + width + 32)
                {
                    let block = Arc::new(Block {
                        packed: Some(packed),
                        base: base.into(),
                        changed: Box::default(),
                        bytes: Default::default(),
                        runs,
                        #[cfg(feature = "indexed-history")]
                        index: Index {
                            tags: if runs { u64::MAX } else { tags(&raw) },
                            count: 0,
                        },
                    });
                    self.install(start, count, width, block);
                }
            }
            return;
        }
        let changed: Box<[u16]> = (0..width)
            .filter(|&i| diff[i] != 0)
            .map(|i| i as u16)
            .collect();
        let mut bytes = Vec::with_capacity(count * cols);
        for i in start..start + count {
            let (row, _) = payload(&self.lines[i]).unwrap();
            bytes.extend(changed.iter().map(|&j| row[j as usize]));
        }
        #[cfg(feature = "indexed-history")]
        let changed = if width.div_ceil(16) < cols {
            let mut dense = vec![0u16; width.div_ceil(16)];
            for &i in changed.iter() {
                dense[i as usize / 16] |= 1 << (i % 16);
            }
            dense.into_boxed_slice()
        } else {
            changed
        };
        let block = Arc::new(Block {
            #[cfg(feature = "entropy-history")]
            packed: None,
            #[cfg(feature = "indexed-history")]
            index: Index {
                tags: if runs {
                    u64::MAX
                } else {
                    tags(base) | tags(&bytes)
                },
                count: cols,
            },
            base: base.into(),
            changed,
            bytes: bytes.into_boxed_slice().into(),
            runs,
        });
        self.install(start, count, width, block)
    }
    fn install(&mut self, start: usize, count: usize, width: usize, block: Arc<Block>) {
        for i in start..start + count {
            self.lines[i] = Line::Cold(
                block.clone(),
                ((i - start) * width) as u32,
                self.lines[i].len() as u32,
            );
        }
    }
}

impl Screen {
    pub fn compact_history(&mut self) -> bool {
        self.history.compact_page() || self.primary.as_mut().is_some_and(|s| s.compact_history())
    }
}

#[test]
fn cold_rows_are_random_access_and_lossless() {
    let mut s = Screen::new(102, 8);
    let mut p = crate::Parser::new();
    for n in 0..720 {
        let row = if n < 300 {
            format!("{n:06} {}", "a".repeat(70))
        } else {
            format!("{n:06} \x1b[31m東京 abcdefghijklmnopqrstuvwxyz\x1b[m")
        };
        p.advance(&mut s, format!("{row}\r\n").as_bytes());
    }
    let copy = s.history.lines.clone();
    let expected: Vec<_> = copy.iter().map(|x| x.decode(102).into_owned()).collect();
    drop(copy);
    while s.compact_history() {}
    assert!(matches!(s.history.lines[20], Line::Cold(..)));
    assert!(matches!(s.history.lines[400], Line::Cold(..)));
    for (line, want) in s.history.lines.iter().zip(expected).rev() {
        assert_eq!(line.decode(102), want);
        assert_eq!(line.decode(4), &want[..4]);
    }
}

#[test]
fn cold_resize_matches_stream_and_anchors() {
    let mut s = Screen::new(92, 10);
    let mut p = crate::Parser::new();
    for n in 0..1400 {
        p.advance(
            &mut s,
            format!("{n:05} {}\r\n", "abc".repeat(21)).as_bytes(),
        );
    }
    while s.compact_history() {}
    s.browse(650);
    s.select_absolute(Some((742 * 92 + 3, 747 * 92 + 40)), false);
    let mut anchor = Some(745 * 92 + 15);
    for (width, height) in [(47, 11), (36, 14), (90, 10), (91, 20), (91, 9), (91, 30)] {
        anchor = s.reflow_grid(width, height, anchor);
        let pos = anchor.unwrap();
        assert_eq!(s.absolute_row(pos / width)[pos % width].ch, 'a');
        let mut text = String::new();
        for i in 0..s.history_len() + s.rows {
            let row = s.absolute_row(i);
            text.extend(row.iter().take(s.extent(i).end()).map(|c| c.ch));
            if !s.extent(i).wrapped() {
                text.push('\n')
            }
        }
        assert_eq!(text.lines().take_while(|l| !l.is_empty()).count(), 1400);
        for (i, row) in text.lines().take(1400).enumerate() {
            assert_eq!(row, format!("{i:05} {}", "abc".repeat(21)));
        }
        assert!(s.selection.is_some());
        assert!(s.history.lines.capacity() <= 8192);
    }
}
#[test]
fn partition_recovers_incompatible_templates() {
    let mut history = History::default();
    let mut expected = Vec::new();
    for i in 0..256 {
        let mut bytes = vec![if i < 64 { b'a' } else { b'b' }; 80];
        bytes[0] = b'0' + (i % 10) as u8;
        expected.push(bytes.clone());
        history.push(Line::Ascii(bytes.into()), crate::Extent(80));
    }
    history.compact_page();
    for (row, original) in history.lines.iter().zip(expected).take(128) {
        assert!(matches!(row, Line::Cold(..)));
        assert!(row.decode(80).iter().map(|c| c.ch as u8).eq(original));
    }
}
#[cfg(feature = "indexed-history")]
#[test]
fn dense_slice_and_filtered_hits() {
    let mut s = Screen::new(128, 8);
    let mut parser = crate::Parser::new();
    for n in 0..512 {
        parser.advance(
            &mut s,
            format!(
                "{n:020} {}{}\r\n",
                "q".repeat(50),
                if n == 42 { "FIND" } else { "none" }
            )
            .as_bytes(),
        );
    }
    let collect = |s: &Screen| {
        let mut all = Vec::new();
        for q in ["find", "none", "xyz", "Q", "q\n", "0", "42", "qf"] {
            s.matches(q, |l, r| all.push((q, l, r)))
        }
        all
    };
    let before = collect(&s);
    while s.compact_history() {}
    assert_eq!(before, collect(&s));
    let Line::Cold(b, _, _) = &s.history.lines[0] else {
        panic!()
    };
    assert!(!b.runs);
    let width = b.base.len();
    assert!(b.index.count > b.changed.len());
    for i in 0..width {
        assert_eq!(
            b.decode(42 * width + i, width - i),
            b.decode(42 * width, width)[i..]
        );
    }
}
// Gear hash, retaining at most the last 64 bytes. It proposes cuts and
// dictionary buckets only. A complete byte equality check authorizes sharing.
#[cfg(feature = "history-dictionary")]
fn gear(data: &[u8]) -> u64 {
    data[data.len().saturating_sub(64)..]
        .iter()
        .fold(0u64, |s, &b| {
            (s << 1).wrapping_add(
                u64::from(b)
                    .wrapping_mul(0x9e3779b97f4a7c15)
                    .rotate_left(19),
            )
        })
}
#[cfg(feature = "history-dictionary")]
impl History {
    fn intern_remaining(&mut self, start: usize, end: usize) {
        let mut slots = [usize::MAX; 128];
        for i in start..end {
            let (Line::Ascii(bytes) | Line::Runs(bytes, _)) = &self.lines[i] else {
                continue;
            };
            let hash = gear(bytes);
            let slot = &mut slots[((hash ^ (hash >> 32)) & 127) as usize];
            let hit = match self.lines.get(*slot) {
                Some(Line::Ascii(old) | Line::Runs(old, _)) if old == bytes => Some(old.clone()),
                _ => None,
            };
            if let Some(shared) = hit {
                match &mut self.lines[i] {
                    Line::Ascii(b) | Line::Runs(b, _) => *b = shared,
                    _ => unreachable!(),
                }
            } else {
                *slot = i;
            }
        }
    }
}
#[cfg(feature = "history-dictionary")]
#[test]
fn dictionary_collision() {
    let mut h = History::default();
    for c in [1, 2, 2, 1] {
        let mut bytes = vec![65; 128];
        bytes[0] = c;
        h.push(Line::Ascii(bytes.into()), crate::Extent(128));
    }
    h.intern_remaining(0, 4);
    assert!(!h.lines[0].shared(&h.lines[1]));
    assert!(h.lines[1].shared(&h.lines[2]));
}
#[test]
#[cfg(feature = "entropy-history")]
fn installed_entropy_rows_survive_slices() {
    let mut history = History::default();
    let mut seed = 9u32;
    let mut expected = Vec::new();
    for _ in 0..256 {
        let bytes: Vec<_> = (0..240)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                65 + (seed >> 30) as u8
            })
            .collect();
        expected.push(bytes.clone());
        history.push(Line::Ascii(bytes.into()), crate::Extent(240));
    }
    history.compact_page();
    for (line, want) in history.lines.iter().zip(expected).take(128) {
        let Line::Cold(b, off, _) = line else {
            panic!()
        };
        assert!(b.packed.is_some());
        assert!(
            b.decode(*off as usize + 17, 123)
                .iter()
                .map(|c| c.ch as u8)
                .eq(want[17..140].iter().copied())
        );
    }
}
