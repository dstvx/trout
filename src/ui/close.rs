//! Cell coordinates shared by drawing, keyboard focus and pointer hit testing.
use super::{Cell, Mode, Screen, Ui};

#[derive(Default)]
pub(crate) struct Dialog {
    pub grid: (usize, usize),
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    buttons: usize,
    labels: [&'static str; 2],
    pressed: Option<usize>,
}

impl Dialog {
    fn button(&self, x: usize, y: usize) -> Option<usize> {
        if y != self.buttons {
            return None;
        }
        let mut start = self.start();
        for (i, label) in self.labels.iter().enumerate() {
            if (start..start + label.len()).contains(&x) {
                return Some(i);
            }
            start += label.len() + self.gap();
        }
        None
    }
    fn gap(&self) -> usize {
        if self.width >= 15 { 2 } else { 0 }
    }
    fn start(&self) -> usize {
        self.left
            + (self
                .width
                .saturating_sub(self.labels[0].len() + self.labels[1].len() + self.gap()))
                / 2
    }
    pub fn contains(&self, x: usize, y: usize) -> bool {
        (self.left..self.left + self.width).contains(&x)
            && (self.top..self.top + self.height).contains(&y)
    }
}
impl Ui {
    pub(super) fn draw_close(&mut self, s: &Screen) {
        let question = &self.settings.close_prompt;
        let width = (question.chars().count() + 8).max(28).min(s.cols);
        let border = width >= 17 && s.rows >= 5;
        let height = if border { 5 } else { s.rows.min(3) };
        let left = (s.cols - width) / 2;
        let top = (s.rows - height) / 2;
        let buttons = top + height - 1 - usize::from(border);
        let labels = match width {
            15.. => ["[ Yes ]", "[ No ]"],
            9.. => ["[Yes]", "[No]"],
            6.. => ["[Y]", "[N]"],
            1 => ["Y", ""],
            _ => ["Y", "N"],
        };
        let d = Dialog {
            grid: (s.cols, s.rows),
            left,
            top,
            width,
            height,
            buttons,
            labels,
            pressed: self.dialog.pressed,
        };
        for y in top..top + height {
            let mut row = vec![' '; width];
            if border {
                if y == top || y == top + height - 1 {
                    row.fill('─');
                    (row[0], row[width - 1]) = if y == top {
                        ('╭', '╮')
                    } else {
                        ('╰', '╯')
                    };
                } else {
                    row[0] = '│';
                    row[width - 1] = '│';
                }
            }
            if y == buttons {
                let mut x = d.start() - left;
                for label in labels {
                    for ch in label.chars() {
                        row[x] = ch;
                        x += 1
                    }
                    x += d.gap();
                }
            } else if y == top + usize::from(border) {
                let n = question
                    .chars()
                    .count()
                    .min(width - 4 * usize::from(border));
                for (dst, c) in row[(width - n) / 2..]
                    .iter_mut()
                    .zip(question.chars().take(n))
                {
                    *dst = c
                }
            }
            self.shown.push((y * s.cols + left, row));
        }
        self.dialog = d;
    }

    pub(super) fn close_cell(&self, x: usize, y: usize) -> Cell {
        let d = &self.dialog;
        let mut c = Cell {
            ch: self.shown[y - d.top].1[x - d.left],
            ..Cell::default()
        };
        if let Some(button) = d.button(x, y) {
            c.bold = true;
            if button == self.index {
                c.bg = 0x9bc5e8;
                c.fg = trout::BG
            } else {
                c.bg = 0x30343b
            }
        } else if y == d.top
            || y == d.top + d.height - 1
            || x == d.left
            || x == d.left + d.width - 1
        {
            c.fg = 0x9bc5e8;
        }
        c
    }

    fn finish_close(&mut self, yes: bool) {
        self.confirmed_close = yes;
        self.mode(Mode::Normal);
    }
    pub(super) fn close_key(&mut self, symbol: u32, ch: char) {
        match symbol {
            0xff0d | 0xff8d => self.finish_close(self.index == 0),
            0xff1b => self.finish_close(false),
            0xff51 | 0xff52 => self.index = 0,
            0xff53 | 0xff54 => self.index = 1,
            0xff09 | 0xfe20 => self.index ^= 1,
            _ => match ch.to_ascii_lowercase() {
                'y' => self.finish_close(true),
                'n' => self.finish_close(false),
                _ => (),
            },
        }
    }
    pub fn close_target(&self, px: i32, py: i32) -> Option<usize> {
        let a = trout::appearance();
        let x = usize::try_from(px).ok()?.checked_sub(a.pad)? / a.width;
        let y = usize::try_from(py).ok()?.checked_sub(a.pad)? / a.pitch;
        self.dialog.button(x, y)
    }
    pub fn close_click(&mut self, px: i32, py: i32, down: bool) {
        let target = self.close_target(px, py);
        if down {
            self.dialog.pressed = target;
            if let Some(i) = target {
                self.index = i;
                self.refresh = true
            }
        } else if let Some(i) = self.dialog.pressed.take()
            && target == Some(i)
        {
            self.finish_close(i == 0);
        }
    }
}

#[test]
fn keyboard_and_pointer_share_centered_buttons() {
    use super::{Confirm, Key};
    let mut ui = Ui::default();
    let mut screen = Screen::new(80, 24);
    let mut input = Vec::new();
    let key = |symbol| Key {
        symbol,
        ch: '\0',
        shift: false,
        serial: 1,
    };
    for (movement, confirm) in [(0xff53, false), (0xff09, false), (0xff51, true)] {
        ui.ask(Confirm::Close);
        ui.tick(&mut screen, &mut -1, true);
        assert_eq!((ui.dialog.left, ui.dialog.top), (26, 9));
        assert_eq!(ui.close_cell(35, 12).bg, 0x9bc5e8);
        ui.key(key(movement), &mut screen, &mut input);
        assert_eq!(ui.close_cell(44, 12).bg == 0x9bc5e8, !confirm);
        ui.key(key(0xff0d), &mut screen, &mut input);
        assert_eq!(ui.confirmed_close, confirm);
        assert!(input.is_empty());
    }
    let a = trout::appearance();
    for (x, confirm) in [(44, false), (35, true)] {
        ui.ask(Confirm::Close);
        ui.tick(&mut screen, &mut -1, true);
        for down in [true, false] {
            ui.close_click(
                (a.pad + x * a.width) as i32,
                (a.pad + 12 * a.pitch) as i32,
                down,
            )
        }
        assert!(!ui.closing());
        assert_eq!(ui.confirmed_close, confirm);
    }
    ui.ask(Confirm::Close);
    for cols in 1..32 {
        for rows in 1..7 {
            let mut s = Screen::new(cols, rows);
            ui.tick(&mut s, &mut -1, true);
            assert!(s.overlay.0 <= cols && s.overlay.1 <= rows);
        }
    }
}
