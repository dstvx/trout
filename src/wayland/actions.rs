use super::*;
use trout::Screen;

pub(super) enum Action {
    #[cfg(all(feature = "links", feature = "clipboard"))]
    Link(i32, i32, u32, bool),
    #[cfg(feature = "desktop")]
    Command(char, u32),
    #[cfg(feature = "desktop")]
    Key(crate::ui::Key),
    Stamp(u32, u32, bool),
    Page(isize),
    Input,
    Leave,
    PointerLeave((i32, i32)),
    #[cfg(feature = "clipboard")]
    Copy(u32),
    #[cfg(feature = "clipboard")]
    Paste,
    Pointer(i32, i32, Mouse, bool),
}
#[derive(Clone, Copy)]
pub(super) enum Mouse {
    Move,
    Button(u8, bool),
    Wheel(bool),
}
fn dismiss(anchor: &mut Option<usize>, s: &mut Screen) -> bool {
    *anchor = None;
    let changed = s.offset() != 0 || s.selection.is_some();
    if changed {
        s.browse(isize::MIN);
        s.select(None);
    }
    changed
}
#[derive(Default)]
pub(super) struct Gesture {
    #[cfg(feature = "history")]
    pub(super) bar: crate::scrollbar::Drag,
    serial: u32,
    time: u32,
    alt: bool,
    previous: Option<(u32, usize)>,
    clicks: u8,
    start: i32,
    rectangle: bool,
    unit: (usize, usize),
    timer: Option<std::time::Instant>,
}
impl Gesture {
    fn extend(&self, s: &mut Screen, a: usize, i: usize, px: i32) -> bool {
        let next = if self.clicks >= 2 {
            let (lo, hi) = s.unit(i, self.clicks);
            Some((lo.min(self.unit.0), hi.max(self.unit.1)))
        } else if a != i || self.start.abs_diff(px) >= 3 || s.selection.is_some() {
            Some((a.min(i), a.max(i)))
        } else {
            None
        };
        let changed = s.selection != next;
        if changed {
            s.select_absolute(next, self.rectangle)
        }
        changed
    }
}
fn grid_cell(s: &Screen, px: i32, py: i32) -> Option<(usize, usize)> {
    let ui = trout::appearance();
    let x = (px as usize).checked_sub(ui.pad)? / ui.width;
    let y = (py as usize).checked_sub(ui.pad)? / ui.pitch;
    (x < s.cols && y < s.rows).then_some((x, y))
}
fn clamped_cell(s: &Screen, px: i32, py: i32) -> (usize, usize) {
    let ui = trout::appearance();
    let x = (px.max(0) as usize).saturating_sub(ui.pad) / ui.width;
    let y = (py.max(0) as usize).saturating_sub(ui.pad) / ui.pitch;
    (x.min(s.cols - 1), y.min(s.rows - 1))
}
impl Window {
    pub fn resize_grid(&mut self, s: &mut Screen, w: usize, h: usize) {
        self.gesture.previous = None;
        self.anchor = s.reflow_grid(w, h, self.anchor);
        if let Some(i) = self.anchor {
            self.gesture.unit = s.unit(i, self.gesture.clicks)
        }
    }
    pub fn drag_scroll(&mut self, s: &mut Screen, timeout: &mut i32) -> bool {
        let (x, y) = self.pointer;
        let g = &mut self.gesture;
        let bottom = (trout::appearance().pad + s.rows * trout::appearance().pitch) as i32;
        if let Some(a) = self.anchor
            && (y < 0 || y >= bottom)
            && cfg!(feature = "history")
        {
            let now = std::time::Instant::now();
            let due = g.timer.get_or_insert(now);
            let mut changed = false;
            if now >= *due {
                let old = s.offset();
                s.browse(if y < 0 { 1 } else { -1 });
                if old == s.offset() {
                    return false;
                }
                let col = ((x - trout::appearance().pad as i32).max(0) as usize
                    / trout::appearance().width)
                    .min(s.cols - 1);
                let i = s.view_base() + col + if y < 0 { 0 } else { (s.rows - 1) * s.cols };
                g.extend(s, a, i, x);
                changed = true;
                g.timer = Some(now + std::time::Duration::from_millis(45));
            }
            let delay = (g.timer.unwrap() - now).as_millis() as i32 + 1;
            if *timeout < 0 || *timeout > delay {
                *timeout = delay
            }
            return changed;
        }
        g.timer = None;
        false
    }

