use std::process::{Command, Stdio};
use trout::Screen;
pub struct Target {
    pub start: usize,
    pub end: usize,
    pub value: String,
    pub label: char,
}
pub fn is_url(s: &str) -> bool {
    ["https://", "http://", "www."]
        .iter()
        .any(|p| s.starts_with(p) && s.len() > p.len())
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}
pub fn open_url(s: &str) -> bool {
    if !is_url(s) {
        return false;
    }
    let url = if s.starts_with("www.") {
        format!("https://{s}")
    } else {
        s.to_owned()
    };
    spawn(Command::new("xdg-open").arg(url))
}
fn spawn(cmd: &mut Command) -> bool {
    if let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        let _ = std::thread::Builder::new()
            .name("trout-open".into())
            .spawn(move || {
                let _ = child.wait();
            });
        true
    } else {
        false
    }
}
fn token(s: &str) -> Option<&str> {
    let mut v = s.trim_start_matches(['(', '[', '{', '\'']);
    // Delimiters can be nested in any order around a wrapped URL.
    let mut excess = [('(', ')'), ('[', ']'), ('{', '}')]
        .map(|(l, r)| (r, v.matches(r).count().saturating_sub(v.matches(l).count())));
    while let Some(c) = v.chars().next_back() {
        if let Some((_, n)) = excess.iter_mut().find(|(r, n)| c == *r && *n != 0) {
            *n -= 1;
        } else if !".,;:!?'".contains(c) {
            break;
        }
        v = &v[..v.len() - c.len_utf8()];
    }
    (is_url(v)
        || v.contains('.') && file_position(v).1.is_some() && !v.contains("://")
        || v.contains('/') && !v.contains("://") && v.len() > 1)
        .then_some(v)
}
pub fn visible(s: &Screen) -> Vec<Target> {
    let mut list = Vec::new();
    let mut text = String::new();
    let mut pos = Vec::new();
    let base = s.view_base();
    let mut add = |a: usize, b: usize, value: &str| {
        if list.len() < 26 && !list.iter().any(|t: &Target| t.start == a) {
            list.push(Target {
                start: a,
                end: b,
                value: value.into(),
                label: (b'a' + list.len() as u8) as char,
            })
        }
    };
    for y in 0..s.rows {
        let row = s.view_row(y);
        let mut x = 0;
        while x < row.len() {
            let id = row[x].link;
            let start = x;
            x += 1;
            if id != 0 {
                while x < row.len() && row[x].link == id {
                    x += 1
                }
                if let Some(link) = s.link_at(start, y)
                    && is_url(link)
                {
                    add(y * s.cols + start, y * s.cols + x - 1, link)
                }
            }
        }
    }
    let first = base / s.cols;
    let mut push = |i: usize, c: char| {
        if c.is_whitespace() || "<>\"`".contains(c) {
            if text.len() <= 4096
                && let Some(v) = token(&text)
            {
                let start = v.as_ptr() as usize - text.as_ptr() as usize;
                add(pos[start], pos[start + v.len() - 1], v);
            }
            text.clear();
            pos.clear();
        } else if text.len() <= 4096 {
            text.push(c);
            pos.resize(text.len(), i - base);
        }
    };
    s.visit_text(first, first + s.rows, &mut push);
    push(base, ' ');
    list
}
pub fn at(s: &Screen, x: usize, y: usize) -> Option<Target> {
    if x >= s.cols || y >= s.rows {
        return None;
    }
    let i = y * s.cols + x;
    if let Some(link) = s.link_at(x, y)
        && is_url(link)
    {
        let row = s.view_row(y);
        let (mut l, mut r) = (x, x);
        while l > 0 && row[l - 1].link == row[x].link {
            l -= 1
        }
        while r + 1 < row.len() && row[r + 1].link == row[x].link {
            r += 1
        }
        return Some(Target {
            start: y * s.cols + l,
            end: y * s.cols + r,
            value: link.into(),
            label: ' ',
        });
    }
    if s.view_row(y).get(x)?.ch.is_whitespace() {
        return None;
    }
    let base = s.view_base();
    let (a, b) = s.unit(base + i, 3);
    let mut text = String::new();
    let mut pos = Vec::new();
    let mut found = None;
    let mut push = |j: usize, c: char| {
        if found.is_some() {
            return;
        }
        if c.is_whitespace() || "<>\"`".contains(c) {
            if text.len() <= 4096
                && let Some(v) = token(&text)
            {
                let off = v.as_ptr() as usize - text.as_ptr() as usize;
                let (start, end) = (pos[off], pos[off + v.len() - 1]);
                if (start..=end).contains(&(base + i)) {
                    found = Some(Target {
                        start: start.saturating_sub(base),
                        end: end - base,
                        value: v.into(),
                        label: ' ',
                    })
                }
            }
            text.clear();
            pos.clear()
        } else if text.len() <= 4096 {
            text.push(c);
            pos.resize(text.len(), j)
        }
    };
    s.visit_text(
        a.max((base + i).saturating_sub(4097)) / s.cols,
        b.min(base + i + 4097) / s.cols + 1,
        &mut push,
    );
    push(0, ' ');
    found
}

