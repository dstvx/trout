//! Regression tests for terminal behavior.
use trout::{Parser, Screen};

fn row(s: &Screen, y: usize) -> String {
    s.row(y)
        .iter()
        .map(|cell| cell.ch)
        .collect::<String>()
        .trim_end_matches(' ')
        .to_string()
}

#[test]
fn blank_rows_survive_reflow() {
    let mut s = Screen::new(8, 5);
    Parser::new().advance(&mut s, b"top\r\n\r\n\r\n\r\nend");
    for width in [6, 10, 8] {
        s.resize(width, 5);
        assert_eq!(row(&s, 0), "top");
        for y in 1..4 {
            assert_eq!(row(&s, y), "");
        }
        assert_eq!(row(&s, 4), "end");
    }
}

#[test]
fn word_selection_includes_wide_glyph_spacers_across_wraps() {
    let mut s = Screen::new(4, 3);
    Parser::new().advance(&mut s, "日本語".as_bytes());
    for pos in 0..6 {
        let range = s.unit(pos, 2);
        s.select_absolute(Some(range), false);
        assert_eq!(s.selected(), "日本語", "column {pos}");
    }
}

#[test]
fn editing_a_clipped_wide_glyph_leaves_no_orphan_cell() {
    for op in [b"\x1b[1K".as_slice(), b"\x1b[@"] {
        let mut s = Screen::new(5, 2);
        let mut p = Parser::new();
        p.advance(&mut s, "\x1b[?1049habc界".as_bytes());
        s.resize(4, 2);
        assert!(!s.row(0)[3].wide);
        assert_eq!(row(&s, 0), "abc");
        p.advance(&mut s, b"\x1b[1;4H");
        p.advance(&mut s, op);
        assert!(!s.row(0)[3].wide);
    }
}

#[cfg(feature = "history")]
#[test]
fn taller_narrower_grid_restores_history_rows() {
    let mut s = Screen::new(6, 2);
    Parser::new().advance(&mut s, b"aa\r\nbb\r\ncc\r\n");
    assert_eq!(s.history_len(), 2);
    s.resize(4, 4);
    assert_eq!(s.history_len(), 0);
    assert_eq!((s.x, s.y), (0, 3));
    assert_eq!([row(&s, 0), row(&s, 1), row(&s, 2)], ["aa", "bb", "cc"]);
}

#[cfg(feature = "history")]
#[test]
fn partial_scroll_region_does_not_add_history() {
    let mut s = Screen::new(8, 4);
    Parser::new().advance(&mut s, b"header\x1b[2;4r\x1b[4;1Hone\r\ntwo\r\nthree\r\n");
    assert_eq!(row(&s, 0), "header");
    assert_eq!(row(&s, 1), "two");
    assert_eq!(s.history_len(), 0);
}

#[test]
fn bracketed_paste_filters_controls_and_embedded_terminators() {
    let mut s = Screen::new(8, 2);
    Parser::new().advance(&mut s, b"\x1b[?2004h");
    let mut out = Vec::new();
    s.paste(b"a\x03b\x04c\x1b[201~d\ne", &mut out);
    assert_eq!(out, b"\x1b[200~abc[201~d\re\x1b[201~");
}

#[cfg(feature = "history")]
#[test]
fn growing_grid_preserves_rows_below_cursor() {
    let mut s = Screen::new(6, 3);
    Parser::new().advance(&mut s, b"a\r\nb\r\nc\r\nd\r\ne\x1b[1;1H");
    s.resize(8, 4);
    assert_eq!(
        [row(&s, 0), row(&s, 1), row(&s, 2), row(&s, 3)],
        ["b", "c", "d", "e"]
    );
    assert_eq!(s.y, 1);
}

#[test]
fn origin_mode_homes_clips_and_reports_relative_position() {
    let mut s = Screen::new(6, 5);
    let mut p = Parser::new();
    p.advance(
        &mut s,
        b"\x1b[2;4r\x1b[?6hA\x1b[99;1HB\x1b[6n\x1b[99AC\x1b[?6$p",
    );
    assert_eq!(row(&s, 1), "AC");
    assert_eq!(row(&s, 3), "B");
    assert_eq!(s.replies, b"\x1b[3;2R\x1b[?6;1$y");
    p.advance(&mut s, b"\x1b[?6l");
    assert_eq!((s.x, s.y), (0, 0));
}

#[test]
fn custom_tab_stops_cross_words_and_reset() {
    let mut s = Screen::new(150, 2);
    let mut p = Parser::new();
    p.advance(
        &mut s,
        b"\x1b[3g\x1b[4G\x1bH\x1b[65G\x1bH\x1b[140G\x1bH\r\x1b[2I",
    );
    assert_eq!(s.x, 64);
    p.advance(&mut s, b"\x1b[g\t");
    assert_eq!(s.x, 139);
    p.advance(&mut s, b"\x1b[Z");
    assert_eq!(s.x, 3);
    p.advance(&mut s, b"\x1b[65535I");
    assert_eq!(s.x, 149);
    p.advance(&mut s, b"\x1b[65535Z");
    assert_eq!(s.x, 0);
    p.advance(&mut s, b"\x1bc\t");
    assert_eq!(s.x, 8);
}

#[test]
fn erase_right_at_pending_wrap_and_resize_unused_columns() {
    let mut p = Parser::new();
    let mut s = Screen::new(4, 3);
    p.advance(&mut s, b"abcd\x1b[K!");
    assert_eq!(row(&s, 0), "abcd");
    assert_eq!(row(&s, 1), "!");
    s.resize(6, 3);
    p.advance(&mut s, b"\x1bcabc\x1b[1;6H\x1b7");
    s.resize(3, 3);
    p.advance(&mut s, b"\x1b8!");
    assert_eq!(row(&s, 0), "ab!");
}

