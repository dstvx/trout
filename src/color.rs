use crate::parser::Params;
use crate::{BG, Cell, FG, Screen, Style};

const ANSI: [u32; 16] = [
    0x171a21, 0xe36a76, 0x90c878, 0xe6be76, 0x72aaf5, 0xc58be8, 0x6acaca, 0xd0d4dc, 0x626e80,
    0xff8893, 0xb1e794, 0xffdc93, 0x94c4ff, 0xe5acff, 0x8cecec, 0xffffff,
];
thread_local! {static COLORS:std::cell::Cell<[u32;16]>=const{std::cell::Cell::new(ANSI)};}

impl crate::Appearance {
    // Only literal colors are imported. Never interpret shell, include or other directives.
    fn parse_colors(&mut self, input: &str) -> [u32; 16] {
        let mut colors = ANSI;
        for line in input.lines() {
            let mut fields = line.split_ascii_whitespace();
            let (Some(key), Some(value)) = (fields.next(), fields.next()) else {
                continue;
            };
            let Some(hex) = value.strip_prefix('#') else {
                continue;
            };
            if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            let Ok(rgb) = u32::from_str_radix(hex, 16) else {
                continue;
            };
            match key {
                "cursor" => self.stroke = Some(rgb),
                "selection_foreground" => self.selection.0 = rgb,
                "selection_background" => self.selection.1 = rgb,
                _ => {
                    if let Some(entry) = key
                        .strip_prefix("color")
                        .and_then(|n| n.parse::<usize>().ok())
                        .and_then(|i| colors.get_mut(i))
                    {
                        *entry = rgb;
                    }
                }
            }
        }
        colors
    }
    pub fn load_colors(&mut self, input: &str) {
        TRANSITIONS.set([None; 4]);
        COLORS.set(self.parse_colors(input));
    }
}

#[test]
fn kitty_palette_subset() {
    let mut ui = crate::COMPACT;
    let colors = ui.parse_colors("color8  #7F7F7F\ncolor4 #B9B9B9\ncolor16 #ffffff\ncolor4 #invalid\ncursor #D5D5D5\nselection_background #abcdef\nshell /bin/false");
    assert_eq!(colors[8], 0x7f7f7f);
    assert_eq!(colors[4], 0xb9b9b9);
    assert_eq!(colors[0], ANSI[0]);
    assert_eq!(ui.stroke, Some(0xd5d5d5));
    assert_eq!(ui.selection, (BG, 0xabcdef));
}

pub(crate) fn palette(i: u16) -> u32 {
    #[cfg(feature = "palette-tracking")]
    if i < 16 && TAGGED.get() {
        return (i as u32 + 1) << 24;
    }
    match i as u32 {
        0..=15 => COLORS.get()[i as usize],
        16..=231 => {
            let n = i as u32 - 16;
            let channel = |v| if v == 0 { 0 } else { 55 + 40 * v };
            channel(n / 36) << 16 | channel(n / 6 % 6) << 8 | channel(n % 6)
        }
        n => 0x010101 * (8 + 10 * (n.min(255) - 232)),
    }
}
impl Screen {
    // Reply from the terminal defaults even if the current pen is styled.
    pub(crate) fn report_color(&mut self, id: u8, rgb: u32) {
        use std::io::Write;
        if self.replies.len() <= 65536 - 26 {
            let [_, r, g, b] = rgb.to_be_bytes();
            let _ = write!(
                self.replies,
                "\x1b]{id};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x1b\\"
            );
        }
    }

    #[inline]
    pub(crate) fn sgr_reset(&mut self) {
        self.pen = Cell::default();
        self.inverse = false;
    }
    pub(crate) fn sgr(&mut self, params: &Params) {
        let mut args = params.iter();
        while let Some(p) = args.next() {
            match p[0] {
                0 => self.sgr_reset(),
                1 => self.pen.bold = true,
                2 => self.pen.style.set(Style::FAINT, true),
                22 => {
                    self.pen.bold = false;
                    self.pen.style.set(Style::FAINT, false);
                }
                3 | 23 => self.pen.style.set(Style::ITALIC, p[0] == 3),
                8 | 28 => self.pen.style.set(Style::CONCEAL, p[0] == 8),
                9 | 29 => self.pen.style.set(Style::STRIKE, p[0] == 9),
                53 | 55 => self.pen.style.set(Style::OVERLINE, p[0] == 53),
                4 | 21 | 24 => {
                    let kind = match p[0] {
                        21 => 2,
                        24 => 0,
                        _ => p.get(1).copied().unwrap_or(1),
                    };
                    if kind <= 5 {
                        self.pen.underline = kind != 0;
                        self.pen.style.underline(kind as u8);
                    }
                }
                7 | 27 => self.inverse = p[0] == 7,
                30..=37 => self.pen.fg = palette(p[0] - 30),
                39 => self.pen.fg = FG,
                40..=47 => self.pen.bg = palette(p[0] - 40),
                49 => self.pen.bg = BG,
                90..=97 => self.pen.fg = palette(p[0] - 90 + 8),
                100..=107 => self.pen.bg = palette(p[0] - 100 + 8),
                38 | 48 | 58 => {
                    let color = if p.len() > 1 {
                        match &p[1..] {
                            [5, i] => palette(*i),
                            [2, r, g, b] | [2, _, r, g, b] => rgb(*r, *g, *b),
                            _ => continue,
                        }
                    } else {
                        let mut next = || args.next().map(|a| a[0]);
                        match next() {
                            Some(5) => {
                                if let Some(i) = next() {
                                    palette(i)
                                } else {
                                    break;
                                }
                            }
                            Some(2) => {
                                if let (Some(r), Some(g), Some(b)) = (next(), next(), next()) {
                                    rgb(r, g, b)
                                } else {
                                    break;
                                }
                            }
                            _ => continue,
                        }
                    };
                    if p[0] == 38 {
                        self.pen.fg = color
                    } else if p[0] == 48 {
                        self.pen.bg = color
                    }
                }
                _ => (),
            }
        }
    }
}
fn rgb(r: u16, g: u16, b: u16) -> u32 {
    (r.min(255) as u32) << 16 | (g.min(255) as u32) << 8 | b.min(255) as u32
}

