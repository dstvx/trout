//! Streaming parser for the sequences implemented by Screen.
//! Unsupported control strings are skipped without retaining their payload.
use crate::Screen;

#[derive(Default, Clone)]
pub(crate) struct Params {
    values: [u16; 32],
    last: usize,
    joins: u32,
}
impl Params {
    pub(super) fn single(&self) -> bool {
        self.last == 0
    }
    pub fn iter(&self) -> impl Iterator<Item = &[u16]> {
        let mut i = 0;
        std::iter::from_fn(move || {
            if i > self.last {
                return None;
            }
            let start = i;
            while i < self.last && self.joins & (1 << i) != 0 {
                i += 1
            }
            i += 1;
            Some(&self.values[start..i])
        })
    }
}

#[derive(Default, Clone, Copy)]
enum State {
    #[default]
    Ground,
    Escape,
    Intermediate(u8),
    Csi,
    CursorStyle,
    SoftReset,
    ModeQuery,
    Ignore,
    String(u8),
    Terminate(u8),
}

#[derive(Default)]
pub struct Parser {
    #[cfg(feature = "vector-parser")]
    sgr: LastSgr,
    #[cfg(feature = "notifications")]
    notification: Option<(String, String)>,
    #[cfg(feature = "desktop")]
    pub title: Option<String>,
    #[cfg(feature = "desktop")]
    pub clipboard: Option<String>,
    #[cfg(feature = "desktop")]
    pub cwd: Option<std::path::PathBuf>,
    #[cfg(feature = "desktop")]
    pub bell: bool,
    #[cfg(feature = "desktop")]
    started_command: Option<std::time::Instant>,
    #[cfg(feature = "desktop")]
    pub completed: Option<(u64, i32)>,
    dec_space: bool,
    state: State,
    params: Params,
    private: u8,
    string: Vec<u8>,
    overflow: bool,
    started: bool,
    utf: [u8; 4],
    len: usize,
    need: usize,
}
impl Parser {
    pub fn from_env() -> Self {
        Self {
            dec_space: std::env::var_os("TROUT_DEC_BLANK").is_some_and(|v| v == "space"),
            ..Self::default()
        }
    }
    pub fn new() -> Self {
        Self::default()
    }
    #[cfg(feature = "notifications")]
    pub fn take_notification(&mut self) -> Option<(String, String)> {
        self.notification.take()
    }
    #[cfg(feature = "notifications")]
    fn desktop_message(&mut self) {
        let Ok(osc) = std::str::from_utf8(&self.string) else {
            return;
        };
        if osc.chars().any(char::is_control) {
            return;
        }
        let (title, body) = if let Some(body) = osc.strip_prefix("9;") {
            // Other terminals multiplex progress reports and commands on OSC 9.
            if body
                .split_once(';')
                .is_some_and(|(id, _)| id.parse::<u32>().is_ok())
            {
                return;
            }
            ("", body)
        } else if let Some(pair) = osc
            .strip_prefix("777;notify;")
            .and_then(|v| v.split_once(';'))
        {
            pair
        } else {
            return;
        };
        if title.len() > 128 || body.len() > 2048 || (title.is_empty() && body.is_empty()) {
            return;
        }
        self.notification = Some((title.into(), body.into()));
    }
    #[cold]
    #[inline(never)]
    fn finish(&mut self, _screen: &mut Screen, _kind: u8) {
        #[cfg(feature = "images")]
        if self.overflow && _kind == b'_' && self.string.first() == Some(&b'G') {
            _screen.abort_graphics();
        }
        if !self.overflow {
            if _kind == b']' {
                #[cfg(feature = "graphemes")]
                if let Some(body) = self.string.strip_prefix(b"66;") {
                    _screen.explicit_text(body);
                }
                #[cfg(feature = "desktop")]
                if let Ok(value) = std::str::from_utf8(&self.string) {
                    if let Some(title) = value
                        .strip_prefix("0;")
                        .or_else(|| value.strip_prefix("2;"))
                    {
                        self.title=Some(title.chars().filter(|c|!c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')).take(200).collect());
                    } else if let Some(uri) = value.strip_prefix("7;file://") {
                        // Remote hosts cannot set a local working directory.
                        self.cwd = None;
                        if let Some((host, path)) = uri.split_once('/')
                            && (host.is_empty() || host == "localhost" || {
                                static HOST: std::sync::OnceLock<String> =
                                    std::sync::OnceLock::new();
                                HOST.get_or_init(|| {
                                    std::fs::read_to_string("/proc/sys/kernel/hostname")
                                        .unwrap_or_default()
                                })
                                .trim()
                                    == host
                            })
                            && let Some(path) = crate::decode_uri(path)
                        {
                            self.cwd = Some(std::path::Path::new("/").join(path));
                        }
                    } else if let Some(request) = value.strip_prefix("52;") {
                        if let Some(("" | "c", payload)) = request.split_once(';')
                            && payload != "?"
                            && !payload.is_empty()
                        {
                            let mut bytes = Vec::new();
                            if crate::base64::decode(payload.as_bytes(), &mut bytes, 6144, 8192)
                                .is_ok()
                            {
                                self.clipboard =
                                    String::from_utf8(bytes).ok().filter(|s| !s.contains('\0'));
                            }
                        }
                    } else if let Some(marker) = value.strip_prefix("133;") {
                        let (tag, extra) = marker.split_once(';').unwrap_or((marker, ""));
                        _screen.shell_event(tag, extra);
                        match tag {
                            "C" => self.started_command = Some(std::time::Instant::now()),
                            "D" => {
                                if let Some(t) = self.started_command.take() {
                                    self.completed = Some((
                                        t.elapsed().as_secs(),
                                        extra.split(';').next().unwrap_or("").parse().unwrap_or(0),
                                    ));
                                }
                            }
                            _ => (),
                        }
                    }
                }
                match self.string.as_slice() {
                    b"10;?" => _screen.report_color(10, crate::FG),
                    b"11;?" => _screen.report_color(11, crate::BG),
                    _ => _screen.prompt_marker(&self.string),
                }
            }
            #[cfg(feature = "notifications")]
            if _kind == b']' {
                self.desktop_message()
            }
            #[cfg(feature = "links")]
            if _kind == b']' {
                _screen.osc(&self.string)
            }
            #[cfg(feature = "images")]
            if _kind == b'_' && self.string.first() == Some(&b'G') {
                _screen.graphics(&self.string[1..])
            }
        }
        self.state = State::Ground;
    }
    // Keep the bulk path off the instruction path of ordinary text.
    #[cfg(feature = "images")]
    #[inline(never)]
    fn apc_payload<'a>(&mut self, bytes: &'a [u8]) -> &'a [u8] {
        let n = 1 + apc_span(&bytes[1..]);
        let take = n.min(8192 - self.string.len());
        self.string.extend_from_slice(&bytes[..take]);
        self.overflow |= take < n;
        &bytes[n..]
    }

