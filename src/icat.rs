//! PNG preview sender. One 4096-byte Kitty packet payload at a time.
use std::io::{Read, Write};
use std::os::fd::AsRawFd;

// Preserve native size when possible. Reserve a row for the returning prompt.
fn fit(w: u32, h: u32, ws: libc::winsize) -> Option<(u32, u32)> {
    let (cols, rows) = (u32::from(ws.ws_col), u32::from(ws.ws_row));
    let (pw, ph) = (u32::from(ws.ws_xpixel), u32::from(ws.ws_ypixel));
    if cols == 0 || rows < 2 || pw == 0 || ph == 0 {
        return None;
    }
    let available = ph * (rows - 1) / rows;
    if w <= pw && h <= available {
        return None;
    }
    let scale = (pw as f64 / w as f64).min(available as f64 / h as f64);
    let cells = |n: u32, max: u32, px: u32| {
        ((n as f64 * scale * max as f64 / px as f64).round() as u32).max(1)
    };
    Some((
        cells(w, cols, pw).min(cols),
        cells(h, rows, ph).min(rows - 1),
    ))
}

fn encode(input: &[u8], out: &mut [u8; 4096]) -> usize {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    for (src, dst) in input.chunks(3).zip(out.as_chunks_mut::<4>().0.iter_mut()) {
        let mut word = [0; 4];
        word[1..=src.len()].copy_from_slice(src);
        let value = u32::from_be_bytes(word);
        for (i, ch) in dst.iter_mut().enumerate() {
            *ch = if i > src.len() {
                b'='
            } else {
                TABLE[((value >> (18 - 6 * i)) & 63) as usize]
            };
        }
    }
    input.len().div_ceil(3) * 4
}
pub fn send(path: std::ffi::OsString) -> crate::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut remaining = file.metadata()?.len();
    if !(24..=8 << 20).contains(&remaining) {
        return Err("expected a PNG up to 8 MiB".into());
    }
    let mut input = [0; 3072];
    let mut payload = [0; 4096];
    let mut stdout = std::io::stdout().lock();
    let mut first = true;
    while remaining != 0 {
        let n = input.len().min(remaining as usize);
        file.read_exact(&mut input[..n])?;
        remaining -= n as u64;
        if first {
            let width = u32::from_be_bytes(input[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(input[20..24].try_into().unwrap());
            if &input[..8] != b"\x89PNG\r\n\x1a\n"
                || &input[12..16] != b"IHDR"
                || !(1..=2_097_152).contains(&(width as u64 * height as u64))
            {
                return Err("expected a PNG up to 2,097,152 pixels".into());
            }
            stdout.write_all(b"\x1b_Ga=T,f=100,t=d,q=2,")?;
            let mut size = libc::winsize {
                ws_col: 0,
                ws_row: 0,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            // stdout remains locked and the kernel writes a winsize on success.
            if unsafe { libc::ioctl(stdout.as_raw_fd(), libc::TIOCGWINSZ, &mut size) } == 0
                && let Some((cols, rows)) = fit(width, height, size)
            {
                write!(stdout, "c={cols},r={rows},")?;
            }
            first = false;
        } else {
            stdout.write_all(b"\x1b_G")?;
        }
        stdout.write_all(if remaining == 0 { b"m=0;" } else { b"m=1;" })?;
        let len = encode(&input[..n], &mut payload);
        stdout.write_all(&payload[..len])?;
        stdout.write_all(b"\x1b\\")?;
        stdout.flush()?;
    }
    stdout.write_all(b"\r\n")?;
    Ok(())
}
#[test]
fn packet_boundaries() {
    let mut buf = [0; 4096];
    for (s, encoded) in [("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
        let n = encode(s.as_bytes(), &mut buf);
        assert_eq!(&buf[..n], encoded.as_bytes());
    }
    assert_eq!(encode(&[255; 3072], &mut buf), 4096);
    assert!(buf.iter().all(|b| *b == b'/'));
}

#[test]
fn scale_only_down_to_viewport() {
    let ws = libc::winsize {
        ws_col: 80,
        ws_row: 24,
        ws_xpixel: 800,
        ws_ypixel: 600,
    };
    assert_eq!(fit(128, 128, ws), None);
    assert_eq!(fit(1600, 800, ws), Some((80, 16)));
    assert_eq!(fit(1150, 1150, ws), Some((58, 23)));
}