    pub(super) fn zoom_wheel(&mut self, up: bool, shift: bool) -> bool {
        if !self
            .keyboard
            .state
            .as_ref()
            .is_some_and(|s| s.active(c"Control"))
        {
            return false;
        }
        let step = if shift { 1 } else { 2 };
        self.adjust_zoom(if up { step } else { -step });
        true
    }

    // Units are half-pixels. Accumulate changes until a frame is available.
    pub(super) fn adjust_zoom(&mut self, delta: isize) {
        let current = trout::user_zoom();
        let target = if delta == 0 {
            32
        } else {
            self.zoom_target
                .unwrap_or(current)
                .saturating_add_signed(delta)
                .clamp(12, 144)
        };
        self.zoom_target = (current != target).then_some(target);
    }
    pub fn apply_zoom(&mut self, s: &mut Screen) -> bool {
        if !self.ready() {
            return false;
        }
        let Some(target) = self.zoom_target.take() else {
            return false;
        };
        let old = trout::user_zoom();
        trout::zoom(target);
        let ui = trout::appearance();
        let Ok((cols, rows)) = crate::dimensions(self.size) else {
            trout::zoom(old);
            return false;
        };
        if (self.size.0 as usize) < 2 * ui.width + 2 * ui.pad
            || (self.size.1 as usize) < ui.pitch + 2 * ui.pad
        {
            trout::zoom(old);
            return false;
        }
        self.anchor = None;
        self.gesture.previous = None;
        s.zoom_grid(cols, rows);
        s.dirty.fill(true);
        true
    }
    pub(super) fn shortcut(&mut self, key: u32, _serial: u32) -> bool {
        use xkb::keysyms::*;
        let Some(s) = &self.keyboard.state else {
            return false;
        };
        let shift = s.active(c"Shift");
        let ctrl = s.active(c"Control");
        let sym = s.sym(key.saturating_add(8));
        #[cfg(feature = "desktop")]
        {
            let ch = char::from_u32(xkb::unicode(sym)).unwrap_or('\0');
            if self.capture {
                let sym = if self.ui.closing() && ctrl && ch.eq_ignore_ascii_case(&'c') {
                    0xff1b
                } else {
                    sym
                };
                self.actions.push(Action::Key(crate::ui::Key {
                    symbol: sym,
                    ch,
                    shift,
                    serial: _serial,
                }));
                return true;
            }
            let mods = u8::from(ctrl)
                | u8::from(shift) << 1
                | u8::from(s.active(c"Mod1")) << 2
                | u8::from(s.active(c"Mod4")) << 3;
            let logical = match sym {
                0xff0d | 0xff8d => '\r',
                0xff55 => '\u{e000}',
                0xff56 => '\u{e001}',
                _ => ch.to_ascii_lowercase(),
            };
            let custom = self
                .ui
                .settings
                .bindings
                .iter()
                .rev()
                .find(|b| b.mods == mods && b.key == logical)
                .map(|b| b.command);
            if let Some(c) = custom.or_else(|| (mods == 3 && logical == '\r').then_some('w')) {
                self.capture = "pfhu".contains(c);
                self.keyboard.repeat = None;
                match c {
                    '\0' => return false,
                    'c' => self.actions.push(Action::Copy(_serial)),
                    'v' => self.actions.push(Action::Paste),
                    '+' => self.adjust_zoom(2),
                    '-' => self.adjust_zoom(-2),
                    '0' => self.adjust_zoom(0),
                    '[' => self.actions.push(Action::Page(1)),
                    ']' => self.actions.push(Action::Page(-1)),
                    _ => self.actions.push(Action::Command(c, _serial)),
                }
                return true;
            }
            if ctrl && shift && !s.active(c"Mod1") && !s.active(c"Mod4") {
                let c = ch.to_ascii_lowercase();
                if "pfhuyokjrtbnl".contains(c) {
                    self.capture = "pfhu".contains(c);
                    self.keyboard.repeat = None;
                    self.actions.push(Action::Command(c, _serial));
                    return true;
                }
            }
        }
        if ctrl && !s.active(c"Mod1") && !s.active(c"Mod4") {
            // Logical symbols keep non-US layouts and keypad shortcuts usable.
            let step = match sym {
                0x2b | 0x3d | 0xffab | 0xffbd => Some(2),
                0x2d | 0xffad => Some(-2),
                0x30 | KEY_KP_0 => Some(0),
                _ => None,
            };
            if let Some(step) = step {
                self.adjust_zoom(step);
                return true;
            }
        }
        #[allow(non_upper_case_globals)]
        let action = match sym {
            KEY_Page_Up if shift && cfg!(feature = "history") => Action::Page(1),
            KEY_Page_Down if shift && cfg!(feature = "history") => Action::Page(-1),
            #[cfg(feature = "clipboard")]
            KEY_C | KEY_c if ctrl && shift => Action::Copy(_serial),
            #[cfg(feature = "clipboard")]
            KEY_V | KEY_v if ctrl && shift => Action::Paste,
            _ => return false,
        };
        self.actions.push(action);
        true
    }
    pub(super) fn press(&mut self, key: u32, serial: u32) {
        if self.shortcut(key, serial) {
            #[cfg(feature = "kitty-keyboard")]
            if !self.consumed.contains(&key) {
                self.consumed.push(key);
            }
            return;
        }
        let before = self.input.len();
        self.keyboard
            .press(key, self.application, &mut self.input, true);
        // Modifier-only kitty protocol events must not cancel a pending copy.
        if self.input.len() != before
            && self
                .keyboard
                .state
                .as_ref()
                .is_some_and(|state| !matches!(state.sym(key.saturating_add(8)), 0xffe1..=0xffee))
        {
            self.actions.push(Action::Input);
        }
    }
    pub fn on_input(&mut self, s: &mut Screen) -> bool {
        self.gesture.previous = None;
        dismiss(&mut self.anchor, s)
    }
    pub fn actions(&mut self, s: &mut Screen) -> bool {
        let mut changed = false;
        if s.mouse == 0 || !s.sgr_mouse {
            self.held = 0;
        }
        let mut actions = self.actions.drain(..).peekable();
        while let Some(action) = actions.next() {
            // Process leave in event order, even when a press was queued
            // during this same dispatch and the compositor ends the grab.
            if let Action::PointerLeave((px, py)) = action {
                let (x, y) = clamped_cell(s, px, py);
                while self.held != 0 {
                    let b = self.held.trailing_zeros();
                    self.held &= self.held - 1;
                    self.input
                        .extend(format!("\x1b[<{b};{};{}m", x + 1, y + 1).bytes());
                }
                self.anchor = None;
                self.gesture = Gesture::default();
                continue;
            }
            if matches!(action, Action::Leave) {
                self.anchor = None;
                self.gesture = Gesture::default();
                continue;
            }
            #[cfg(feature = "desktop")]
            if self.ui.closing() {
                match action {
                    Action::Pointer(x, y, Mouse::Button(0, down), _) => {
                        self.ui.close_click(x, y, down)
                    }
                    Action::Key(k) => self.ui.key(k, s, &mut self.input),
                    _ => continue,
                }
                changed = true;
                continue;
            }
            match action {
                #[cfg(all(feature = "links", feature = "clipboard"))]
                Action::Link(px, py, serial, _shift) => {
                    let Some((x, y)) = grid_cell(s, px, py) else {
                        continue;
                    };
                    #[cfg(feature = "desktop")]
                    self.ui.click(s, x, y, serial, _shift);
                    #[cfg(not(feature = "desktop"))]
                    if y < s.rows
                        && let Some(url) = s.link_at(x, y)
                    {
                        let _ = self.clip.copy(url.into(), serial);
                    }
                }
                #[cfg(feature = "desktop")]
                Action::Command(c, serial) => {
                    self.ui.command(c, s, serial);
                    changed = true;
                }
                #[cfg(feature = "desktop")]
                Action::Key(k) => {
                    self.ui.key(k, s, &mut self.input);
                    changed = true;
                }
                Action::Stamp(serial, time, alt) => {
                    self.gesture.serial = serial;
                    self.gesture.time = time;
                    self.gesture.alt = alt;
                }
                Action::Leave | Action::PointerLeave(_) => unreachable!(),
                Action::Input => {
                    self.gesture.previous = None;
                    changed |= dismiss(&mut self.anchor, s)
                }
                Action::Page(n) => {
                    s.browse(n * s.rows.saturating_sub(1).max(1) as isize);
                    changed = true
                }
                #[cfg(feature = "clipboard")]
                Action::Copy(serial) => {
                    if let Err(e) = self.clip.copy_selection(s, serial, &self.primary) {
                        eprintln!("copy: {e}")
                    }
                }
                #[cfg(feature = "clipboard")]
                Action::Paste => {
                    if let Err(e) = self.clip.receive() {
                        eprintln!("paste: {e}")
                    }
                }
                Action::Pointer(px, py, event, shift) => {
                    let cell = grid_cell(s, px, py);
                    let (x, y) = cell.unwrap_or_else(|| clamped_cell(s, px, py));
                    let i = s.view_base() + y * s.cols + x;
                    let g = &mut self.gesture;
                    #[cfg(feature = "history")]
                    let dragging = g.bar.active();
                    #[cfg(not(feature = "history"))]
                    let dragging = false;
                    if !dragging
                        && s.mouse == 0
                        && self.anchor.is_none()
                        && self.held == 0
                        && matches!(event, Mouse::Move)
                        && matches!(actions.peek(),Some(Action::Pointer(_,_,Mouse::Move,m)) if *m==shift)
                    {
                        continue;
                    }
                    #[cfg(feature = "history")]
                    if match event {
                        Mouse::Button(0, true) => g.bar.press(s, self.size, px, py),
                        Mouse::Move => g.bar.motion(s, self.size, py),
                        Mouse::Button(0, false) => g.bar.release(),
                        _ => false,
                    } {
                        g.previous = None;
                        changed = true;
                        continue;
                    }
                    let dragging = self.anchor.is_some()
                        && matches!(event, Mouse::Move | Mouse::Button(0, false));
                    let owned = match event {
                        Mouse::Button(b, false) => self.held & (1 << b) != 0,
                        Mouse::Move => self.held != 0,
                        _ => false,
                    };
                    if cell.is_none() && !dragging && !owned && !matches!(event, Mouse::Wheel(_)) {
                        continue;
                    }
                    if owned || (s.mouse != 0 && s.sgr_mouse && !shift && !dragging) {
                        let (code, end) = match event {
                            Mouse::Wheel(up) => (if up { 64 } else { 65 }, 'M'),
                            Mouse::Button(b, down) => {
                                if down {
                                    self.held |= 1 << b;
                                } else if owned {
                                    self.held &= !(1 << b);
                                } else {
                                    continue;
                                }
                                (b, if down { 'M' } else { 'm' })
                            }
                            Mouse::Move
                                if s.mouse == 1003 || (s.mouse == 1002 && self.held != 0) =>
                            {
                                (32 + self.held.trailing_zeros().min(3) as u8, 'M')
                            }
                            _ => continue,
                        };
                        self.input
                            .extend(format!("\x1b[<{code};{};{}{end}", x + 1, y + 1).bytes());
                        continue;
                    }
                    match event {
                        Mouse::Button(0, true) => {
                            g.clicks = if g
                                .previous
                                .is_some_and(|(t, j)| j == i && g.time.wrapping_sub(t) <= 350)
                            {
                                g.clicks % 3 + 1
                            } else {
                                1
                            };
                            g.previous = Some((g.time, i));
                            g.start = px;
                            g.rectangle = g.alt && g.clicks == 1;
                            g.timer = None;
                            g.unit = s.unit(i, g.clicks);
                            self.anchor = Some(i);
                            changed |= s.selection.is_some() || g.clicks >= 2;
                            s.select_absolute((g.clicks >= 2).then_some(g.unit), g.rectangle);
                        }
                        Mouse::Button(2, true) => {
                            if let Some((a, b)) = s.selection {
                                let anchor = if i.abs_diff(a) < i.abs_diff(b) { b } else { a };
                                s.select_absolute(Some((anchor, i)), s.rectangular());
                                changed = true
                            }
                        }
                        #[cfg(feature = "clipboard")]
                        Mouse::Button(2, false) if s.selection.is_some() => {
                            let _ = self.primary.copy_selection(s, g.serial, &self.clip);
                        }
                        #[cfg(feature = "clipboard")]
                        Mouse::Button(1, true) => {
                            let _ = self.primary.receive();
                        }
                        Mouse::Move | Mouse::Button(0, false) => {
                            if let Some(a) = self.anchor {
                                changed |= g.extend(s, a, i, px);
                                if matches!(event, Mouse::Button(0, false)) {
                                    self.anchor = None;
                                    if a != i {
                                        g.previous = None
                                    }
                                    #[cfg(feature = "clipboard")]
                                    if s.selection.is_some() && !self.primary.manager.is_null() {
                                        let _ =
                                            self.primary.copy_selection(s, g.serial, &self.clip);
                                    }
                                }
                            }
                        }
                        Mouse::Wheel(up) => {
                            let mut lines = 3isize;
                            while !dragging
                                && self.anchor.is_none()
                                && s.mouse == 0
                                && matches!(actions.peek(),Some(Action::Pointer(_,_,Mouse::Wheel(v),m)) if *v==up && *m==shift)
                            {
                                actions.next();
                                lines = lines.saturating_add(3);
                            }
                            s.browse(if up { lines } else { -lines });
                            changed = true
                        }
                        _ => (),
                    }
                }
            }
        }
        #[cfg(feature = "desktop")]
        {
            self.capture = self.ui.mode != crate::ui::Mode::Normal;
            if let Some((value, serial)) = self.ui.copy.take()
                && let Err(e) = self.clip.copy(value, serial)
            {
                eprintln!("trout: {e}")
            }
            // Page and wheel actions can change the target without motion.
            self.ui.sync_offset(s);
            if std::mem::take(&mut self.ui.pointer_changed) {
                changed |= self
                    .ui
                    .hover(s, if self.hidden { (-1, -1) } else { self.pointer });
            }
            // wp_cursor_shape_device_v1 pointer (hand) and text (I-beam).
            let hand = if self.ui.closing() {
                self.ui
                    .close_target(self.pointer.0, self.pointer.1)
                    .is_some()
            } else {
                self.ui.over_link()
            };
            let icon = if hand { 4 } else { 9 };
            if !self.hidden
                && !self.shape_device.is_null()
                && icon != self.pointer_icon
                && let Some(serial) = self.pointer_serial
            {
                unsafe {
                    send(
                        self.shape_device,
                        1,
                        &mut [Arg { u: serial }, Arg { u: icon }],
                    );
                }
                self.pointer_icon = icon;
            }
        }
        #[cfg(feature = "history")]
        {
            changed |= self.gesture.bar.update_hover(s, self.size, self.pointer);
        }
        changed
    }
}

