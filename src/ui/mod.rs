//! Keyboard overlays never write to the terminal grid or its scrollback.
mod bindings;
mod close;
mod config;
mod targets;
pub use config::Settings;
use std::time::{Duration, Instant};
use targets::open_url;
pub use targets::quote_paths;
use trout::{Cell, Screen};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Normal,
    Find,
    Hints,
    Unicode,
    Palette,
    Confirm,
}

pub enum Confirm {
    Paste(Vec<u8>),
    Close,
    Clipboard(String),
}
const COMMANDS: &[(char, &str)] = &[
    ('w', "New window here"),
    ('f', "Find in scrollback"),
    ('k', "Previous prompt"),
    ('j', "Next prompt"),
    ('o', "Select last output"),
    ('y', "Copy last command"),
    ('h', "URL and path hints"),
    ('u', "Unicode character"),
    ('r', "Reload settings"),
    ('t', "Toggle smooth cursor"),
    ('n', "Toggle completion alerts"),
    ('b', "Toggle visual bell"),
    ('l', "Return to live output"),
];
const SYMBOLS: &[(char, &str)] = &[
    ('→', "right arrow"),
    ('←', "left arrow"),
    ('↑', "up arrow"),
    ('↓', "down arrow"),
    ('✓', "check mark"),
    ('✗', "cross mark"),
    ('★', "star"),
    ('♥', "heart"),
    ('•', "bullet"),
    ('…', "ellipsis"),
    ('—', "em dash"),
    ('·', "middle dot"),
    ('π', "pi"),
    ('λ', "lambda"),
    ('Ω', "omega"),
    ('α', "alpha"),
    ('β', "beta"),
    ('∞', "infinity"),
    ('≈', "approx"),
    ('≠', "not equal"),
    ('≤', "less equal"),
    ('≥', "greater equal"),
    ('±', "plus minus"),
    ('°', "degree"),
    ('×', "multiply"),
    ('─', "horizontal line"),
    ('█', "block"),
];
#[derive(Clone, Copy)]
pub struct Key {
    pub symbol: u32,
    pub ch: char,
    pub shift: bool,
    pub serial: u32,
}
struct Glide {
    start: (usize, usize),
    at: Instant,
    duration_ms: u32,
}
impl Glide {
    fn sample(&self, now: Instant, end: (usize, usize)) -> Option<(usize, usize)> {
        // Keep the quick ease-out for typing. Longer moves gradually blend
        // toward smoothstep so the first frame doesn't skip half a word.
        let elapsed = now.duration_since(self.at).as_secs_f64() * 1000.0;
        let remaining = 1.0 - (elapsed / f64::from(self.duration_ms)).min(1.0);
        let blend = f64::from(self.duration_ms - 68) / 96.0;
        let weight = remaining * remaining * (1.0 + 2.0 * blend * (1.0 - remaining));
        let axis =
            |a: usize, b: usize| (b as f64 + (a as f64 - b as f64) * weight).round() as usize;
        let p = (axis(self.start.0, end.0), axis(self.start.1, end.1));
        (p != end).then_some(p)
    }
}
#[derive(Default)]
pub struct Ui {
    pub mode: Mode,
    pub pid: u32,
    pub cwd: Option<std::path::PathBuf>,
    pub confirmed_close: bool,
    pub(crate) dialog: close::Dialog,
    pending: Option<Confirm>,
    query: String,
    index: usize,
    count: usize,
    active: Option<(usize, usize)>,
    hits: Vec<(usize, usize)>,
    cached_hits: Vec<(usize, usize)>,
    cached_query: String,
    back: Option<Box<(String, Vec<(usize, usize)>)>>,
    plan: Option<Box<trout::QueryPlan>>,
    complete: bool,
    targets: Vec<targets::Target>,
    hover: Option<(usize, usize, u16)>,
    hover_grid: Option<(usize, usize, usize)>,
    shown: Vec<(usize, Vec<char>)>,
    notice: Option<(Instant, String)>,
    last_offset: usize,
    prompt: Option<usize>,
    last_cursor: Option<(usize, usize)>,
    glide: Option<Glide>,
    bell: Option<Instant>,
    flash: u32,
    pub settings: Settings,
    pub reload: bool,
    pub copy: Option<(String, u32)>,
    pub pointer_changed: bool,
    refresh: bool,
    content_pending: bool,
    pub revision: u32,
}
impl Ui {
    pub fn closing(&self) -> bool {
        matches!(self.pending, Some(Confirm::Close))
    }
    pub fn ask(&mut self, request: Confirm) {
        if self.closing() {
            return;
        }
        if self.pending.is_some() && !matches!(request, Confirm::Close) {
            return;
        }
        self.mode(Mode::Confirm);
        self.pending = Some(request);
    }
    pub fn notice(&mut self, msg: impl Into<String>) {
        self.notice = Some((Instant::now() + Duration::from_millis(1200), msg.into()));
        self.refresh = true;
    }
    pub fn ring(&mut self) {
        if self.settings.bell {
            self.bell = Some(Instant::now());
        }
    }
    pub fn resized(&mut self, s: &Screen, zoom: bool) {
        self.glide = None;
        self.last_cursor = None;
        self.hover = None;
        self.pointer_changed = true;
        self.notice(if zoom {
            format!(
                " Zoom {}%  ·  {} × {} ",
                (trout::user_zoom() * 100 + 16) / 32,
                s.cols,
                s.rows
            )
        } else {
            format!(" {} × {} ", s.cols, s.rows)
        });
        self.content_changed();
    }
    pub fn content_changed(&mut self) {
        self.hover_grid = None;
        self.back = None;
        self.complete = false;
        if self.prompt.take().is_some() {
            self.refresh = true
        }
        self.content_pending = matches!(self.mode, Mode::Find | Mode::Hints);
        if self.hover.is_some() || self.mode == Mode::Normal {
            self.pointer_changed = true;
        }
    }
    pub fn over_link(&self) -> bool {
        self.hover.is_some()
    }
    pub fn hover(&mut self, s: &Screen, (x, y): (i32, i32)) -> bool {
        let ui = trout::appearance();
        let col = (x - ui.pad as i32).max(-1);
        let row = (y - ui.pad as i32).max(-1);
        let grid = (s.view_base(), s.cols, s.rows);
        let (cx, cy) = (col as usize / ui.width, row as usize / ui.pitch);
        if col >= 0
            && row >= 0
            && cx < s.cols
            && cy < s.rows
            && self.mode == Mode::Normal
            && self.hover_grid == Some(grid)
            && self
                .hover
                .is_some_and(|(a, b, _)| (a..=b).contains(&(cy * s.cols + cx)))
        {
            return false;
        }
        self.hover_grid = None;
        let next = if col < 0 || row < 0 || self.mode != Mode::Normal {
            None
        } else {
            targets::at(s, col as usize / ui.width, row as usize / ui.pitch)
                .map(|t| (t.start, t.end))
        };
        let mut group = 0;
        if let Some((a, b)) = next {
            let row = s.view_row(cy);
            if (a / s.cols == cy
                && b / s.cols == cy
                && row[a % s.cols..=b % s.cols]
                    .iter()
                    .all(|cell| cell.link == row[cx].link))
                || (row[cx].link != 0 && s.link_at(cx, cy).is_some_and(targets::is_url))
            {
                if s.grouped_link(row[cx].link) {
                    group = row[cx].link;
                }
                self.hover_grid = Some(grid)
            }
        }
        let next = next.map(|(a, b)| (a, b, group));
        if self.hover == next {
            return false;
        }
        self.hover = next;
        self.refresh = true;
        true
    }
    pub fn click(&mut self, s: &Screen, x: usize, y: usize, serial: u32, copy: bool) {
        if let Some(t) = targets::at(s, x, y) {
            if copy {
                self.copy = Some((t.value, serial))
            } else {
                self.launch(&t.value)
            }
        }
    }
    fn launch(&mut self, url: &str) {
        if !targets::is_url(url) {
            if !targets::launch_window(self.pid, self.cwd.as_deref(), Some(url)) {
                self.notice(" Cannot open local path ")
            }
        } else if !open_url(url) {
            self.notice(" Cannot open URL ")
        }
    }
    fn mode(&mut self, mode: Mode) {
        self.prompt = None;
        self.dialog = Default::default();
        self.mode = mode;
        self.complete = false;
        self.cached_hits = Vec::new();
        self.plan = None;
        self.back = None;
        self.pending = None;
        self.content_pending = false;
        self.query.clear();
        self.index = 0;
        self.count = 0;
        self.active = None;
        self.hits.clear();
        self.targets.clear();
        self.hover = None;
        self.pointer_changed = true;
        self.notice = None;
        self.refresh = true;
    }
    pub fn command(&mut self, c: char, s: &mut Screen, serial: u32) {
        if self.pending.is_some() {
            return;
        }
        let current = self.prompt;
        self.mode(Mode::Normal);
        match c {
            'w' => {
                if !targets::launch_window(self.pid, self.cwd.as_deref(), None) {
                    self.notice(" Cannot open window ")
                }
            }
            'p' => self.mode(Mode::Palette),
            'u' => self.mode(Mode::Unicode),
            'f' => self.mode(Mode::Find),
            'h' => {
                self.targets = targets::visible(s);
                if self.targets.is_empty() {
                    self.notice(" No visible links or paths ")
                } else {
                    self.mode = Mode::Hints;
                }
            }
            'k' | 'j' => {
                if let Some(y) = s.jump_prompt(current, c == 'k') {
                    self.prompt = Some(y);
                    self.last_offset = s.offset();
                    self.pointer_changed = true;
                } else {
                    self.prompt = current;
                    self.notice(" No more prompt markers ")
                }
            }
            'o' => {
                if !s.select_output() {
                    self.notice(" No saved output ")
                }
            }
            'y' => {
                if s.last_command().is_empty() {
                    self.notice(" No saved command ")
                } else {
                    self.copy = Some((s.last_command().to_string(), serial));
                    self.notice(" Command copied ");
                }
            }
            'r' => self.reload = true,
            'l' => s.browse(isize::MIN),
            'n' => {
                self.settings.alerts = !self.settings.alerts;
                self.notice(if self.settings.alerts {
                    " Alerts on "
                } else {
                    " Alerts off "
                });
            }
            't' => {
                self.settings.smooth = !self.settings.smooth;
                self.notice(if self.settings.smooth {
                    " Smooth cursor on "
                } else {
                    " Smooth cursor off "
                });
            }
            'b' => {
                self.settings.bell = !self.settings.bell;
                self.notice(if self.settings.bell {
                    " Visual bell on "
                } else {
                    " Visual bell off "
                });
            }
            _ => (),
        }
    }
    fn find(&mut self, s: &Screen, step: i32, reset: bool) {
        let mut prior = None;
        let mut first = None;
        let mut next = None;
        let pivot = if reset {
            usize::MAX
        } else {
            self.active.map_or(usize::MAX, |a| a.0)
        };
        let mut count = 0;
        let mut last = None;
        let mut consume = |a, b| {
            count += 1;
            let item = Some((a, b, count));
            last = item;
            if first.is_none() {
                first = item
            }
            if a < pivot || (step == 0 && a == pivot) {
                prior = item
            }
            if a > pivot && next.is_none() {
                next = item
            }
        };
        if self.back.as_ref().is_some_and(|p| p.0 == self.query) {
            (self.cached_query, self.cached_hits) = *self.back.take().unwrap();
            self.complete = true
        }
        if self.complete && self.query == self.cached_query {
            for &(a, b) in &self.cached_hits {
                consume(a, b)
            }
        } else {
            let extend = self.complete
                && !self.cached_query.is_empty()
                && self.query.starts_with(&self.cached_query);
            let prior = if extend {
                std::mem::take(&mut self.cached_hits)
            } else {
                Vec::new()
            };
            self.cached_hits.clear();
            self.complete = true;
            let snapshot = extend && prior.len() <= 256 && self.cached_query.len() <= 128;
            let old = if snapshot {
                Some(std::mem::take(&mut self.cached_query))
            } else {
                None
            };
            self.cached_query.clone_from(&self.query);
            let mut record = |a, b| {
                consume(a, b);
                if self.cached_hits.len() < 4096 {
                    self.cached_hits.push((a, b))
                } else {
                    self.complete = false
                }
            };
            if extend {
                s.extend_matches(&self.query, &prior, &mut record);
                if let Some(old) = old {
                    self.back = Some(Box::new((old, prior)))
                }
            } else {
                s.planned_matches(
                    &self.query,
                    self.plan.get_or_insert_with(Default::default),
                    &mut record,
                )
            }
        }
        self.count = count;
        let chosen = if step > 0 {
            next.or(first)
        } else {
            prior.or(last)
        };
        self.active = chosen.map(|(a, b, k)| {
            self.index = k;
            (a, b)
        });
        self.refresh = true;
    }
    fn search(&mut self, s: &mut Screen, step: i32) {
        self.find(s, step, step == 0);
        if let Some((a, _)) = self.active {
            let y = a / s.cols;
            s.reveal_row(y.saturating_sub(s.rows / 2));
        }
    }
    fn choices(&self) -> Vec<(char, &'static str)> {
        let query = self.query.to_ascii_lowercase();
        let mut choices = if self.mode == Mode::Unicode {
            SYMBOLS
        } else {
            COMMANDS
        }
        .iter()
        .copied()
        .filter(|(_, name)| name.to_ascii_lowercase().contains(&query))
        .collect::<Vec<_>>();
        if self.mode == Mode::Unicode {
            let q = self.query.trim_start_matches("U+").trim_start_matches("u+");
            if let Ok(n) = u32::from_str_radix(q, 16)
                && let Some(c) = char::from_u32(n)
                && !c.is_control()
            {
                choices.insert(0, (c, "code point"));
            }
        }
        choices
    }
    pub fn key(&mut self, key: Key, s: &mut Screen, input: &mut Vec<u8>) {
        let Key {
            symbol,
            ch,
            shift,
            serial,
        } = key;
        self.refresh = true;
        let enter = matches!(symbol, 0xff0d | 0xff8d);
        let up = matches!(symbol, 0xff52 | 0xfe20);
        let down = matches!(symbol, 0xff54 | 0xff09);
        if self.closing() {
            self.close_key(symbol, ch);
            return;
        }
        if self.mode == Mode::Confirm && symbol != 0xff1b {
            if enter && shift {
                match self.pending.take() {
                    Some(Confirm::Close) => unreachable!(),
                    Some(Confirm::Paste(bytes)) => {
                        s.paste(&bytes, input);
                        s.select(None);
                        s.browse(isize::MIN)
                    }
                    Some(Confirm::Clipboard(value)) => self.copy = Some((value, serial)),
                    None => (),
                }
                self.mode(Mode::Normal)
            }
            return;
        }
        if symbol == 0xff1b {
            self.mode(Mode::Normal);
            return;
        }
        if self.mode == Mode::Hints {
            if let Some(t) = self
                .targets
                .iter()
                .find(|t| t.label == ch.to_ascii_lowercase())
            {
                let value = t.value.clone();
                self.mode(Mode::Normal);
                if shift {
                    self.copy = Some((value, serial))
                } else {
                    self.launch(&value)
                }
            }
            return;
        }
        if enter || up || down {
            if self.mode == Mode::Find {
                self.search(s, if down || enter && shift { 1 } else { -1 });
            } else {
                let choices = self.choices();
                if !choices.is_empty() {
                    if enter {
                        let c = choices[self.index % choices.len()].0;
                        if self.mode == Mode::Unicode {
                            s.paste(c.to_string().as_bytes(), input);
                            s.browse(isize::MIN);
                            s.select(None);
                            self.mode(Mode::Normal);
                        } else {
                            self.command(c, s, serial)
                        }
                    } else {
                        self.index =
                            (self.index + if up { choices.len() - 1 } else { 1 }) % choices.len();
                    }
                }
            }
            return;
        }
        if symbol == 0xff08 {
            self.query.pop();
        } else if !ch.is_control() && self.query.len() < 256 {
            self.query.push(ch)
        } else {
            return;
        }
        self.index = 0;
        if self.mode == Mode::Find {
            self.search(s, 0)
        }
    }
}