    pub fn advance(&mut self, s: &mut Screen, bytes: &[u8]) {
        use State::*;
        let mut bytes = bytes;
        while let Some((&b, rest)) = bytes.split_first() {
            if self.len == 0 && matches!(self.state, Ground) && (32..127).contains(&b) {
                let n = 1 + printable(rest);
                if s.modes.vt.charset.active() == 0 {
                    s.ascii(&bytes[..n]);
                } else {
                    for &b in &bytes[..n] {
                        let ch = s.modes.vt.charset.map(b);
                        s.print(if ch == '\u{a0}' && self.dec_space {
                            ' '
                        } else {
                            ch
                        })
                    }
                }
                bytes = &bytes[n..];
                continue;
            }
            if self.len == 0
                && matches!(self.state, Ground)
                && b >= 0xc2
                && s.modes.vt.charset.active() == 0
                && !s.modes.vt.insert
            {
                let n = s.unicode(bytes);
                if n != 0 {
                    bytes = &bytes[n..];
                    continue;
                }
            }
            #[cfg(feature = "images")]
            let current = bytes;
            bytes = rest;
            if self.len != 0 {
                if b & 0xc0 == 0x80 {
                    self.utf[self.len] = b;
                    self.len += 1;
                    if self.len == self.need {
                        let c = std::str::from_utf8(&self.utf[..self.len])
                            .ok()
                            .and_then(|v| v.chars().next());
                        s.print(c.unwrap_or(char::REPLACEMENT_CHARACTER));
                        self.len = 0;
                    }
                    continue;
                }
                self.len = 0;
                s.print(char::REPLACEMENT_CHARACTER);
            }
            if matches!(b, 0x18 | 0x1a) {
                #[cfg(feature = "images")]
                if matches!(self.state, String(b'_') | Terminate(b'_')) {
                    s.abort_graphics();
                }
                self.state = Ground;
                continue;
            }
            if let Terminate(kind) = self.state {
                if b == b'\\' {
                    self.finish(s, kind);
                    continue;
                }
                #[cfg(feature = "images")]
                if kind == b'_' {
                    s.abort_graphics();
                }
                self.state = Escape;
            }
            if let String(kind) = self.state {
                match b {
                    32.. if kind == b']'
                        && cfg!(any(
                            feature = "links",
                            feature = "notifications",
                            feature = "graphemes"
                        )) =>
                    {
                        let n = apc_span(bytes);
                        let room = 8192 - self.string.len();
                        self.overflow |= n >= room;
                        if room > 0 {
                            self.string.push(b);
                            self.string.extend_from_slice(&bytes[..n.min(room - 1)])
                        }
                        bytes = &bytes[n..];
                    }
                    27 => self.state = Terminate(kind),
                    #[cfg(feature = "images")]
                    32.. if kind == b'_' => bytes = self.apc_payload(current),
                    7 if kind == b']' => self.finish(s, kind),
                    _ if (kind == b']'
                        && (cfg!(any(
                            feature = "links",
                            feature = "notifications",
                            feature = "graphemes"
                        )) || self.string.len() < 6))
                        || (kind == b'_' && cfg!(feature = "images")) =>
                    {
                        if self.string.len() < 8192 {
                            self.string.push(b)
                        } else {
                            self.overflow = true
                        }
                    }
                    _ => (),
                }
                continue;
            }
            if b < 32 && s.modes.vt.insert {
                s.insert_edge = None;
            }
            match b {
                27 => {
                    self.state = Escape;
                    continue;
                }
                #[cfg(feature = "desktop")]
                7 => {
                    self.bell = true;
                    continue;
                }
                0..=31 => {
                    if b == 13 && matches!(self.state, Ground) && bytes.first() == Some(&10) {
                        s.x = 0;
                        s.lf();
                        bytes = &bytes[1..];
                        if s.modes.vt.charset.active() == 0
                            && !s.modes.vt.insert
                            && matches!(bytes.first(), Some(32..=126 | 0xc2..=0xf4))
                        {
                            bytes = &bytes[s.repeat_rows(bytes)..];
                        }
                    } else {
                        s.execute(b);
                    }
                    continue;
                }
                127 => continue,
                _ => (),
            }
            match self.state {
                Ground if b < 128 => s.print(b as char),
                Ground => {
                    self.need = match b {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => {
                            s.print(char::REPLACEMENT_CHARACTER);
                            continue;
                        }
                    };
                    self.utf[0] = b;
                    self.len = 1;
                }
                Escape => {
                    self.state = match b {
                        b'[' => {
                            self.started = false;
                            self.private = 0;
                            self.params.last = 0;
                            self.params.values[0] = 0;
                            self.params.joins = 0;
                            // A complete reset followed by printable text. Keep the
                            // general CSI path for fragmented and non-default character sets.
                            if matches!(bytes, [b'm', ..] | [b'0', b'm', ..]) {
                                bytes = &bytes[if bytes[0] == b'm' { 1 } else { 2 }..];
                                // Consecutive resets have the same effect as the last one.
                                while let Some(tail) = bytes
                                    .strip_prefix(b"\x1b[m")
                                    .or_else(|| bytes.strip_prefix(b"\x1b[0m"))
                                {
                                    bytes = tail
                                }
                                s.sgr_reset();
                                self.state = Ground;
                                if s.modes.vt.charset.active() == 0
                                    && matches!(bytes.first(), Some(32..=126))
                                {
                                    let n = 1 + printable(&bytes[1..]);
                                    s.ascii(&bytes[..n]);
                                    bytes = &bytes[n..];
                                }
                                continue;
                            }
                            if let Some(n) = short(s, bytes) {
                                bytes = &bytes[n..];
                                self.state = Ground;
                                continue;
                            }
                            // Most SGR and cursor commands fit in one read.
                            // Consume plain numeric fields here, retaining the
                            // streaming state at any fragment or uncommon byte.
                            #[cfg(feature = "vector-parser")]
                            let original = bytes;
                            #[cfg(feature = "vector-parser")]
                            if self.sgr.n != 0 && bytes.starts_with(&self.sgr.key[..self.sgr.n]) {
                                s.csi(&self.sgr.args, 0, 'm');
                                bytes = &bytes[self.sgr.n..];
                                self.state = Ground;
                                continue;
                            }
                            let p = &mut self.params;
                            loop {
                                let Some((&next, tail)) = bytes.split_first() else {
                                    break Csi;
                                };
                                match next {
                                    b'0'..=b'9' => {
                                        let n = &mut p.values[p.last];
                                        #[cfg(all(
                                            feature = "vector-parser",
                                            target_arch = "x86_64"
                                        ))]
                                        if *n == 0
                                            && let Some(a) = bytes.first_chunk::<4>()
                                            && a[3].is_ascii_digit()
                                            && let Some(v) = four_digits(a)
                                        {
                                            *n = v;
                                            self.started = true;
                                            bytes = &bytes[4..];
                                            continue;
                                        }
                                        *n = n
                                            .saturating_mul(10)
                                            .saturating_add((next - b'0').into());
                                    }
                                    b';' if p.last + 1 < p.values.len() => {
                                        p.last += 1;
                                        p.values[p.last] = 0;
                                    }
                                    0x40..=0x7e => {
                                        #[cfg(feature = "vector-parser")]
                                        if next == b'm'
                                            && p.last > 0
                                            && original.len() - tail.len() <= 16
                                        {
                                            let n = original.len() - tail.len();
                                            self.sgr.key[..n].copy_from_slice(&original[..n]);
                                            self.sgr.args = p.clone();
                                            self.sgr.n = n;
                                        }
                                        s.csi(p, 0, next as char);
                                        bytes = tail;
                                        break Ground;
                                    }
                                    _ => break Csi,
                                }
                                self.started = true;
                                bytes = tail;
                            }
                        }
                        b']' | b'P' | b'_' | b'^' | b'X' => {
                            self.overflow = false;
                            self.string.clear();
                            // DCS, SOS and PM all ignore their payload and
                            // have identical cancellation and ST behavior.
                            String(if matches!(b, b'P' | b'^' | b'X') {
                                b'P'
                            } else {
                                b
                            })
                        }
                        0x20..=0x2f => Intermediate(b),
                        _ => {
                            s.escape(b);
                            Ground
                        }
                    }
                }
                Intermediate(prefix) => {
                    if b >= 0x30 {
                        s.intermediate(prefix, b);
                        self.state = Ground
                    } else {
                        self.state = Intermediate(0)
                    }
                }
                Csi => {
                    let p = &mut self.params;
                    match b {
                        b'<'..=b'?' if !self.started => self.private = b,
                        b'!' if !self.started => self.state = SoftReset,
                        b' ' if self.private == 0 && p.last == 0 => self.state = CursorStyle,
                        b'$' if matches!(self.private, 0 | b'?') && p.last == 0 => {
                            self.state = ModeQuery
                        }
                        b'0'..=b'9' => {
                            let n = &mut p.values[p.last];
                            *n = n.saturating_mul(10).saturating_add((b - b'0').into());
                        }
                        b';' | b':' if p.last + 1 < p.values.len() => {
                            if b == b':' {
                                p.joins |= 1 << p.last
                            }
                            p.last += 1;
                            p.values[p.last] = 0;
                        }
                        0x40..=0x7e => {
                            s.csi(p, self.private, b as char);
                            self.state = Ground
                        }
                        _ => self.state = Ignore,
                    }
                    self.started = true;
                }
                ModeQuery => {
                    if b == b'p' {
                        s.query_mode(self.params.values[0], self.private == b'?');
                    }
                    self.state = if (0x40..=0x7e).contains(&b) {
                        Ground
                    } else {
                        Ignore
                    };
                }
                SoftReset => {
                    if b == b'p' {
                        s.soft_reset();
                    }
                    self.state = if (0x40..=0x7e).contains(&b) {
                        Ground
                    } else {
                        Ignore
                    };
                }
                CursorStyle => {
                    if b == b'q' {
                        s.cursor_style(self.params.values[0]);
                    }
                    self.state = if (0x40..=0x7e).contains(&b) {
                        Ground
                    } else {
                        Ignore
                    };
                }
                Ignore => {
                    if (0x40..=0x7e).contains(&b) {
                        self.state = Ground
                    }
                }
                Terminate(_) | String(_) => unreachable!(),
            }
        }
    }
}

