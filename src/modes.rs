use crate::Screen;
#[cfg(feature = "kitty-keyboard")]
use crate::parser::Params;

#[derive(Default)]
pub(crate) struct Modes {
    pub(super) vt: crate::vt::Vt,
    pub sync: bool,
    pub focus: bool,
    #[cfg(feature = "desktop")]
    pub command: String,
    // OSC 133 marks the start of the current editable shell prompt.
    pub prompt: Option<usize>,
    pub redraw_prompt: bool,
    pub flags: u16,
    #[cfg(feature = "kitty-keyboard")]
    stack: Vec<u16>,
    #[cfg(feature = "links")]
    links: Vec<(Box<str>, Box<str>)>,
    #[cfg(feature = "links")]
    pub link: u16,
}
impl Screen {
    pub(crate) fn prompt_marker(&mut self, osc: &[u8]) {
        let Some(marker) = osc.strip_prefix(b"133;") else {
            return;
        };
        match marker.split(|b| *b == b';').next() {
            Some(b"A") => {
                // The shell moves up by its *previous* number of input rows
                // before repainting. Zoom may already have changed that count.
                if self.modes.redraw_prompt
                    && self.x == 0
                    && let Some(y) = self.modes.prompt
                {
                    self.goto(0, y);
                }
                self.modes.redraw_prompt = false;
                self.modes.prompt = (self.x == 0 && !self.alternate()).then_some(self.y);
            }
            Some(b"C" | b"D") => self.modes.prompt = None,
            _ => (),
        }
    }
    pub fn focus_event(&mut self, focused: bool, out: &mut Vec<u8>) {
        if self.unfocused == focused {
            self.unfocused = !focused;
            if self.modes.focus {
                out.extend(if focused { b"\x1b[I" } else { b"\x1b[O" })
            }
        }
    }
    pub fn synchronized(&self) -> bool {
        self.modes.sync
    }
    pub fn keyboard_flags(&self) -> u16 {
        self.modes.flags
    }
    #[cfg(feature = "kitty-keyboard")]
    pub(crate) fn keyboard_mode(&mut self, op: u8, p: &Params) {
        let mut args = p.iter().map(|a| a[0]);
        let n = args.next().unwrap_or(0);
        let flags = n & 31;
        let m = &mut self.modes;
        match op {
            b'?' => self.replies.extend(format!("\x1b[?{}u", m.flags).bytes()),
            b'>' => {
                if m.stack.len() == 16 {
                    m.stack.remove(0);
                }
                m.stack.push(m.flags);
                m.flags = flags;
            }
            b'<' => {
                for _ in 0..n.clamp(1, 17) {
                    m.flags = m.stack.pop().unwrap_or(0)
                }
            }
            b'=' => match args.next().unwrap_or(1) {
                1 => m.flags = flags,
                2 => m.flags |= flags,
                3 => m.flags &= !flags,
                _ => (),
            },
            _ => (),
        }
    }
    #[cfg(feature = "links")]
    pub(crate) fn osc(&mut self, bytes: &[u8]) {
        let Some(rest) = bytes.strip_prefix(b"8;") else {
            return;
        };
        let m = &mut self.modes;
        m.link = 0;
        let Some((params, url)) = std::str::from_utf8(rest)
            .ok()
            .and_then(|s| s.split_once(';'))
        else {
            return;
        };
        if url.is_empty() || url.len() > 2048 || url.chars().any(char::is_control) {
            return;
        }
        // An OSC 8 id may be reused for different destinations. Intern
        // the pair, keeping the per-cell index and existing entry cap.
        let id = params
            .split(':')
            .find_map(|v| v.strip_prefix("id="))
            .filter(|v| v.len() <= 256 && !v.chars().any(char::is_control))
            .unwrap_or("");
        if let Some(i) = m
            .links
            .iter()
            .position(|(u, key)| &**u == url && &**key == id)
        {
            m.link = i as u16 + 1
        } else if m.links.len() < 256 {
            m.links.push((url.into(), id.into()));
            m.link = m.links.len() as u16
        }
    }
    #[cfg(feature = "links")]
    pub fn link_at(&self, x: usize, y: usize) -> Option<&str> {
        if x >= self.cols || y >= self.rows {
            return None;
        }
        let id = self.view_row(y).get(x)?.link;
        self.modes
            .links
            .get(id.checked_sub(1)? as usize)
            .map(|(url, _)| &**url)
    }

    #[cfg(feature = "links")]
    pub fn grouped_link(&self, link: u16) -> bool {
        link != 0
            && self
                .modes
                .links
                .get(usize::from(link - 1))
                .is_some_and(|(_, id)| !id.is_empty())
    }
}
