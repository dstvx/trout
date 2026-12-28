use trout::Parser;
use trout::{BG, FG, Screen};

fn line(s: &Screen, y: usize) -> String {
    s.row(y).iter().map(|c| c.ch).collect()
}

#[test]
fn fragmented_utf8_and_color() {
    let bytes = "\x1b[38;2;12;34;56;48;5;196mΩ\x1b[0m界e\u{301}\x1b[6n".as_bytes();
    for chunk in 1..=bytes.len() {
        let mut s = Screen::new(8, 2);
        let mut p = Parser::new();
        for b in bytes.chunks(chunk) {
            p.advance(&mut s, b)
        }
        assert_eq!(line(&s, 0), "Ω界\0e    ");
        assert_eq!((s.row(0)[0].fg, s.row(0)[0].bg), (0x0c2238, 0xff0000));
        assert_eq!((s.row(0)[1].fg, s.row(0)[1].bg), (FG, BG));
        assert_eq!(s.row(0)[3].mark, '\u{301}');
        assert_eq!(s.replies, b"\x1b[1;5R");
    }
}

#[test]
fn delayed_wrap_and_dirty_slots() {
    let mut s = Screen::new(3, 2);
    let mut p = Parser::new();
    p.advance(&mut s, b"abcdef");
    assert_eq!(s.origin, 0);
    s.dirty.fill(false);
    p.advance(&mut s, b"g");
    assert_eq!(s.origin, 1);
    assert_eq!(s.dirty, [true, false]);
    assert_eq!(line(&s, 0), "def");
    assert_eq!(line(&s, 1), "g  ");
    p.advance(&mut s, b"hi\rX");
    assert_eq!(line(&s, 1), "Xhi");
}

#[test]
fn ring_and_margins_match_linear_reference() {
    let mut p = Parser::new();
    for height in 2..12 {
        let mut s = Screen::new(3, height);
        let mut reference = vec![' '; height];
        let mut seed = 32u32;
        let mut rand = |max: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % max
        };
        for step in 0..500 {
            let (first, end) = if step % 2 == 0 {
                (0, height)
            } else {
                let a = rand(height - 1);
                (a, a + 2 + rand(height - a - 1))
            };
            let y = rand(height);
            let ch = (b'A' + rand(26) as u8) as char;
            reference[y] = ch;
            let n = rand(height + 3) + 1;
            let count = n.min(end - first);
            let down = rand(2) == 0;
            let cmd = if down { 'T' } else { 'S' };
            p.advance(
                &mut s,
                format!(
                    "\x1b[{};{}r\x1b[{};1H{ch}\x1b[{n}{cmd}",
                    first + 1,
                    end,
                    y + 1
                )
                .as_bytes(),
            );
            if down {
                reference[first..end].rotate_right(count);
                reference[first..first + count].fill(' ');
            } else {
                reference[first..end].rotate_left(count);
                reference[end - count..end].fill(' ');
            }
            for (i, c) in reference.iter().enumerate() {
                assert_eq!(s.row(i)[0].ch, *c)
            }
        }
    }
}

#[test]
fn wide_edit_and_resize() {
    let mut s = Screen::new(6, 3);
    let mut p = Parser::new();
    p.advance(&mut s, "界\x1b[2G!\r\nbb\r\nc界".as_bytes());
    assert_eq!(line(&s, 0), " !    ");
    s.resize(2, 2);
    assert_eq!(line(&s, 0), "c ");
    assert_eq!(line(&s, 1), "界\0");
    assert_eq!((s.x, s.y), (1, 1));
    s.resize(7, 4);
    #[cfg(feature = "history")]
    assert_eq!(line(&s, 1), "bb     ");
    assert_eq!(line(&s, s.y), "c界\0    ");
    assert!(s.dirty.iter().all(|v| *v));
}

#[test]
fn cursor_erase_and_image_sequences() {
    let mut s = Screen::new(5, 3);
    let mut p = Parser::new();
    p.advance(
        &mut s,
        b"hello\x1b[3G\x1b[K\x1b[?25l\x1b[?1h\x1b_Ga=T;AAAA\x1b\\\x1b]1337;File=x:AAAA\x07",
    );
    assert_eq!(line(&s, 0), "he   ");
    assert!(!s.visible && s.application);
    p.advance(&mut s, b"\x1b[2J\x1b[H\x1b[?25h");
    assert_eq!(line(&s, 0), "     ");
    assert!(s.visible);
}

