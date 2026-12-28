// The thumb and pointer share the same track, including at fractional grid sizes.
use crate::damage::Rect;
use trout::{Screen, Scrollbar};

pub fn shade(s: &Screen) -> u8 {
    if s.scrollbar_hover { 190 } else { 117 }
}

// Use the margin as the pointer target so the narrow thumb is easy to grab.
fn hit(size: (u32, u32), (x, y): (i32, i32)) -> bool {
    let ui = trout::appearance();
    let pad = ui.pad as i32;
    let w = size.0 as i32;
    if pad < 3 || !(pad..size.1 as i32 - pad).contains(&y) {
        return false;
    }
    match ui.scrollbar {
        Scrollbar::Left => (0..pad).contains(&x),
        Scrollbar::Right => (w - pad..w).contains(&x),
        Scrollbar::Off => false,
    }
}

pub fn thumb(s: &Screen, size: (u32, u32)) -> Option<Rect> {
    if s.offset() == 0 && !s.scrollbar_hover {
        return None;
    }
    track(s, size)
}

fn track(s: &Screen, size: (u32, u32)) -> Option<Rect> {
    let ui = trout::appearance();
    let pad = ui.pad;
    let (w, h) = (size.0 as usize, size.1 as usize);
    let n = s.history_len();
    if n == 0 || pad < 3 || w < 2 * pad || h <= 2 * pad + 1 || s.alternate() {
        return None;
    }
    let width = (pad - 2).min(4);
    let inset = (pad - width) / 2;
    let x = match ui.scrollbar {
        Scrollbar::Left => inset,
        Scrollbar::Right => w - inset - width,
        Scrollbar::Off => return None,
    };
    let span = h - 2 * pad;
    // Leave at least a quarter of the track available for motion.
    let max_height = span * 3 / 4;
    let height = (span * s.rows / (s.rows + n)).clamp(18.min(max_height), max_height);
    let travel = span - height;
    let y = pad + ((n - s.offset()) * travel + n / 2) / n;
    Some(Rect {
        x,
        right: x + width,
        y,
        bottom: y + height,
    })
}

#[derive(Default)]
pub struct Drag(Option<i32>);
impl Drag {
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
    pub fn update_hover(&self, s: &mut Screen, size: (u32, u32), pointer: (i32, i32)) -> bool {
        let hover = self.0.is_some() || hit(size, pointer);
        std::mem::replace(&mut s.scrollbar_hover, hover) != hover
            && s.history_len() != 0
            && !s.alternate()
    }
    pub fn press(&mut self, s: &mut Screen, size: (u32, u32), x: i32, y: i32) -> bool {
        if !hit(size, (x, y)) {
            return false;
        }
        let Some(r) = track(s, size) else {
            return false;
        };
        self.0 = Some(if (r.y..r.bottom).contains(&(y as usize)) {
            y - r.y as i32
        } else {
            let grab = r.height() as i32 / 2;
            seek(s, size, r, y - grab);
            grab
        });
        true
    }
    pub fn motion(&self, s: &mut Screen, size: (u32, u32), y: i32) -> bool {
        let Some(grab) = self.0 else { return false };
        if let Some(r) = track(s, size) {
            seek(s, size, r, y - grab.min(r.height() as i32 - 1));
        }
        true
    }
    pub fn release(&mut self) -> bool {
        self.0.take().is_some()
    }
}

fn seek(s: &mut Screen, size: (u32, u32), r: Rect, top: i32) {
    let pad = trout::appearance().pad;
    let travel = size.1 as usize - 2 * pad - r.height();
    let pos = (top - pad as i32).clamp(0, travel as i32) as usize;
    if pos + pad == r.y && pos != 0 && pos != travel {
        return;
    }
    let offset = ((travel - pos) * s.history_len() + travel / 2) / travel;
    s.browse(offset as isize - s.offset() as isize);
}

#[test]
fn scrollbar_drag_and_live_edge() {
    let mut s = Screen::new(20, 4);
    let mut p = trout::Parser::new();
    for _ in 0..500 {
        p.advance(&mut s, b"hello\r\n");
    }
    let size = (208, 88);
    assert_eq!(thumb(&s, size), None);
    s.browse(isize::MAX);
    let r = thumb(&s, size).unwrap();
    assert_eq!(r.y, 4);
    assert!(r.right <= 4);
    let mut drag = Drag::default();
    assert!(!drag.press(&mut s, size, 4, 8));
    assert!(drag.press(&mut s, size, 2, 8));
    assert!(drag.motion(&mut s, size, 39));
    assert_eq!(s.offset(), s.history_len().div_ceil(2));
    assert!(drag.motion(&mut s, size, 100));
    assert_eq!(thumb(&s, size), None);
    assert!(drag.motion(&mut s, size, -8));
    assert_eq!(s.offset(), s.history_len());
    assert!(drag.release());
    assert!(!drag.motion(&mut s, size, 100));
    assert!(drag.press(&mut s, size, 2, 44));
    assert_eq!(s.offset(), s.history_len().div_ceil(2));
}

#[test]
fn hover_reveals_only_hidden_history_and_caps_the_thumb() {
    let mut s = Screen::new(20, 24);
    let mut p = trout::Parser::new();
    let mut drag = Drag::default();
    let size = (208, 488);
    assert!(!drag.update_hover(&mut s, size, (2, 100)));
    assert_eq!(thumb(&s, size), None);
    p.advance(&mut s, b"\r\n".repeat(24).as_slice());
    assert_eq!(s.history_len(), 1);
    let r = thumb(&s, size).unwrap();
    assert_eq!(r.height(), 360);
    assert_eq!(r.bottom, 484);
    let bright = shade(&s);
    assert!(drag.update_hover(&mut s, size, (30, 100)));
    assert_eq!(thumb(&s, size), None);
    s.browse(1);
    assert!(shade(&s) < bright);
    assert_eq!(thumb(&s, size).unwrap().y, 4);
    assert!(drag.update_hover(&mut s, size, (1, 100)));
    assert_eq!(shade(&s), bright);
    assert!(!drag.update_hover(&mut s, size, (2, 105)));
    assert!(drag.update_hover(&mut s, size, (-1, -1)));
    s.browse(-1);
    assert!(drag.press(&mut s, size, 2, 5));
    assert_eq!(s.offset(), 1);
    p.advance(&mut s, b"\x1b[?1049h");
    assert_eq!(thumb(&s, size), None);
}