pub use config::Watch;
pub fn mix(a: u32, b: u32, t: u32) -> u32 {
    let f = |n: u32| (((a >> n & 255) * (255 - t) + (b >> n & 255) * t + 127) / 255) << n;
    f(0) | f(8) | f(16)
}
fn wait(timeout: &mut i32, ms: i32) {
    if *timeout < 0 || ms < *timeout {
        *timeout = ms.max(1)
    }
}
impl Ui {
    pub fn configure(&mut self, first: bool) -> bool {
        self.reload = false;
        let Some(dir) = crate::config_dir() else {
            return false;
        };
        self.apply(first, Settings::load(&dir))
    }
    pub fn apply(&mut self, first: bool, cfg: Result<Settings, String>) -> bool {
        match cfg {
            Ok(cfg) => {
                crate::text::RULES.set((cfg.underline, cfg.exclude));
                self.settings = cfg;
                self.revision = self.revision.wrapping_add(1);
                if !first {
                    match crate::read_config(
                        crate::config_dir().unwrap_or_default().join("colors.conf"),
                    ) {
                        Ok(colors) => trout::reload_colors(&colors),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            trout::reload_colors("")
                        }
                        Err(e) => eprintln!("trout: retaining previous colors: {e}"),
                    }
                    self.notice(" Settings reloaded ");
                }
                true
            }
            Err(e) => {
                eprintln!("trout: {e}");
                self.notice(format!(" Reload failed · {e} "));
                false
            }
        }
    }
    fn label(&mut self, s: &Screen, row: usize, text: String) {
        let mut chars: Vec<char> = text.chars().take(s.cols).collect();
        if chars.is_empty() {
            return;
        }
        chars.truncate(s.cols);
        self.shown
            .push((row * s.cols + s.cols - chars.len(), chars));
    }
    fn labels(&mut self, s: &Screen) {
        self.shown.clear();
        match self.mode {
            Mode::Confirm if self.closing() => self.draw_close(s),
            Mode::Confirm => {
                let message = match &self.pending {
                    Some(Confirm::Paste(v)) => format!("Paste {} bytes?", v.len()),
                    Some(Confirm::Clipboard(v)) => format!("App wants to copy {} bytes", v.len()),
                    _ => return,
                };
                self.label(
                    s,
                    0,
                    format!(" {message}  Shift+Enter confirms · Esc cancels "),
                );
                if s.rows > 1
                    && let Some(v) = match &self.pending {
                        Some(Confirm::Paste(v)) => Some(v.as_slice()),
                        Some(Confirm::Clipboard(v)) => Some(v.as_bytes()),
                        _ => None,
                    }
                {
                    let preview = String::from_utf8_lossy(&v[..v.len().min(256)])
                        .chars()
                        .map(|c| if c.is_control() { ' ' } else { c })
                        .collect::<String>();
                    self.label(s, 1, preview);
                }
            }
            Mode::Find => {
                let y = usize::from(
                    self.active
                        .is_some_and(|(a, _)| a / s.cols == s.view_base() / s.cols),
                ) * (s.rows - 1);
                self.label(
                    s,
                    y,
                    format!(
                        " Find  {}▏  {}/{} ",
                        self.query,
                        if self.count == 0 { 0 } else { self.index },
                        self.count
                    ),
                );
            }
            Mode::Hints => {
                for t in &self.targets {
                    self.shown
                        .push((t.start, vec![t.label.to_ascii_uppercase()]))
                }
            }
            Mode::Unicode | Mode::Palette => {
                let unicode = self.mode == Mode::Unicode;
                let title = if unicode {
                    "Unicode · name or hex"
                } else {
                    "Commands"
                };
                self.label(s, 0, format!(" {title}  {}▏ ", self.query));
                let choices = self.choices();
                if choices.is_empty() && s.rows > 1 {
                    self.label(s, 1, " No match ".into())
                }
                for (j, (c, name)) in choices
                    .iter()
                    .enumerate()
                    .skip(self.index)
                    .take(6.min(s.rows - 1))
                {
                    let prefix = if unicode {
                        format!("{c} U+{:04X}", *c as u32)
                    } else {
                        self.settings
                            .bindings
                            .iter()
                            .rev()
                            .find(|b| b.command == *c)
                            .map(|b| b.label.clone())
                            .unwrap_or_else(|| {
                                if *c == 'w' {
                                    "Ctrl Shift Enter".into()
                                } else {
                                    format!("Ctrl Shift {}", c.to_ascii_uppercase())
                                }
                            })
                    };
                    self.label(
                        s,
                        j - self.index + 1,
                        format!(
                            " {} {name}  {prefix} ",
                            if j == self.index { "›" } else { " " }
                        ),
                    );
                }
            }
            Mode::Normal => {
                if let Some((_, msg)) = &self.notice {
                    self.label(s, 0, msg.clone())
                } else if s.offset() != 0 {
                    self.label(
                        s,
                        0,
                        format!(
                            " ↑ {} / {}  ·  {}% ",
                            s.offset(),
                            s.history_len(),
                            100 * (s.history_len() - s.offset()) / s.history_len().max(1)
                        ),
                    )
                }
            }
        }
    }
    pub fn sync_offset(&mut self, s: &Screen) {
        if self.last_offset != s.offset() {
            self.prompt = None;
            self.last_offset = s.offset();
            self.hover = None;
            if self.mode == Mode::Hints {
                self.content_pending = true;
            }
            self.refresh = true;
            self.pointer_changed = true;
        }
    }
    pub fn tick(&mut self, s: &mut Screen, timeout: &mut i32, ready: bool) -> bool {
        let now = Instant::now();
        if let Some((deadline, _)) = &self.notice {
            if now >= *deadline {
                self.notice = None;
                self.refresh = true
            } else {
                wait(timeout, (*deadline - now).as_millis() as i32 + 1)
            }
        }
        self.sync_offset(s);
        if self.content_pending && ready {
            self.content_pending = false;
            match self.mode {
                Mode::Find => self.find(s, 0, false),
                Mode::Hints => {
                    self.targets = targets::visible(s);
                    self.refresh = true
                }
                _ => (),
            }
        }
        if self.closing() && self.dialog.grid != (s.cols, s.rows) {
            self.refresh = true
        }
        let mut changed = self.refresh;
        if self.refresh {
            self.refresh = false;
            self.labels(s);
            self.hits.clear();
            if self.mode == Mode::Find {
                let base = s.view_base();
                let mut highlight = |a: usize, b: usize| {
                    if b >= base && a < base + s.cols * s.rows {
                        let left = a.saturating_sub(base);
                        if let Some(last) = self.hits.last_mut()
                            && last.1 + 1 >= left
                        {
                            last.1 = b - base
                        } else {
                            self.hits.push((left, b - base))
                        }
                    }
                };
                if self.complete {
                    let start = self.cached_hits.partition_point(|&(_, b)| b < base);
                    for &(a, b) in &self.cached_hits[start..] {
                        if a >= base + s.cols * s.rows {
                            break;
                        }
                        highlight(a, b);
                    }
                } else {
                    s.matches(&self.query, highlight)
                }
            }
            s.dirty.fill(true);
        }
        let a = trout::appearance();
        let cur = (s.x * a.width, s.y * a.pitch);
        let enabled = self.settings.smooth
            && s.offset() == 0
            && self.mode == Mode::Normal
            && s.cursor_visible()
            && !s.unfocused;
        let old = s.glide;
        if !enabled {
            self.glide = None;
        } else if let Some(last) = self.last_cursor
            && last != cur
        {
            // Measure from the displayed pixel so rapid completions retarget
            // without a jump. Keep long carriage returns and page jumps instant.
            let start = old.unwrap_or(last);
            let columns = start.0.abs_diff(cur.0).div_ceil(a.width);
            let carriage_return = cur.0 == 0 && last.1 != cur.1 && columns > 12;
            self.glide =
                (!carriage_return && start.1.abs_diff(cur.1) <= 3 * a.pitch && start != cur)
                    .then_some(Glide {
                        start,
                        at: now,
                        duration_ms: 68 + 3 * columns.saturating_sub(4).min(32) as u32,
                    });
        }
        self.last_cursor = enabled.then_some(cur);
        s.glide = self.glide.as_ref().and_then(|g| g.sample(now, cur));
        if s.glide.is_none() {
            self.glide = None;
        }
        changed |= old != s.glide;
        if ready && s.glide.is_some() {
            wait(timeout, 8);
        }
        let origin = s.view_origin();
        let mut dirty = |y: usize| {
            if y < s.rows {
                s.dirty.mark((origin + y) % s.rows);
            }
        };
        if let Some(t) = self.bell {
            let elapsed = now.duration_since(t).as_millis();
            if elapsed >= 180 {
                self.bell = None;
                self.flash = 0
            } else {
                self.flash = (180 - elapsed) as u32;
            }
            dirty(0);
            dirty(s.rows - 1);
            changed = true;
        }
        if ready && self.bell.is_some() {
            wait(timeout, 16)
        }
        s.overlay = self.shown.iter().fold((0, 0), |(w, h), (i, v)| {
            (w.max(i % s.cols + v.len()), h.max(i / s.cols + 1))
        });
        if self.flash > 0 {
            s.overlay = (s.cols, s.rows)
        }
        if let Some((x, y)) = s.glide {
            s.overlay.0 = s.overlay.0.max(x.div_ceil(a.width) + 1);
            s.overlay.1 = s.overlay.1.max(y.div_ceil(a.pitch) + 1);
        }
        s.modal = self.mode != Mode::Normal;
        changed
    }
    pub fn plain(&self) -> bool {
        !self.closing()
            && self.prompt.is_none()
            && self.shown.is_empty()
            && self.hover.is_none()
            && self.hits.is_empty()
            && self.flash == 0
    }
    pub fn paint(&self, s: &Screen, x: usize, y: usize, mut c: Cell) -> Cell {
        if self.closing() {
            return if self.dialog.contains(x, y) {
                self.close_cell(x, y)
            } else {
                c
            };
        }
        if self.plain() {
            return c;
        }
        if self.prompt == Some(s.history_len() - s.offset() + y) {
            c.bg = mix(c.bg, 0x9bc5e8, 54)
        }
        let pos = y * s.cols + x;
        if let Some((_, v)) = self
            .shown
            .iter()
            .find_map(|(i, v)| pos.checked_sub(*i).and_then(|j| v.get(j)).map(|c| (i, *c)))
        {
            return Cell {
                ch: v,
                fg: 0x111111,
                bg: 0x9bc5e8,
                bold: true,
                ..Cell::default()
            };
        }
        if self
            .hover
            .is_some_and(|(a, b, group)| (a..=b).contains(&pos) || (group != 0 && c.link == group))
        {
            c.underline = true;
            c.fg = 0x91cfff;
        }
        if !self.hits.is_empty() {
            let j = self.hits.partition_point(|(a, _)| *a <= pos);
            if j > 0 && self.hits[j - 1].1 >= pos {
                c.bg = if self
                    .active
                    .is_some_and(|(a, b)| (a..=b).contains(&(s.view_base() + pos)))
                {
                    0xffbb66
                } else {
                    0xe7dd91
                };
                c.fg = 0x111111;
            }
        }
        if self.flash > 0 && (y == 0 || y + 1 == s.rows) {
            c.bg = mix(c.bg, 0xe6a980, self.flash)
        }
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trout::Parser;
    fn key(ch: char, symbol: u32) -> Key {
        Key {
            ch,
            symbol,
            shift: false,
            serial: 99,
        }
    }
    #[test]
    fn search_exit_after_resize() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 12);
        Parser::new().advance(&mut s, b"\x1b[12;1Hzzz");
        ui.command('f', &mut s, 7);
        let mut input = vec![];
        ui.key(key('z', 122), &mut s, &mut input);
        ui.tick(&mut s, &mut -1, true);
        assert_eq!(ui.count, 3);
        s.resize(8, 2);
        ui.resized(&s, false);
        ui.key(key('\0', 0xff1b), &mut s, &mut input);
        ui.tick(&mut s, &mut -1, true);
        assert!(!s.modal && ui.hits.is_empty());
    }
    #[test]
    fn search_wraps_and_is_render_only() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 5);
        Parser::new().advance(&mut s, b"ABC\r\nabc");
        let mut input = Vec::new();
        ui.command('f', &mut s, 7);
        ui.key(key('a', 97), &mut s, &mut input);
        ui.tick(&mut s, &mut -1, true);
        assert_eq!((ui.count, ui.index), (2, 2));
        assert_ne!(
            ui.paint(&s, 0, 0, s.view_row(0)[0]).bg,
            ui.paint(&s, 0, 1, s.view_row(1)[0]).bg
        );
        for expected in [1, 2] {
            ui.key(key('\r', 0xff0d), &mut s, &mut input);
            assert_eq!(ui.index, expected);
        }
        ui.key(key('\0', 0xff1b), &mut s, &mut input);
        ui.tick(&mut s, &mut -1, true);
        assert!(input.is_empty() && !s.modal && ui.hits.is_empty());
        assert_eq!(s.view_row(0)[0].ch, 'A');
        assert_eq!(s.view_row(0)[0].bg, trout::BG);
    }
    #[test]
    fn refining_and_undoing_search_preserves_all_matches() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 5);
        Parser::new().advance(&mut s, b"ab ac AB");
        ui.command('f', &mut s, 7);
        let mut input = vec![];
        for (event, count, start) in [
            (key('a', 97), 3, 6),
            (key('b', 98), 2, 6),
            (key('\0', 0xff54), 2, 0),
            (key('\0', 0xff54), 2, 6),
            (key('\0', 0xff08), 3, 6),
            (key('c', 99), 1, 3),
        ] {
            ui.key(event, &mut s, &mut input);
            assert_eq!((ui.count, ui.active.unwrap().0), (count, start));
        }
        assert!(input.is_empty());
    }
    #[test]
    fn search_beyond_cache_limit_still_finds_the_last_match() {
        let mut ui = Ui::default();
        let mut s = Screen::new(100, 50);
        let mut parser = Parser::new();
        parser.advance(&mut s, &[b'a'; 4097]);
        parser.advance(&mut s, b"b");
        ui.command('f', &mut s, 7);
        let mut input = vec![];
        ui.key(key('a', 97), &mut s, &mut input);
        assert_eq!(ui.count, 4097);
        ui.key(key('b', 98), &mut s, &mut input);
        assert_eq!((ui.count, ui.active.unwrap().0), (1, 4096));
    }
    #[test]
    fn shifted_hint_copies_the_wrapped_target_without_typing() {
        let mut ui = Ui::default();
        let mut s = Screen::new(12, 5);
        ui.command('h', &mut s, 7);
        assert!(ui.mode == Mode::Normal && ui.notice.is_some());
        Parser::new().advance(&mut s, b"(https://example.org/x).");
        ui.command('h', &mut s, 7);
        ui.labels(&s);
        let label = ui.shown[0].1[0];
        assert!(label.is_ascii_uppercase());
        let mut input = vec![];
        ui.key(
            Key {
                shift: true,
                ..key(label, label as u32)
            },
            &mut s,
            &mut input,
        );
        assert_eq!(ui.copy, Some(("https://example.org/x".into(), 99)));
        assert!(ui.mode == Mode::Normal && input.is_empty());
    }
    #[test]
    fn pending_paste_cannot_be_replaced_or_accepted_by_plain_enter() {
        let mut ui = Ui::default();
        let mut s = Screen::new(80, 4);
        let mut input = vec![];
        ui.ask(Confirm::Paste(b"a\nb".to_vec()));
        ui.ask(Confirm::Clipboard("secret".into()));
        ui.command('p', &mut s, 7);
        ui.key(key('\r', 0xff0d), &mut s, &mut input);
        ui.labels(&s);
        assert_eq!(ui.shown[1].1, ['a', ' ', 'b']);
        assert!(input.is_empty() && ui.copy.is_none());
        ui.key(key('\0', 0xff1b), &mut s, &mut input);
        assert!(ui.pending.is_none() && input.is_empty());
        ui.ask(Confirm::Clipboard("ok".into()));
        ui.labels(&s);
        assert!(ui.shown[0].1.iter().collect::<String>().contains("2 bytes"));
        ui.key(
            Key {
                shift: true,
                ..key('\r', 0xff0d)
            },
            &mut s,
            &mut input,
        );
        assert_eq!(ui.copy, Some(("ok".into(), 99)));
        assert!(input.is_empty() && ui.mode == Mode::Normal);
    }
    #[test]
    fn palette_wraps_and_invalid_code_points_never_reach_the_pty() {
        let mut ui = Ui::default();
        let mut s = Screen::new(60, 8);
        let mut input = vec![];
        ui.command('p', &mut s, 7);
        ui.labels(&s);
        assert!(
            ui.shown[1]
                .1
                .iter()
                .collect::<String>()
                .contains("Ctrl Shift Enter")
        );
        ui.key(key('\0', 0xff52), &mut s, &mut input);
        assert_eq!(ui.index, COMMANDS.len() - 1);
        ui.key(key('\0', 0xff54), &mut s, &mut input);
        assert_eq!(ui.index, 0);
        for invalid in ["U+001B", "U+D800", "U+110000"] {
            ui.command('u', &mut s, 7);
            ui.labels(&s);
            assert!(ui.shown[1].1.iter().collect::<String>().contains("U+2192"));
            for ch in invalid.chars() {
                ui.key(key(ch, ch as u32), &mut s, &mut input);
            }
            ui.labels(&s);
            assert_eq!(ui.shown[1].1.iter().collect::<String>().trim(), "No match");
            ui.key(key('\r', 0xff0d), &mut s, &mut input);
            assert!(ui.mode == Mode::Unicode && input.is_empty());
        }
    }
    #[test]
    fn palette_toggles_survive_failed_settings_reload() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 5);
        for enabled in [false, true, false] {
            for c in ['n', 't', 'b'] {
                ui.command(c, &mut s, 7);
            }
            assert_eq!(
                [ui.settings.alerts, ui.settings.smooth, ui.settings.bell],
                [enabled; 3]
            );
        }
        ui.command('r', &mut s, 7);
        assert!(ui.reload);
        assert!(!ui.apply(false, Err("invalid setting".into())));
        assert!(!ui.settings.alerts && !ui.settings.smooth && !ui.settings.bell);
        assert!(ui.notice.unwrap().1.contains("invalid setting"));
    }
    #[test]
    fn palette_and_picker_only_commit_the_selected_scalar() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 6);
        let mut input = Vec::new();
        ui.command('p', &mut s, 7);
        for c in "unicode".chars() {
            ui.key(key(c, c as u32), &mut s, &mut input)
        }
        ui.key(key('\r', 0xff0d), &mut s, &mut input);
        for c in "1f41f".chars() {
            ui.key(key(c, c as u32), &mut s, &mut input)
        }
        ui.key(key('\r', 0xff0d), &mut s, &mut input);
        assert_eq!(input, "🐟".as_bytes());
        assert!(ui.mode == Mode::Normal);
    }
    #[test]
    fn command_copy_and_output_selection_obey_shell_markers() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 5);
        for c in ['y', 'o', 'k'] {
            ui.command(c, &mut s, 7);
            assert!(ui.notice.is_some() && ui.copy.is_none());
        }
        Parser::new().advance(
            &mut s,
            b"\x1b]133;A\x07$ echo ok\r\n\x1b]133;C;cmdline_url=echo%20ok\x07ok\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ",
        );
        ui.command('y', &mut s, 8);
        assert_eq!(ui.copy, Some(("echo ok".into(), 8)));
        ui.command('o', &mut s, 9);
        assert_eq!(s.selected(), "ok");
    }
    #[test]
    fn prompts_inside_the_live_grid_are_navigable() {
        let mut ui = Ui::default();
        let mut s = Screen::new(20, 8);
        Parser::new().advance(
            &mut s,
            b"\x1b]133;A\x07> one\r\n\x1b]133;A\x07> two\r\n\x1b]133;A\x07> ",
        );
        for (key, y) in [('k', 1), ('k', 0), ('j', 1), ('j', 2)] {
            ui.command(key, &mut s, 1);
            assert_eq!(ui.prompt, Some(y));
        }
    }
    #[test]
    fn movement_retargets_without_leaving_marks() {
        let mut ui = Ui::default();
        let mut s = Screen::new(40, 5);
        ui.tick(&mut s, &mut -1, true);
        s.dirty.fill(false);
        s.x = 2;
        ui.tick(&mut s, &mut -1, true);
        let motion = ui.glide.as_ref().unwrap();
        let halfway = motion.sample(motion.at + Duration::from_millis(34), (20, 0));
        assert_eq!(halfway, Some((15, 0)));
        assert_eq!(
            motion.sample(motion.at + Duration::from_millis(68), (20, 0)),
            None
        );
        s.glide = halfway;
        s.x = 3;
        ui.tick(&mut s, &mut -1, true);
        assert_eq!(s.glide, halfway);
        assert!(!s.dirty.contains(&true));
        s.x = 35;
        ui.tick(&mut s, &mut -1, true);
        assert_eq!(s.glide, halfway);
        s.x = 34;
        ui.tick(&mut s, &mut -1, true);
        s.unfocused = true;
        ui.tick(&mut s, &mut -1, true);
        assert!(s.glide.is_none());
    }
    #[test]
    fn long_completion_moves_monotonically_and_returns_instantly() {
        let mut ui = Ui::default();
        let mut s = Screen::new(80, 5);
        s.x = 8;
        ui.tick(&mut s, &mut -1, true);
        s.x = 38;
        ui.tick(&mut s, &mut -1, true);
        let motion = ui.glide.as_ref().unwrap();
        assert_eq!(motion.duration_ms, 146);
        let mut last = 80;
        for ms in (16..145).step_by(16) {
            let (x, y) = motion
                .sample(motion.at + Duration::from_millis(ms), (380, 0))
                .unwrap_or((380, 0));
            assert!(x > last && x <= 380);
            assert_eq!(y, 0);
            last = x;
        }
        assert!(
            motion
                .sample(motion.at + Duration::from_millis(146), (380, 0))
                .is_none()
        );
        s.glide = None;
        s.x = 0;
        s.y = 1;
        ui.tick(&mut s, &mut -1, true);
        assert!(s.glide.is_none());
    }
    #[test]
    fn ui_animations_stop() {
        let mut ui = Ui::default();
        let mut s = Screen::new(24, 3);
        ui.tick(&mut s, &mut -1, true);
        s.x = 1;
        ui.ring();
        let mut timeout = -1;
        assert!(ui.tick(&mut s, &mut timeout, true));
        assert_eq!(timeout, 8);
        assert_ne!(ui.flash, 0);
        let past = Instant::now() - Duration::from_secs(1);
        ui.glide.as_mut().unwrap().at = past;
        ui.bell = Some(past);
        let mut timeout = -1;
        ui.tick(&mut s, &mut timeout, true);
        assert!(!ui.tick(&mut s, &mut timeout, true));
        assert_eq!(timeout, -1);
        assert_eq!(s.overlay, (0, 0));
    }
    #[test]
    fn osc8_hover_joins_only_matching_explicit_ids_and_urls() {
        let mut ui = Ui::default();
        let mut s = Screen::new(18, 7);
        let mut p = Parser::new();
        for (y, (id, path)) in [
            ("x", "a"),
            ("x", "a"),
            ("y", "a"),
            ("x", "b"),
            ("", "a"),
            ("", "a"),
        ]
        .into_iter()
        .enumerate()
        {
            p.advance(&mut s,format!("\x1b[{};2H\x1b]8;meta=1:id={id};https://example.org/{path}\x07link\x1b]8;;\x07",y+1).as_bytes());
        }
        let a = trout::appearance();
        for (hover, highlighted) in [(0, vec![0, 1]), (2, vec![2]), (3, vec![3]), (4, vec![4])] {
            assert!(ui.hover(
                &s,
                ((a.pad + a.width) as i32, (a.pad + hover * a.pitch) as i32)
            ));
            for y in 0..6 {
                let cell = s.row(y)[1];
                assert_eq!(
                    ui.paint(&s, 1, y, cell).fg != cell.fg,
                    highlighted.contains(&y),
                    "hover {hover}, row {y}"
                );
                assert!(!ui.paint(&s, 0, y, s.row(y)[0]).underline);
            }
        }
        assert_eq!(s.link_at(1, 3), Some("https://example.org/b"));
    }

    #[test]
    fn hints_and_pointer_agree_for_wrapped_url() {
        let mut s = Screen::new(12, 5);
        Parser::new().advance(&mut s, b"(https://example.org/x).\r\n/tmp/a");
        let v = targets::visible(&s);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].value, "https://example.org/x");
        assert_eq!(v[1].value, "/tmp/a");
        assert_eq!(targets::at(&s, 1, 1).unwrap().value, v[0].value);
        assert!(!targets::is_url("javascript:alert(1)"));
    }
    #[test]
    fn wrapped_url_keeps_internal_apostrophes() {
        let url = "https://example.org/jo's?q=a";
        for (prefix, suffix) in [("", ""), ("'", "'."), ("(", ").")] {
            let mut s = Screen::new(url.len() - 1, 3);
            Parser::new().advance(&mut s, format!("{prefix}{url}{suffix}").as_bytes());
            let hints = targets::visible(&s);
            assert_eq!(hints.len(), 1);
            assert_eq!(hints[0].value, url);
            for i in prefix.len()..prefix.len() + url.len() {
                assert_eq!(targets::at(&s, i % s.cols, i / s.cols).unwrap().value, url);
                s.select(Some(s.unit(i, 2)));
                assert_eq!(s.selected(), url);
            }
        }
    }
    #[test]
    fn uri_drop_quotes_paths_and_rejects_controls_and_remote_files() {
        assert_eq!(
            quote_paths(b"# meta\r\nfile:///a%20b\r\nfile://localhost/tmp/joe%27s\r\n").unwrap(),
            br"'/a b' '/tmp/joe'\''s'"
        );
        for bad in [
            "file://bad/dir",
            "file:///a%0D",
            "file:///a%1b",
            "file:///a%ff",
            "file:///%",
            "file:///a\nhttps://bad",
        ] {
            assert!(quote_paths(bad.as_bytes()).is_none());
        }
    }
    #[test]
    fn paper_is_premultiplied() {
        for a in 0..=255 {
            let cfg = Settings {
                alpha: a,
                tint: 0xff00ff,
                tint_amount: 255,
                ..Default::default()
            };
            assert_eq!(cfg.pixel(0, 0, (1, 1)).to_be_bytes(), [a, a, 0, a]);
        }
    }
}
#[test]
fn confirmations_require_explicit_acceptance() {
    let mut ui = Ui::default();
    let mut s = Screen::new(20, 3);
    let mut input = Vec::new();
    let key = |symbol, shift| Key {
        symbol,
        shift,
        serial: 123,
        ch: '\0',
    };
    ui.ask(Confirm::Close);
    ui.key(key(0xff1b, false), &mut s, &mut input);
    assert!(!ui.confirmed_close);
    ui.ask(Confirm::Paste(b"a\nb".to_vec()));
    ui.key(key(0xff0d, true), &mut s, &mut input);
    assert_eq!(input, b"a\rb");
    ui.ask(Confirm::Clipboard("ok".into()));
    ui.key(key(0xff0d, true), &mut s, &mut input);
    assert_eq!(ui.copy, Some(("ok".into(), 123)));
    ui.ask(Confirm::Close);
    ui.key(key(0xff0d, false), &mut s, &mut input);
    assert!(ui.confirmed_close)
}