#[test]
fn editing_wide_characters_preserves_pairs() {
    let mut p = Parser::new();
    let mut s = Screen::new(9, 3);
    let actions = [
        "界", "Z", "\x1b[2P", "\x1b[@", "\x1b[K", "\x1b[2D", "\x1b[1G", "\x1b[1X", "\r\n",
        "\x1b[?7l", "\x1b[?7h",
    ];
    let mut r = 167u32;
    for i in 0..10000 {
        r = r.wrapping_mul(1664525).wrapping_add(1013904223);
        p.advance(&mut s, actions[r as usize % actions.len()].as_bytes());
        if i % 67 == 0 {
            s.resize(1 + (r as usize % 12), 3)
        }
        for y in 0..s.rows {
            let row = s.row(y);
            for (x, c) in row.iter().enumerate() {
                assert_eq!(c.ch == '\0', x > 0 && row[x - 1].wide);
                assert!(!c.wide || x + 1 < s.cols)
            }
        }
    }
}

#[test]
fn alternate_restores_resize_and_paste() {
    let mut s = Screen::new(8, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"shell\x1b[?2004h\x1b[?1049happ\x1b[?1002;1006h");
    assert!(s.alternate() && s.sgr_mouse && s.mouse == 1002);
    // DECSET 1049 starts at the inherited column on a cleared grid.
    assert_eq!(line(&s, 0), "     app");
    s.resize(10, 4);
    p.advance(&mut s, b"\x1b[?1049l");
    assert_eq!(line(&s, 0), "shell     ");
    assert_eq!((s.x, s.y), (5, 0));
    assert!(!s.alternate() && s.mouse == 1002 && s.sgr_mouse);
    p.advance(&mut s, b"\x1b[?1002;1006l");
    assert!(s.mouse == 0 && !s.sgr_mouse);
    let mut out = vec![];
    s.paste(b"hello\n\x1b[201~", &mut out);
    assert_eq!(out, b"\x1b[200~hello\r[201~\x1b[201~");
}

#[cfg(feature = "history")]
#[test]
fn bounded_history_and_reverse_selection() {
    let mut s = Screen::new(4, 2);
    let mut p = Parser::new();
    for _ in 0..9000 {
        p.advance(&mut s, b"xyz\r\n")
    }
    s.browse(isize::MAX);
    assert_eq!(s.offset(), 8192);
    s.select(Some((6, 1)));
    assert_eq!(s.selected(), "yz\nxyz");
    p.advance(&mut s, b"\x1b[3J");
    assert_eq!(s.offset(), 0);
}

#[test]
fn malformed_and_overlong_controls_recover() {
    let mut s = Screen::new(10, 2);
    let mut p = Parser::new();
    p.advance(&mut s, b"\x1b[");
    p.advance(&mut s, &[b';'; 128]);
    p.advance(&mut s, b"HD\x1b]1;");
    for _ in 0..50 {
        p.advance(&mut s, &[b'A'; 2048])
    }
    p.advance(&mut s, b"\x07K\xe2\x1b[38:2::1:2:3m!");
    assert_eq!(line(&s, 0), "DK�!      ");
    assert_eq!(s.row(0)[3].fg, 0x010203);
}

#[test]
fn sync_update_query() {
    let mut p = Parser::new();
    let mut s = Screen::new(8, 3);
    p.advance(&mut s, b"\x1b[?2026hframe\x1b[?2026$p");
    assert!(s.synchronized());
    assert_eq!(s.replies, b"\x1b[?2026;1$y");
    p.advance(&mut s, b"\x1b[?2026l");
    assert!(!s.synchronized());
}
#[cfg(feature = "kitty-keyboard")]
#[test]
fn keyboard_stack() {
    let mut p = Parser::new();
    let mut s = Screen::new(8, 3);
    p.advance(
        &mut s,
        b"\x1b[>1u\x1b[>3u\x1b[=8;2u\x1b[?u\x1b[<u\x1b[?u\x1b[?1049h\x1b[?u\x1b[?1049l\x1b[?u",
    );
    assert_eq!(s.replies, b"\x1b[?11u\x1b[?1u\x1b[?0u\x1b[?1u");
}
#[cfg(feature = "links")]
#[test]
fn links_end_at_terminator() {
    let mut p = Parser::new();
    let mut s = Screen::new(8, 3);
    for b in b"\x1b]8;id=a;https://example.org/\x1b\\abc\x1b]8;;\x07d" {
        p.advance(&mut s, &[*b])
    }
    assert_eq!(s.link_at(2, 0), Some("https://example.org/"));
    assert_eq!(s.link_at(3, 0), None);
}

