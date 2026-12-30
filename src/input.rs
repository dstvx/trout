use crate::xkb;
use std::time::{Duration, Instant};
#[cfg(feature = "compose")]
use xkb::compose;

pub struct Keyboard {
    #[cfg(feature = "kitty-keyboard")]
    pub flags: u16,
    pub state: Option<xkb::State>,
    pub pending_map: Option<Vec<u8>>,
    pub newline: bool,
    pub delay: i32,
    pub rate: i32,
    pub repeat: Option<(u32, Instant)>,
    #[cfg(feature = "compose")]
    compose: std::cell::OnceCell<Option<compose::State>>,
}
impl Keyboard {
    pub fn new() -> Self {
        Self {
            #[cfg(feature = "kitty-keyboard")]
            flags: 0,
            state: None,
            pending_map: None,
            newline: false,
            delay: 500,
            rate: 25,
            repeat: None,
            #[cfg(feature = "compose")]
            compose: Default::default(),
        }
    }
    // The compositor can replace a keymap before the first input event.
    // The most recent snapshot is sufficient until a key or modifier arrives.
    pub fn materialize(&mut self) {
        if let Some(bytes) = self.pending_map.take() {
            if let Some(state) = xkb::State::from_bytes(&bytes) {
                self.state = Some(state);
            } else {
                eprintln!("trout: could not load Wayland keymap")
            }
            #[cfg(all(feature = "compact-shm", target_env = "gnu"))]
            {
                drop(bytes);
                unsafe {
                    libc::malloc_trim(0);
                }
            }
        }
    }
    // Pay this cost during the first frame callback if no event needed it sooner.
    pub fn warm(&mut self) {
        self.materialize();
        #[cfg(feature = "compose")]
        self.compose.get_or_init(|| {
            let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
                .iter()
                .filter_map(std::env::var_os)
                .find(|s| !s.is_empty())
                .unwrap_or_else(|| "C".into());
            compose::State::new(&locale)
        });
    }
    pub fn leave(&mut self) {
        // Pointer events can still arrive after wl_keyboard.leave.
        if let Some(state) = &mut self.state {
            state.update(0, 0, 0, 0);
        }
        self.cancel_input();
    }
    pub fn cancel_input(&mut self) {
        self.repeat = None;
        #[cfg(feature = "compose")]
        if let Some(Some(c)) = self.compose.get_mut() {
            c.reset()
        }
    }
    pub fn tick(&mut self, application: bool, out: &mut Vec<u8>) -> i32 {
        if let Some((key, mut when)) = self.repeat {
            let now = Instant::now();
            if when <= now {
                self.press(key, application, out, false);
                // Emit at most one repeat, preserving phase even after a stalled frame.
                let period = 1_000_000_000u64 / self.rate.clamp(1, 1000) as u64;
                let late = now.duration_since(when).as_nanos() % u128::from(period);
                when = now + Duration::from_nanos(period - late as u64);
                self.repeat = Some((key, when));
            }
            (when - now).as_millis() as i32 + 1
        } else {
            -1
        }
    }
    pub fn press(&mut self, key: u32, application: bool, out: &mut Vec<u8>, initial: bool) {
        self.warm();
        let Some(state) = &self.state else { return };
        let code = key.saturating_add(8);
        if initial && state.repeats(code) {
            self.repeat = (self.rate > 0).then(|| {
                (
                    key,
                    Instant::now() + Duration::from_millis(self.delay.clamp(0, 60000) as u64),
                )
            });
        }
        let sym = state.sym(code);
        #[cfg(feature = "compose")]
        if let Some(Some(c)) = self.compose.get_mut()
            && c.feed(sym, out)
        {
            return;
        }
        #[cfg(feature = "kitty-keyboard")]
        if crate::kitty_keys::encode(state, code, self.flags, if initial { 1 } else { 2 }, out) {
            return;
        }
        let active = |name| state.active(name);
        let modifier = 1
            + u8::from(active(c"Shift"))
            + 2 * u8::from(active(c"Mod1"))
            + 4 * u8::from(active(c"Control"));
        if let Some(sequence) = special(sym, application, modifier) {
            out.extend(sequence.bytes());
            if self.newline && sequence.ends_with('\r') {
                out.push(b'\n');
            }
            return;
        }
        let mut buf = [0; 128];
        let text = state.text(code, &mut buf);
        if !text.is_empty() {
            if active(c"Mod1") {
                out.push(27)
            }
            out.extend(text.bytes());
        }
    }
}

