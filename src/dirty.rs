//! Physical row set. The unused high bits of the final word stay clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dirty {
    words: Box<[u64]>,
    rows: usize,
}
impl Dirty {
    pub(crate) fn new(rows: usize) -> Self {
        let mut set = Self {
            words: vec![0; rows.div_ceil(64)].into_boxed_slice(),
            rows,
        };
        set.fill(true);
        set
    }
    #[inline]
    pub fn mark(&mut self, p: usize) {
        assert!(p < self.rows);
        self.words[p / 64] |= 1 << (p % 64);
    }
    pub fn fill(&mut self, value: bool) {
        self.words.fill(if value { u64::MAX } else { 0 });
        if !self.rows.is_multiple_of(64) {
            *self.words.last_mut().unwrap() &= (1 << (self.rows % 64)) - 1;
        }
    }
    pub fn contains(&self, value: &bool) -> bool {
        if *value {
            self.words.iter().any(|&w| w != 0)
        } else {
            self.words
                .iter()
                .map(|w| w.count_ones() as usize)
                .sum::<usize>()
                < self.rows
        }
    }
    pub fn pop(&mut self, word: &mut usize) -> Option<usize> {
        while let Some(w) = self.words.get_mut(*word) {
            if *w != 0 {
                let i = w.trailing_zeros() as usize;
                *w &= *w - 1;
                return Some(*word * 64 + i);
            }
            *word += 1;
        }
        None
    }
    pub fn iter(&self) -> impl Iterator<Item = &bool> {
        (0..self.rows).map(|i| &self[i])
    }
}
impl std::ops::Index<usize> for Dirty {
    type Output = bool;
    fn index(&self, p: usize) -> &bool {
        assert!(p < self.rows);
        if self.words[p / 64] & (1 << (p % 64)) != 0 {
            &true
        } else {
            &false
        }
    }
}
#[test]
fn boundaries() {
    for n in 0..260 {
        let mut d = Dirty::new(n);
        for step in [1, 2, 63, 64, 65] {
            let mut i = 0;
            for p in (0..n).step_by(step) {
                d.mark(p)
            }
            for p in (0..n).step_by(step) {
                assert_eq!(d.pop(&mut i), Some(p))
            }
            assert_eq!(d.pop(&mut i), None);
        }
    }
}
impl<const N: usize> PartialEq<[bool; N]> for Dirty {
    fn eq(&self, other: &[bool; N]) -> bool {
        self.iter().eq(other)
    }
}