#[test]
fn cursor_blink_is_independent_of_visibility() {
    let mut s = Screen::new(20, 5);
    let mut p = Parser::new();
    assert_eq!(s.blink, cfg!(feature = "blink"));
    p.advance(&mut s, b"\x1b[?12l");
    assert!(s.visible && !s.blink);
    s.resize(10, 4);
    p.advance(&mut s, b"\x1b[?1049h");
    assert!(!s.blink);
    p.advance(&mut s, b"\x1b[?1049l\x1b[?25l\x1b[?1");
    p.advance(&mut s, b"2h");
    assert!(!s.visible);
    assert_eq!(s.blink, cfg!(feature = "blink"));
    p.advance(&mut s, b"\x1b[?25;12h");
    assert!(s.visible);
    assert_eq!(s.blink, cfg!(feature = "blink"));
}

#[test]
fn upstream_cursor_style_reset() {
    use trout::CursorShape::*;
    let mut p = Parser::new();
    let mut s = Screen::new(12, 4);
    for (code, shape, blink) in [
        (2, Block, false),
        (3, Underline, true),
        (4, Underline, false),
        (5, Beam, true),
        (6, Beam, false),
        (7, Beam, false),
        (0, Block, true),
        (1, Block, true),
    ] {
        for byte in format!("\x1b[{code} q").bytes() {
            p.advance(&mut s, &[byte]);
        }
        assert_eq!(
            (s.cursor_shape, s.blink),
            (shape, blink && cfg!(feature = "blink"))
        );
    }
    p.advance(&mut s, b"\x1b[6 q\x1b[?12s\x1b[?12h");
    s.resize(11, 5);
    p.advance(&mut s, b"\x1b[?12r");
    assert_eq!((s.cursor_shape, s.blink), (Beam, false));
    p.advance(&mut s, b"\x1b[ q");
    assert_eq!((s.cursor_shape, s.blink), (Block, cfg!(feature = "blink")));
    p.advance(&mut s, b"\x1b[6 q\x1b[?25l\x1bc");
    assert_eq!(
        (s.cursor_shape, s.visible, s.blink),
        (Block, true, cfg!(feature = "blink"))
    );
}

#[test]
fn upstream_restore_wrap() {
    let mut p = Parser::new();
    let mut s = Screen::new(3, 2);
    p.advance(&mut s, b"abc\x1b7\r\x1b8X");
    assert_eq!(line(&s, 0), "abc");
    assert_eq!(line(&s, 1), "X  ");
}

#[cfg(feature = "history")]
#[test]
fn upstream_clear_scrollback() {
    let mut p = Parser::new();
    let mut s = Screen::new(5, 2);
    p.advance(&mut s, b"old\r\nkeep\r\nnew");
    s.browse(1);
    s.select(Some((0, 2)));
    assert_eq!(s.selected(), "old");
    p.advance(&mut s, b"\x1b[3J");
    s.browse(1);
    assert_eq!(s.offset(), 0);
    assert!(s.selected().is_empty());
    assert_eq!(line(&s, 0), "keep ");
    assert_eq!(line(&s, 1), "new  ");
}

#[test]
fn upstream_resize_wrap() {
    for width in [3, 4, 5] {
        for restore in [true, false] {
            let mut s = Screen::new(4, 2);
            let mut p = Parser::new();
            p.advance(&mut s, b"abcd\x1b7");
            s.resize(width, 3);
            if restore {
                p.advance(&mut s, b"\r\x1b8");
            }
            p.advance(&mut s, b"!");
            if width == 5 {
                assert_eq!(line(&s, 0), "abcd!");
            } else if width == 3 {
                assert_eq!(line(&s, 0), "abc");
                assert_eq!(line(&s, 1), "d! ");
            } else {
                assert_eq!(s.row(1)[0].ch, '!');
            }
        }
    }
}

#[test]
fn upstream_region_selection() {
    for (row, expected) in [(0, "a"), (1, ""), (2, "c"), (3, "d"), (4, "e")] {
        let mut s = Screen::new(3, 5);
        let mut p = Parser::new();
        p.advance(&mut s, b"a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r");
        s.select(Some((3 * row, 3 * row)));
        p.advance(&mut s, b"\x1b[S");
        assert_eq!(s.selected(), expected);
        p.advance(&mut s, b"\x1b[T");
        assert_eq!(s.selected(), expected);
    }
}

