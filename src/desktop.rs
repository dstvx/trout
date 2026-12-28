// Shell landmarks travel with the row through history, eviction and reflow.
use crate::Screen;
#[derive(Default)]
pub struct QueryPlan {
    prefix_hits: Vec<(usize, usize)>,
    window: Option<(std::sync::Weak<()>, usize, usize, usize)>,
    key: String,
    // A weak row identity follows immutable rows through ring rotation.
    // No absolute screen coordinate or evicted row is held strongly.
    recent: Option<(std::sync::Weak<[u8]>, Vec<u16>, usize)>,
    masks: Option<Box<[u64; 128]>>,
    prefix: Vec<usize>,
    pattern: Vec<char>,
}
impl QueryPlan {
    fn compile(&mut self, query: &str) {
        if self.key == query {
            return;
        }
        self.recent = None;
        self.prefix_hits.clear();
        self.window = None;
        self.key.clear();
        self.key.push_str(query);
        if query.is_ascii() && (1..=64).contains(&query.len()) {
            let masks = self.masks.get_or_insert_with(|| Box::new([0; 128]));
            masks.fill(0);
            for (i, c) in query.bytes().enumerate() {
                masks[c.to_ascii_lowercase() as usize] |= 1 << i
            }
        } else {
            self.pattern.clear();
            self.pattern
                .extend(query.chars().map(|c| c.to_ascii_lowercase()));
            let p = &self.pattern;
            self.prefix.clear();
            self.prefix.resize(p.len(), 0);
            let mut k = 0;
            for i in 1..p.len() {
                while k > 0 && p[i] != p[k] {
                    k = self.prefix[k - 1]
                }
                if p[i] == p[k] {
                    k += 1
                }
                self.prefix[i] = k;
            }
        }
    }
}
const PROMPT: u32 = 1 << 30;
const OUTPUT: u32 = 1 << 29;
const END: u32 = 1 << 28;

pub fn decode_uri(value: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(b) = bytes.next() {
        decoded.push(if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else {
            b
        });
    }
    let value = String::from_utf8(decoded).ok()?;
    (!value.chars().any(char::is_control)).then_some(value)
}

impl Screen {
    pub(crate) fn shell_event(&mut self, tag: &str, extra: &str) {
        if self.alternate() {
            return;
        }
        let flag = match tag {
            "A" => PROMPT,
            "C" => {
                self.modes.command = extra
                    .split(';')
                    .find_map(|v| decode_uri(v.strip_prefix("cmdline_url=")?))
                    .unwrap_or_default();
                OUTPUT
            }
            "D" => END,
            _ => return,
        };
        let p = self.physical(self.y);
        self.lines[p].0 |= flag;
    }
    pub fn last_command(&self) -> &str {
        &self.primary.as_deref().unwrap_or(self).modes.command
    }
    pub fn reveal_row(&mut self, y: usize) {
        let offset = self.history_len().saturating_sub(y);
        self.browse(offset as isize - self.offset() as isize);
    }
    pub fn jump_prompt(&mut self, current: Option<usize>, older: bool) -> Option<usize> {
        let total = self.history_len() + self.rows;
        let prompt = |y: &usize| self.extent(*y).0 & PROMPT != 0;
        let pivot = match current.filter(|&i| i < total) {
            Some(i) => i,
            None if self.offset() > 0 => self.history_len() - self.offset(),
            None => (self.history_len()..total)
                .rev()
                .find(prompt)
                .unwrap_or(self.history_len()),
        };
        let y = if older {
            (0..pivot).rev().find(prompt)
        } else {
            (pivot + 1..total).find(prompt)
        }?;
        self.reveal_row(y);
        Some(y)
    }
    pub fn select_output(&mut self) -> bool {
        let total = self.history_len() + self.rows;
        let Some(end) = (0..total).rev().find(|&y| self.extent(y).0 & END != 0) else {
            return false;
        };
        let Some(start) = (0..=end).rev().find(|&y| self.extent(y).0 & OUTPUT != 0) else {
            return false;
        };
        if (start..end).any(|y| self.extent(y).0 & END != 0) {
            return false;
        }
        let stop =
            end + usize::from(self.extent(end).end() > 0 && self.extent(end).0 & PROMPT == 0);
        if stop <= start {
            return false;
        }
        self.select_absolute(Some((start * self.cols, stop * self.cols - 1)), false);
        self.reveal_row(start);
        true
    }

