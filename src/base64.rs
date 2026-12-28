// 0xff marks padding and invalid bytes, both handled by the scalar tail.
const SEXTET: [u8; 256] = {
    let mut table = [255; 256];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut i = 0;
    while i < 64 {
        table[alphabet[i] as usize] = i as u8;
        i += 1;
    }
    table
};

pub(crate) fn decode(
    payload: &[u8],
    out: &mut Vec<u8>,
    limit: usize,
    chunk: usize,
) -> Result<(), &'static str> {
    if payload.len() > chunk || payload.len() % 4 == 1 {
        return Err("EINVAL:chunk");
    }
    // Each complete quartet resets the bit accumulator. Grow geometrically,
    // capped by the validated upload limit, without trusting a declared length
    // enough to reserve the entire frame on receipt of a tiny first packet.
    let room = limit.saturating_sub(out.len());
    let wanted = out.len() + room.min(payload.len() * 3 / 4);
    if wanted > out.capacity() {
        let cap = wanted.max(out.capacity().saturating_mul(2).min(limit));
        out.reserve_exact(cap - out.len());
    }
    let mut rest = payload;
    #[cfg(all(feature = "images", target_arch = "x86_64"))]
    if payload.len() >= 64 && std::is_x86_feature_detected!("ssse3") {
        // SAFETY: CPU support is checked above.
        let used = unsafe { decode_blocks::<false>(payload, out, room) };
        rest = &payload[used..];
    }
    while let Some((&[a, b, c, d], tail)) = rest.split_first_chunk::<4>() {
        let [a, b, c, d] = [a, b, c, d].map(|v| SEXTET[v as usize]);
        if a | b | c | d >= 64 || limit.saturating_sub(out.len()) < 3 {
            break;
        }
        out.extend_from_slice(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d]);
        rest = tail;
    }
    if rest.is_empty() {
        return Ok(());
    }
    scalar(rest, out, limit)
}

#[cold]
fn scalar(payload: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), &'static str> {
    let mut bits = 0u32;
    let mut n = 0;
    let mut pad = 0;
    for &b in payload {
        if b == b'=' {
            pad += 1;
            continue;
        }
        if pad != 0 {
            return Err("EINVAL:padding");
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("EINVAL:base64"),
        };
        bits = (bits << 6) | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            if out.len() >= limit {
                return Err("ENOSPC:upload");
            }
            out.push((bits >> n) as u8)
        }
    }
    if pad > 2
        || (pad > 0 && (!payload.len().is_multiple_of(4) || n != 2 * pad))
        || (bits & ((1 << n) - 1)) != 0
    {
        return Err("EINVAL:padding");
    }
    Ok(())
}

#[test]
fn quartet_and_scalar_agree() {
    for len in [4, 6, 7, 8, 12] {
        for pos in 0..len {
            for b in 0..=255 {
                let mut input = b"QWJjZGVmZ2hp".to_vec();
                input.truncate(len);
                input[pos] = b;
                for cap in [2, 4, 7, 11] {
                    let mut a = vec![0];
                    let mut b = a.clone();
                    assert_eq!(
                        decode(&input, &mut a, cap, 4096),
                        scalar(&input, &mut b, cap)
                    );
                    assert_eq!(a, b);
                }
            }
        }
    }
}

