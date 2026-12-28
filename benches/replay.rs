use std::{hint::black_box, time::Instant};
use trout::{Parser, Screen};

fn main() {
    for (name, sample) in [
        (
            "ascii",
            "the quick brown trout swims upstream 1234567890\r\n",
        ),
        (
            "sgr",
            "\x1b[38;2;100;200;40mtrout\x1b[0m >>> \x1b[31merror\x1b[0m\r\n",
        ),
        ("utf8", "π ≈ 3.14159  魚  привет  café  Ω\r\n"),
        (
            "mixed",
            "trout π ≈ 3.14159  café Ω привет trout π ≈ 3.14159  café Ω привет \r\n",
        ),
        (
            "distinct",
            "π ≈ 3.14159 café Ω привет π ≈ 3.14159 café Ω привет\r\n",
        ),
        ("varied-math", "π ≈ 3.14159 café Ω привет"),
        ("varied-kana", "今日は良い天気ですね。"),
        ("wide", "今日は良い天気ですね。魚と川と小さな町。\r\n"),
        (
            "combining",
            "e\u{301} a\u{300} o\u{302} и\u{306} a\u{308} e\u{301} a\u{300} o\u{302}\r\n",
        ),
    ] {
        // Change the interior and the final field on every row to defeat
        // both exact template reuse and the numbered-prefix optimization.
        let payload = if name.starts_with("varied-") {
            (0..32000u32)
                .map(|i| {
                    let value = i.wrapping_mul(2654435761);
                    format!("{sample} {value:08x} {sample} {i:05}\r\n")
                })
                .collect()
        } else if name == "distinct" {
            (0..32000).map(|i| format!("{i:08} {sample}")).collect()
        } else {
            sample.repeat(32000)
        };
        let mut times = Vec::new();
        let mut screen = Screen::new(120, 36);
        let mut parser = Parser::new();
        for _ in 0..11 {
            let start = Instant::now();
            for bytes in payload.as_bytes().chunks(16384) {
                parser.advance(&mut screen, black_box(bytes))
            }
            black_box(&screen);
            times.push(start.elapsed());
        }
        times.sort_unstable();
        println!(
            "{name} {:.1} MiB/s",
            payload.len() as f64 / 1048576. / times[5].as_secs_f64()
        );
    }
}
