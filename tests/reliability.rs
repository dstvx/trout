use trout::{Parser, Screen};

#[test]
fn vt_query_vectors_across_every_boundary() {
    for (input, reply) in [
        ("\x1b[?2004h\x1b[?2004$p", "\x1b[?2004;1$y"),
        ("\x1b[?2004l\x1b[?2004$p", "\x1b[?2004;2$y"),
        ("\x1b[?2004p", ""),
        ("\x1b[?9999$p", "\x1b[?9999;0$y"),
        ("\x1b[5n", "\x1b[0n"),
        ("\x1b[3;5H\x1b[6n", "\x1b[3;5R"),
        ("\x1b[2;4H\x1b7\x1b[H\x1b8\x1b[6n", "\x1b[2;4R"),
        ("\x1b[4;6H\x1b[?1049h\x1b[?1049l\x1b[6n", "\x1b[4;6R"),
        ("abc界e\u{301}\x1b[6n", "\x1b[1;7R"),
        ("\x1b[?1004h\x1b[?1004$p", "\x1b[?1004;1$y"),
    ] {
        for cut in 0..=input.len() {
            let mut s = Screen::new(20, 8);
            let mut p = Parser::new();
            let (a, b) = input.as_bytes().split_at(cut);
            p.advance(&mut s, a);
            p.advance(&mut s, b);
            assert_eq!(s.replies, reply.as_bytes(), "{input:?} split {cut}");
        }
    }
}

#[cfg(feature = "history")]
#[test]
fn seeded_reflow_preserves_text() {
    let mut seed = 0x56c5_a1b2u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for case in 0..64 {
        let mut s = Screen::new(80, 10);
        let mut p = Parser::new();
        let mut original = String::new();
        for _ in 0..120 {
            original.push(if random() % 5 == 0 {
                '界'
            } else {
                char::from(b'a' + (random() % 26) as u8)
            });
        }
        p.advance(&mut s, original.as_bytes());
        for step in 0..32 {
            let (w, h) = (2 + random() % 95, 2 + random() % 18);
            s.resize(w, h);
            s.browse(isize::MAX);
            let mut got = String::new();
            loop {
                let rows = if s.offset() == 0 {
                    h
                } else {
                    s.offset().min(h)
                };
                for y in 0..rows {
                    got.extend(
                        s.view_row(y)
                            .iter()
                            .map(|c| c.ch)
                            .filter(|&c| c != ' ' && c != '\0'),
                    );
                }
                if s.offset() == 0 {
                    break;
                }
                s.browse(-(rows as isize));
            }
            assert_eq!(got, original, "case {case} step {step} at {w}x{h}");
        }
    }
}

fn equivalent(a: &Screen, b: &Screen) {
    assert_eq!(
        (a.x, a.y, a.cols, a.rows, a.history_len()),
        (b.x, b.y, b.cols, b.rows, b.history_len())
    );
    assert_eq!(a.replies, b.replies);
    for y in 0..a.rows {
        assert_eq!(a.row(y), b.row(y), "row {y}");
        for (left, right) in a.row(y).iter().zip(b.row(y)) {
            assert_eq!(a.suffix(left.mark), b.suffix(right.mark));
        }
    }
}