fn apc_span(bytes: &[u8]) -> usize {
    let mut rest = bytes;
    while let Some((word, tail)) = rest.split_first_chunk::<8>() {
        // A byte below 32 has no high three bits. Normalise those bits
        // to bit 7 independently in each lane.
        let w = u64::from_ne_bytes(*word);
        if (w | w << 1 | w << 2) & 0x8080808080808080 != 0x8080808080808080 {
            break;
        }
        rest = tail;
    }
    bytes.len() - rest.len() + rest.iter().take_while(|&&b| b >= 32).count()
}
#[cfg(all(test, feature = "images"))]
#[test]
fn apc_stops_before_all_control_bytes() {
    for pos in 0..26 {
        for b in 0..=255 {
            let mut bytes = [255; 26];
            bytes[pos] = b;
            assert_eq!(apc_span(&bytes), if b < 32 { pos } else { 26 });
        }
    }
}

#[inline]
fn printable(mut bytes: &[u8]) -> usize {
    let total = bytes.len();
    #[cfg(target_arch = "x86_64")]
    while let Some((chunk, rest)) = bytes.split_first_chunk::<16>() {
        use std::arch::x86_64::*;
        // SSE2 is baseline on x86-64. A signed compare also catches UTF-8.
        let stop = unsafe {
            let v = _mm_loadu_si128(chunk.as_ptr().cast());
            _mm_movemask_epi8(_mm_or_si128(
                _mm_cmplt_epi8(v, _mm_set1_epi8(32)),
                _mm_cmpeq_epi8(v, _mm_set1_epi8(127)),
            ))
        };
        if stop != 0 {
            return total - bytes.len() + stop.trailing_zeros() as usize;
        }
        bytes = rest;
    }
    total - bytes.len()
        + bytes
            .iter()
            .take_while(|&&v| v.wrapping_sub(32) < 95)
            .count()
}
#[test]
fn printable_boundaries() {
    for n in 0..66 {
        let mut b = [65; 66];
        for v in 0..=255 {
            b[n] = v;
            assert_eq!(printable(&b), if (32..127).contains(&v) { 66 } else { n });
        }
    }
}

