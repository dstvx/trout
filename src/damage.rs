//! Half-open surface coordinates. Keep two disjoint scissors without allocating.
//! The common cursor move has exactly two endpoints.
use trout::{CursorShape, Screen};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub right: usize,
    pub bottom: usize,
}
impl Rect {
    pub fn surface((w, h): (u32, u32)) -> Self {
        Self {
            right: w as usize,
            bottom: h as usize,
            ..Self::default()
        }
    }
    pub fn width(self) -> usize {
        self.right - self.x
    }
    pub fn height(self) -> usize {
        self.bottom - self.y
    }
    fn area(self) -> usize {
        self.width() * self.height()
    }
    pub fn join(self, b: Self) -> Self {
        Self {
            x: self.x.min(b.x),
            y: self.y.min(b.y),
            right: self.right.max(b.right),
            bottom: self.bottom.max(b.bottom),
        }
    }
    fn overlaps(self, b: Self) -> bool {
        self.x < b.right && b.x < self.right && self.y < b.bottom && b.y < self.bottom
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Plan {
    boxes: [Rect; 2],
    count: usize,
}
impl Plan {
    pub fn rects(&self) -> &[Rect] {
        &self.boxes[..self.count]
    }
    pub fn one(r: Rect) -> Self {
        Self {
            boxes: [r, r],
            count: 1,
        }
    }
    // Render.Damage: compare a single envelope with non-overlapping splits.
    // Preserve exact distant cursor endpoints. For three boxes, try each
    // pairing. A join that intersects the spare box would overblend.
    pub fn add(&mut self, r: Rect) {
        if self.count == 0 {
            *self = Self::one(r);
            return;
        }
        let [a, b] = self.boxes;
        let ar = a.join(r);
        if self.count == 1 {
            if a.overlaps(r) || ar.area() <= a.area() + r.area() {
                *self = Self::one(ar);
            } else {
                self.boxes[1] = r;
                self.count = 2;
            }
            return;
        }
        let whole = ar.join(b);
        let mut best = whole.area();
        *self = Self::one(whole);
        for (u, v) in [(ar, b), (b.join(r), a), (a.join(b), r)] {
            let area = u.area() + v.area();
            if !u.overlaps(v) && area < best {
                best = area;
                *self = Self {
                    boxes: [u, v],
                    count: 2,
                };
            }
        }
    }
}

#[derive(Default)]
pub struct Tracker {
    #[cfg(feature = "scrollbar-plane")]
    pub detached: bool,
    #[cfg(feature = "history")]
    pub thumb: Option<(Rect, u8)>,
    pub shift: usize,
    origin: usize,
    grid: (usize, usize, usize),
    cursor: Option<(Rect, u16, CursorShape)>,
}
impl Tracker {
    // Text adds changed spans separately. A positive shift requires a
    // retained-buffer blit or caller promotion to full damage.
    pub fn changes(&mut self, s: &Screen, off: bool, phase: u16, size: (u32, u32)) -> Plan {
        self.shift = 0;
        let origin = s.view_origin();
        let cursor = (s.cursor_visible() && !off && s.offset() == 0).then(|| {
            let (x, y) = s.cursor_pixels();
            let x = trout::appearance().pad + x;
            let y = trout::appearance().pad + y;
            let r = Rect {
                x,
                y: y + if s.cursor() == CursorShape::Underline {
                    trout::appearance().pitch - 2
                } else {
                    0
                },
                right: x + if s.cursor() == CursorShape::Beam {
                    2
                } else {
                    trout::appearance().width
                },
                bottom: y + trout::appearance().pitch,
            };
            (r, phase, s.cursor())
        });
        let old = std::mem::replace(&mut self.cursor, cursor);
        let grid = (s.cols, s.rows, trout::appearance().half_px);
        #[cfg(feature = "history")]
        let moved = {
            let next = crate::scrollbar::thumb(s, size).map(|r| (r, crate::scrollbar::shade(s)));
            #[cfg(feature = "scrollbar-plane")]
            let next = if self.detached { None } else { next };
            std::mem::replace(&mut self.thumb, next) != next
        };
        #[cfg(not(feature = "history"))]
        let moved = false;
        let previous = std::mem::replace(&mut self.origin, origin);
        if self.grid != grid || moved {
            self.grid = grid;
            return Plan::one(Rect::surface(size));
        }
        let mut plan = Plan::default();
        let a = trout::appearance();
        let mut old = old;
        if previous != origin {
            let d = (origin + s.rows - previous) % s.rows;
            if d > s.rows / 2
                || a.pad + s.rows * a.pitch > size.1 as usize
                || a.pad + s.cols * a.width > size.0 as usize
            {
                return Plan::one(Rect::surface(size));
            }
            self.shift = d * a.pitch;
            let cut = a.pad + self.shift;
            plan.add(Rect {
                x: a.pad,
                y: a.pad + s.rows * a.pitch - self.shift,
                right: a.pad + s.cols * a.width,
                bottom: a.pad + s.rows * a.pitch,
            });
            old = old.and_then(|(mut r, phase, shape)| {
                if r.bottom <= cut {
                    return None;
                }
                r.y = r.y.max(cut) - self.shift;
                r.bottom -= self.shift;
                Some((r, phase, shape))
            });
        }
        if old != cursor {
            for (r, _, _) in [old, cursor].into_iter().flatten() {
                // Shrunk buffers are already repainted from scratch.
                if r.right <= size.0 as usize && r.bottom <= size.1 as usize {
                    plan.add(r);
                }
            }
        }
        plan
    }
}

#[test]
fn bounded_disjoint_cover() {
    let mut p = Plan::default();
    let mut points = Vec::new();
    for i in 0..100 {
        let x = i * 37 % 101;
        let y = i * 23 % 53;
        let r = Rect {
            x,
            y,
            right: x + 3,
            bottom: y + 5,
        };
        points.push(r);
        p.add(r);
        if p.count == 2 {
            assert!(!p.boxes[0].overlaps(p.boxes[1]));
        }
        for &q in &points {
            assert!(p.rects().iter().any(|&b| b.join(q) == b));
        }
    }
}

#[test]
fn cursor_move_and_hidden_idle() {
    let mut s = Screen::new(102, 50);
    let mut tracker = Tracker::default();
    let size = (1030, 1014);
    s.cursor_shape = CursorShape::Beam;
    tracker.changes(&s, false, 1, size);
    s.dirty.fill(false);
    s.x = 101;
    s.y = 49;
    let plan = tracker.changes(&s, false, 2, size);
    assert_eq!(plan.rects().len(), 2);
    assert_eq!(plan.rects().iter().map(|r| r.area()).sum::<usize>(), 80);
    assert_eq!(tracker.changes(&s, true, 0, size).rects()[0].area(), 40);
    assert!(tracker.changes(&s, true, 0, size).rects().is_empty());
    s.origin = 1;
    assert_eq!(tracker.changes(&s, true, 0, size).rects()[0].height(), 20);
    assert_eq!(tracker.shift, 20);
}
