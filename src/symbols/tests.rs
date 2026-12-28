use super::*;

fn mask(c: char, w: usize, h: usize, ink: usize) -> Vec<u8> {
    let mut bytes = vec![0; w * h];
    draw(c, &mut bytes, w, h, ink);
    bytes
}

#[test]
fn all_masks_fit_and_have_ink() {
    let mut count = 0;
    for c in (0..=0x1fbff)
        .filter_map(char::from_u32)
        .filter(|&c| supports(c))
    {
        count += 1;
        for (w, h, ink) in [
            (4, 8, 8),
            (10, 25, 20),
            (11, 26, 21),
            (20, 40, 40),
            (45, 180, 90),
        ] {
            let m = mask(c, w, h, ink);
            assert_eq!(
                m.iter().any(|&a| a != 0),
                c != '\u{2800}',
                "U+{:04X} {w}x{h}",
                c as u32
            );
        }
    }
    assert_eq!(count, 898);
}

#[test]
fn endpoints_match_at_every_zoom() {
    for half in 12..=144 {
        let w = (half * 10 + 16) / 32;
        let ink = (half * 20 + 16) / 32;
        let h = ink + (half * 5 + 16) / 32;
        let refs = [' ', '─', '━', '═', '│', '┃', '║'].map(|c| {
            if c == ' ' {
                vec![0; w * h]
            } else {
                mask(c, w, h, ink)
            }
        });
        for (code, &arms) in ARMS.iter().enumerate() {
            if matches!(code,4..=11|76..=79|0x71..=0x73) {
                continue;
            }
            let c = char::from_u32(0x2500 + code as u32).unwrap();
            let m = mask(c, w, h, ink);
            for side in 0..4 {
                let kind = usize::from(arms >> (2 * side) & 3);
                let reference = &refs[if kind == 0 || side < 2 {
                    kind
                } else {
                    kind + 3
                }];
                for i in 0..if side < 2 { h } else { w } {
                    let j = [i * w, i * w + w - 1, i, (h - 1) * w + i][side];
                    assert_eq!(m[j], reference[j], "{c} side {side} pixel {i} {w}x{h}");
                }
            }
        }
    }
}

#[test]
fn braille_bits_and_partition_complements() {
    for bits in 0..=255u32 {
        let m = mask(char::from_u32(0x2800 + bits).unwrap(), 10, 24, 20);
        for (i, b) in [1, 8, 2, 16, 4, 32, 64, 128].into_iter().enumerate() {
            assert_eq!(
                m[(i / 2 * 6 + 2) * 10 + 5 * (i % 2) + 2] == 255,
                bits & b != 0
            );
        }
    }
    for (l, r) in [('▀', '▄'), ('▌', '▐'), ('▚', '▞'), ('▛', '▗')] {
        let a = mask(l, 11, 25, 20);
        let b = mask(r, 11, 25, 20);
        assert!(a.iter().zip(b).all(|(&a, b)| a ^ b == 255));
    }
}

#[test]
fn edges_and_centres() {
    let heavy = mask('━', 10, 25, 20);
    for (i, &a) in heavy.iter().enumerate() {
        assert_eq!(a, if (110..140).contains(&i) { 255 } else { 0 });
    }
    for c in ['╪', '╫'] {
        assert_eq!(mask(c, 10, 25, 20)[125], 255);
    }
    let double = mask('╬', 10, 25, 20);
    assert_eq!(double[125], 0);
    assert_eq!(double[103], 255);
    assert_eq!(double[147], 255);
    assert!(mask('╱', 10, 25, 20).iter().any(|a| (1..255).contains(a)));
}

#[test]
fn fractional_blocks_partition_odd_and_even_cells() {
    for half in 12..=144 {
        let w = (half * 10 + 16) / 32;
        let ink = (half * 20 + 16) / 32;
        let h = ink + (half * 5 + 16) / 32;
        for (a, b) in [('▀', '▄'), ('▌', '▐'), ('▁', '▀')] {
            let first = mask(a, w, h, ink);
            let second = mask(b, w, h, ink);
            if a == '▁' {
                let sum: usize = first.iter().map(|&v| v as usize).sum();
                assert!((8 * sum).abs_diff(w * h * 255) <= 4 * w)
            } else {
                assert!(
                    first
                        .iter()
                        .zip(second)
                        .all(|(&x, y)| u16::from(x) + u16::from(y) == 255)
                )
            }
        }
    }
}