#[test]
fn charset_alignment_and_insert_mode_streaming() {
    for chunk in 1..12 {
        let mut s = Screen::new(6, 2);
        let mut p = Parser::new();
        for data in b"\x1b#8\x1b[2J\x1b)0\x0eqx\x0fB\x08\x1b[4h12\x1b[4l".chunks(chunk) {
            p.advance(&mut s, data);
        }
        assert_eq!(row(&s, 0), "─│12B");
        p.advance(&mut s, b"\x1b#8");
        assert_eq!(row(&s, 1), "EEEEEE");
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn selector_and_spacing_repair_at_edge() {
    for (cols, input, first, second) in [
        (3, "a*\u{fe0f}", "a*\0", ""),
        (3, "ab*\u{fe0f}", "ab", "*\0"),
        (2, "aจำ", "a", "จ\0"),
        (5, "abc👍\u{fe0e}d", "abc👍d", ""),
    ] {
        for split in 0..=input.len() {
            let mut s = Screen::new(cols, 2);
            let mut p = Parser::new();
            p.advance(&mut s, &input.as_bytes()[..split]);
            p.advance(&mut s, &input.as_bytes()[split..]);
            assert_eq!(row(&s, 0), first);
            assert_eq!(row(&s, 1), second);
            s.select(Some((0, cols * 2 - 1)));
            assert_eq!(s.selected(), input);
        }
    }
}

#[test]
fn reverse_backspace_stops_at_hard_breaks_and_margins() {
    for (data, expected) in [
        ("abcdX\x08\x08", (3, 0)),
        ("abcd\r\n\x08", (0, 1)),
        ("abcdX\x1b[2;3r\x1b[2;1H\x08", (0, 1)),
        ("abcdX\r\x1b[?7l\x08", (0, 1)),
    ] {
        let mut s = Screen::new(4, 3);
        Parser::new().advance(&mut s, data.as_bytes());
        assert_eq!((s.x, s.y), expected, "{data:?}");
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn explicit_cluster_width_survives_chunking_and_resize() {
    let data = "\x1b]66;w=2;▶\x07\u{fe0e}\x1b]66;s=1:w=1;⛔\x1b\\\u{fe0f}\x1b]66;w=1;👨‍👩\x07";
    for n in 1..=data.len() {
        let mut s = Screen::new(10, 3);
        let mut p = Parser::new();
        for part in data.as_bytes().chunks(n) {
            p.advance(&mut s, part);
        }
        assert_eq!(s.x, 4);
        s.resize(8, 3);
        assert!(s.row(0)[0].wide && s.row(0)[0].fixed());
        assert_eq!(s.row(0)[1].ch, '\0');
        assert!(!s.row(0)[2].wide && s.row(0)[2].fixed());
        assert_eq!(s.suffix(s.row(0)[3].mark), Some("‍👩"));
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn invalid_explicit_clusters_are_atomic() {
    let mut s = Screen::new(6, 3);
    let mut p = Parser::new();
    for body in [
        "w=1:n=1:d=1;ab",
        "n=1;X",
        "d=2;X",
        "n=1:d=16;X",
        "h=3;X",
        "v=3;X",
        "n=1:n=2:d=3;X",
        "w=2;",
        "w=1:w=2;a",
        "w=2;\n",
        "w=1;\u{301}",
        "w=999;a",
    ] {
        p.advance(&mut s, format!("\x1b]66;{body}\x07").as_bytes());
    }
    assert_eq!(s.x, 0);
    assert_eq!(row(&s, 0), "");
}

#[cfg(feature = "graphemes")]
#[test]
fn spacing_cluster_wraps_as_a_unit_and_caps_advance() {
    for (cols, data, x, y) in [(8, "षःःःःःः", 4, 0), (4, "aকোং", 4, 1), (3, "কোং", 0, 0)]
    {
        let mut s = Screen::new(cols, 3);
        let mut p = Parser::new();
        for byte in data.bytes() {
            p.advance(&mut s, &[byte]);
        }
        assert_eq!((s.x.min(cols - 1), s.y), (x.min(cols - 1), y), "{data}");
        s.select_absolute(Some((0, 2 * cols - 1)), false);
        let got = s.selected();
        assert_eq!(got.trim_end(), if cols == 3 { "" } else { data });
    }
}

#[test]
fn literal_tabs_preserve_content_and_copy_without_padding() {
    let mut s = Screen::new(20, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"a\tb\tc");
    s.select(Some((0, 19)));
    assert_eq!(s.selected(), "a\tb\tc");
    p.advance(&mut s, b"\r\t");
    assert_eq!(s.row(0)[0].ch, 'a');
    assert_eq!(s.x, 8);
    p.advance(&mut s, b"\x1bc\t\x1b[b");
    assert_eq!(s.row(0)[0].ch, '\t');
    assert_eq!(s.x, 8);
}

#[test]
#[cfg(feature = "graphemes")]
fn scaled_text_geometry_copy_and_overwrite() {
    for scale in 2..=7 {
        let data = format!("\x1b]66;s={scale};AB\x1b\\");
        for chunk in 1..=data.len() {
            let mut s = Screen::new(20, 9);
            let mut p = Parser::new();
            for input in data.as_bytes().chunks(chunk) {
                p.advance(&mut s, input);
            }
            assert_eq!(s.x, scale * 2);
            for y in 0..scale {
                for x in 0..scale * 2 {
                    let c = s.row(y)[x];
                    assert_eq!(c.tile(), Some((scale, 1, x % scale, y)));
                    assert_eq!(c.ch, if x < scale { 'A' } else { 'B' });
                }
            }
            s.select(Some((1, scale * 2 - 1)));
            assert_eq!(s.selected(), "AB");
            p.advance(&mut s, b"\x1b[1;2H!");
            assert_eq!(s.row(0)[1].ch, '!');
            for y in 0..scale {
                assert!(s.row(y)[..scale].iter().all(|c| c.tile().is_none()));
                assert!(s.row(y)[scale].tile().is_some());
            }
        }
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn scaled_lower_slice_collision_and_selector() {
    let mut s = Screen::new(4, 4);
    let mut p = Parser::new();
    p.advance(&mut s, "\x1b[1;2H\x1b]66;s=2;X\x07\x1b[2;1H界".as_bytes());
    assert_eq!((s.x, s.y), (2, 2));
    assert_eq!(s.row(2)[0].ch, '界');
    p.advance(&mut s, "\x1bc\x1b]66;s=2;😐\x07\u{fe0e}".as_bytes());
    assert_eq!(s.x, 2);
    assert!(s.row(1)[2].tile().is_none());
    p.advance(&mut s, b"\x1b[2;1Habc");
    assert_eq!(s.row(1)[2].ch, 'a');
    assert_eq!(s.row(2)[0].ch, 'c');
}

#[cfg(all(feature = "history", feature = "graphemes"))]
#[test]
fn scaled_history_survives_ring_rotation() {
    let mut s = Screen::new(32, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"\x1b]66;s=2;Hi\x07\r\n\r\n\r\n\r\n");
    s.browse(2);
    let tile = s.view_row(1)[3];
    assert_eq!(tile.tile(), Some((2, 1, 1, 1)));
    assert_eq!(tile.ch, 'i');
}

#[cfg(all(feature = "history", feature = "desktop"))]
#[test]
fn resize_with_live_search_and_eviction() {
    let mut s = Screen::new(12, 4);
    let mut p = Parser::new();
    for i in 0..8300 {
        p.advance(&mut s, format!("id{i}\r\n").as_bytes());
    }
    p.advance(&mut s, b"needle");
    let mut range = None;
    s.matches("needle", |a, b| range = Some((a, b)));
    s.select_absolute(range, false);
    let mut anchor = Some(range.unwrap().0);
    for cols in [8, 32, 9, 48, 12] {
        anchor = s.reflow_grid(cols, 5, anchor);
        assert!(anchor.unwrap() < (s.history_len() + s.rows) * cols);
        assert_eq!(s.selected(), "needle");
        assert!(s.history_len() <= 8192);
    }
    s.select(None);
    assert_eq!(s.selected(), "");
}

#[cfg(feature = "graphemes")]
#[test]
fn partial_tiles_and_clipped_erase() {
    let mut s = Screen::new(8, 6);
    let mut p = Parser::new();
    p.advance(&mut s, "\x1b]66;w=2:s=3:x=4:c=2:r=2;好\x07".as_bytes());
    assert_eq!(s.row(0)[0].tile(), Some((3, 2, 4, 0)));
    assert_eq!(s.row(1)[1].tile(), Some((3, 2, 5, 1)));
    assert_eq!((s.x, s.y), (2, 0));
    for input in ["x=6", "y=3", "x=5:c=2", "r=4", "c=99", "x=-1", "x=0:x=1"] {
        p.advance(&mut s, format!("\x1b]66;s=3:w=2:{input};!\x07").as_bytes());
        assert_eq!((s.x, s.y), (2, 0));
    }
    p.advance(&mut s, b"\x1b[2K");
    assert!(s.row(1)[1].tile().is_none());
    p.advance(&mut s, b"\x1b[2;1H\x1b]66;s=2;L\x07\x1b[H12345678\x1b[1K");
    assert_eq!(s.row(1)[0].ch, 'L');
    assert_eq!(s.row(2)[1].tile(), Some((2, 1, 1, 1)));
}

#[cfg(feature = "graphemes")]
#[test]
fn scaled_reflow_preserves_slices() {
    for cols in [3, 4, 6] {
        let mut s = Screen::new(5, 8);
        Parser::new().advance(&mut s, b"\x1b]66;s=3;AB\x07\x1b[4;1HX");
        s.resize(cols, 8);
        for y in 0..3 {
            for x in 0..3 {
                assert_eq!(s.row(y)[x].tile(), Some((3, 1, x, y)));
                assert_eq!(s.row(y)[x].ch, 'A');
            }
        }
        assert_eq!(
            if cols == 3 {
                s.row(3)[0].ch
            } else {
                s.row(0)[3].ch
            },
            'X'
        );
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn scaled_below_margin_terminates() {
    let mut s = Screen::new(5, 6);
    let mut p = Parser::new();
    p.advance(&mut s, b"\x1b[1;3r\x1b[6;1H\x1b]66;s=2;A\x07");
    assert_eq!((s.x, s.y), (2, 4));
    p.advance(&mut s, b"\x1b[6;1H\x1b]66;s=2:w=2;B\x07");
    assert_eq!(s.row(4)[1].ch, 'B');
    assert!(s.row(4)[0].tile().is_none());
    assert!(s.x < 5 && s.y < 6);
}

#[cfg(feature = "graphemes")]
#[test]
fn scaled_random_edit_resize_and_scroll() {
    let mut seed = 7129u32;
    let mut next = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed as usize
    };
    let mut s = Screen::new(18, 9);
    let mut p = Parser::new();
    for i in 0..3000 {
        match next() % 11 {
            0 => s.resize(1 + next() % 22, 1 + next() % 11),
            1 => p.advance(
                &mut s,
                format!("\x1b[{};{}H", 1 + next() % 11, 1 + next() % 22).as_bytes(),
            ),
            2 => p.advance(&mut s, b"\x1b[2K"),
            3 => p.advance(&mut s, b"\x1b[T"),
            4 => p.advance(&mut s, b"\x1b[P\x1b[@"),
            5 => p.advance(&mut s, "好\u{fe0e}\r\n".as_bytes()),
            6 => p.advance(&mut s, b"abc\t!"),
            7 => p.advance(&mut s, b"\x1b]66;s=2:w=3;x\x07"),
            8 => p.advance(&mut s, b"\x1b]66;s=3:w=2:x=4:y=1;a\x07"),
            _ => p.advance(
                &mut s,
                format!("\x1b]66;s={};B\x07", 1 + next() % 7).as_bytes(),
            ),
        }
        assert!(s.x < s.cols && s.y < s.rows, "step {i}");
        for y in 0..s.rows {
            for (x, c) in s.row(y).iter().enumerate() {
                if c.wide {
                    assert_eq!(s.row(y)[x + 1].ch, '\0');
                }
                if c.ch == '\0' {
                    assert!(x > 0 && s.row(y)[x - 1].wide);
                }
                if let Some((scale, w, dx, dy)) = c.tile() {
                    assert!(dx < scale * w && dy < scale);
                }
            }
        }
    }
}

#[test]
#[cfg(feature = "graphemes")]
fn fractional_blocks_preserve_logical_order() {
    let mut s = Screen::new(16, 6);
    let mut p = Parser::new();
    for byte in "\x1b]66;w=1:n=1:d=2;ab\x07\x1b]66;w=2:s=2:n=2:d=3:h=2:v=1;سلام\x07".as_bytes()
    {
        p.advance(&mut s, &[*byte]);
    }
    assert_eq!(s.x, 5);
    s.resize(14, 6);
    assert_eq!(s.fraction(s.row(0)[0].mark), 0x21);
    for y in 0..2 {
        for x in 1..5 {
            let c = s.row(y)[x];
            assert_eq!(s.fraction(c.mark), 0x632);
            assert_eq!(c.tile(), Some((2, 2, x - 1, y)));
        }
    }
    s.select(Some((0, 4)));
    assert_eq!(s.selected(), "abسلام");
}
#[test]
#[cfg(feature = "graphemes")]
fn long_scaled_grapheme() {
    let mut s = Screen::new(16, 6);
    Parser::new().advance(&mut s, "\x1b]66;s=2;👨‍👩‍👧‍👦A\x07".as_bytes());
    assert_eq!(s.x, 6);
    s.select(Some((0, 5)));
    assert_eq!(s.selected(), "👨‍👩‍👧‍👦A");
}

// Stop at the margin in the direction of motion unless already past it.
#[test]
fn vertical_motion_respects_directional_scroll_margins() {
    for action in ['A', 'B', 'E', 'F'] {
        for (from, up, down) in [(2, 1, 7), (3, 3, 7), (5, 3, 7), (7, 3, 7), (9, 3, 10)] {
            let row = if matches!(action, 'A' | 'F') {
                up
            } else {
                down
            };
            let col = if matches!(action, 'E' | 'F') { 1 } else { 4 };
            let setup = format!("\x1b[3;7r\x1b[{from};4H");
            for input in [
                format!("\x1b[65535{action}"),
                format!("\x1b[3{action}\x1b[5{action}"),
            ] {
                for split in 0..=input.len() {
                    let mut screen = Screen::new(8, 10);
                    let mut parser = Parser::new();
                    parser.advance(&mut screen, setup.as_bytes());
                    parser.advance(&mut screen, &input.as_bytes()[..split]);
                    parser.advance(&mut screen, &input.as_bytes()[split..]);
                    assert_eq!(
                        (screen.x + 1, screen.y + 1),
                        (col, row),
                        "{from} {input:?} split {split}"
                    );
                }
            }
        }
    }
}

#[test]
fn erase_above_clears_through_cursor_on_second_line() {
    let mut s = Screen::new(6, 3);
    Parser::new().advance(&mut s, b"first\r\nsecond\r\nthird\x1b[2;3H\x1b[1J");
    assert_eq!(row(&s, 0), "");
    assert_eq!(row(&s, 1), "   ond");
    assert_eq!(row(&s, 2), "third");
}

#[cfg(feature = "history")]
#[test]
fn partial_scroll_preserves_scrollback_position() {
    let mut s = Screen::new(6, 4);
    let mut parser = Parser::new();
    parser.advance(&mut s, b"first\r\n2\r\n3\r\n4\r\n5\r\n6");
    s.browse(2);
    let history = s.history_len();
    parser.advance(&mut s, b"\x1b[2;3r\x1b[3;1H\n\x1b[99S");
    assert_eq!((s.history_len(), s.offset()), (history, 2));
    assert_eq!(s.view_row(0)[0].ch, 'f');
    assert_eq!(row(&s, 3), "6");
}

#[cfg(feature = "graphemes")]
#[test]
fn ten_scalar_emoji_preserves_width_and_copy() {
    let input = "👨🏻‍❤️‍💋‍👨🏻Z";
    for split in 0..=input.len() {
        let mut s = Screen::new(8, 2);
        let mut parser = Parser::new();
        parser.advance(&mut s, &input.as_bytes()[..split]);
        parser.advance(&mut s, &input.as_bytes()[split..]);
        assert_eq!(s.x, 3, "split {split}");
        s.select(Some((0, 2)));
        assert_eq!(s.selected(), input, "split {split}");
    }
}

#[test]
fn application_modes_cross_screen_switches() {
    for mode in [47, 1047, 1049] {
        for mouse in [1000, 1002, 1003] {
            for enter in [true, false] {
                let switch = format!("\x1b[?{mode}{}", if enter { 'h' } else { 'l' });
                let setup = if enter {
                    String::new()
                } else {
                    format!("\x1b[?{mode}h")
                };
                let seq = format!(
                    "{setup}\x1b[?25l\x1b[?1;{mouse};1006;2004h\x1b[4h{switch}\x1b[?25$p\x1b[?{mouse}$p\x1b[?2004$p"
                );
                for cut in 0..=seq.len() {
                    let mut s = Screen::new(8, 3);
                    let mut p = Parser::new();
                    p.advance(&mut s, &seq.as_bytes()[..cut]);
                    p.advance(&mut s, &seq.as_bytes()[cut..]);
                    assert_eq!(
                        s.replies,
                        format!("\x1b[?25;2$y\x1b[?{mouse};1$y\x1b[?2004;1$y").as_bytes()
                    );
                    assert!(s.application && s.sgr_mouse && s.bracketed && !s.visible);
                    p.advance(&mut s, b"ab\rX");
                    assert_eq!(row(&s, 0), "Xab");
                }
            }
        }
    }
}

#[test]
fn tui_mode_resets_reach_the_shell() {
    let mut s = Screen::new(8, 3);
    Parser::new().advance(
        &mut s,
        b"\x1b[?25l\x1b[?1;1002;1006;2004h\x1b[?1049h\x1b[?25h\x1b[?1;1002;1006;2004l\x1b[?1049l",
    );
    assert!(s.visible && !s.application && !s.sgr_mouse && !s.bracketed);
    assert_eq!(s.mouse, 0);
}

#[test]
fn tab_after_full_row_preserves_pending_wrap() {
    for cols in 1..=20 {
        let data = format!("{}\tB", "a".repeat(cols));
        for cut in 0..=data.len() {
            let mut s = Screen::new(cols, 3);
            let mut p = Parser::new();
            p.advance(&mut s, &data.as_bytes()[..cut]);
            p.advance(&mut s, &data.as_bytes()[cut..]);
            assert_eq!(row(&s, 0), "a".repeat(cols));
            assert_eq!(row(&s, 1), "B");
        }
    }
}

#[test]
fn shifting_cells_breaks_displaced_wrap() {
    for (command, first) in [("P", "acd"), ("@", "a bc")] {
        let mut s = Screen::new(4, 4);
        Parser::new().advance(&mut s, format!("abcdef\x1b[1;2H\x1b[{command}").as_bytes());
        s.select(Some((0, 7)));
        assert_eq!(s.selected(), format!("{first}\nef"));
        s.resize(10, 4);
        assert_eq!(row(&s, 0), first);
        assert_eq!(row(&s, 1), "ef");
    }
}

#[test]
fn shifted_rows_keep_only_internal_wraps() {
    for (cmd, expected) in [
        ("1;1H\x1b[L", "abcdefghi"),
        ("2;1H\x1b[L", "abc\n\ndefghi"),
        ("2;1H\x1b[M", "abc\nghi"),
        ("2;3r\x1b[2;1H\x1b[T", "abc\n\ndef"),
        ("2;3r\x1b[2;1H\x1b[S", "abc\nghi"),
    ] {
        let mut s = Screen::new(3, 5);
        Parser::new().advance(&mut s, format!("abcdefghi\x1b[{cmd}").as_bytes());
        s.select(Some((0, 14)));
        assert_eq!(s.selected(), expected, "{cmd:?}");
    }
}

#[test]
fn repeated_widening_preserves_saved_cursor_at_wrap() {
    for text in ["AAA|", "ab界"] {
        for alt in [false, true] {
            let mut s = Screen::new(4, 4);
            let mut p = Parser::new();
            p.advance(&mut s, format!("abc\r\n{text}\x1b7").as_bytes());
            if alt {
                p.advance(&mut s, b"\x1b[?1049happ");
            }
            for cols in [5, 6, 9] {
                s.resize(cols, 4);
            }
            if alt {
                p.advance(&mut s, b"\x1b[?1049l");
            }
            assert_eq!((s.x, s.y, s.wrap_pending()), (4, 1, false));
            p.advance(&mut s, b"\x1b[H\x1b8X");
            assert_eq!(s.row(1)[4].ch, 'X');
        }
    }
}

#[cfg(feature = "links")]
#[test]
fn stale_hyperlink_coordinates_after_resize() {
    let mut s = Screen::new(8, 4);
    Parser::new().advance(&mut s, b"\x1b]8;;https://example.org\x07abc\x1b]8;;\x07");
    s.resize(5, 2);
    assert_eq!(s.link_at(0, 0), Some("https://example.org"));
    for (x, y) in [(0, 2), (7, 3), (5, 0), (usize::MAX, usize::MAX)] {
        assert_eq!(s.link_at(x, y), None);
    }
}

#[test]
fn paste_normalizes_line_endings_without_empty_frames() {
    for b in [false, true] {
        let mut s = Screen::new(5, 3);
        s.bracketed = b;
        let mut out = vec![b'x'];
        s.paste(b"", &mut out);
        s.paste(b"\x04\x1b", &mut out);
        assert_eq!(out, b"x");
        s.paste(b"a\r\nb\rc\nd\t", &mut out);
        assert_eq!(
            out,
            if b {
                b"x\x1b[200~a\rb\rc\rd\t\x1b[201~".as_slice()
            } else {
                b"xa\rb\rc\rd\t"
            }
        );
    }
}

#[test]
fn newline_mode_distinguishes_line_feed_from_index() {
    for (op, x) in [
        ("\n", 0),
        ("\x0b", 0),
        ("\x0c", 0),
        ("\x1bD", 3),
        ("\x1bE", 0),
    ] {
        let input = format!("\x1b[4;20h\x1b[4$p\x1b[20$p\x1b[?1049habc{op}");
        for cut in 0..=input.len() {
            let mut s = Screen::new(4, 3);
            let mut p = Parser::new();
            p.advance(&mut s, &input.as_bytes()[..cut]);
            p.advance(&mut s, &input.as_bytes()[cut..]);
            assert_eq!((s.x, s.y), (x, 1));
            p.advance(
                &mut s,
                b"\x1b[?1049l\x1b[4;20l\x1b[20$p\x1b[4$p\x1b[999$pabc\n",
            );
            assert_eq!((s.x, s.y), (3, 1));
            assert_eq!(
                s.replies,
                b"\x1b[4;1$y\x1b[20;1$y\x1b[20;2$y\x1b[4;2$y\x1b[999;0$y"
            );
        }
    }
}

#[test]
fn reverse_index_preserves_pending_wrap_at_margin() {
    for (y, next, x) in [(1, 1, 3), (2, 3, 1), (3, 2, 3), (5, 4, 3)] {
        let mut s = Screen::new(4, 5);
        Parser::new().advance(&mut s, format!("\x1b[2;4r\x1b[{y};1Habcd\x1bMX").as_bytes());
        assert_eq!((s.x, s.y), (x, next - 1));
    }
}

#[test]
fn block_copy_is_direction_independent() {
    let mut s = Screen::new(4, 4);
    Parser::new().advance(&mut s, b"abcd\r\nefgh\r\nijkl");
    for (l, r, expected) in [
        (3, 3, "d\nh\nl"),
        (1, 3, "bcd\nfgh\njkl"),
        (0, 0, "a\ne\ni"),
    ] {
        for endpoints in [(l, 8 + r), (8 + r, l), (r, 8 + l), (8 + l, r)] {
            s.select_absolute(Some(endpoints), true);
            assert_eq!(s.selected(), expected);
        }
    }
}

#[test]
fn wrapped_spaces_and_blank_lines_survive_copy() {
    for cols in 3..=11 {
        let mut s = Screen::new(cols, 10);
        Parser::new().advance(&mut s, b"ab   cd  ef\r\n\r\nend");
        s.select(Some((0, cols * 10 - 1)));
        assert_eq!(s.selected(), "ab   cd  ef\n\nend");
        s.select_absolute(Some(s.unit(2, 3)), false);
        assert_eq!(s.selected(), "ab   cd  ef");
        s.resize(7, 10);
        assert_eq!(s.selected(), "ab   cd  ef");
    }
}

#[test]
fn tab_padding_survives_reflow_and_edits() {
    for (edit, expected) in [
        ("", "abc\tZ"),
        ("\x1b[1;5H  Q", "abc\t  Q Z"),
        ("\x1b[1;4H!", "abc!    Z"),
    ] {
        let mut s = Screen::new(20, 8);
        let mut p = Parser::new();
        p.advance(&mut s, b"abc\tZ");
        p.advance(&mut s, edit.as_bytes());
        for cols in [20, 4, 3, 2, 5, 20] {
            s.resize(cols, 8);
            s.select(Some((0, 8 * cols - 1)));
            assert_eq!(s.selected(), expected, "{cols} columns, {edit:?}");
            #[cfg(feature = "desktop")]
            {
                let mut text = String::new();
                s.visit_text(0, 8, |_, c| text.push(c));
                assert_eq!(text.trim_end(), expected);
            }
        }
    }
}

#[cfg(feature = "history")]
#[test]
fn split_tab_in_scrollback() {
    let mut s = Screen::new(20, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"a\t  \r\nb\r\nc\r\nd");
    for cols in [3, 5, 20] {
        s.resize(cols, 3);
        s.select_absolute(Some((0, usize::MAX)), false);
        assert_eq!(s.selected(), "a\t  \nb\nc\nd");
    }
}

#[test]
fn combining_mark_across_soft_wrap_damages_base_row() {
    for (text, col) in [("abcdefghij", 7), ("abcdef界ij", 6), ("abcdefg界", 6)] {
        for cut in 0..=2 {
            let mut s = Screen::new(8, 3);
            let mut p = Parser::new();
            p.advance(&mut s, text.as_bytes());
            p.advance(&mut s, b"\r");
            s.dirty.fill(false);
            let acute = "\u{301}".as_bytes();
            p.advance(&mut s, &acute[..cut]);
            p.advance(&mut s, &acute[cut..]);
            assert_eq!(s.row(0)[col].mark, '\u{301}', "{text}");
            assert_eq!(s.dirty, [true, false, false]);
            assert_eq!((s.x, s.y, s.wrap_pending()), (0, 1, false));
        }
    }
    let mut s = Screen::new(8, 3);
    Parser::new().advance(&mut s, "abcdefgh\r\n\u{301}".as_bytes());
    assert_eq!(s.row(0)[7].mark, '\0');
}

#[test]
fn text_area_cell_and_grid_size_queries() {
    let query = b"\x1b[14t\x1b[16t\x1b[18t\x1b[14;2t\x1b[?16t";
    let ui = trout::appearance();
    for cut in 0..=query.len() {
        let mut p = Parser::new();
        let mut s = Screen::new(81, 24);
        for (width, height) in [(81, 24), (12, 5)] {
            s.resize(width, height);
            p.advance(&mut s, &query[..cut]);
            p.advance(&mut s, &query[cut..]);
            assert_eq!(
                s.replies,
                format!(
                    "\x1b[4;{};{}t\x1b[6;{};{}t\x1b[8;{height};{width}t",
                    height * ui.pitch,
                    width * ui.width,
                    ui.pitch,
                    ui.width
                )
                .as_bytes()
            );
            s.replies.clear();
        }
    }
}

#[test]
fn word_selection_clamps_stale_coordinates_after_resize() {
    let mut s = Screen::new(80, 24);
    s.resize(8, 3);
    for pos in [0, 8, 16, 80 * 24 - 1, usize::MAX] {
        let (a, b) = s.unit(pos, 2);
        assert!(a <= b && b < 24);
        s.select_absolute(Some((a, b)), false);
        assert_eq!(s.selected(), "");
    }
}

#[cfg(feature = "history")]
#[test]
fn scroll_up_and_resize_preserve_browsed_output() {
    let mut s = Screen::new(10, 3);
    let mut p = Parser::new();
    p.advance(&mut s, b"one\r\ntwo\r\n$ \x1b[2S\x1b[2A");
    assert_eq!(s.history_len(), 2);
    s.browse(2);
    for (w, h) in [(10, 6), (4, 4), (12, 8)] {
        s.resize(w, h);
        assert!(s.offset() <= s.history_len());
        s.select_absolute(Some((0, usize::MAX)), false);
        assert_eq!(s.selected(), "one\ntwo\n$ ");
    }
}

#[test]
fn deleting_leading_wide_characters_preserves_cell_pairs() {
    for n in [1, 2, 3, 65535] {
        let mut s = Screen::new(8, 2);
        Parser::new().advance(&mut s, format!("界界ab\r\x1b[{n}P").as_bytes());
        let mut tail = false;
        for c in s.row(0) {
            assert_eq!(c.ch == '\0', tail);
            tail = c.wide;
        }
        assert!(!tail);
    }
}

#[test]
fn cursor_follows_text_on_narrowing() {
    let mut s = Screen::new(20, 5);
    let mut p = Parser::new();
    p.advance(&mut s, b"$ ls\r\nABCDEFGHIJKLMNOPQRST\x1b[2;6H\x1b7");
    for w in [12, 7, 6, 20] {
        s.resize(w, 5);
        assert_eq!(s.row(s.y)[s.x].ch, 'F');
        p.advance(&mut s, b"\x1b[H\x1b8");
        assert_eq!(s.row(s.y)[s.x].ch, 'F');
    }
}

#[test]
fn custom_tab_stop_preserves_default_stops() {
    for (input, col) in [
        ("\x1b[1;30H\x1b[g\r\t", 8),
        ("\x1b[1;4H\x1bH\r\t", 3),
        ("\x1b[1;4H\x1bH\r\t\t", 8),
        ("\x1b[3g\t", 39),
    ] {
        let mut s = Screen::new(40, 2);
        Parser::new().advance(&mut s, input.as_bytes());
        assert_eq!(s.x, col);
    }
}

#[cfg(feature = "history")]
#[test]
fn reflow_preserves_saved_cursor_when_rows_below_overflow() {
    let mut s = Screen::new(92, 23);
    let mut p = Parser::new();
    for _ in 0..12 {
        p.advance(&mut s, &[b'a'; 89]);
        p.advance(&mut s, b"\r\n");
    }
    p.advance(
        &mut s,
        b"\r\n---\r\n$ input\r\n---\r\nstatus\x1b[15;3H\x1b7",
    );
    s.resize(88, 23);
    assert_eq!(s.row(s.y)[s.x].ch, 'i');
    p.advance(&mut s, b"\x1b[H\x1b8");
    assert_eq!(s.row(s.y)[s.x].ch, 'i');
}

#[test]
fn clamp_bottom_margin_before_validating_region() {
    let mut s = Screen::new(10, 6);
    let mut p = Parser::new();
    p.advance(&mut s, b"abc\x1b[5;99r");
    assert_eq!((s.x, s.y), (0, 0));
    p.advance(&mut s, b"\x1b[?6h\x1b[2;4H");
    for invalid in ["6;99", "7;8", "5;5", "4;3"] {
        p.advance(&mut s, format!("\x1b[{invalid}r").as_bytes());
        assert_eq!((s.x, s.y), (3, 5));
    }
    p.advance(&mut s, b"\x1b[H");
    assert_eq!(s.y, 4);
}

#[test]
fn insert_mode_tracks_selector_width_across_writes() {
    for (cluster, width) in [("❤️", 2), ("⌚\u{fe0e}", 1)] {
        for cut in 0..=cluster.len() {
            for suffix in ["bcd", "界d"] {
                let mut s = Screen::new(6, 2);
                let mut p = Parser::new();
                p.advance(&mut s, format!("a{suffix}\x1b[2G\x1b[4h").as_bytes());
                p.advance(&mut s, &cluster.as_bytes()[..cut]);
                p.advance(&mut s, &cluster.as_bytes()[cut..]);
                assert_eq!(s.x, 1 + width);
                s.select(Some((0, 5)));
                assert_eq!(s.selected(), format!("a{cluster}{suffix}"));
            }
        }
    }
}

#[test]
fn shrinking_insert_restores_the_clipped_right_edge() {
    let cluster = "⌚\u{fe0e}";
    for (suffix, kept) in [
        ("bcd", "bcd"),
        ("bcde", "bcd"),
        ("bc ", "bc "),
        ("b界", "b界"),
        ("b界e", "b界"),
        ("bc界", "bc"),
        ("bce\u{301}", "bce\u{301}"),
    ] {
        for split in 0..=cluster.len() {
            let mut s = Screen::new(5, 2);
            let mut p = Parser::new();
            p.advance(
                &mut s,
                format!("a\x1b[1;31m{suffix}\x1b[m\x1b[2G\x1b[4h").as_bytes(),
            );
            let before = s.row(0).to_vec();
            p.advance(&mut s, &cluster.as_bytes()[..split]);
            p.advance(&mut s, &cluster.as_bytes()[split..]);
            assert_eq!((s.x, s.y, s.wrap_pending()), (2, 0, false));
            if suffix != "bc界" {
                assert_eq!(&s.row(0)[2..], &before[1..4], "{suffix:?} split {split}");
            }
            s.select(Some((0, 4)));
            assert_eq!(s.selected(), format!("a{cluster}{kept}"));
        }
    }
}

#[cfg(feature = "history")]
#[test]
fn primary_reflow_through_one_column() {
    for text in ["label", "a界bc", "   界e\u{301}", "ab界界c"] {
        let mut s = Screen::new(12, 4);
        let mut p = Parser::new();
        p.advance(&mut s, format!("{text}\r\nz").as_bytes());
        for width in [4, 1, 1, 12] {
            s.resize(width, 4);
            for y in 0..s.rows {
                let mut trail = false;
                for cell in s.row(y) {
                    assert_eq!(trail, cell.ch == '\0');
                    trail = cell.wide;
                }
                assert!(!trail);
            }
            s.select_absolute(Some((0, usize::MAX)), false);
            assert_eq!(s.selected(), format!("{text}\nz"), "{width} cols");
        }
        assert_eq!(
            s.row(0).iter().filter(|c| c.wide).count(),
            text.matches('界').count()
        );
    }
}

#[cfg(feature = "history")]
#[test]
fn indexing_above_a_footer_preserves_history_and_selection() {
    for op in ["\n", "\x1bD", "\x1b[S"] {
        let mut s = Screen::new(8, 4);
        let mut p = Parser::new();
        p.advance(&mut s, b"one\r\ntwo\r\nthree\r\nfooter\x1b[1;3r\x1b[3;1H");
        s.select(Some((24, 29)));
        p.advance(&mut s, op.as_bytes());
        assert_eq!(s.history_len(), 1);
        assert_eq!(s.selected(), "footer");
        s.select_absolute(Some((0, 2)), false);
        s.browse(1);
        p.advance(&mut s, b"\x1b[2S");
        assert_eq!(s.offset(), 3);
        assert_eq!(s.selected(), "one");
        assert_eq!(row(&s, 3), "footer");
        p.advance(&mut s, b"\x1b[H\x1b[M\x1b[T\x1b[?1049h\x1b[1;3r\x1b[S");
        assert_eq!(s.history_len(), 0);
        p.advance(&mut s, b"\x1b[?1049l");
        assert_eq!(s.history_len(), 3);
    }
}

#[cfg(all(feature = "history", feature = "graphemes"))]
#[test]
fn erased_page_does_not_join_wrapped_history_on_resize() {
    for input in [
        "12345678901234567890123456",
        "\x1b]66;s=2;ab\x07\x1b]66;s=2;ab\x07\x1b]66;s=2;ab\x07",
    ] {
        for erase in ["\x1b[J", "\x1b[2J"] {
            let mut s = Screen::new(5, 5);
            let mut p = Parser::new();
            p.advance(&mut s, input.as_bytes());
            assert!(s.history_len() > 0);
            p.advance(&mut s, format!("\x1b[H{erase}").as_bytes());
            for (cols, rows) in [(5, 7), (7, 7), (3, 4)] {
                s.resize(cols, rows);
                assert_eq!((s.x, s.y), (0, 0), "{input:?} {erase:?}");
                assert_eq!(row(&s, s.y), "");
                assert!(s.history_len() > 0);
            }
        }
    }
}

#[test]
fn emoji_selector_only_widens_eligible_symbols() {
    for (symbols, width) in [("ℹ↩↪⌨⏏⏭⏮⏯⏱⏲⏸⏹⏺◻◼⤴⤵#*0123456789❤", 2), ("x★☆☇☟☡", 1)]
    {
        for ch in symbols.chars() {
            let mut s = Screen::new(6, 2);
            let mut p = Parser::new();
            p.advance(&mut s, ch.encode_utf8(&mut [0; 4]).as_bytes());
            p.advance(&mut s, "\u{fe0f}X".as_bytes());
            assert_eq!(s.row(0)[width].ch, 'X', "{ch}");
            assert_eq!(s.row(0)[0].wide, width == 2);
            assert_eq!(s.x, width + 1);
        }
    }
}

#[test]
fn reset_preserves_replies_already_queued_for_the_pty() {
    let input = b"\x1b[?1000;2004h\x1b[2;4H\x1b[6n\x1bc\x1b[6n";
    for split in 0..=input.len() {
        let mut s = Screen::new(8, 3);
        let mut p = Parser::new();
        let mut sent = Vec::new();
        for chunk in [&input[..split], &input[split..]] {
            p.advance(&mut s, chunk);
            sent.append(&mut s.replies);
        }
        assert_eq!(sent, b"\x1b[2;4R\x1b[1;1R", "split {split}");
        assert_eq!(s.mouse, 0);
        assert!(!s.bracketed);
    }
}

#[test]
fn relative_vertical_position_uses_page_except_in_origin_mode() {
    for (mode, limit) in [("", 5), ("\x1b[?6h", 3)] {
        for from in [1, 2, 3] {
            let input = format!("\x1b[2;4r{mode}\x1b[{from};3H\x1b[65535e");
            for split in 0..=input.len() {
                let mut s = Screen::new(8, 6);
                let mut p = Parser::new();
                p.advance(&mut s, &input.as_bytes()[..split]);
                p.advance(&mut s, &input.as_bytes()[split..]);
                assert_eq!((s.x, s.y), (2, limit));
            }
        }
    }
}

#[test]
fn reverse_video_does_not_swap_erase_background() {
    for op in ["2X", "K", "J", "2K", "2J", "P", "@"] {
        let mut s = Screen::new(6, 2);
        let mut p = Parser::new();
        p.advance(
            &mut s,
            format!("abcdef\r\x1b[38;2;255;0;0;48;2;0;255;0;7m\x1b[{op}").as_bytes(),
        );
        let cell = s.row(0)[if op == "P" { 5 } else { 0 }];
        assert_eq!((cell.ch, cell.bg), (' ', 0x00ff00), "{op}");
        p.advance(&mut s, b"x");
        assert_eq!((s.row(0)[0].fg, s.row(0)[0].bg), (0x00ff00, 0xff0000));
    }
}

#[test]
fn edits_beyond_the_right_margin_leave_delayed_wrap_intact() {
    for op in ["@", "1P", "2@", "65535P", "X", "3X"] {
        for text in ["abcd", "ab界"] {
            let mut s = Screen::new(4, 2);
            let mut p = Parser::new();
            p.advance(&mut s, text.as_bytes());
            let line = s.row(0).to_vec();
            p.advance(&mut s, format!("\x1b[{op}").as_bytes());
            assert!(s.wrap_pending());
            assert_eq!(s.row(0), line, "{op} {text}");
            p.advance(&mut s, b"Z");
            assert_eq!(row(&s, 1), "Z");
        }
    }
}

#[test]
fn text_selector_narrows_default_emoji_squares() {
    for base in ["◽", "◾"] {
        for selector in ["", "\u{fe0e}", "\u{fe0f}"] {
            let mut s = Screen::new(8, 2);
            let mut p = Parser::new();
            p.advance(&mut s, base.as_bytes());
            assert_eq!(s.x, 2);
            p.advance(&mut s, selector.as_bytes());
            p.advance(&mut s, b"X");
            let width = if selector == "\u{fe0e}" { 1 } else { 2 };
            assert_eq!(s.row(0)[width].ch, 'X');
            assert_eq!(s.x, width + 1);
        }
    }
}

#[cfg(feature = "graphemes")]
#[test]
fn scaled_selector_advance_matches_complete_cluster() {
    for cluster in ["◽\u{fe0e}", "◾\u{fe0e}", "ℹ\u{fe0f}", "★\u{fe0f}"] {
        let (base, selector) = cluster.split_at(cluster.chars().next().unwrap().len_utf8());
        let mut a = Screen::new(10, 4);
        let mut b = Screen::new(10, 4);
        Parser::new().advance(&mut a, format!("\x1b]66;s=2;{cluster}\x07").as_bytes());
        Parser::new().advance(
            &mut b,
            format!("\x1b]66;s=2;{base}\x07{selector}").as_bytes(),
        );
        assert_eq!((a.x, a.y), (b.x, b.y), "{cluster}");
        for y in 0..2 {
            for (c, d) in a.row(y).iter().zip(b.row(y)) {
                assert_eq!((c.ch, c.tile()), (d.ch, d.tile()), "{cluster}");
            }
        }
    }
}

#[test]
fn latin_runs_and_repeated_sgr_match_split_reads() {
    let input = "\x1b[1;38;5;144mÀéøçàèñßùπ\x1b[0m\x1b[1;38;5;144mÊÇÊÇÊÇÊÇ\x1b[0123D\x1b[6n";
    for cols in [7, 8, 9, 16, 48] {
        let read = |n| {
            let mut s = Screen::new(cols, 4);
            let mut p = Parser::new();
            for chunk in input.as_bytes().chunks(n) {
                p.advance(&mut s, chunk);
            }
            let grid: Vec<_> = (0..4).map(|y| s.row(y).to_vec()).collect();
            (grid, s.x, s.y, s.replies)
        };
        let baseline = read(1);
        for n in 2..=input.len() {
            assert_eq!(read(n), baseline, "cols {cols} chunk {n}");
        }
    }
}
