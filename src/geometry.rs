//! Optional blocked index, built only on a resize. Keep it while the
//! leading rows survive. An eviction resets the physical index origin.
use super::*;
const N: usize = 128;
const STEP: usize = 64;
pub(super) struct Geometry {
    complete: usize,
    ends: [u16; N + 1],
    maximum: [u32; 2 * N],
}
fn width(h: &History, i: usize) -> u32 {
    let e = h.extents[i];
    if e.wrapped() || e.0 & crate::sizing::TILES != 0 {
        u32::MAX
    } else {
        h.lines[i].len().max(e.end()) as u32
    }
}
impl Geometry {
    fn new() -> Self {
        Self {
            complete: 0,
            ends: [0; N + 1],
            maximum: [0; 2 * N],
        }
    }
    fn sum(&self, mut b: usize) -> usize {
        let mut n = 0;
        while b != 0 {
            n += self.ends[b] as usize;
            b &= b - 1;
        }
        n
    }
    pub(super) fn truncate(&mut self, n: usize) {
        // A Fenwick prefix never consults a node past its end.
        // Stale max nodes are traversed only inside the current prefix.
        self.complete = self.complete.min(n / STEP);
    }
    fn extend(&mut self, h: &History) {
        while self.complete < h.lines.len() / STEP {
            let b = self.complete;
            let rows = b * STEP..(b + 1) * STEP;
            let count = rows.clone().filter(|&i| !h.extents[i].wrapped()).count();
            let end = b + 1;
            self.ends[end] = (count + self.sum(b) - self.sum(end & (end - 1))) as u16;
            let mut node = N + b;
            self.maximum[node] = rows.map(|i| width(h, i)).max().unwrap();
            while node > 1 {
                node /= 2;
                self.maximum[node] = self.maximum[node * 2].max(self.maximum[node * 2 + 1]);
            }
            self.complete = end;
        }
    }
    fn limit(&self, h: &History, rows: usize) -> usize {
        let n = self.complete * STEP;
        let mut end = h.lines.len();
        let mut need = rows;
        while end > n && need > 0 {
            end -= 1;
            if !h.extents[end].wrapped() {
                need -= 1;
            }
        }
        if need > 0 {
            let total = self.sum(self.complete);
            if total < need {
                return 0;
            }
            let mut rank = total - need;
            let mut b = 0;
            let mut step = N;
            while step > 0 {
                let next = b + step;
                if next <= self.complete && self.ends[next] as usize <= rank {
                    rank -= self.ends[next] as usize;
                    b = next;
                }
                step /= 2;
            }
            end = b * STEP;
            while end < n {
                if !h.extents[end].wrapped() {
                    if rank == 0 {
                        break;
                    }
                    rank -= 1;
                }
                end += 1;
            }
        }
        while end > 0 && h.extents[end - 1].wrapped() {
            end -= 1;
        }
        end
    }
    fn first(&self, h: &History, cols: usize, limit: usize) -> usize {
        let mut end = limit / STEP;
        // Leftmost failing leaf. Out-of-prefix nodes can only route
        // the search into the final partial block, which is scanned.
        if self.maximum[1] as usize > cols {
            let mut i = 1;
            while i < N {
                i = i * 2 + usize::from(self.maximum[2 * i] as usize <= cols);
            }
            end = end.min(i - N);
        }
        let start = end * STEP;
        (start..limit)
            .find(|&i| width(h, i) as usize > cols)
            .unwrap_or(limit)
    }
}
impl History {
    pub(super) fn bounds(
        &mut self,
        rows: usize,
        cols: usize,
        same: bool,
    ) -> Option<(usize, usize)> {
        if self.lines.len() < 512 {
            return None;
        }
        let mut g = self
            .geometry
            .take()
            .unwrap_or_else(|| Box::new(Geometry::new()));
        g.extend(self);
        let end = g.limit(self, rows);
        let keep = if same { end } else { g.first(self, cols, end) };
        self.geometry = Some(g);
        Some((keep, end))
    }
}
#[test]
fn index_matches_scan() {
    let mut h = History::default();
    for i in 0..8192 {
        let mut e = crate::Extent(50);
        if i % 19 == 8 {
            e.0 |= crate::Extent::WRAP;
        }
        h.push(Line::Ascii(vec![32; 50].into()), e);
    }
    for n in [8192, 8191, 6017, 573] {
        h.lines.truncate(n);
        h.extents.truncate(n);
        if let Some(g) = &mut h.geometry {
            g.truncate(n)
        }
        for rows in [1, 20, 64, 511, 5489, 8190, 8192] {
            let mut limit = n;
            let mut left = rows;
            while limit > 0 && (left > 0 || h.extents[limit - 1].wrapped()) {
                limit -= 1;
                if !h.extents[limit].wrapped() {
                    left -= 1
                }
            }
            assert_eq!(h.bounds(rows, 50, true), Some((limit, limit)));
            for w in [30, 50, 70] {
                let expected = (0..limit)
                    .find(|&i| width(&h, i) as usize > w)
                    .unwrap_or(limit);
                assert_eq!(h.bounds(rows, w, false), Some((expected, limit)));
            }
        }
    }
}
