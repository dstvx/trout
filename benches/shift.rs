//! Headless ICH/DCH latency. Build against each libtrout with rustc -O.
use std::{hint::black_box, time::Instant};
use trout::{Parser, Screen};
fn main() {
    for cols in [80, 240, 1024] {
        let mut s = Screen::new(cols, 2);
        let mut p = Parser::new();
        p.advance(&mut s, "x界".repeat(cols / 3).as_bytes());
        p.advance(&mut s, format!("\x1b[1;{}H", cols / 2).as_bytes());
        let mut times = vec![];
        for _ in 0..11 {
            let start = Instant::now();
            for _ in 0..20000 {
                p.advance(&mut s, black_box(b"\x1b[@\x1b[P"));
            }
            black_box(&s);
            times.push(start.elapsed().as_nanos() / 40000);
        }
        times.sort_unstable();
        println!("{cols} columns {} ns/edit", times[5]);
    }
}