#[allow(non_upper_case_globals)]
fn special(sym: u32, app: bool, modifier: u8) -> Option<String> {
    use xkb::keysyms::*;
    let suffix = match sym {
        KEY_Up | KEY_KP_Up => "A",
        KEY_Down | KEY_KP_Down => "B",
        KEY_Right | KEY_KP_Right => "C",
        KEY_Left | KEY_KP_Left => "D",
        KEY_Home | KEY_KP_Home => "H",
        KEY_End | KEY_KP_End => "F",
        KEY_F1 => "P",
        KEY_F2 => "Q",
        KEY_F3 => "R",
        KEY_F4 => "S",
        KEY_ISO_Left_Tab => return Some("\x1b[Z".into()),
        KEY_BackSpace | KEY_Return | KEY_KP_Enter | KEY_Escape | KEY_Tab => {
            let key = match sym {
                KEY_BackSpace => "\x7f",
                KEY_Escape => "\x1b",
                KEY_Tab => "\t",
                _ => "\r",
            };
            return Some(if (modifier - 1) & 2 != 0 {
                format!("\x1b{key}")
            } else {
                key.into()
            });
        }
        _ => {
            let number = match sym {
                KEY_Insert | KEY_KP_Insert => 2,
                KEY_Delete | KEY_KP_Delete => 3,
                KEY_Page_Up | KEY_KP_Page_Up => 5,
                KEY_Page_Down | KEY_KP_Page_Down => 6,
                KEY_F5..=KEY_F12 => [15, 17, 18, 19, 20, 21, 23, 24][(sym - KEY_F5) as usize],
                _ => return None,
            };
            return Some(if modifier > 1 {
                format!("\x1b[{number};{modifier}~")
            } else {
                format!("\x1b[{number}~")
            });
        }
    };
    Some(if modifier > 1 {
        format!("\x1b[1;{modifier}{suffix}")
    } else if app || (KEY_F1..=KEY_F4).contains(&sym) {
        format!("\x1bO{suffix}")
    } else {
        format!("\x1b[{suffix}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "kitty-keyboard")]
    #[test]
    fn shift_enter_respects_keyboard_negotiation() {
        let mut k = Keyboard::new();
        k.state = Some(xkb::State::us());
        let mut s = trout::Screen::new(80, 24);
        let mut parser = trout::Parser::new();
        for (mode, expected) in [
            ("", b"\r".as_slice()),
            ("\x1b[=5u", b"\x1b[13;2u"), // Fish
            ("\x1b[=1u", b"\x1b[13;2u"),
            ("\x1b[=0u", b"\r"),
        ] {
            parser.advance(&mut s, mode.as_bytes());
            k.flags = s.keyboard_flags();
            let mut out = Vec::new();
            k.state.as_mut().unwrap().update(1, 0, 0, 0);
            k.press(28, false, &mut out, true);
            assert_eq!(out, expected, "{mode:?}");
            out.clear();
            k.state.as_mut().unwrap().update(0, 0, 0, 0);
            k.press(28, false, &mut out, true);
            assert_eq!(out, b"\r");
        }
    }

    #[test]
    fn shell_keys() {
        let mut k = Keyboard::new();
        k.state = Some(xkb::State::us());
        let mut out = vec![];
        k.press(30, false, &mut out, true);
        k.press(14, false, &mut out, true);
        k.state.as_mut().unwrap().update(4, 0, 0, 0);
        k.press(46, false, &mut out, true);
        k.press(32, false, &mut out, true);
        k.press(105, false, &mut out, true);
        assert_eq!(out, b"a\x7f\x03\x04\x1b[1;5D");
        k.leave();
        assert!(k.repeat.is_none());
    }
}

#[cfg(all(test, feature = "compose"))]
#[test]
fn compose_accent() {
    let Some(mut state) = compose::State::new(std::ffi::OsStr::new("en_US.UTF-8")) else {
        return;
    };
    let mut out = vec![];
    assert!(state.feed(0xfe51, &mut out));
    assert!(state.feed(b'e' as u32, &mut out));
    assert_eq!(out, "é".as_bytes());
}

#[test]
fn delayed_repeat_preserves_phase() {
    let mut k = Keyboard::new();
    k.rate = 25;
    let first = Instant::now() - Duration::from_millis(1013);
    k.repeat = Some((2, first));
    let timeout = k.tick(false, &mut vec![]);
    let (_, next) = k.repeat.unwrap();
    assert_eq!((next - first).as_nanos() % 40_000_000, 0);
    assert!((1..=41).contains(&timeout));
}

#[test]
fn international_layouts_and_replacement_failure() {
    for (layout, key, expected) in [
        (c"us", 21, "y"),
        (c"de", 21, "z"),
        (c"fr", 16, "a"),
        (c"es", 39, "ñ"),
        (c"ru", 30, "ф"),
    ] {
        let mut k = Keyboard::new();
        k.state = Some(xkb::State::layout(layout));
        let mut bytes = Vec::new();
        k.press(key, false, &mut bytes, true);
        assert_eq!(bytes, expected.as_bytes());
        if layout == c"de" {
            k.pending_map = Some(b"invalid".to_vec());
            k.materialize();
            bytes.clear();
            k.press(key, false, &mut bytes, true);
            assert_eq!(bytes, expected.as_bytes());
        }
    }
}

#[test]
fn newline_mode_return_and_keypad_enter() {
    let mut k = Keyboard::new();
    k.state = Some(xkb::State::us());
    for key in [28, 96] {
        for newline in [false, true] {
            k.newline = newline;
            let mut out = vec![];
            k.press(key, false, &mut out, true);
            assert_eq!(out, if newline { b"\r\n".as_slice() } else { b"\r" });
        }
    }
}