#[test]
fn mouse_modes_and_selection() {
    let mut w = Window::new();
    let mut s = Screen::new(6, 2);
    let mut p = trout::Parser::new();
    p.advance(&mut s, b"hello\x1b[?1006;1000h");
    for shift in [false, true] {
        w.actions
            .push(Action::Pointer(4, 4, Mouse::Button(0, true), shift));
        w.actions
            .push(Action::Pointer(44, 4, Mouse::Button(0, false), shift));
        w.actions(&mut s);
    }
    assert_eq!(s.selected(), "hello");
    assert_eq!(w.input, b"\x1b[<0;1;1M\x1b[<0;5;1m");
}

#[test]
fn input_cancels_drag_even_at_live_bottom() {
    let mut w = Window::new();
    w.keyboard.state = Some(xkb::State::us());
    let mut s = Screen::new(14, 3);
    trout::Parser::new().advance(&mut s, b"abcde");
    w.actions
        .push(Action::Pointer(4, 4, Mouse::Button(0, true), false));
    w.actions.push(Action::Pointer(44, 4, Mouse::Move, false));
    assert!(w.actions(&mut s));
    assert_eq!(s.selected(), "abcde");
    w.press(42, 1); // Shift
    assert!(!w.actions(&mut s));
    #[cfg(feature = "clipboard")]
    {
        w.keyboard.state.as_mut().unwrap().update(5, 0, 0, 0);
        w.press(46, 2); // Ctrl+Shift+C
        assert!(!w.actions(&mut s));
        w.keyboard.state.as_mut().unwrap().update(0, 0, 0, 0);
    }
    assert_eq!(s.selected(), "abcde");
    s.dirty.fill(false);
    w.press(30, 3);
    w.actions.push(Action::Pointer(54, 4, Mouse::Move, false));
    w.actions
        .push(Action::Pointer(54, 4, Mouse::Button(0, false), false));
    assert!(w.actions(&mut s));
    assert_eq!(s.selection, None);
    assert!(s.dirty.iter().copied().eq([true, false, false]));
    assert_eq!(w.input, b"a");
    assert_eq!(s.row(0)[0].ch, 'a');
}