    // Stream cells once. Combining scalars share their base's address.
    pub fn visit_text(&self, first: usize, last: usize, visit: impl FnMut(usize, char)) {
        self.scan(first, last, 0, None, visit)
    }
    fn scan(
        &self,
        first: usize,
        last: usize,
        _required: u64,
        anchor: Option<u8>,
        mut visit: impl FnMut(usize, char),
    ) {
        let mut trailing_tab = false;
        for y in first..last.min(self.history_len() + self.rows) {
            let mut tab = std::mem::take(&mut trailing_tab);
            #[cfg(feature = "indexed-history")]
            if _required != 0
                && self.absent(y, _required)
                && !self.extent(y).wrapped()
                && (y == 0 || !self.extent(y - 1).wrapped())
            {
                visit((y + 1) * self.cols - 1, '\n');
                continue;
            }
            if let Some(bytes) = self.plain_bytes(y, &mut [0; 512]) {
                if let Some(a) = anchor
                    && !self.extent(y).wrapped()
                    && (y == 0 || !self.extent(y - 1).wrapped())
                    && !bytes.contains(&a)
                {
                    visit((y + 1) * self.cols - 1, '\n');
                    continue;
                }
                for (x, &ch) in bytes.iter().enumerate() {
                    visit(y * self.cols + x, ch as char)
                }
                if !self.extent(y).wrapped() {
                    visit((y + 1) * self.cols - 1, '\n')
                }
                continue;
            }
            if let Some((text, n)) = self.run_text(y, &mut [0; 512]) {
                if anchor.is_none_or(|a| text.as_bytes().contains(&a))
                    || self.extent(y).wrapped()
                    || y > 0 && self.extent(y - 1).wrapped()
                {
                    for (x, ch) in text.chars().take(n).enumerate() {
                        visit(y * self.cols + x, ch)
                    }
                }
                if !self.extent(y).wrapped() {
                    visit((y + 1) * self.cols - 1, '\n')
                }
                continue;
            }
            let row = self.absolute_row(y);
            let extent = self.extent(y);
            for (x, c) in Self::text_cells(&row, 0..extent.end().min(row.len()), &mut tab) {
                if c.ch == '\0' {
                    continue;
                }
                let i = y * self.cols + x;
                visit(i, c.ch);
                if let Some(suffix) = self.suffix(c.mark) {
                    for ch in suffix.chars() {
                        visit(i, ch)
                    }
                } else if c.mark != '\0' {
                    visit(i, c.mark)
                }
            }
            trailing_tab = tab && extent.wrapped();
            if !extent.wrapped() {
                visit((y + 1) * self.cols - 1, '\n')
            }
        }
    }
    // KMP over logical lines. Only the pattern, its prefix function and a
    // ring of recent cell positions are allocated, regardless of history size.
    pub fn matches(&self, query: &str, mut hit: impl FnMut(usize, usize)) {
        self.match_rows(query, 0, usize::MAX, &mut QueryPlan::default(), &mut hit);
    }
    pub fn planned_matches(
        &self,
        query: &str,
        plan: &mut QueryPlan,
        mut hit: impl FnMut(usize, usize),
    ) {
        let mut y = 0;
        if query.is_ascii() && !query.contains('\n') && (1..=64).contains(&query.len()) {
            plan.compile(query);
            let masks = plan.masks.as_ref().unwrap();
            let end = 1u64 << (query.len() - 1);
            let base = self.history.removed;
            let id = self
                .history
                .identity
                .get_or_init(|| std::sync::Arc::new(()));
            if let Some((old, cols, prior, rows)) = plan.window.take()
                && cols == self.cols
                && std::ptr::eq(old.as_ptr(), std::sync::Arc::as_ptr(id))
                && let Some(lost) = base.checked_sub(prior)
                && lost <= rows
                && rows - lost <= self.history_len()
            {
                y = rows - lost;
                let skip = lost * cols;
                plan.prefix_hits.retain_mut(|(a, b)| {
                    if *a < skip {
                        return false;
                    }
                    *a -= skip;
                    *b -= skip;
                    hit(*a, *b);
                    true
                });
            } else {
                plan.prefix_hits.clear()
            }
            let mut cache = true;
            while y < self.history_len() && !self.extent(y).wrapped() {
                let Some(bytes) = self.shared_ascii(y) else {
                    break;
                };
                let len = bytes.len().min(self.extent(y).end());
                if !plan.recent.as_ref().is_some_and(|(key, _, n)| {
                    *n == len && std::ptr::eq(key.as_ptr(), std::sync::Arc::as_ptr(bytes))
                }) {
                    if bytes[..len].iter().any(|&b| b < 32) {
                        break;
                    }
                    let mut hits = plan.recent.take().map_or_else(Vec::new, |(_, v, _)| v);
                    hits.clear();
                    let mut state = 0u64;
                    for (i, b) in bytes[..len].iter().enumerate() {
                        state = ((state << 1) | 1) & masks[b.to_ascii_lowercase() as usize];
                        if state & end != 0 {
                            hits.push(i as u16)
                        }
                    }
                    plan.recent = Some((std::sync::Arc::downgrade(bytes), hits, len));
                }
                for &i in &plan.recent.as_ref().unwrap().1 {
                    let b = y * self.cols + i as usize;
                    let a = b + 1 - query.len();
                    hit(a, b);
                    if plan.prefix_hits.len() < 4096 {
                        plan.prefix_hits.push((a, b))
                    } else {
                        cache = false
                    }
                }
                y += 1;
            }
            // Continue over compressed or styled complete lines. Exclude
            // any logical line crossing into the mutable screen.
            let mut hard = self.history_len();
            while hard > y && self.extent(hard - 1).wrapped() {
                hard -= 1
            }
            if cache && y < hard {
                let mut prior = std::mem::take(&mut plan.prefix_hits);
                self.match_rows(query, y, hard, plan, &mut |a, b| {
                    hit(a, b);
                    if prior.len() < 4096 {
                        prior.push((a, b))
                    } else {
                        cache = false
                    }
                });
                plan.prefix_hits = prior;
                y = hard;
            }
            if cache && y > 0 {
                plan.window = Some((std::sync::Arc::downgrade(id), self.cols, base, y))
            }
            if plan
                .recent
                .as_ref()
                .is_some_and(|(weak, _, _)| weak.strong_count() == 0)
            {
                plan.recent = None
            }
        }
        self.match_rows(query, y, usize::MAX, plan, &mut hit);
    }
    // A longer match must start in a logical line with a prefix hit.
    // Rescan complete lines to preserve combining marks and wrapped cells.
    pub fn extend_matches(
        &self,
        query: &str,
        prior: &[(usize, usize)],
        mut hit: impl FnMut(usize, usize),
    ) {
        if query.contains('\n') || !query.is_ascii() || query.len() > 64 {
            return self.matches(query, hit);
        }
        let mut plan = QueryPlan::default();
        let mut end = 0;
        let total = self.history_len() + self.rows;
        for &(a, _) in prior {
            let mut start = a / self.cols;
            if start < end || start >= total {
                continue;
            }
            end = start + 1;
            while start > 0 && self.extent(start - 1).wrapped() {
                start -= 1
            }
            while end < total && self.extent(end - 1).wrapped() {
                end += 1
            }
            self.match_rows(query, start, end, &mut plan, &mut hit);
        }
    }
    // Previous-only navigation can stop after the nearest logical line.
    pub fn preceding_match(&self, query: &str, before: usize) -> Option<(usize, usize)> {
        let mut result = None;
        if query.contains('\n') {
            self.matches(query, |l, r| {
                if l < before {
                    result = Some((l, r))
                }
            });
            return result;
        }
        let mut plan = QueryPlan::default();
        let mut end = (before / self.cols)
            .saturating_add(1)
            .min(self.history_len() + self.rows);
        while end < self.history_len() + self.rows && end > 0 && self.extent(end - 1).wrapped() {
            end += 1
        }
        while end > 0 {
            let mut start = end - 1;
            while start > 0 && self.extent(start - 1).wrapped() {
                start -= 1
            }
            self.match_rows(query, start, end, &mut plan, &mut |l, r| {
                if l < before {
                    result = Some((l, r))
                }
            });
            if result.is_some() {
                break;
            }
            end = start;
        }
        result
    }
    fn match_rows(
        &self,
        query: &str,
        first: usize,
        last: usize,
        plan: &mut QueryPlan,
        hit: &mut dyn FnMut(usize, usize),
    ) {
        if query.is_empty() {
            return;
        }
        plan.compile(query);
        if query.is_ascii() && query.len() <= 64 {
            let masks = plan.masks.as_ref().unwrap();
            let mut positions = [0usize; 64];
            let mut state = 0u64;
            let mut slot = 0usize;
            let end = 1 << (query.len() - 1);
            let required = 0u64;
            #[cfg(feature = "indexed-history")]
            let required = if query.contains('\n') {
                0
            } else {
                query.bytes().fold(required, |bits, b| {
                    bits | 1u64 << (b.to_ascii_lowercase() & 63)
                })
            };
            // Prefer punctuation to decimal digits in numbered logs. Only
            // probe bytes with no case equivalent, never across soft wraps.
            let anchor = if query.len() >= 4 && !query.contains('\n') {
                query
                    .bytes()
                    .filter(|c| !c.is_ascii_alphabetic())
                    .min_by_key(|c| {
                        if c.is_ascii_punctuation() {
                            0
                        } else if c.is_ascii_digit() {
                            1
                        } else {
                            2
                        }
                    })
            } else {
                None
            };
            // A hard ASCII line has a one-to-one byte-to-cell mapping.
            // Resume the general scanner before the first soft wrap.
            let mut first = first;
            let limit = last.min(self.history_len() + self.rows);
            if first < limit
                && !query.contains('\n')
                && (first == 0 || !self.extent(first - 1).wrapped())
            {
                let mut scratch = [0; 512];
                'rows: while first < limit && !self.extent(first).wrapped() {
                    let bytes = if first < self.history_len() {
                        #[cfg(feature = "indexed-history")]
                        if required != 0 && self.absent(first, required) {
                            first += 1;
                            continue;
                        }
                        let Some(bytes) = self.plain_bytes(first, &mut scratch) else {
                            break;
                        };
                        bytes
                    } else {
                        let row = self.row(first - self.history_len());
                        let n = self.extent(first).end().min(row.len());
                        if n > scratch.len() {
                            break;
                        }
                        for (dst, c) in scratch[..n].iter_mut().zip(row) {
                            if !(' '..='~').contains(&c.ch) || c.mark != '\0' || c.continuation() {
                                break 'rows;
                            }
                            *dst = c.ch as u8;
                        }
                        &scratch[..n]
                    };
                    if anchor.is_none_or(|a| bytes.contains(&a)) {
                        let mut bits = 0u64;
                        for (x, b) in bytes.iter().enumerate() {
                            bits = ((bits << 1) | 1) & masks[b.to_ascii_lowercase() as usize];
                            if bits & end != 0 {
                                let i = first * self.cols + x;
                                hit(i + 1 - query.len(), i);
                            }
                        }
                    }
                    first += 1;
                }
            }
            self.scan(first, last, required, anchor, |i, c| {
                positions[slot] = i;
                state = if c.is_ascii() {
                    ((state << 1) | 1) & masks[c.to_ascii_lowercase() as usize]
                } else {
                    0
                };
                slot = (slot + 1) & 63;
                if state & end != 0 {
                    hit(positions[(slot + 64 - query.len()) & 63], i)
                }
            });
            return;
        }
        let pattern = &plan.pattern;
        let prefix = &plan.prefix;
        let n = pattern.len();
        let mut positions = vec![0; n];
        let mut k = 0;
        let mut slot = 0;
        let eligible = query.is_ascii() && !query.contains('\n') && prefix[n - 1] == 0;
        let mut start = first;
        let limit = last.min(self.history_len() + self.rows);
        // Unbordered patterns cannot overlap. Use the library substring
        // searcher only on complete case-folded ASCII lines.
        let folded = eligible.then(|| query.to_ascii_lowercase());
        while start < limit && eligible {
            if self.extent(start).wrapped() || (start > 0 && self.extent(start - 1).wrapped()) {
                break;
            }
            let mut scratch = [0; 512];
            let Some(bytes) = self.plain_bytes(start, &mut scratch) else {
                break;
            };
            if bytes.len() > 512 {
                break;
            }
            let mut line = [0; 512];
            line[..bytes.len()].copy_from_slice(bytes);
            let line = &mut line[..bytes.len()];
            line.make_ascii_lowercase();
            for (i, _) in std::str::from_utf8(line)
                .unwrap()
                .match_indices(folded.as_deref().unwrap())
            {
                let off = start * self.cols + i;
                hit(off, off + n - 1)
            }
            start += 1;
        }
        self.visit_text(start, last, |i, c| {
            positions[slot] = i;
            slot = (slot + 1) % n;
            let c = c.to_ascii_lowercase();
            while k > 0 && c != pattern[k] {
                k = prefix[k - 1]
            }
            if c == pattern[k] {
                k += 1
            }
            if k == n {
                hit(positions[slot], i);
                k = prefix[n - 1]
            }
        });
    }
}

