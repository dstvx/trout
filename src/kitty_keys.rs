//! Progressive keyboard encoding. Return false to use ordinary text input.
use crate::xkb;
use std::io::Write;

// XKB keysyms in protocol order, starting at CAPS_LOCK, KP_DECIMAL and MEDIA_PLAY.
fn extended(sym: u32, all: bool) -> Option<u32> {
    Some(match sym {
        0xffca..=0xffe0 => 57376 + sym - 0xffca,
        0xff95..=0xff9f => [
            57423, 57417, 57419, 57418, 57420, 57421, 57422, 57424, 57427, 57425, 57426,
        ][(sym - 0xff95) as usize],
        0xffaa..=0xffaf => [57411, 57413, 57416, 57412, 57409, 57410][(sym - 0xffaa) as usize],
        0xffbd => 57415,
        0xffe5 if all => 57358,
        0xff14 => 57359,
        0xff7f if all => 57360,
        0xff61 => 57361,
        0xff13 => 57362,
        0xff67 => 57363,
        0x1008ff11..=0x1008ff17 => {
            [57438, 57440, 57439, 57428, 57432, 57436, 57435][(sym - 0x1008ff11) as usize]
        }
        0x1008ff1c => 57437,
        0x1008ff31 => 57429,
        0x1008ff3e => 57434,
        0x1008ff97 => 57433,
        0xffed if all => 57445,
        0xffe7 if all => 57446,
        0xffee if all => 57451,
        0xffe8 if all => 57452,
        0xfe03 if all => 57453,
        0xfe11 if all => 57454,
        _ => return None,
    })
}

#[allow(non_upper_case_globals)]
pub fn encode(s: &xkb::State, key: u32, flags: u16, event: u8, out: &mut Vec<u8>) -> bool {
    use xkb::keysyms::*;
    if flags == 0 {
        return false;
    }
    if event == 3 && flags & 2 == 0 {
        return true;
    }
    let sym = s.sym(key);
    let active = |name| s.active(name);
    let mods = 1
        + u16::from(active(c"Shift"))
        + 2 * u16::from(active(c"Mod1"))
        + 4 * u16::from(active(c"Control"))
        + 8 * u16::from(active(c"Mod4"))
        + 64 * u16::from(active(c"Lock"))
        + 128 * u16::from(active(c"Mod2"));
    let all = flags & 8 != 0;
    let modifier = (mods - 1) & 63;
    let (n, end) = match sym {
        KEY_Escape => (27, 'u'),
        // Keep plain Enter as CR, but disambiguate Shift+Enter on request.
        KEY_Return if !all && (modifier == 0 || (modifier == 1 && flags & 1 == 0)) => {
            return event == 3;
        }
        KEY_Tab | KEY_BackSpace | KEY_ISO_Left_Tab if !all && modifier < 2 => {
            return event == 3;
        }
        KEY_Return => (13, 'u'),
        KEY_Tab | KEY_ISO_Left_Tab => (9, 'u'),
        KEY_BackSpace => (127, 'u'),
        KEY_Up => (1, 'A'),
        KEY_Down => (1, 'B'),
        KEY_Left => (1, 'D'),
        KEY_Right => (1, 'C'),
        KEY_Home => (1, 'H'),
        KEY_End => (1, 'F'),
        KEY_Insert => (2, '~'),
        KEY_Delete => (3, '~'),
        KEY_Page_Up => (5, '~'),
        KEY_Page_Down => (6, '~'),
        KEY_F1 => (1, 'P'),
        KEY_F2 => (1, 'Q'),
        KEY_F3 => (13, '~'),
        KEY_F4 => (1, 'S'),
        KEY_F5..=KEY_F12 => (
            [15, 17, 18, 19, 20, 21, 23, 24][(sym - KEY_F5) as usize],
            '~',
        ),
        KEY_KP_0..=KEY_KP_9 => (57399 + sym - KEY_KP_0, 'u'),
        KEY_KP_Enter => (57414, 'u'),
        KEY_Shift_L if all => (57441, 'u'),
        KEY_Control_L if all => (57442, 'u'),
        KEY_Alt_L if all => (57443, 'u'),
        KEY_Super_L if all => (57444, 'u'),
        KEY_Shift_R if all => (57447, 'u'),
        KEY_Control_R if all => (57448, 'u'),
        KEY_Alt_R if all => (57449, 'u'),
        KEY_Super_R if all => (57450, 'u'),
        _ => {
            if let Some(code) = extended(sym, all) {
                (code, 'u')
            } else {
                if !all && (modifier < 2 || flags & 1 == 0) {
                    return event == 3;
                }
                let n = xkb::unicode(s.base(key));
                if n == 0 {
                    return event == 3;
                }
                (n, 'u')
            }
        }
    };
    out.extend(b"\x1b[");
    if n != 1 || mods != 1 || (flags & 2 != 0 && event != 1) || end == 'u' {
        let _ = write!(out, "{n}");
        let shifted = xkb::unicode(sym);
        if flags & 4 != 0 && end == 'u' && n >= 32 && n != 127 && !(57344..=57454).contains(&n) {
            let base = xkb::unicode(s.level_zero(key, 0));
            let shift = modifier & 1 != 0 && shifted != 0 && shifted != n;
            if shift {
                let _ = write!(out, ":{shifted}");
            }
            if base != 0 && base != n {
                if !shift {
                    out.push(b':');
                }
                let _ = write!(out, ":{base}");
            }
        }
        let mut buf = [0; 128];
        let text = if flags & 16 != 0 && event != 3 && modifier < 2 {
            s.text(key, &mut buf)
        } else {
            ""
        };
        let mut chars = text.chars().filter(|c| !c.is_control()).peekable();
        if mods != 1 || (flags & 2 != 0 && event != 1) || chars.peek().is_some() {
            let _ = write!(out, ";{mods}");
            if flags & 2 != 0 && event != 1 {
                let _ = write!(out, ":{event}");
            }
            for (i, c) in chars.enumerate() {
                out.push(if i == 0 { b';' } else { b':' });
                let _ = write!(out, "{}", c as u32);
            }
        }
    }
    out.push(end as u8);
    true
}

#[test]
fn progressive_keys() {
    let mut state = xkb::State::us();
    let mut out = vec![];
    encode(&state, 38, 26, 1, &mut out);
    encode(&state, 38, 26, 3, &mut out);
    state.update(4, 0, 0, 0);
    encode(&state, 54, 1, 1, &mut out);
    assert_eq!(out, b"\x1b[97;1;97u\x1b[97;1:3u\x1b[99;5u");
}

#[test]
fn extended_ranges() {
    for (key, code) in [
        (0xffca, 57376),
        (0xffe0, 57398),
        (0xff95, 57423),
        (0xffae, 57409),
        (0x1008ff17, 57435),
        (0xfe11, 57454),
    ] {
        assert_eq!(extended(key, true), Some(code));
    }
    assert_eq!(extended(0xfe11, false), None);
}