#[test]
fn local_drag_survives_shift_release_and_click_jitter() {
    let mut w = Window::new();
    let mut s = Screen::new(8, 2);
    trout::Parser::new().advance(&mut s, b"abcde\x1b[?1006;1000h");
    for (x, mouse, shift) in [
        (4, Mouse::Button(0, true), true),
        (5, Mouse::Move, true),
        (5, Mouse::Button(0, false), false),
    ] {
        w.actions.push(Action::Pointer(x, 4, mouse, shift));
    }
    assert!(!w.actions(&mut s));
    assert_eq!(s.selection, None);
    w.actions
        .push(Action::Pointer(44, 4, Mouse::Button(0, true), true));
    w.actions
        .push(Action::Pointer(4, 4, Mouse::Button(0, false), false));
    assert!(w.actions(&mut s));
    assert_eq!(s.selected(), "abcde");
    assert!(w.input.is_empty() && w.anchor.is_none());
}

#[test]
fn click_units_extension_and_box() {
    let mut w = Window::new();
    let mut s = Screen::new(10, 2);
    trout::Parser::new().advance(&mut s, b"hi trout\r\nabcdef");
    for (t, button, x, y, alt, expected) in [
        (10, 0, 37, 4, false, "t"),
        (100, 0, 34, 4, false, "trout"),
        (200, 0, 34, 4, false, "hi trout"),
        (700, 0, 34, 4, false, ""),
        (800, 0, 34, 4, false, "trout"),
        (900, 2, 4, 4, false, "hi trout"),
        (1600, 0, 14, 24, true, "i t\nbcd"),
    ] {
        w.actions.push(Action::Stamp(1, t, alt));
        w.actions.push(Action::Pointer(
            if button == 0 { 34 } else { x },
            4,
            Mouse::Button(button, true),
            false,
        ));
        w.actions
            .push(Action::Pointer(x, y, Mouse::Button(button, false), false));
        w.actions(&mut s);
        assert_eq!(s.selected(), expected, "time {t}");
    }
}
#[cfg(feature = "history")]
#[test]
fn drag_scroll_reaches_history_without_motion() {
    let mut w = Window::new();
    let mut s = Screen::new(5, 2);
    trout::Parser::new().advance(&mut s, b"one\r\ntwo\r\nthree");
    w.actions
        .push(Action::Pointer(24, 4, Mouse::Button(0, true), false));
    w.actions(&mut s);
    w.pointer = (4, -2);
    let mut timeout = -1;
    assert!(w.drag_scroll(&mut s, &mut timeout));
    assert!(timeout > 0);
    assert_eq!(s.selected(), "one\ntwo");
}