#[cfg(all(feature = "vector-parser", target_arch = "x86_64"))]
fn four_digits(b: &[u8; 4]) -> Option<u16> {
    use std::arch::x86_64::*;
    unsafe {
        let raw = _mm_cvtsi32_si128(i32::from_le_bytes(*b));
        let d = _mm_sub_epi8(raw, _mm_set1_epi8(48));
        let excess = _mm_subs_epu8(d, _mm_set1_epi8(9));
        if _mm_cvtsi128_si32(excess) != 0 {
            return None;
        }
        let values = _mm_unpacklo_epi8(d, _mm_setzero_si128());
        let pairs = _mm_madd_epi16(values, _mm_setr_epi16(10, 1, 10, 1, 0, 0, 0, 0));
        Some(
            (_mm_cvtsi128_si32(pairs) * 100 + _mm_cvtsi128_si32(_mm_srli_si128::<4>(pairs))) as u16,
        )
    }
}
#[cfg(feature = "vector-parser")]
#[derive(Default)]
struct LastSgr {
    key: [u8; 16],
    n: usize,
    args: Params,
}
#[test]
#[cfg(all(feature = "vector-parser", target_arch = "x86_64"))]
fn decimal_exhaustive() {
    for n in 0..10000 {
        assert_eq!(
            four_digits(format!("{n:04}").as_bytes().first_chunk().unwrap()),
            Some(n)
        );
    }
    for i in 0..4 {
        for b in 0..=255 {
            let mut a = *b"1234";
            a[i] = b;
            assert_eq!(four_digits(&a).is_some(), b.is_ascii_digit());
        }
    }
}