#[test]
fn prefix_reuse_matches_complete_search() {
    let mut s = Screen::new(7, 4);
    let mut p = crate::Parser::new();
    for _ in 0..30 {
        p.advance(&mut s, "12345aBcabc abc\r\n☀aBc\na\u{301}bc\r\n".as_bytes());
    }
    for query in ["abc", "abca", "abcd", "bc", "abc abc", "zzz"] {
        let mut prior = vec![];
        s.matches(&query[..1], |l, r| prior.push((l, r)));
        let mut expected = vec![];
        s.matches(query, |l, r| expected.push((l, r)));
        let mut actual = vec![];
        s.extend_matches(query, &prior, |l, r| actual.push((l, r)));
        assert_eq!(expected, actual);
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn search_oracle() {
    let mut s = Screen::new(102, 4);
    let mut parser = crate::Parser::new();
    for i in 0..480 {
        parser.advance(&mut s, format!("{i:08} {}z\r\n", "a".repeat(72)).as_bytes());
    }
    for i in 0..280 {
        parser.advance(
            &mut s,
            format!("{i:08} \x1b[31ma\x1b[32mbé\x1b[0m\r\n").as_bytes(),
        );
    }
    parser.advance(&mut s, b"foo\tbar\r\n");
    parser.advance(&mut s, "a".repeat(210).as_bytes());
    for _ in 0..2 {
        let mut chars = Vec::new();
        for y in 0..s.history_len() + s.rows {
            let row = s.absolute_row(y);
            let ext = s.extent(y);
            for (x, c) in Screen::text_cells(&row, 0..ext.end().min(row.len()), &mut false) {
                chars.push((y * s.cols + x, c.ch.to_ascii_lowercase()))
            }
            if !ext.wrapped() {
                chars.push(((y + 1) * s.cols - 1, '\n'))
            }
        }
        let mut plan = QueryPlan::default();
        for q in [
            "aaaa",
            "foo\tbar",
            "z\n0",
            "abé",
            "111?",
            "0000",
            "",
            &"a".repeat(65),
            &format!("{}z", "a".repeat(67)),
        ] {
            let mut hits = vec![];
            s.planned_matches(q, &mut plan, |a, b| hits.push((a, b)));
            let reference: Vec<_> = chars
                .windows(q.chars().count().max(1))
                .filter(|w| w.iter().map(|v| v.1).eq(q.chars()))
                .map(|w| (w[0].0, w.last().unwrap().0))
                .collect();
            assert_eq!(hits, reference);
            for pivot in [0, 10, 4200, usize::MAX] {
                assert_eq!(
                    s.preceding_match(q, pivot),
                    hits.iter().copied().rfind(|h| h.0 < pivot)
                )
            }
        }
        #[cfg(feature = "cold-history")]
        while s.compact_history() {}
    }
}

#[cfg(all(test, feature = "history"))]
#[test]
fn reused_search_after_rollover() {
    let mut s = Screen::new(24, 4);
    let mut parser = crate::Parser::new();
    let mut plan = QueryPlan::default();
    for (i, n) in [8192, 17, 200, 42, 92].into_iter().enumerate() {
        let line = if i % 2 == 0 {
            b"target row\r\n".as_slice()
        } else {
            b"other row\r\n"
        };
        parser.advance(&mut s, &line.repeat(n));
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        s.matches("other", |a, b| expected.push((a, b)));
        s.planned_matches("other", &mut plan, |a, b| actual.push((a, b)));
        assert_eq!(plan.window.as_ref().unwrap().3, s.history_len());
        assert!(plan.recent.is_some());
        assert_eq!(actual, expected);
    }
    parser.advance(&mut s, b"\x1b[3J\x1b[2J\x1b[Hnew row\r\n");
    s.planned_matches("other", &mut plan, |_, _| panic!("stale match"));
}