#[test]
fn streaming_and_resize_property() {
    let seed = std::env::var("TROUT_TEST_SEED").map_or(428119u64, |s| s.parse().unwrap());
    let cases = std::env::var("TROUT_TEST_CASES").map_or(32usize, |s| s.parse().unwrap());
    assert!(seed != 0 && cases > 0);
    let mut state = seed;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as usize
    };
    let atoms = [
        "hello",
        "界日本語",
        "π🚀",
        "cafe\u{301}",
        "0123456789",
        "\r\n",
        "\t",
        "\x1b[H",
        "\x1b[6n",
        "\x1b[1;32m",
        "\x1b[0m",
        "\x1b[2K",
        "\x1b[1P",
        "\x1b[2@",
        "\x1b[2;3H",
        "\x1b[3C",
        "\x1b[1A",
        "\x1b[2J",
    ];
    for _ in 0..cases {
        let (mut a, mut b) = (Screen::new(32, 8), Screen::new(32, 8));
        let (mut pa, mut pb) = (Parser::new(), Parser::new());
        for _ in 0..16 {
            let line: String = (0..16).map(|_| atoms[next() % atoms.len()]).collect();
            pa.advance(&mut a, line.as_bytes());
            for chunk in line.as_bytes().chunks(next() % 9 + 1) {
                pb.advance(&mut b, chunk);
            }
            equivalent(&a, &b);
            let (w, h) = (next() % 60 + 4, next() % 16 + 2);
            a.resize(w, h);
            b.resize(w, h);
            equivalent(&a, &b);
        }
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn unicode_break_vectors_and_streaming() {
    use unicode_segmentation::UnicodeSegmentation;
    let Ok(path) = std::env::var("TROUT_GRAPHEME_TEST") else {
        return;
    };
    let corpus = std::fs::read_to_string(path).unwrap();
    let (mut total, mut printable) = (0, 0);
    for line in corpus.lines() {
        let raw = line.split('#').next().unwrap().trim();
        if raw.is_empty() {
            continue;
        }
        let expected: Vec<String> = raw
            .split('÷')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|g| {
                g.split('×')
                    .map(|cp| char::from_u32(u32::from_str_radix(cp.trim(), 16).unwrap()).unwrap())
                    .collect()
            })
            .collect();
        let text = expected.concat();
        assert_eq!(text.graphemes(true).collect::<Vec<_>>(), expected, "{raw}");
        total += 1;
        if !text.chars().any(char::is_control) {
            let (mut a, mut b) = (Screen::new(80, 2), Screen::new(80, 2));
            Parser::new().advance(&mut a, text.as_bytes());
            let mut p = Parser::new();
            for byte in text.as_bytes().chunks(1) {
                p.advance(&mut b, byte);
            }
            equivalent(&a, &b);
            printable += 1;
        }
    }
    eprintln!("UAX29 vectors {total}, terminal streaming {printable}");
    assert!(total >= 700 && printable > 300);
}

#[test]
fn shared_vt_oracle() {
    fn decode(hex: &str) -> Vec<u8> {
        assert_eq!(hex.len() % 2, 0);
        (0..hex.len())
            .step_by(2)
            .map(|n| u8::from_str_radix(&hex[n..n + 2], 16).unwrap())
            .collect()
    }
    for line in include_str!("vt.tsv").lines() {
        let mut fields = line.split_whitespace();
        let id = fields.next().unwrap();
        if id == "keyboard" && !cfg!(feature = "kitty-keyboard") {
            continue;
        }
        let input = decode(fields.next().unwrap());
        let expected = decode(fields.next().unwrap());
        for i in 0..=input.len() {
            let (mut screen, mut parser) = (Screen::new(80, 24), Parser::new());
            parser.advance(&mut screen, &input[..i]);
            parser.advance(&mut screen, &input[i..]);
            assert_eq!(screen.replies, expected, "case {id} split {i}");
        }
    }
}

// The terminal receives the base and selector separately. Compare its final
// advance to that of the complete sequence for initially single-cell bases.
#[test]
fn split_emoji_selector_matches_cluster_width() {
    use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
    let mut checked = 0;
    for base in (0x20..=0x2fff)
        .chain(0x1f000..=0x1faff)
        .filter_map(char::from_u32)
    {
        if base.width() != Some(1) {
            continue;
        }
        let mut screen = Screen::new(8, 2);
        let mut parser = Parser::new();
        parser.advance(&mut screen, base.encode_utf8(&mut [0; 4]).as_bytes());
        if screen.x != 1 || screen.row(0)[0].wide {
            continue;
        }
        parser.advance(&mut screen, "\u{fe0f}".as_bytes());
        assert_eq!(
            screen.x,
            format!("{base}\u{fe0f}").width(),
            "U+{:04X}",
            base as u32
        );
        checked += 1;
    }
    assert!(checked > 12000);
}
