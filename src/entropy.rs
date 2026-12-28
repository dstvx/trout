//! Independent row streams. Use only on immutable pages which fail the
//! column-delta test. Shared coding tables are charged to the page.
#[path = "ends.rs"]
mod ends;
use std::{cmp::Reverse, collections::BinaryHeap};

enum Model {
    Tree(Box<[[u16; 2]]>),
    Ans(Box<[[u8; 3]; 256]>),
}
pub(super) struct Packed {
    model: Model,
    data: Box<[u8]>,
    ends: ends::Ends,
}
impl Packed {
    pub(super) fn choose(bytes: &[u8], width: usize, header: usize) -> Option<Box<Self>> {
        let mut counts = [0u32; 256];
        for &x in bytes {
            counts[x as usize] += 1;
        }
        let score = |p: &Self| {
            let table = match &p.model {
                Model::Tree(t) => size_of_val(&**t),
                Model::Ans(_) => 768,
            };
            header + size_of::<Self>() + p.ends.bytes() + table + p.data.len()
        };
        let mut best = Self::huffman(bytes, width, &counts)?;
        if let Some(candidate) = Self::ans(bytes, width, &counts)
            && score(&candidate) < score(&best)
        {
            best = candidate
        }
        (4 * score(&best) <= 3 * bytes.len()).then(|| Box::new(best))
    }
    fn huffman(bytes: &[u8], width: usize, counts: &[u32; 256]) -> Option<Self> {
        let mut queue = BinaryHeap::new();
        for (i, &n) in counts.iter().enumerate() {
            if n > 0 {
                queue.push(Reverse((n, i as u16)));
            }
        }
        if queue.len() < 2 {
            return None;
        }
        let mut tree = Vec::new();
        while queue.len() > 1 {
            let Reverse((a, l)) = queue.pop()?;
            let Reverse((b, r)) = queue.pop()?;
            queue.push(Reverse((a + b, 256 + tree.len() as u16)));
            tree.push([l, r]);
        }
        let mut codes = [(0u32, 0u32); 256];
        let mut stack = vec![(queue.pop()?.0.1, 0u32, 0u32)];
        while let Some((node, code, len)) = stack.pop() {
            if node < 256 {
                codes[node as usize] = (code, len);
                continue;
            }
            if len >= 32 {
                return None;
            }
            let [l, r] = tree[(node - 256) as usize];
            stack.push((l, code, len + 1));
            stack.push((r, code | (1 << len), len + 1));
        }
        let mut data = Vec::new();
        let mut ends = Vec::new();
        for row in bytes.chunks_exact(width) {
            let (mut acc, mut n) = (0u64, 0);
            for &x in row {
                let (code, len) = codes[x as usize];
                acc |= u64::from(code) << n;
                n += len;
                while n >= 8 {
                    data.push(acc as u8);
                    acc >>= 8;
                    n -= 8;
                }
            }
            if n != 0 {
                data.push(acc as u8)
            }
            ends.push(data.len() as u32);
        }
        Some(Self {
            model: Model::Tree(tree.into_boxed_slice()),
            data: data.into_boxed_slice(),
            ends: ends::Ends::new(ends),
        })
    }
    fn ans(bytes: &[u8], width: usize, counts: &[u32; 256]) -> Option<Self> {
        let alphabet = counts.iter().filter(|&&n| n > 0).count();
        if alphabet < 2 {
            return None;
        }
        let mut freq = [0usize; 256];
        let mut left = 256;
        for (i, &n) in counts.iter().enumerate() {
            if n != 0 {
                freq[i] = 1 + (256 - alphabet) * n as usize / bytes.len();
                left -= freq[i];
            }
        }
        // Largest remainders first. All symbols keep at least one slot.
        let mut order: Vec<_> = (0..256).filter(|&i| counts[i] > 0).collect();
        order.sort_unstable_by_key(|&i| {
            Reverse(((256 - alphabet) * counts[i] as usize) % bytes.len())
        });
        for &i in order.iter().take(left) {
            freq[i] += 1;
        }
        let mut decode = Box::new([[0; 3]; 256]);
        let mut base = [0usize; 256];
        let mut at = 0;
        for (i, &f) in freq.iter().enumerate() {
            base[i] = at;
            decode[at..at + f].fill([i as u8, at as u8, f as u8]);
            at += f;
        }
        debug_assert_eq!(at, 256);
        let mut data = Vec::new();
        let mut ends = Vec::new();
        for row in bytes.chunks_exact(width) {
            let mut x = 65536usize;
            for &b in row.iter().rev() {
                let f = freq[b as usize];
                if x >= f * 65536 {
                    data.push(x as u8);
                    x >>= 8;
                }
                x = (x / f) * 256 + base[b as usize] + x % f;
            }
            data.extend_from_slice(&(x as u32).to_le_bytes());
            ends.push(data.len() as u32);
        }
        Some(Self {
            model: Model::Ans(decode),
            data: data.into_boxed_slice(),
            ends: ends::Ends::new(ends),
        })
    }
    pub(super) fn read(&self, i: usize, out: &mut [u8]) {
        let row = &self.data[self.ends.range(i)];
        match &self.model {
            Model::Tree(tree) => {
                let mut bit = 0;
                for p in out {
                    let mut node = 255 + tree.len();
                    while node >= 256 {
                        let side = (row[bit / 8] >> (bit % 8)) & 1;
                        node = tree[node - 256][side as usize] as usize;
                        bit += 1;
                    }
                    *p = node as u8;
                }
            }
            Model::Ans(lut) => {
                let (mut bytes, tail) = row.split_last_chunk::<4>().unwrap();
                let mut x = u32::from_le_bytes(*tail) as usize;
                for p in out {
                    let [v, start, f] = lut[x % 256];
                    *p = v;
                    x = (x / 256) * f as usize + (x % 256 - start as usize);
                    if x < 65536 {
                        let (&b, rest) = bytes.split_last().unwrap();
                        bytes = rest;
                        x = x * 256 + b as usize;
                    }
                }
                debug_assert!(bytes.is_empty() && x == 65536);
            }
        }
    }
}
#[test]
fn entropy_roundtrip() {
    for alphabet in [2, 3, 10, 37, 128, 255, 256] {
        let mut seed = 93u32;
        let mut counts = [0; 256];
        let bytes: Vec<_> = (0..128 * 512)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = (seed >> 8) % alphabet;
                counts[v as usize] += 1;
                v as u8
            })
            .collect();
        for make in [Packed::ans, Packed::huffman] {
            let p = make(&bytes, 512, &counts).unwrap();
            for i in (0..128).rev() {
                let mut out = [0; 512];
                p.read(i, &mut out);
                assert_eq!(&out[..], &bytes[i * 512..(i + 1) * 512]);
            }
        }
    }
}