#[test]
fn upstream_tab_and_repeat() {
    let mut s = Screen::new(80, 4);
    let mut p = Parser::new();
    p.advance(&mut s, b"\x1b[3I");
    assert_eq!(s.x, 24);
    p.advance(&mut s, b"\x1b[2147483647I");
    assert_eq!(s.x, 79);
    p.advance(&mut s, b"\x1b[2Z");
    assert_eq!(s.x, 64);
    p.advance(&mut s, b"x\x1b[15b\x1b[I!");
    assert_eq!(s.row(0)[79].ch, 'x');
    assert_eq!(s.row(1)[0].ch, '!');
    p.advance(&mut s, "界\u{301}\x1b[2b".as_bytes());
    for x in [1, 3, 5] {
        let c = s.row(1)[x];
        assert_eq!((c.ch, c.mark, c.wide), ('界', '\u{301}', true));
    }
}

#[test]
fn upstream_soft_reset() {
    let mut s = Screen::new(3, 2);
    let mut p = Parser::new();
    p.advance(&mut s, b"\x1b[31mabc\x1b[!p");
    assert!(!s.wrap_pending());
    p.advance(&mut s, b"X");
    assert_eq!(line(&s, 0), "abX");
    assert_eq!(s.row(0)[2].fg, FG);
}

#[test]
fn upstream_erase_pending() {
    let mut s = Screen::new(2, 2);
    let mut p = Parser::new();
    p.advance(&mut s, "ab\r\n世\r\nxy\x1b[1K".as_bytes());
    assert_eq!(line(&s, 0), "世\0");
    assert_eq!(line(&s, 1), "  ");
}

#[test]
fn rendition_toggles_and_resets() {
    use trout::Style;
    let mut s = Screen::new(24, 2);
    let mut p = Parser::new();
    let seq = "\x1b[1;2;3;4:3;8;9;53m界\x1b[22mA\x1b[23;24;28;29;55mB\x1b[21mC\x1b[4:0mD\x1b[4:5;58;2;1;2;3mE\x1b[0mF";
    for b in seq.as_bytes() {
        p.advance(&mut s, &[*b]);
    }
    let r = s.row(0);
    for c in &r[..2] {
        assert!(c.bold && c.underline && c.style.has(Style::FAINT));
        for bit in [
            Style::ITALIC,
            Style::CONCEAL,
            Style::STRIKE,
            Style::OVERLINE,
        ] {
            assert!(c.style.has(bit));
        }
        assert_eq!(c.style.mask(c.underline) >> 5, 3);
    }
    assert!(!r[2].bold && !r[2].style.has(Style::FAINT) && r[2].style.has(Style::ITALIC));
    for i in [3, 5, 7] {
        assert_eq!(
            r[i],
            trout::Cell {
                ch: r[i].ch,
                ..Default::default()
            }
        );
    }
    assert_eq!(r[4].style.mask(r[4].underline) >> 5, 2);
    assert_eq!(r[6].style.mask(r[6].underline), 5 << 5);
    assert!(!r[6].bold && r[6].fg == FG);
    assert_eq!(line(&s, 0).trim_end(), "界\0ABCDEF");
}

#[test]
fn selection_tracks_text_and_whole_glyphs() {
    let mut s = Screen::new(10, 6);
    Parser::new().advance(&mut s, "\r\n  a b  \r\n\r\n界e\u{301}  ".as_bytes());
    s.select(Some((59, 0)));
    assert_eq!(s.selected(), "  a b  \n\n界e\u{301}  ");
    assert_eq!(s.selected_span(1, s.row(1)), 0..7);
    assert!(s.selected_span(2, s.row(2)).is_empty());
    assert_eq!(s.selected_span(3, s.row(3)), 0..5);
    for i in [30, 31] {
        s.select(Some((i, i)));
        assert_eq!(s.selected_span(3, s.row(3)), 0..2);
        assert_eq!(s.selected(), "界");
    }
    s.select(Some((15, 19)));
    assert_eq!(s.selected(), "  ");
}