// Two common numeric fields fit in registers. Leave partial or extended
// fields untouched so streaming CSI handles empty and colon arguments.
const PAIRS: [u16; 256] = {
    let mut t = [u16::MAX; 256];
    let mut i = 0;
    while i < 100 {
        t[(i / 10) * 16 + i % 10] = i as u16;
        i += 1
    }
    t
};
fn small(bytes: &[u8]) -> Option<(u16, usize)> {
    let &[a, b] = bytes.first_chunk::<2>()?;
    if !a.is_ascii_digit() {
        return None;
    }
    if !b.is_ascii_digit() {
        return Some(((a - 48) as u16, 1));
    }
    let v = PAIRS[((a & 15) * 16 + (b & 15)) as usize];
    if let Some(&c) = bytes.get(2).filter(|c| c.is_ascii_digit()) {
        Some((v * 10 + (c - 48) as u16, 3))
    } else {
        Some((v, 2))
    }
}
fn short(s: &mut Screen, bytes: &[u8]) -> Option<usize> {
    if let Some(body) = bytes.strip_prefix(b"38;5;") {
        let (v, n) = small(body)?;
        if body.get(n) == Some(&b'm') {
            s.pen.fg = crate::color::palette(v);
            let mut end = n + 6;
            if s.modes.vt.charset.active() == 0 {
                let count = printable(&bytes[end..]);
                if count > 0 {
                    s.ascii(&bytes[end..end + count]);
                    end += count
                }
                if bytes[end..].starts_with(b"\x1b[m") {
                    s.sgr_reset();
                    end += 3
                } else if bytes[end..].starts_with(b"\x1b[0m") {
                    s.sgr_reset();
                    end += 4
                }
            }
            return Some(end);
        }
        return None;
    }
    let (a, i) = if matches!(bytes.first(), Some(b'A'..=b'D')) {
        (0, 0)
    } else {
        small(bytes)?
    };
    let (b, j) = if bytes.get(i) == Some(&b';') {
        let (v, n) = small(&bytes[i + 1..])?;
        (Some(v), i + 1 + n)
    } else {
        (None, i)
    };
    let op = *bytes.get(j)?;
    match op {
        b'm' if !matches!(a, 38 | 48 | 58) && !matches!(b, Some(38 | 48 | 58)) => {
            s.short_sgr(a, b);
        }
        b'H' | b'f' => s.goto(
            b.unwrap_or(1).saturating_sub(1) as usize,
            s.base_row() + a.saturating_sub(1) as usize,
        ),
        b'A'..=b'D' if b.is_none() => {
            let mut end = j + 1;
            let mut count = usize::from(a.max(1));
            while let Some(t) = bytes[end..].strip_prefix(b"\x1b[") {
                let (v, n) = small(t).unwrap_or((1, 0));
                if t.get(n) != Some(&op) {
                    break;
                }
                count = count.saturating_add(usize::from(v.max(1)));
                end += n + 3;
            }
            match op {
                b'A' | b'B' => s.vertical(s.x, count, op == b'B'),
                b'C' => s.goto(s.x.saturating_add(count), s.y),
                _ => s.goto(s.x.saturating_sub(count), s.y),
            }
            return Some(end);
        }
        _ => return None,
    }
    Some(j + 1)
}
impl Params {
    pub(crate) fn short(a: u16, b: Option<u16>) -> Self {
        let mut p = Self::default();
        p.values[0] = a;
        if let Some(v) = b {
            p.last = 1;
            p.values[1] = v;
        }
        p
    }
}
#[test]
fn numeric_and_style_shortcuts() {
    for n in 0..1000 {
        let text = format!("{n}m");
        assert_eq!(small(text.as_bytes()), Some((n, text.len() - 1)));
    }
    for bytes in [
        b"\x1b[38;5;208mabc\x1b[0m\x1b[31;1mhello\x1b[2;4H".as_slice(),
        b"\x1b[2;4r\x1b[?6h\x1b[2;2H!\x1b[1;1fX",
        b"\x1b[3C\x1b[C\x1b[12C\x1b[2D\x1b[2D!\x1b[25b",
        b"\x1b[1;3mabc\x1b[7m\x1b[2J\x1b[1;3mxx\x1b[2;0H",
    ] {
        let (mut a, mut b) = (Screen::new(20, 4), Screen::new(20, 4));
        let mut p = Parser::new();
        Parser::new().advance(&mut a, bytes);
        for c in bytes {
            p.advance(&mut b, std::slice::from_ref(c))
        }
        assert_eq!(a.cells, b.cells);
        assert_eq!(a.pen, b.pen);
        assert_eq!((a.x, a.y, a.pending), (b.x, b.y, b.pending));
    }
}
