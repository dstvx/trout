//! Small monotone offsets for entropy pages. At most 128 rows. Pick the
//! shortest representation including any control stream in the byte count.
enum Code {
    Fixed(u32),
    Packed(u32, usize, usize, std::sync::atomic::AtomicUsize),
    Stream(usize),
    Elias(usize, usize),
    Second,
}
pub(super) struct Ends {
    code: Code,
    data: Box<[u8]>,
}
fn get(data: &[u8], start: usize, n: usize) -> usize {
    debug_assert!(n <= 32);
    let bytes = &data[start / 8..];
    let word = if let Some(a) = bytes.first_chunk::<8>() {
        u64::from_le_bytes(*a)
    } else {
        let mut a = [0; 8];
        a[..bytes.len()].copy_from_slice(bytes);
        u64::from_le_bytes(a)
    };
    ((word >> (start % 8)) & ((1u64 << n) - 1)) as usize
}
fn put(data: &mut [u8], start: usize, n: usize, x: usize) {
    for i in 0..n {
        let k = start + i;
        data[k / 8] |= (((x >> i) & 1) as u8) << (k % 8)
    }
}
impl Ends {
    pub(super) fn bytes(&self) -> usize {
        self.data.len()
    }
    pub(super) fn new(ends: Vec<u32>) -> Self {
        let n = ends.len();
        let lengths: Vec<_> = ends
            .iter()
            .enumerate()
            .map(|(i, &v)| v - if i > 0 { ends[i - 1] } else { 0 })
            .collect();
        let base = *lengths.iter().min().unwrap();
        let range = *lengths.iter().max().unwrap() - base;
        if range == 0 {
            return Self {
                code: Code::Fixed(base),
                data: Box::default(),
            };
        }
        let b = (32 - range.leading_zeros()) as usize;
        let mut best = Self {
            code: Code::Packed(base, b, 0, Default::default()),
            data: vec![0; (b * n).div_ceil(8)].into(),
        };
        for (i, &v) in lengths.iter().enumerate() {
            put(&mut best.data, i * b, b, (v - base) as usize)
        }
        let mut offer = |code, data: Vec<u8>| {
            if data.len() < best.bytes() {
                best = Self {
                    code,
                    data: data.into(),
                }
            }
        };
        // Four two-bit byte lengths per control byte.
        let c = n.div_ceil(4);
        let mut stream = vec![0; c];
        let mut second = Vec::new();
        let mut prev = 0i64;
        for (i, &v) in lengths.iter().enumerate() {
            let size = ((32 - v.leading_zeros()) as usize).div_ceil(8).max(1);
            stream[i / 4] |= ((size - 1) as u8) << (2 * (i % 4));
            stream.extend_from_slice(&v.to_le_bytes()[..size]);
            let diff = i64::from(v) - prev;
            prev = v.into();
            let mut z = ((diff << 1) ^ (diff >> 63)) as u64;
            while z >= 128 {
                second.push(z as u8 | 128);
                z >>= 7
            }
            second.push(z as u8);
        }
        offer(Code::Stream(c), stream);
        offer(Code::Second, second);
        let max = ends[n - 1] as usize;
        let k = (max / n).max(1).ilog2() as usize;
        let low = (n * k).div_ceil(8);
        let mut ef = vec![0; low + (n + (max >> k)).div_ceil(8)];
        for (i, &v) in ends.iter().enumerate() {
            put(&mut ef, i * k, k, v as usize);
            put(&mut ef[low..], i + ((v as usize) >> k), 1, 1);
        }
        offer(Code::Elias(k, low), ef);
        // Append restart sums only when the result still beats raw u32.
        if matches!(best.code, Code::Packed(..))
            && n > 16
            && best.bytes() + 4 * ((n - 1) / 16) <= 4 * n
        {
            let mut bytes = best.data.into_vec();
            best.code = Code::Packed(base, b, bytes.len(), Default::default());
            for i in (16..n).step_by(16) {
                bytes.extend_from_slice(&ends[i - 1].to_le_bytes());
            }
            best.data = bytes.into();
        }
        best
    }
    pub(super) fn range(&self, i: usize) -> std::ops::Range<usize> {
        if let Code::Packed(base, b, _, ref last) = self.code {
            // Store row number and offset together. A concurrent reader
            // can replace this hint but never split the two halves.
            use std::sync::atomic::Ordering::Relaxed;
            let prior = last.load(Relaxed);
            let start = if i == 0 {
                0
            } else if prior >> 24 == i {
                prior & 0xff_ffff
            } else {
                self.at(i - 1)
            };
            let end = start + base as usize + get(&self.data, i * b, b);
            if end <= 0xff_ffff && i < 128 {
                last.store(((i + 1) << 24) | end, Relaxed)
            }
            return start..end;
        }
        let start = if i == 0 { 0 } else { self.at(i - 1) };
        start..self.at(i)
    }
    pub(super) fn at(&self, i: usize) -> usize {
        let d = &self.data;
        match self.code {
            Code::Fixed(v) => (i + 1) * v as usize,
            Code::Packed(v, b, offset, _) => {
                let j = if offset == 0 { 0 } else { i / 16 };
                let sum = if j == 0 {
                    0
                } else {
                    u32::from_le_bytes(d[offset + 4 * j - 4..offset + 4 * j].try_into().unwrap())
                        as usize
                };
                sum + (i + 1 - 16 * j) * v as usize
                    + (16 * j..=i).map(|j| get(d, j * b, b)).sum::<usize>()
            }
            Code::Stream(mut at) => {
                let mut sum = 0;
                for j in 0..=i {
                    let n = 1 + get(d, j * 2, 2);
                    sum += get(&d[at..], 0, 8 * n);
                    at += n;
                }
                sum
            }
            Code::Second => {
                let mut iter = d.iter();
                let (mut sum, mut len) = (0, 0i64);
                for _ in 0..=i {
                    let mut z = 0i64;
                    for shift in (0..63).step_by(7) {
                        let &v = iter.next().unwrap();
                        z |= i64::from(v & 127) << shift;
                        if v < 128 {
                            break;
                        }
                    }
                    len += (z >> 1) ^ -(z & 1);
                    sum += len as usize;
                }
                sum
            }
            Code::Elias(k, low) => {
                let mut skip = i;
                for (j, &word) in d[low..].iter().enumerate() {
                    let count = word.count_ones() as usize;
                    if skip >= count {
                        skip -= count;
                        continue;
                    }
                    let mut v = word;
                    for _ in 0..skip {
                        v &= v - 1
                    }
                    return ((j * 8 + v.trailing_zeros() as usize - i) << k) | get(d, i * k, k);
                }
                unreachable!()
            }
        }
    }
}
#[test]
fn offset_domain() {
    let mut x = 31u32;
    for n in 1..=128 {
        for max in [0, 1, 7, 254, 256, 512, 2048] {
            let mut sum = 0;
            let a: Vec<_> = (0..n)
                .map(|_| {
                    x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                    sum += x % (max + 1);
                    sum
                })
                .collect();
            let code = Ends::new(a.clone());
            for (i, &v) in a.iter().enumerate() {
                assert_eq!(code.at(i), v as usize);
                assert_eq!(code.range(i).end, v as usize)
            }
            for i in (0..n).rev() {
                assert_eq!(
                    code.range(i),
                    (if i == 0 { 0 } else { a[i - 1] as usize })..a[i] as usize
                )
            }
            assert!(code.bytes() <= 4 * n);
        }
    }
}