#[cfg(feature = "clipboard")]
#[test]
#[ignore = "requires an isolated compositor with primary selection"]
fn isolated_primary_roundtrip() -> crate::Result<()> {
    if std::env::var_os("TROUT_TEST_PRIMARY").is_none() {
        return Ok(());
    }
    let conn = Connection::open(crate::Backend::Shm)?;
    let font = std::fs::read(std::env::var_os("TROUT_FONT").unwrap())?;
    let mut text = crate::text::Text::new(&font)?;
    let mut s = Screen::new(80, 24);
    trout::Parser::new().advance(&mut s, b"trout");
    let mut window = conn.pending()?;
    conn.present(&mut window, &mut s, &mut text)?;
    drop(window);
    for _ in 0..3 {
        conn.roundtrip()?;
    }
    {
        let mut w = conn.pending()?;
        assert!(w.focused);
        w.actions
            .push(Action::Pointer(4, 4, Mouse::Button(0, true), false));
        w.actions
            .push(Action::Pointer(44, 4, Mouse::Button(0, false), false));
        w.actions(&mut s);
    }
    for _ in 0..3 {
        conn.roundtrip()?;
    }
    {
        let mut w = conn.pending()?;
        w.actions
            .push(Action::Pointer(4, 4, Mouse::Button(1, true), false));
        w.actions(&mut s);
        assert!(w.primary.fd() >= 0);
    }
    for _ in 0..50 {
        conn.roundtrip()?;
        if let Some(data) = conn.pending()?.primary.read() {
            assert_eq!(data, b"trout");
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("primary transfer timed out")
}

#[test]
fn zoom_bindings_and_coalescing() {
    let mut w = Window::new();
    w.keyboard.state = Some(xkb::State::us());
    let mut s = Screen::new(80, 24);
    w.keyboard.state.as_mut().unwrap().update(1, 0, 0, 0);
    assert!(!w.zoom_wheel(true, true));
    w.keyboard.state.as_mut().unwrap().update(4, 0, 0, 0);
    w.press(13, 1); // Ctrl+=
    assert_eq!(w.zoom_target, Some(34));
    w.press(12, 2);
    assert!(w.zoom_target.is_none());
    w.keyboard.state.as_mut().unwrap().update(5, 0, 0, 0);
    w.press(13, 3); // Ctrl++
    assert!(w.zoom_wheel(true, true));
    assert!(w.zoom_wheel(false, false));
    assert_eq!(w.zoom_target, Some(33));
    assert!(w.apply_zoom(&mut s));
    assert!(!w.apply_zoom(&mut s));
    assert_eq!(trout::appearance().half_px, 33);
    assert_eq!((s.cols, s.rows), (80, 22));
    w.keyboard.state.as_mut().unwrap().update(4, 0, 0, 0);
    for _ in 0..100 {
        w.zoom_wheel(true, false);
    }
    assert_eq!(w.zoom_target, Some(144));
    assert!(w.apply_zoom(&mut s));
    for _ in 0..100 {
        w.zoom_wheel(false, false);
    }
    assert_eq!(w.zoom_target, Some(12));
    assert!(w.apply_zoom(&mut s));
    w.press(11, 4);
    assert!(w.apply_zoom(&mut s));
    assert_eq!(trout::appearance().half_px, 32);
    assert_eq!((s.cols, s.rows), (80, 24));
    assert!(w.input.is_empty());
}

#[cfg(feature = "history")]
#[test]
fn resize_recovers_wraps_and_rows_below_cursor() {
    let mut w = Window::new();
    let mut s = Screen::new(30, 5);
    let mut p = trout::Parser::new();
    p.advance(
        &mut s,
        "first 0123456789界 tail\r\nsecond abcdefghijkl\r\nthird line\x1b[1;2H".as_bytes(),
    );
    let before: Vec<_> = (0..3).map(|i| s.row(i).to_vec()).collect();
    for (cols, rows) in [(8, 2), (6, 3), (15, 4), (30, 5)] {
        w.resize_grid(&mut s, cols, rows)
    }
    for (i, row) in before.iter().enumerate() {
        assert!(row == s.row(i), "lost row {i}");
    }
    assert_eq!((s.x, s.y), (1, 0));
}

#[cfg(feature = "desktop")]
#[test]
fn map_overrides_default_and_unbind_forwards_to_pty() {
    let mut w = Window::new();
    w.keyboard.state = Some(xkb::State::us());
    let mut s = Screen::new(40, 8);
    w.keyboard.state.as_mut().unwrap().update(5, 0, 0, 0);
    let dir = std::env::temp_dir().join(format!("trout-map-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("trout.conf");
    std::fs::write(&path, "map Ctrl+Shift+F zoom_in\n").unwrap();
    w.ui.settings = crate::ui::Settings::load(&dir).unwrap();
    w.press(33, 1);
    assert_eq!(w.zoom_target, Some(34));
    std::fs::write(&path, "map Ctrl+Shift+F zoom_in\nmap Ctrl+Shift+F unbind\n").unwrap();
    w.ui.settings = crate::ui::Settings::load(&dir).unwrap();
    w.press(33, 2);
    w.actions(&mut s);
    assert_eq!(w.input, b"\x06");
    assert_eq!(w.zoom_target, Some(34));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn leave_cancels_drag_without_discarding_selection() {
    let mut w = Window::new();
    let mut s = Screen::new(10, 2);
    trout::Parser::new().advance(&mut s, b"abc");
    s.select(Some((0, 1)));
    w.anchor = Some(0);
    w.gesture.timer = Some(std::time::Instant::now());
    w.actions.push(Action::Leave);
    w.actions(&mut s);
    assert!(w.anchor.is_none() && w.gesture.timer.is_none());
    assert_eq!(s.selected(), "ab");
}

#[test]
fn application_receives_motion_and_wheel_barriers() {
    let mut w = Window::new();
    let mut s = Screen::new(16, 4);
    trout::Parser::new().advance(&mut s, b"\x1b[?1006;1003h");
    for (x, event) in [
        (4, Mouse::Move),
        (14, Mouse::Move),
        (14, Mouse::Wheel(true)),
        (24, Mouse::Wheel(true)),
    ] {
        w.actions.push(Action::Pointer(x, 4, event, false));
    }
    w.actions(&mut s);
    assert_eq!(
        w.input,
        b"\x1b[<35;1;1M\x1b[<35;2;1M\x1b[<64;2;1M\x1b[<64;3;1M"
    );
}

#[test]
fn sgr_drag_tracks_buttons_across_modifier_changes() {
    let mut w = Window::new();
    let mut s = Screen::new(8, 3);
    trout::Parser::new().advance(&mut s, b"\x1b[?1006;1002h");
    for (event, shift) in [
        (Mouse::Button(0, false), false),
        (Mouse::Button(0, true), false),
        (Mouse::Button(2, true), false),
        (Mouse::Button(2, false), false),
        (Mouse::Move, false),
        (Mouse::Button(0, false), true),
        (Mouse::Move, false),
    ] {
        w.actions.push(Action::Pointer(4, 4, event, shift));
    }
    w.actions(&mut s);
    assert_eq!(
        String::from_utf8(w.input).unwrap(),
        "\x1b[<0;1;1M\x1b[<2;1;1M\x1b[<2;1;1m\x1b[<32;1;1M\x1b[<0;1;1m"
    );
}

#[test]
fn mouse_padding_ignores_presses_but_finishes_drags() {
    let mut w = Window::new();
    let mut s = Screen::new(8, 3);
    trout::Parser::new().advance(&mut s, b"\x1b[?1006;1003h");
    for (x, y) in [(0, 4), (4, 0), (84, 4), (4, 64)] {
        for e in [Mouse::Move, Mouse::Button(0, true), Mouse::Button(0, false)] {
            w.actions.push(Action::Pointer(x, y, e, false));
        }
    }
    w.actions
        .push(Action::Pointer(14, 4, Mouse::Button(0, true), false));
    w.actions
        .push(Action::Pointer(-3, 4, Mouse::Button(0, false), false));
    w.actions(&mut s);
    assert_eq!(w.input, b"\x1b[<0;2;1M\x1b[<0;1;1m");
}

#[test]
fn triple_drag_over_empty_line() {
    let mut w = Window::new();
    let mut s = Screen::new(8, 3);
    trout::Parser::new().advance(&mut s, b"one\r\n\r\nthree");
    for t in [10, 20, 30] {
        w.actions.push(Action::Stamp(1, t, false));
        w.actions
            .push(Action::Pointer(4, 4, Mouse::Button(0, true), false));
        if t < 30 {
            w.actions
                .push(Action::Pointer(4, 4, Mouse::Button(0, false), false));
        }
    }
    w.actions.push(Action::Pointer(4, 24, Mouse::Move, false));
    w.actions(&mut s);
    assert_eq!(s.selected(), "one");
    w.actions
        .push(Action::Pointer(4, 44, Mouse::Button(0, false), false));
    w.actions(&mut s);
    assert_eq!(s.selected(), "one\n\nthree");
}

#[test]
fn pointer_leave_completes_queued_drag_once() {
    let mut w = Window::new();
    let mut s = Screen::new(8, 3);
    trout::Parser::new().advance(&mut s, b"\x1b[?1006;1002h");
    w.actions
        .push(Action::Pointer(4, 4, Mouse::Button(0, true), false));
    w.actions.push(Action::PointerLeave((14, 4)));
    w.actions
        .push(Action::Pointer(14, 4, Mouse::Button(0, false), false));
    w.actions(&mut s);
    assert_eq!(w.input, b"\x1b[<0;1;1M\x1b[<0;2;1m");
}

#[cfg(all(feature = "desktop", feature = "history"))]
#[test]
fn stationary_pointer_follows_scrolled_links_in_same_frame() {
    let mut w = Window::new();
    let mut s = Screen::new(24, 2);
    trout::Parser::new().advance(&mut s, b"https://example.org/a\r\n\x1b]8;;https://example.org/b\x07link\x1b]8;;\x07\r\nplain\r\nlast");
    let pad = trout::appearance().pad as i32;
    w.pointer = (pad + 1, pad + 1);
    w.ui.pointer_changed = true;
    for (page, expected) in [(0, false), (1, true), (1, true), (-2, false)] {
        w.actions.push(Action::Page(page));
        w.actions(&mut s);
        w.ui.tick(&mut s, &mut -1, true);
        assert_eq!(w.ui.over_link(), expected, "page {page}");
        if expected {
            w.ui.click(&s, 0, 0, 1, true);
            let expected_url = if s.offset() == 1 {
                "https://example.org/b"
            } else {
                "https://example.org/a"
            };
            assert_eq!(w.ui.copy.take().unwrap().0, expected_url);
        }
    }
}

#[test]
fn keyboard_leave_stops_modifier_shortcuts_on_unfocused_pointer_events() {
    let mut w = Window::new();
    w.keyboard.state = Some(xkb::State::us());
    w.keyboard.state.as_mut().unwrap().update(4, 1, 2, 0);
    w.keyboard.leave();
    assert!(!w.zoom_wheel(true, false));
    let state = w.keyboard.state.as_mut().unwrap();
    assert!(!state.active(c"Shift") && !state.active(c"Lock"));
    state.update(4, 0, 0, 0);
    assert!(w.zoom_wheel(true, false));
}
