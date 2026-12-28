#![cfg(feature = "desktop")]
use trout::{Parser, Screen};

#[test]
fn fish_markers_survive_el_history_and_zoom() {
    let mut s = Screen::new(20, 4);
    let mut parser = Parser::new();
    let bytes = b"\x1b]133;A;click_events=1\x07> \x1b]133;B\x07echo one; echo two\r\n\x1b]133;C;cmdline_url=echo%20one%3B%20echo%20two\x07one\r\ntwo\r\n\x1b]133;D;0\x07X  \r\x1b[K\x1b]133;A\x07> ";
    for b in bytes.chunks(2) {
        parser.advance(&mut s, b)
    }
    assert_eq!(s.last_command(), "echo one; echo two");
    assert_eq!(parser.completed.unwrap().1, 0);
    assert!(s.select_output());
    assert_eq!(s.selected(), "one\ntwo");
    parser.advance(&mut s, b"\r\n\r\n\r\n\r\n");
    let newer = s.jump_prompt(None, true).unwrap();
    let older = s.jump_prompt(Some(newer), true).unwrap();
    assert_eq!(s.jump_prompt(Some(older), false), Some(newer));
    s.zoom_grid(10, 4);
    assert!(s.select_output());
    assert_eq!(s.selected(), "one\ntwo");
    assert_eq!(s.last_command(), "echo one; echo two");
}

#[test]
fn streaming_matches_cross_only_soft_wraps() {
    let mut s = Screen::new(5, 2);
    let mut p = Parser::new();
    p.advance(&mut s, "xxxCafé\r\nabc\r\ndef\r\naaaa".as_bytes());
    let find = |q| {
        let mut hits = vec![];
        s.matches(q, |a, b| hits.push((a, b)));
        hits
    };
    assert_eq!(find("café"), [(3, 6)]);
    assert!(find("cde").is_empty());
    assert_eq!(find("aa").len(), 3);
}

#[test]
fn title_bell_and_command_sanitization() {
    let mut s = Screen::new(20, 3);
    let mut p = Parser::new();
    p.advance(
        &mut s,
        b"\x1b]2;running\x1b\\\x1b]133;C;cmdline_url=bad%0a\x07",
    );
    assert_eq!(p.title.as_deref(), Some("running"));
    assert!(!p.bell);
    assert!(s.last_command().is_empty());
    p.advance(&mut s, b"\x07");
    assert!(p.bell);
}
