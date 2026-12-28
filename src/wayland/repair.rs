//! Repair a released age-one buffer from the current frame. Never write
//! into a buffer the compositor owns. The two mappings are distinct.
use super::{Plan, Rect};

pub(super) fn copy(dst: &mut [u32], src: &[u32], stride: usize, plan: &Plan) {
    for &r in plan.rects() {
        region(dst, src, stride, r)
    }
}
fn region(dst: &mut [u32], src: &[u32], stride: usize, r: Rect) {
    if r.height() == 0 || r.width() == 0 {
        return;
    }
    // An uncut band can use a single contiguous copy. Otherwise bisect
    // rows recursively to visit nearby lines before the next subproblem.
    if r.x == 0 && r.right == stride {
        let range = r.y * stride..r.bottom * stride;
        span(&mut dst[range.clone()], &src[range]);
    } else if r.height() > 8 {
        let m = r.y + r.height() / 2;
        region(dst, src, stride, Rect { bottom: m, ..r });
        region(dst, src, stride, Rect { y: m, ..r });
    } else {
        for y in r.y..r.bottom {
            let range = y * stride + r.x..y * stride + r.right;
            dst[range.clone()].copy_from_slice(&src[range])
        }
    }
}
fn span(dst: &mut [u32], src: &[u32]) {
    #[cfg(all(feature = "stream-copy", target_arch = "x86_64"))]
    if dst.len() >= 65536 && (dst.as_ptr() as usize).is_multiple_of(16) {
        use std::arch::x86_64::*;
        let (groups, tail) = dst.as_chunks_mut::<4>();
        let (input, rest) = src.as_chunks::<4>();
        // Every target is aligned, the slices have the same length and
        // ownership is exclusive until the final fence.
        unsafe {
            for (x, y) in groups.iter_mut().zip(input) {
                _mm_stream_si128(x.as_mut_ptr().cast(), _mm_loadu_si128(y.as_ptr().cast()));
            }
            _mm_sfence();
        }
        tail.copy_from_slice(rest);
        return;
    }
    dst.copy_from_slice(src)
}

#[test]
fn exact_repair() {
    let n = 513 * 259;
    let src: Vec<_> = (1..=n as u32).collect();
    for r in [
        Rect {
            x: 17,
            y: 9,
            right: 512,
            bottom: 230,
        },
        Rect::surface((513, 259)),
    ] {
        let mut dst = vec![0; n];
        copy(&mut dst, &src, 513, &Plan::one(r));
        for i in 0..n {
            let inside =
                (r.x..r.right).contains(&(i % 513)) && (r.y..r.bottom).contains(&(i / 513));
            assert_eq!(dst[i], if inside { src[i] } else { 0 });
        }
    }
}