// Treat a drop as quoted data. Never paste newlines, controls or remote URIs.
pub fn quote_paths(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = String::new();
    for line in std::str::from_utf8(bytes)
        .ok()?
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let path = line.strip_prefix("file://")?;
        let path = path
            .strip_prefix("localhost/")
            .map(|v| &path[path.len() - v.len() - 1..])
            .unwrap_or(path);
        if !path.starts_with('/') {
            return None;
        }
        let path = trout::decode_uri(path)?;
        if !out.is_empty() {
            out.push(' ')
        }
        out.push('\'');
        for c in path.chars() {
            match c {
                '\\' => out.push_str("'\\\\'"),
                '\'' => out.push_str("'\\''"),
                _ => out.push(c),
            }
        }
        out.push('\'');
    }
    (!out.is_empty()).then(|| out.into_bytes())
}

pub fn launch_window(pid: u32, cwd: Option<&std::path::Path>, target: Option<&str>) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut cmd = Command::new(exe);
    // Prefer the local shell's actual directory over terminal-supplied OSC 7.
    let dir = std::fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .filter(|p| p.is_dir())
        .or_else(|| {
            cwd.filter(|p| p.is_absolute() && p.is_dir())
                .map(Into::into)
        })
        .or_else(|| std::env::current_dir().ok());
    let Some(dir) = dir else { return false };
    cmd.current_dir(&dir);
    if let Some(value) = target {
        let (path, line) = file_position(value);
        let path = if let Some(rest) = path.strip_prefix("~/") {
            let Some(home) = std::env::var_os("HOME") else {
                return false;
            };
            std::path::PathBuf::from(home).join(rest)
        } else {
            dir.join(path)
        };
        let Ok(path) = path.canonicalize() else {
            return false;
        };
        if !path.is_file() {
            return false;
        }
        let editor = std::env::var_os("TROUT_EDITOR")
            .or_else(|| std::env::var_os("EDITOR"))
            .unwrap_or_else(|| "vi".into());
        cmd.arg("--").arg(editor);
        if let Some(n) = line {
            cmd.arg(format!("+{n}"));
        }
        cmd.arg("--").arg(path);
    }
    spawn(&mut cmd)
}
fn file_position(s: &str) -> (&str, Option<u32>) {
    let number = |v: &str| v.parse::<u32>().ok().filter(|n| *n > 0);
    if let Some((path, n)) = s.rsplit_once(':')
        && let Some(line) = number(n)
    {
        if let Some((file, n)) = path.rsplit_once(':')
            && let Some(line) = number(n)
        {
            return (file, Some(line));
        }
        return (path, Some(line));
    }
    (s, None)
}
#[test]
fn line_numbers_are_data() {
    assert_eq!(file_position("src/main.rs:23:5"), ("src/main.rs", Some(23)));
    assert_eq!(file_position("src/a:!"), ("src/a:!", None));
}

#[test]
fn wrapped_hint_delimiters_and_limits() {
    for data in [
        "[https://a.org/x]",
        "([https://a.org/x])",
        "([https://a.org/x.])!",
        "\x1b[31m1\x1b[m https://a.org/x",
    ] {
        let mut s = Screen::new(8, 6);
        trout::Parser::new().advance(&mut s, format!("{data}\r\nnext").as_bytes());
        let list = visible(&s);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].value, "https://a.org/x");
        assert_eq!(at(&s, 3, 0).unwrap().value, list[0].value);
    }
    let mut s = Screen::new(100, 50);
    trout::Parser::new().advance(
        &mut s,
        format!("https://a.org/{} https://b.org", "a".repeat(4096)).as_bytes(),
    );
    let list = visible(&s);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].value, "https://b.org");
    assert!(at(&s, 3, 0).is_none());
}