// Validate all characters before committing a group. Invalid or padded
// groups restart in the ordinary decoder with the original input and limit.
#[cfg(all(feature = "images", target_arch = "x86_64"))]
#[target_feature(enable = "ssse3")]
unsafe fn decode_blocks<const RGB: bool>(input: &[u8], out: &mut Vec<u8>, room: usize) -> usize {
    use std::arch::x86_64::*;
    // A valid character has intersecting masks for its two nibbles.
    // Bits select + or /, digit, A..O or a..o, P..Z or p..z.
    let hi = _mm_setr_epi8(0, 0, 1, 2, 4, 8, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0);
    let lo = _mm_setr_epi8(10, 14, 14, 14, 14, 14, 14, 14, 14, 14, 12, 5, 4, 4, 4, 5);
    let delta = _mm_setr_epi8(0, 0, 19, 4, -65, -65, -71, -71, 0, 0, 0, 0, 0, 0, 0, 0);
    let pack = if RGB {
        _mm_setr_epi8(2, 1, 0, -1, 6, 5, 4, -1, 10, 9, 8, -1, 14, 13, 12, -1)
    } else {
        _mm_setr_epi8(2, 1, 0, 6, 5, 4, 10, 9, 8, 14, 13, 12, -1, -1, -1, -1)
    };
    let mut done = 0;
    for block in input.chunks_exact(16).take(room / 12) {
        // SAFETY: chunks_exact provides 16 readable bytes, without alignment.
        let x = unsafe { _mm_loadu_si128(block.as_ptr().cast()) };
        let high = _mm_and_si128(_mm_srli_epi16::<4>(x), _mm_set1_epi8(15));
        let valid = _mm_and_si128(_mm_shuffle_epi8(hi, high), _mm_shuffle_epi8(lo, x));
        if _mm_movemask_epi8(_mm_cmpeq_epi8(valid, _mm_setzero_si128())) != 0 {
            break;
        }
        let slash = _mm_cmpeq_epi8(x, _mm_set1_epi8(47));
        let offset = _mm_add_epi8(
            _mm_shuffle_epi8(delta, high),
            _mm_and_si128(slash, _mm_set1_epi8(-3)),
        );
        let pairs = _mm_maddubs_epi16(_mm_add_epi8(x, offset), _mm_set1_epi16(0x0140));
        let words = _mm_madd_epi16(pairs, _mm_set1_epi32(0x00011000));
        let mut bytes = [0u8; 16];
        // SAFETY: the local destination holds the entire vector.
        let packed = _mm_shuffle_epi8(words, pack);
        let packed = if RGB {
            _mm_or_si128(packed, _mm_set1_epi32(-16777216))
        } else {
            packed
        };
        unsafe { _mm_storeu_si128(bytes.as_mut_ptr().cast(), packed) };
        out.extend_from_slice(&bytes[..if RGB { 16 } else { 12 }]);
        done += 16;
    }
    done
}

#[cfg(all(test, feature = "images", target_arch = "x86_64"))]
#[test]
fn simd_matches_scalar_at_every_lane() {
    for i in 0..64 {
        for b in 0..=255 {
            let mut input = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            input[i] = b;
            for limit in [36, 48, 49] {
                let (mut a, mut b) = (vec![42], vec![42]);
                assert_eq!(
                    decode(&input, &mut a, limit, 4096),
                    scalar(&input, &mut b, limit)
                );
                assert_eq!(a, b);
            }
        }
    }
}

#[cfg(feature = "images")]
pub(crate) fn rgb(payload: &[u8], out: &mut Vec<u8>, limit: usize) -> Result<(), &'static str> {
    let wanted = out.len() + payload.len();
    if wanted > limit || payload.len() > 4096 || payload.len() % 4 != 0 {
        return Err("EINVAL:chunk");
    }
    if wanted > out.capacity() {
        out.reserve_exact(wanted.max((out.capacity() * 2).min(limit)) - out.len())
    }
    let mut rest = payload;
    #[cfg(target_arch = "x86_64")]
    if payload.len() >= 64 && std::is_x86_feature_detected!("ssse3") {
        // SAFETY: CPU support checked, each quartet writes exactly four bytes.
        let used = unsafe { decode_blocks::<true>(payload, out, payload.len()) };
        rest = &payload[used..];
    }
    for group in rest.chunks_exact(4) {
        let [a, b, c, d] = <[u8; 4]>::try_from(group)
            .unwrap()
            .map(|v| SEXTET[v as usize]);
        if a | b | c | d >= 64 {
            return Err("EINVAL:base64");
        }
        out.extend_from_slice(&[(a << 2) | (b >> 4), (b << 4) | (c >> 2), (c << 6) | d, 255])
    }
    Ok(())
}
