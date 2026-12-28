//! Four optional, exactly tagged gamma tables. Metadata is separate so
//! probing never loads the color slab. Admit only after repeated spans.
use std::cell::RefCell;
#[repr(align(4096))]
struct Slab([[u32; 256]; 4]);
#[derive(Default)]
struct Cache {
    keys: [Option<(u32, u32)>; 4],
    table: Option<Box<Slab>>,
    candidate: Option<(u32, u32)>,
    seen: u8,
    #[cfg(not(feature = "segmented-cache"))]
    hand: usize,
    #[cfg(not(feature = "segmented-cache"))]
    used: [bool; 4],
    #[cfg(feature = "segmented-cache")]
    order: Option<[usize; 4]>,
}
impl Cache {
    #[cfg(not(feature = "segmented-cache"))]
    fn slot(&mut self, hit: Option<usize>) -> usize {
        if let Some(i) = hit {
            self.used[i] = true;
            return i;
        }
        // Clearing all four reference bits guarantees a victim on probe five.
        loop {
            let i = self.hand;
            self.hand = (i + 1) % 4;
            if !std::mem::take(&mut self.used[i]) {
                return i;
            }
        }
    }
    #[cfg(feature = "segmented-cache")]
    fn slot(&mut self, hit: Option<usize>) -> usize {
        // Indices in MRU order, protected then probationary. Move
        // indices instead of copying 1 KiB tables on promotion.
        let q = self.order.get_or_insert([0, 1, 2, 3]);
        match hit {
            None => {
                q.swap(2, 3);
                q[2]
            }
            Some(i) => {
                let pos = q.iter().position(|&x| x == i).unwrap();
                if pos >= 2 {
                    q.swap(2, pos);
                    q.swap(1, 2);
                }
                if pos != 0 {
                    q.swap(0, 1);
                }
                i
            }
        }
    }
    fn get(&mut self, key: (u32, u32)) -> Option<&[u32; 256]> {
        let hit = self.keys.iter().position(|k| *k == Some(key));
        if hit.is_none() {
            if self.candidate != Some(key) {
                self.candidate = Some(key);
                self.seen = 0;
            }
            self.seen += 1;
            if self.seen < 64 {
                return None;
            }
            self.candidate = None;
        }
        let i = self.slot(hit);
        let slab = self
            .table
            .get_or_insert_with(|| Box::new(Slab([[0; 256]; 4])));
        if hit.is_none() {
            for (a, p) in slab.0[i].iter_mut().enumerate() {
                *p = super::ink(key.0, key.1, a as u32);
            }
            self.keys[i] = Some(key);
        }
        Some(&slab.0[i])
    }
}
thread_local! {static CACHE:RefCell<Cache>=RefCell::default();}
pub(super) fn apply(span: &mut [u32], fg: u32, bg: u32, mask: &[u8]) -> bool {
    CACHE.with_borrow_mut(|c| {
        let Some(t) = c.get((fg, bg)) else {
            return false;
        };
        for (pixel, &a) in span.iter_mut().zip(mask) {
            *pixel = t[a as usize]
        }
        true
    })
}
#[test]
fn churn() {
    assert_eq!(size_of::<Slab>(), 4096);
    let mut c = Cache::default();
    for i in (0..40).chain((0..40).rev()) {
        let key = (0xff0011 * i, 0x00ccff);
        for _ in 0..64 {
            c.get(key);
        }
        let t = c.get(key).unwrap();
        for (a, p) in t.iter().enumerate() {
            assert_eq!(*p, super::ink(key.0, key.1, a as u32));
        }
        if i % 2 == 0 {
            c.get((0, 0x00ccff));
        }
    }
}