#[test]
fn selection_repaints_only_changed_endpoints() {
    let mut s = Screen::new(10, 6);
    Parser::new().advance(&mut s, b"\x1b[S");
    s.select(Some((2, 41)));
    s.dirty.fill(false);
    s.select(Some((42, 2)));
    let mut expected = [false; 6];
    expected[(s.view_origin() + 4) % 6] = true;
    assert_eq!(s.dirty, expected);
    s.dirty.fill(false);
    s.select(Some((2, 42)));
    assert!(!s.dirty.contains(&true));
}

#[test]
fn logical_lines_spaces_and_urls() {
    let mut s = Screen::new(9, 6);
    let mut p = Parser::new();
    p.advance(&mut s, b"run (https://a.io/x(b)).  \r\nnext\x1bElast");
    s.select_absolute(Some(s.unit(13, 2)), false);
    assert_eq!(s.selected(), "https://a.io/x(b)");
    s.select_absolute(Some(s.unit(13, 3)), false);
    assert_eq!(s.selected(), "run (https://a.io/x(b)).  ");
    s.select(Some((0, 53)));
    assert_eq!(s.selected(), "run (https://a.io/x(b)).  \nnext\nlast");
    s.select_absolute(Some((32, 1)), true);
    assert_eq!(s.selected(), "un (h\n://a.\n(b)).\next");
}

#[test]
fn joined_clusters_survive_fragmentation() {
    for (cluster, width) in [
        ("👩🏽‍💻", 2),
        ("🇨🇱", 2),
        ("👨‍👩‍👧‍👦", 2),
        ("❤️", 2),
        ("a\u{301}\u{323}", 1),
    ] {
        for split in 0..=cluster.len() {
            let mut s = Screen::new(8, 2);
            let mut p = Parser::new();
            p.advance(&mut s, &cluster.as_bytes()[..split]);
            p.advance(&mut s, &cluster.as_bytes()[split..]);
            assert_eq!(s.x, width, "{cluster} split at {split}");
            s.select(Some((width - 1, width - 1)));
            assert_eq!(s.selected(), cluster);
            s.resize(12, 3);
            assert_eq!(s.selected(), cluster);
        }
    }
}

#[cfg(feature = "history")]
#[test]
fn selected_history_stays_anchored() {
    let mut s = Screen::new(5, 2);
    let mut p = Parser::new();
    p.advance(&mut s, b"abcdefgh  \r\nnext");
    s.select_absolute(Some(s.unit(s.view_base(), 3)), false);
    for delta in [1, -1, 1] {
        s.browse(delta);
        assert_eq!(s.selected(), "abcdefgh  ");
    }
    p.advance(&mut s, b"\r\nmore");
    s.resize(12, 4);
    assert_eq!(s.selected(), "abcdefgh  ");
    s.browse(isize::MIN);
    assert_eq!(s.selected(), "abcdefgh  ");
}

#[cfg(feature = "notifications")]
#[test]
fn desktop_osc_is_bounded_and_fragment_safe() {
    let mut s = Screen::new(10, 2);
    let mut p = Parser::new();
    for b in b"\x1b]777;notify;Build;done; ok\x1b\\" {
        p.advance(&mut s, &[*b]);
    }
    assert_eq!(
        p.take_notification(),
        Some(("Build".into(), "done; ok".into()))
    );
    p.advance(&mut s, b"\x1b]9;plain\x07");
    assert_eq!(p.take_notification(), Some(("".into(), "plain".into())));
    p.advance(&mut s, b"\x1b]9;4;1;50\x07\x1b]9;a\0b\x07\x1b]9;");
    p.advance(&mut s, &[b'a'; 2050]);
    p.advance(&mut s, b"\x07");
    assert_eq!(p.take_notification(), None);
}

#[test]
fn zoom_preserves_selection_cursor_and_wraps() {
    let mut s = Screen::new(20, 5);
    let mut p = Parser::new();
    p.advance(&mut s, "abc界defghijkl".as_bytes());
    s.select(Some((2, 11)));
    let expected = s.selected();
    for cols in [4, 7, 8, 20] {
        s.zoom_grid(cols, 6);
        assert_eq!(s.selected(), expected);
        assert_eq!(
            s.x + usize::from(s.wrap_pending()),
            if cols == 4 {
                3
            } else if cols == 7 {
                7
            } else if cols == 8 {
                6
            } else {
                14
            }
        );
    }
    p.advance(&mut s, b"!");
    s.select(Some((0, 19)));
    assert_eq!(s.selected(), "abc界defghijkl!");
}
#[cfg(feature = "history")]
#[test]
fn zoom_reflows_selected_scrollback() {
    let mut s = Screen::new(12, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"long line 01\r\nsecond\r\nthird\r\nlast");
    s.browse(1);
    s.select(Some((0, 17)));
    for cols in [5, 8, 12] {
        s.zoom_grid(cols, 3);
        assert_eq!(s.selected(), "long line 01\nsecond");
        assert_eq!(s.view_row(0)[0].ch, 'l');
    }
}

