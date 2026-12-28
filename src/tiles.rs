//! Lazy exact mip samples for uncut power-of-two reductions. A single
//! 256x256 source region per image is hot. Each level starts sparse.
use super::Layer;
type Tile = [[u8; 4]; 256];
#[derive(Default)]
pub(super) struct Pyramid {
    region: Option<(usize, usize)>,
    #[cfg(feature = "tile-budget")]
    quota: usize,
    levels: Vec<(usize, Node)>,
    tiles: Vec<Box<Tile>>,
}
// Second radix digit is the Morton index of a 16x16 tile. Upgrade a
// four-key node to a dense array of one-byte tile indices on the fifth key.
#[derive(Default)]
struct Node {
    small: [(u8, u8); 4],
    dense: Option<Box<[u8; 256]>>,
}
impl Node {
    fn get(&self, k: u8) -> u8 {
        if let Some(d) = &self.dense {
            return d[k as usize];
        }
        self.small
            .iter()
            .find(|&&(x, v)| x == k && v != 0)
            .map_or(0, |p| p.1)
    }
    fn put(&mut self, k: u8, v: u8) {
        if let Some(p) = self.small.iter_mut().find(|p| p.1 == 0) {
            *p = (k, v);
            return;
        }
        let d = self.dense.get_or_insert_with(|| {
            let mut d = Box::new([0; 256]);
            for (x, j) in self.small {
                d[x as usize] = j;
            }
            d
        });
        d[k as usize] = v;
    }
}
fn spread(x: usize) -> u8 {
    let a = x as u8 & 15;
    let b = (a | a << 2) & 0x33;
    (b | b << 1) & 0x55
}
impl Pyramid {
    #[cfg(feature = "tile-budget")]
    pub(super) fn limit(&mut self, q: usize) {
        if self.tiles.len() > q {
            self.tiles.clear();
            self.levels.clear()
        }
        self.quota = q;
    }
    fn tile(&mut self, im: &Layer<'_>, factor: usize, x: usize, y: usize) -> &Tile {
        let region = (x / 256, y / 256);
        let key = spread(x / 16) | (spread(y / 16) << 1);
        if self.region == Some(region) {
            if let Some((_, node)) = self.levels.iter().find(|p| p.0 == factor) {
                let i = node.get(key);
                if i != 0 {
                    return &self.tiles[i as usize - 1];
                }
            }
        }
        let limit = 16;
        #[cfg(feature = "tile-budget")]
        let limit = limit.min(self.quota.max(1));
        if self.region != Some(region) || self.tiles.len() >= limit {
            self.levels.clear();
            self.tiles.clear();
            self.region = Some(region);
        }
        let mut t = Box::new([[0; 4]; 256]);
        for dy in 0..16.min(im.height - y) {
            for dx in 0..16.min(im.width - x) {
                let sy = (y + dy) * factor + factor / 2;
                let sx = (x + dx) * factor + factor / 2;
                let at = 4 * (sy * im.stride + sx);
                t[16 * dy + dx].copy_from_slice(&im.rgba[at..at + 4]);
            }
        }
        self.tiles.push(t);
        let i = self
            .levels
            .iter()
            .position(|p| p.0 == factor)
            .unwrap_or_else(|| {
                self.levels.push((factor, Node::default()));
                self.levels.len() - 1
            });
        self.levels[i].1.put(key, self.tiles.len() as u8);
        self.tiles.last().unwrap()
    }
}
impl Layer<'_> {
    pub fn sample_tiles(
        &self,
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        mut row: impl FnMut(usize, usize, &[[u8; 4]]),
    ) -> bool {
        let Some(cache) = self.cache else {
            return false;
        };
        let factor = self.source_width / self.width;
        if factor < 2
            || !factor.is_power_of_two()
            || self.width * factor != self.source_width
            || self.height * factor != self.source_height
            || x > self.width
            || y > self.height
            || w > self.width - x
            || h > self.height - y
        {
            return false;
        }
        let Ok(mut c) = cache.try_borrow_mut() else {
            return false;
        };
        let p = c.get_or_insert_with(Default::default);
        #[cfg(feature = "tile-budget")]
        {
            // Reuse is unlikely on tiny clips. Do not retain more samples
            // than the working set warrants.
            if w * h < 64 {
                return false;
            }
            let q = (w * h).div_ceil(256).clamp(1, 16);
            p.limit(q.min(self.quota));
        }
        for top in (y / 16 * 16..y + h).step_by(16) {
            for left in (x / 16 * 16..x + w).step_by(16) {
                let t = p.tile(self, factor, left, top);
                let l = x.max(left);
                for j in top.max(y)..(top + 16).min(y + h) {
                    let offset = (j - top) * 16;
                    row(
                        l - x,
                        j - y,
                        &t[offset + l - left..offset + (x + w - left).min(16)],
                    );
                }
            }
        }
        true
    }
}
#[test]
fn exact_levels() {
    let data: Vec<_> = (0..516 * 260 * 4)
        .map(|i| (i * 37 + i / 333) as u8)
        .collect();
    let cache = std::cell::RefCell::new(None);
    for f in [2, 4, 2] {
        let im = Layer {
            #[cfg(feature = "tile-budget")]
            quota: 16,
            solid: false,
            x: 0,
            y: 0,
            width: 516 / f,
            height: 260 / f,
            visible_y: 0..260 / f,
            stride: 516,
            source_width: 516,
            source_height: 260,
            rgba: &data,
            cache: Some(&cache),
        };
        let mut count = 0;
        assert!(
            im.sample_tiles(5, 7, im.width - 5, im.height - 7, |x, y, row| {
                for (i, p) in row.iter().enumerate() {
                    let pos = 4
                        * (((2 * (y + 7) + 1) * 260 / (2 * im.height)) * 516
                            + (2 * (x + i + 5) + 1) * 516 / (2 * im.width));
                    assert_eq!(p, &data[pos..pos + 4]);
                    count += 1;
                }
            })
        );
        assert_eq!(count, (im.width - 5) * (im.height - 7));
    }
}