#[cfg(feature = "palette-tracking")]
thread_local! {static TAGGED:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
#[cfg(feature = "palette-tracking")]
pub fn track_palette() -> [u32; 16] {
    TRANSITIONS.set([None; 4]);
    TAGGED.set(true);
    COLORS.get()
}
#[cfg(feature = "palette-tracking")]
impl Cell {
    pub fn resolved(mut self) -> Self {
        let decode = |v: u32| {
            if (1..=16).contains(&(v >> 24)) {
                COLORS.get()[(v >> 24) as usize - 1]
            } else {
                v
            }
        };
        self.fg = decode(self.fg);
        self.bg = decode(self.bg);
        self
    }
}
#[cfg(feature = "palette-tracking")]
impl Screen {
    pub fn palette_changed(&mut self, old: [u32; 16]) {
        let changed = old
            .iter()
            .zip(COLORS.get())
            .enumerate()
            .fold(0u32, |m, (i, (&a, b))| m | (u32::from(a != b) << (i + 1)));
        if changed == 0 {
            return;
        }
        let touches = |v: u32| (v >> 24) < 17 && changed & (1 << (v >> 24)) != 0;
        for y in 0..self.rows {
            let hit = self
                .view_row(y)
                .iter()
                .any(|c| touches(c.fg) || touches(c.bg));
            if hit {
                self.dirty.mark((self.view_origin() + y) % self.rows)
            }
        }
    }
}
#[cfg(all(test, feature = "palette-tracking"))]
#[test]
fn palette_dependencies() {
    let old = track_palette();
    let mut s = Screen::new(10, 4);
    let mut p = crate::Parser::new();
    p.advance(&mut s, b"\x1b[31mR\r\n\x1b[38;2;227;106;118mR\r\n\x1b[41mR");
    s.dirty.fill(false);
    crate::reload_colors("color1 #112233");
    s.palette_changed(old);
    assert!(s.dirty[0] && !s.dirty[1] && s.dirty[2] && !s.dirty[3]);
    assert_eq!(s.row(0)[0].resolved().fg, 0x112233);
    assert_eq!(s.row(1)[0].resolved().fg, 0xe36a76);
    TAGGED.set(false);
    TRANSITIONS.set([None; 4]);
    COLORS.set(old);
}

#[derive(Clone, Copy)]
struct Transition {
    a: u16,
    b: Option<u16>,
    from: (Cell, bool),
    to: (Cell, bool),
}
thread_local! {static TRANSITIONS:std::cell::Cell<[Option<Transition>;4]>=const{std::cell::Cell::new([None;4])};}
impl Screen {
    pub(crate) fn short_sgr(&mut self, a: u16, b: Option<u16>) {
        // Single palette assignments cost less than a full pen lookup.
        if b.is_none() && (30..=37).contains(&a) {
            self.pen.fg = palette(a - 30);
            return;
        }
        let slot = (a as usize ^ b.unwrap_or_default() as usize) & 3;
        let from = (self.pen, self.inverse);
        TRANSITIONS.with(|cache| {
            let entries: &std::cell::Cell<[Option<Transition>]> = cache;
            let entries = entries.as_slice_of_cells();
            if let Some(t) = entries[slot].get()
                && t.a == a
                && t.b == b
                && t.from == from
            {
                (self.pen, self.inverse) = t.to;
                return;
            }
            self.sgr(&Params::short(a, b));
            entries[slot].set(Some(Transition {
                a,
                b,
                from,
                to: (self.pen, self.inverse),
            }));
        })
    }
}