#[test]
fn zoom_round_trip_keeps_logical_text_and_wide_pairs() {
    let mut s = Screen::new(21, 32);
    let mut parser = Parser::new();
    let lines = ["12345界 café", "abc  ", "", "π  Ω界界界a", "e\u{301}   end"];
    parser.advance(&mut s, lines.join("\r\n").as_bytes());
    s.select(Some((0, 4 * 21 + 7)));
    let expected = lines.join("\n");
    for cols in (2..=32).chain((2..=32).rev()).chain([21]) {
        s.zoom_grid(cols, 32);
        assert_eq!(s.selected(), expected, "{cols} cols");
        for y in 0..s.rows {
            let mut tail = false;
            for c in s.row(y) {
                assert_eq!(tail, c.ch == '\0');
                tail = c.wide;
            }
            assert!(!tail);
        }
    }
    assert_eq!((s.x, s.y), (7, 4));
}

// Fish 4.6 moves up by the previous number of wrapped input rows before
// reissuing OSC 133 A. The current grid may already wrap differently.
#[test]
fn fish_prompt_follows_resize_in_both_directions() {
    for zoom in [true, false] {
        let mut s = Screen::new(26, 4);
        let mut p = Parser::new();
        p.advance(
            &mut s,
            b"before\r\n\x1b]133;A;click_events=1\x1b\\alice@server ~> \x1b]133;B\x07dsad",
        );
        let mut up = false;
        for cols in [19, 18, 17, 20, 21, 22, 26, 18] {
            if zoom {
                s.zoom_grid(cols, 4)
            } else {
                s.resize(cols, 4)
            }
            p.advance(&mut s, b"\r\r");
            if up {
                p.advance(&mut s, b"\x1b[A");
            }
            for byte in b"\x1b]133;A;click_events=1\x07alice@server ~> \x1b]133;B\x07dsad" {
                p.advance(&mut s, &[*byte]);
            }
            if cols == 20 {
                p.advance(&mut s, b"\r\n");
            }
            p.advance(&mut s, b"\x1b[J");
            up = cols <= 20;
            assert_eq!((s.x, s.y), (20 % cols, 1 + 20 / cols));
            s.select(Some((0, cols * 4 - 1)));
            assert_eq!(s.selected(), "before\nalice@server ~> dsad");
        }
    }
}

#[test]
fn fish_prompt_survives_bottom_scroll_and_does_not_reuse_completed_commands() {
    let mut s = Screen::new(12, 3);
    let mut p = Parser::new();
    p.advance(
        &mut s,
        b"one\r\ntwo\r\n\x1b]133;A\x07$ \x1b]133;B\x07abcdef",
    );
    s.zoom_grid(6, 3);
    p.advance(&mut s, b"\r\r\x1b]133;A\x07$ \x1b]133;B\x07abcdef\x1b[J");
    s.select(Some((0, 17)));
    assert_eq!(s.selected(), "two\n$ abcdef");
    s.zoom_grid(12, 5);
    p.advance(
        &mut s,
        b"\r\n\x1b]133;C;cmdline_url=abcdef\x07ok\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
    );
    s.select(Some((0, 59)));
    assert!(s.selected().ends_with("$ abcdef\nok\n$ "));
}

#[test]
fn default_colors_for_tui_theme_detection() {
    let mut s = Screen::new(40, 2);
    let mut p = Parser::new();
    for byte in b"\x1b[2;31;47m\x1b]10;?\x07\x1b]11;?\x1b\\\x1b]11;?junk\x07" {
        p.advance(&mut s, &[*byte]);
    }
    assert_eq!(
        s.replies,
        b"\x1b]10;rgb:e5e5/e5e5/e5e5\x1b\\\x1b]11;rgb:1111/1111/1111\x1b\\"
    );
    p.advance(
        &mut s,
        b"\x1b[0;38;2;40;42;45mA\x1b[38;2;44;45;47mB\x1b[48;2;45;45;45mC",
    );
    assert_eq!(s.row(0)[0].fg, 0x282a2d);
    assert_eq!(s.row(0)[1].fg, 0x2c2d2f);
    assert_eq!(s.row(0)[2].bg, 0x2d2d2d);
}

#[test]
fn focus_reports_are_opt_in_and_transition_only() {
    let mut s = Screen::new(10, 3);
    let mut p = Parser::new();
    let mut out = vec![];
    s.focus_event(false, &mut out);
    p.advance(&mut s, b"\x1b[?1004$p\x1b[?1004h\x1b[?1004$p");
    assert_eq!(s.replies, b"\x1b[?1004;2$y\x1b[?1004;1$y");
    s.focus_event(true, &mut out);
    s.focus_event(true, &mut out);
    s.focus_event(false, &mut out);
    p.advance(&mut s, b"\x1b[?1004l");
    s.focus_event(true, &mut out);
    assert_eq!(out, b"\x1b[I\x1b[O");
}
#[cfg(feature = "graphemes")]
#[test]
fn unicode_cluster_boundaries_survive_byte_splits_and_reflow() {
    for (text, width) in [
        ("1️⃣", 2),
        ("क्ष", 1),
        ("का", 2),
        ("ạ́", 1),
        ("👩🏾‍💻", 2),
        ("🇨🇱", 2),
    ] {
        let mut s = Screen::new(8, 3);
        let mut p = Parser::new();
        for b in text.as_bytes() {
            p.advance(&mut s, &[*b]);
        }
        assert_eq!(s.x, width, "{text}");
        s.zoom_grid(4, 3);
        s.select(Some((0, 3)));
        assert_eq!(s.selected(), text);
    }
}

#[cfg(feature = "desktop")]
#[test]
fn local_directory_and_clipboard_requests() {
    let mut s = Screen::new(30, 4);
    let mut p = Parser::new();
    for b in b"\x1b]7;file://localhost/tmp/a%20b\x07\x1b]52;c;YWJj\x07" {
        p.advance(&mut s, &[*b]);
    }
    assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/tmp/a b")));
    assert_eq!(p.clipboard.take().as_deref(), Some("abc"));
    p.advance(
        &mut s,
        b"\x1b]7;file://remote.invalid/tmp\x07\x1b]52;c;?\x07\x1b]52;c;!!!\x07",
    );
    assert!(p.cwd.is_none() && p.clipboard.is_none() && s.replies.is_empty());
}

#[cfg(feature = "history")]
#[test]
fn reflow_at_every_cursor_row_preserves_styled_cells() {
    for cursor in 0..6 {
        let mut s = Screen::new(24, 7);
        let mut p = Parser::new();
        let payload = "00 \x1b[31mabcdefgh界界\x1b[m   \r\n123456789012345678901234\r\n\r\n界abc界def界ghi界\r\nfoo  bar\r\nend";
        p.advance(&mut s, payload.as_bytes());
        p.advance(&mut s, format!("\x1b[{};1H", cursor + 1).as_bytes());
        let before: Vec<_> = (0..6).map(|y| s.row(y).to_vec()).collect();
        for (cols, rows) in [(9, 2), (2, 1), (5, 4), (8, 2), (19, 5), (24, 7)] {
            s.resize(cols, rows);
        }
        for (y, row) in before.iter().enumerate() {
            assert!(
                row == s.row(y),
                "cursor {cursor} row {y} is {:?}",
                line(&s, y)
            );
        }
        assert_eq!((s.x, s.y), (0, cursor));
    }
}

#[test]
fn numeric_csi_matches_single_byte_dispatch() {
    let input=b"\x1b[;H\x1b[1;38;5;232mA\x1b[0mB\x1b[2;5H\x1b[38:2::1:2:3mC\x1b[999999999999;1HD\x1b[3;4\x18E\x1b[1;2;3;4;5;6;7;8;9;10;11;12;13;14;15;16;17;18;19;20;21;22;23;24;25;26;27;28;29;30;31;32;33mF\x1b[6n";
    let run = |width| {
        let mut screen = Screen::new(20, 5);
        let mut parser = Parser::new();
        for part in input.chunks(width) {
            parser.advance(&mut screen, part);
        }
        screen
    };
    let reference = run(1);
    for width in 2..=input.len() {
        let s = run(width);
        for row in 0..5 {
            assert_eq!(s.row(row), reference.row(row));
        }
        assert_eq!(s.replies, reference.replies);
    }
}
