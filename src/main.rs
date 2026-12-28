#[cfg(feature = "blink")]
mod blink;
mod damage;
#[cfg(feature = "color-emoji")]
mod emoji;
#[cfg(feature = "fallback")]
mod fallback;
#[cfg(feature = "fallback")]
mod font_file;

#[cfg(feature = "font-cache")]
mod font_cache;
#[cfg(feature = "images")]
mod icat;
mod input;
#[cfg(feature = "kitty-keyboard")]
mod kitty_keys;
#[cfg(feature = "metrics")]
mod launch_trace;
#[cfg(any(feature = "notifications", feature = "command-notify"))]
mod notifications;
#[cfg(any(
    feature = "font-cache",
    feature = "lazy-xkb",
    feature = "graphemes",
    feature = "notifications",
    feature = "command-notify"
))]
mod optional;
mod pty;
mod raster;
#[cfg(feature = "graphemes")]
mod scaled;
#[cfg(feature = "history")]
mod scrollbar;
#[cfg(feature = "shaping")]
mod shape;
#[cfg(feature = "symbols")]
mod symbols;
mod text;
#[cfg(feature = "desktop")]
mod ui;
mod wayland;
mod xkb;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use std::{
    env,
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    process::ExitCode,
};
use wayland::Connection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    Shm,
    #[cfg(feature = "compact-shm")]
    Composite,
}

impl Backend {
    fn preferred() -> Self {
        #[cfg(feature = "compact-shm")]
        {
            Self::Composite
        }
        #[cfg(not(feature = "compact-shm"))]
        {
            Self::Shm
        }
    }
    fn parse(value: &std::ffi::OsStr) -> Result<Self> {
        match value.to_str() {
            Some("shm") => Ok(Self::Shm),
            #[cfg(feature = "compact-shm")]
            Some("composite") => Ok(Self::Composite),
            _ => Err(format!("unavailable renderer {value:?}, see --features").into()),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Shm => "shm",
            #[cfg(feature = "compact-shm")]
            Self::Composite => "composite",
        }
    }
}

fn config_dir() -> Option<std::path::PathBuf> {
    use std::{env::var_os, path::PathBuf};
    let root = var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join(".config"))
        })?;
    Some(root.join("trout"))
}

fn main() -> ExitCode {
    match start() {
        Ok(code) => code,
        Err(err) => {
            // Machine diagnostics have a closed vocabulary. Never interpolate
            // filenames, command arguments or terminal contents into JSON.
            if env::var_os("TROUT_DIAGNOSTICS").as_deref() == Some(std::ffi::OsStr::new("json")) {
                let source = err.downcast_ref::<io::Error>();
                let category = if source.is_some() {
                    "io"
                } else {
                    "application"
                };
                let errno = source.and_then(io::Error::raw_os_error).unwrap_or(0);
                let _ = writeln!(
                    io::stderr(),
                    r#"{{"version":1,"event":"fatal","category":"{category}","errno":{errno}}}"#
                );
            } else {
                let _ = writeln!(io::stderr(), "trout: {err}");
            }
            ExitCode::FAILURE
        }
    }
}

fn read_config(path: impl AsRef<std::path::Path>) -> io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    const CAP: u64 = 1 << 20;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular configuration file up to 1 MiB",
        )
    };
    if !meta.is_file() || meta.len() > CAP {
        return Err(invalid());
    }
    let mut text = String::new();
    text.try_reserve_exact(meta.len() as usize)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    file.take(CAP + 1).read_to_string(&mut text)?;
    if text.len() as u64 > CAP {
        return Err(invalid());
    }
    Ok(text)
}

fn start() -> Result<ExitCode> {
    #[cfg(feature = "metrics")]
    let _trace = {
        launch_trace::stamp(0);
        launch_trace::Report
    };
    #[cfg(feature = "palette-tracking")]
    let _ = trout::track_palette();
    let mut ui = trout::Appearance {
        pad: 18,
        pitch: 25,
        ..trout::COMPACT
    };
    #[cfg(feature = "desktop")]
    let mut fixed_colors = 0u8;
    let config = config_dir();
    #[cfg(feature = "desktop")]
    let watch = ui::Watch::new();
    if let Some(dir) = &config
        && let Ok(colors) = read_config(dir.join("colors.conf"))
    {
        ui.load_colors(&colors);
    }
    #[cfg(feature = "frame-channel")]
    let mut frames = false;
    let mut backend = Backend::preferred();
    let mut app_id = std::ffi::CString::new("trout")?;
    let mut drawer = None;
    #[cfg(feature = "gradient-cursor")]
    let mut gradient = false;
    #[cfg(not(feature = "gradient-cursor"))]
    let gradient = false;
    let mut args = env::args_os().skip(1);
    #[cfg(feature = "bold-font")]
    let mut bold = env::var_os("TROUT_BOLD_FONT");
    let mut soft = true;
    let mut font = env::var_os("TROUT_FONT");
    while let Some(a) = args.next() {
        #[cfg(feature = "images")]
        if a == "--icat" {
            let path = args.next().ok_or("expected PNG file")?;
            if args.next().is_some() {
                return Err("usage: trout --icat FILE.png".into());
            }
            icat::send(path)?;
            return Ok(ExitCode::SUCCESS);
        }
        if matches!(
            a.to_str(),
            Some(
                "--padding"
                    | "--scrollbar"
                    | "--line-spacing"
                    | "--selection-fg"
                    | "--selection-bg"
                    | "--cursor-color"
                    | "--cursor"
            )
        ) {
            let value = args
                .next()
                .and_then(|v| v.into_string().ok())
                .ok_or("expected appearance value")?;
            #[cfg(feature = "desktop")]
            {
                fixed_colors |= match a.to_str().unwrap() {
                    "--selection-fg" => 1,
                    "--selection-bg" => 2,
                    "--cursor-color" => 4,
                    _ => 0,
                };
            }
            let color = || -> Result<u32> {
                let hex = value.strip_prefix('#').unwrap_or(&value);
                if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("expected RRGGBB".into());
                }
                Ok(u32::from_str_radix(hex, 16)?)
            };
            match a.to_str().unwrap() {
                "--scrollbar" => {
                    ui.scrollbar = match value.as_str() {
                        "off" => trout::Scrollbar::Off,
                        _ if !cfg!(feature = "history") => {
                            return Err("scrollbar requires history".into());
                        }
                        "left" => trout::Scrollbar::Left,
                        "right" => trout::Scrollbar::Right,
                        _ => return Err("expected left, right or off".into()),
                    }
                }
                "--padding" => {
                    ui.pad = value.parse()?;
                    if ui.pad > 128 {
                        return Err("padding must be 0..128".into());
                    }
                }
                "--line-spacing" => {
                    let n: usize = value.parse()?;
                    if n > 32 {
                        return Err("line spacing must be 0..32".into());
                    }
                    ui.pitch = text::H + n
                }
                "--selection-fg" => ui.selection.0 = color()?,
                "--selection-bg" => ui.selection.1 = color()?,
                "--cursor-color" => ui.stroke = Some(color()?),
                _ => {
                    ui.cursor = match value.as_str() {
                        "beam" => trout::CursorShape::Beam,
                        "block" => trout::CursorShape::Block,
                        "underline" => trout::CursorShape::Underline,
                        "outline" => trout::CursorShape::Outline,
                        _ => return Err("expected block, beam, underline or outline".into()),
                    }
                }
            }
            continue;
        }
        if a == "--app-id" {
            let value = args.next().ok_or("expected an application ID")?;
            let name = value
                .to_str()
                .filter(|v| !v.is_empty())
                .ok_or("invalid application ID")?;
            app_id = std::ffi::CString::new(name)?;
            continue;
        }
        if a == "--drawer" {
            let value = args.next().ok_or("expected PERCENT,LEFT,RIGHT")?;
            drawer = Some(wayland::Drawer::parse(
                value.to_str().ok_or("invalid geometry")?,
            )?);
            continue;
        }
        if a == "--" || a == "-e" {
            break;
        }
        #[cfg(feature = "gradient-cursor")]
        if a == "--gradient-cursor" {
            gradient = true;
            continue;
        }
        #[cfg(feature = "frame-channel")]
        if a == "--frame-channel" {
            frames = true;
            continue;
        }
        if a == "--renderer" {
            backend = Backend::parse(&args.next().ok_or("expected renderer")?)?;
            continue;
        }
        #[cfg(feature = "bold-font")]
        if a == "--bold-font" {
            bold = Some(args.next().ok_or("expected bold font file")?);
            continue;
        }
        if a == "--text-filter" {
            soft = match args.next().and_then(|v| v.into_string().ok()).as_deref() {
                Some("soft") => true,
                Some("crisp") => false,
                _ => return Err("expected --text-filter soft|crisp".into()),
            };
            continue;
        }
        if a == "--font" {
            font = Some(args.next().ok_or("expected font file")?);
            continue;
        }
        // A reader such as head can close the feature list early.
        let mut stdout = io::stdout().lock();
        macro_rules! output {
            ($($arg:tt)*) => {{
                if let Err(e) = writeln!(stdout, $($arg)*) {
                    if e.kind() == io::ErrorKind::BrokenPipe { return Ok(ExitCode::SUCCESS); }
                    return Err(e.into());
                }
            }};
        }
        if a == "--features" {
            output!(
                "core: wayland pty utf8 ansi 256color truecolor alternate-screen bracketed-paste sgr-mouse synchronized-output"
            );
            output!("renderer={}\nshm=true", backend.name());
            macro_rules! report {
                ($($feature:literal),*)=>{$(output!("{}={}",$feature,cfg!(feature=$feature));)*};
            }
            output!("compact-shm={}", cfg!(feature = "compact-shm"));
            output!("composite={}", cfg!(feature = "compact-shm"));
            report!(
                "fontconfig",
                "compose",
                "history",
                "cold-history",
                "indexed-history",
                "damage-history",
                "stream-copy",
                "glyph-prefetch",
                "ink-bounds",
                "mono-advance",
                "row-classes",
                "mask-runs",
                "curve-bounds",
                "image-runs",
                "tile-budget",
                "palette-tracking",
                "clip-rows",
                "scrollbar-plane",
                "phase-clock",
                "page-transfer",
                "deferred-gaps",
                "frontier-reflow",
                "row-replay",
                "cold-images",
                "width-pages",
                "geometry-index",
                "font-cache",
                "fast-spawn",
                "lazy-xkb",
                "late-font",
                "font-metadata",
                "image-tiles",
                "paged-history",
                "async-history",
                "history-dictionary",
                "entropy-history",
                "blend-cache",
                "segmented-cache",
                "vector-parser",
                "row-arena",
                "repeat-sync",
                "idle-buffers",
                "frame-channel",
                "dmabuf",
                "symbols",
                "fractional-scale",
                "graphemes",
                "shared-glyphs",
                "desktop",
                "wallpaper",
                "clipboard",
                "fallback",
                "kitty-keyboard",
                "links",
                "command-notify",
                "notifications",
                "ime",
                "images",
                "shaping",
                "bold-font",
                "metrics",
                "blink",
                "gradient-cursor",
                "color-emoji"
            );
        } else if a == "--help" || a == "-h" {
            output!(
                "trout [--app-id ID] [--drawer PERCENT,LEFT,RIGHT[,PULL_PX[,BORDER:ARGB]]] [--renderer composite|shm] [--font FILE] [--text-filter soft|crisp] [-- COMMAND [ARG...]]\n-e COMMAND [ARG...] also accepted\ntrout --features | --version\n--scrollbar left|right|off (left, requires history)\n--padding PX (18) --line-spacing PX (5) --cursor block|beam|underline|outline\n--cursor-color RRGGBB --selection-fg RRGGBB --selection-bg RRGGBB\nCtrl + wheel or +/- to zoom, Ctrl + Shift + wheel for half steps, Ctrl + 0 to reset.\nTROUT_FONT selects a monospace font file."
            );
            #[cfg(feature = "frame-channel")]
            output!("--frame-channel passes a private frame socket to the child (TROUT_FRAME_FD).");
            #[cfg(feature = "gradient-cursor")]
            output!("--gradient-cursor animates the focused cursor from mint to violet.");
            #[cfg(feature = "images")]
            output!("--icat FILE.png displays a PNG in the current graphics-capable terminal.");
            #[cfg(feature = "bold-font")]
            output!("--bold-font FILE or TROUT_BOLD_FONT selects a dedicated bold face.");
        } else if a == "--version" || a == "-V" {
            output!("trout {}", env!("CARGO_PKG_VERSION"))
        } else {
            return Err(format!("unknown option {a:?}, see --help").into());
        }
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(feature = "desktop")]
    let _ = trout::FIXED_COLORS.set(fixed_colors);
    let _ = trout::APPEARANCE.set(ui);
    let mut cmd: Vec<OsString> = args.collect();
    if cmd.is_empty() {
        cmd.push(
            env::var_os("SHELL")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "/bin/sh".into()),
        )
    }
    #[cfg(all(feature = "compact-shm", feature = "fallback"))]
    let automatic = font.is_none();
    let connection = Connection::begin(drawer)?;
    #[cfg(feature = "desktop")]
    let settings = (watch, config.as_deref().map(ui::Settings::load));
    #[cfg(feature = "fontconfig")]
    let mut local = None;
    #[cfg(all(feature = "fontconfig", feature = "bold-font"))]
    let mut local_bold = None;
    // Only a local default pair belongs together. An explicit regular face
    // must never silently pick up an unrelated local bold face.
    #[cfg(feature = "fontconfig")]
    if font.is_none()
        && let Some(dir) = config.map(|root| root.join("fonts"))
    {
        fn open(dir: &std::fs::File, name: &std::ffi::CStr) -> Option<std::fs::File> {
            use std::os::fd::{AsRawFd, FromRawFd};
            // SAFETY: both arguments stay live and ownership transfers exactly once.
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NONBLOCK,
                )
            };
            if fd < 0 {
                return None;
            }
            let f = unsafe { std::fs::File::from_raw_fd(fd) };
            f.metadata().ok()?.is_file().then_some(f)
        }
        let regular = dir.join("Regular.ttf");
        if let Ok(d) = std::fs::File::open(&dir)
            && let Some(f) = open(&d, c"Regular.ttf")
        {
            local = Some(f);
            font = Some(regular.into_os_string());
            #[cfg(feature = "bold-font")]
            if bold.is_none() {
                let path = dir.join("Bold.ttf");
                if let Some(f) = open(&d, c"Bold.ttf") {
                    local_bold = Some(f);
                    bold = Some(path.into_os_string());
                }
            }
        }
    }
    #[cfg(feature = "fontconfig")]
    fn snapshot(mut f: std::fs::File) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut f, &mut data)?;
        Ok(data)
    }
    let path = text::font_path(font.map(Into::into))?;
    #[cfg(feature = "bold-font")]
    let bold = bold
        .map(|path| {
            #[cfg(feature = "fontconfig")]
            if let Some(f) = local_bold {
                return snapshot(f);
            }
            std::fs::read(&path)
        })
        .transpose()?;
    let launch = |bytes: &[u8]| {
        let parse = || -> Result<_> {
            let mut text = text::Text::new(bytes)?;
            text.soft = soft;
            #[cfg(feature = "bold-font")]
            let text = text.with_bold(bold.as_deref())?;
            Ok(text)
        };
        // Both paths validate all requested faces before executing user code.
        #[cfg(feature = "late-font")]
        let (conn, (pair, text)) = connection.finish(backend, drawer, &app_id, || {
            Ok((pty::Pair::prepare(&cmd)?, parse()?))
        })?;
        #[cfg(not(feature = "late-font"))]
        let (conn, pair, text) = {
            let text = parse()?;
            let (conn, pair) =
                connection.finish(backend, drawer, &app_id, || pty::Pair::prepare(&cmd))?;
            (conn, pair, text)
        };
        run(
            conn,
            pair,
            #[cfg(feature = "desktop")]
            settings,
            gradient,
            cmd,
            text,
            drawer,
            #[cfg(feature = "frame-channel")]
            frames,
        )
    };
    #[cfg(feature = "fontconfig")]
    if let Some(f) = local {
        return launch(&snapshot(f)?);
    }
    #[cfg(all(feature = "compact-shm", feature = "fallback"))]
    if automatic && path.starts_with("/usr/share/fonts") {
        // Installed fonts share the same atomic replacement contract as
        // fallback files. User-supplied paths retain snapshot semantics.
        let file = std::fs::File::open(&path)?;
        if let Some(mapped) = unsafe { font_file::FontFile::map(file, 32 << 20) } {
            return launch(mapped.bytes());
        }
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    launch(&bytes)
}

fn dimensions(size: (u32, u32)) -> Result<(usize, usize)> {
    let cols = ((size.0 as usize).saturating_sub(2 * trout::appearance().pad)
        / trout::appearance().width)
        .max(1);
    let rows = ((size.1 as usize).saturating_sub(2 * trout::appearance().pad)
        / trout::appearance().pitch)
        .max(1);
    if size.0 > 65535 || size.1 > 65535 || cols * rows > 262144 {
        return Err("window too large".into());
    }
    Ok((cols, rows))
}

#[cfg(feature = "clipboard")]
fn send_paste(
    clean: bool,
    w: &mut impl Write,
    s: &trout::Screen,
    bytes: &[u8],
    queue: &mut Vec<u8>,
) -> io::Result<()> {
    // Direct writes are legal only with an empty queue and a payload for
    // which the paste sanitizer would be the identity.
    if !queue.is_empty() || bytes.len() < 256 || !clean {
        s.paste(bytes, queue);
        return Ok(());
    }
    let (a, b): (&[u8], &[u8]) = if s.bracketed {
        (b"\x1b[200~", b"\x1b[201~")
    } else {
        (&[], &[])
    };
    let parts = [
        io::IoSlice::new(a),
        io::IoSlice::new(bytes),
        io::IoSlice::new(b),
    ];
    let mut n = match w.write_vectored(&parts) {
        Ok(n) => n,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
            ) =>
        {
            0
        }
        Err(e) => return Err(e),
    };
    for p in parts {
        let skip = n.min(p.len());
        queue.extend_from_slice(&p[skip..]);
        n -= skip;
    }
    Ok(())
}

fn run(
    conn: Connection,
    pair: pty::Prepared,
    #[cfg(feature = "desktop")] settings: (
        ui::Watch,
        Option<std::result::Result<ui::Settings, String>>,
    ),
    _gradient: bool,
    cmd: Vec<OsString>,
    mut text: text::Text,
    drawer: Option<wayland::Drawer>,
    #[cfg(feature = "frame-channel")] frames: bool,
) -> Result<ExitCode> {
    let win = conn.pending()?;
    if win.close {
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(feature = "fractional-scale")]
    let mut win = win;
    #[cfg(feature = "fractional-scale")]
    win.apply_scale();
    let mut size = win.size;
    drop(win);
    let (cols, rows) = dimensions(size)?;
    #[cfg(feature = "frame-channel")]
    let mut proc = if frames {
        let socket = conn.open_frames()?;
        pair.spawn(&cmd, cols, rows, Some(socket.as_raw_fd()))?
    } else {
        pair.spawn(&cmd, cols, rows, None)?
    };
    #[cfg(not(feature = "frame-channel"))]
    let mut proc = pair.spawn(&cmd, cols, rows, None)?;
    #[cfg(feature = "metrics")]
    launch_trace::stamp(4);
    let mut screen = trout::Screen::new(cols, rows);
    let mut parser = trout::Parser::from_env();
    #[cfg(feature = "desktop")]
    let (mut watch, initial) = settings;
    #[cfg(feature = "desktop")]
    if let Some(cfg) = initial {
        conn.pending()?.ui.apply(true, cfg);
    }
    #[cfg(any(feature = "notifications", feature = "command-notify"))]
    let mut desktop = notifications::Desktop::default();
    #[cfg(feature = "desktop")]
    let opened = std::time::Instant::now();
    #[cfg(feature = "desktop")]
    {
        conn.pending()?.ui.pid = proc.child.id();
    }
    let mut written = 0usize;
    let mut initial = true;
    #[cfg(feature = "metrics")]
    let mut content = false;
    let mut draw = true;
    #[cfg(feature = "blink")]
    let mut blink = blink::Blink::default();
    #[cfg(feature = "gradient-cursor")]
    let mut gradient = blink::Gradient::default();
    let mut sync_start = None;
    let tmux_drawer = drawer.is_some()
        && cmd
            .first()
            .is_some_and(|c| std::path::Path::new(c).ends_with("tmux"));
    let mut leaving_tmux = None::<std::time::Instant>;
    let mut burst = Burst::default();
    #[cfg(feature = "cold-history")]
    let mut packing = false;
    let mut reclaim = None;
    #[cfg(feature = "images")]
    let mut image_reclaim = None;
    #[cfg(feature = "images")]
    let mut credit = 0usize;
    let mut buffer = [0u8; 16384];
    loop {
        let mut state = conn.pending()?;
        let win = &mut *state;
        #[cfg(feature = "desktop")]
        {
            if std::mem::take(&mut win.close_requested) {
                if win
                    .ui
                    .settings
                    .ask_close(|| proc.busy() || screen.alternate())
                {
                    win.confirm(ui::Confirm::Close)
                } else {
                    win.close = true
                }
            }
            win.close |= win.ui.confirmed_close;
        }
        if win.close {
            drop(state);
            drop(proc.master);
            #[cfg(feature = "compact-shm")]
            if drawer.is_some() {
                conn.hide_drawer()?;
            }
            let _ = proc.child.try_wait();
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(feature = "fractional-scale")]
        let scaled = win.apply_scale();
        #[cfg(not(feature = "fractional-scale"))]
        let scaled = false;
        if scaled {
            text.invalidate();
            screen.dirty.fill(true);
        }
        if size != win.size || scaled {
            reclaim = Some(std::time::Instant::now());
            win.resized = true;
            size = win.size;
            let (w, h) = dimensions(size)?;
            if scaled || (w, h) != (screen.cols, screen.rows) {
                win.resize_grid(&mut screen, w, h);
                proc.resize(w, h)?;
                #[cfg(feature = "desktop")]
                if opened.elapsed().as_millis() > 200 {
                    win.ui.resized(&screen, false)
                } else {
                    win.ui.content_changed()
                }
            }
            draw = true;
        }
        if screen.unfocused == win.focused {
            screen.focus_event(win.focused, &mut win.input);
            draw = true;
        }
        draw |= win.actions(&mut screen);
        #[cfg(feature = "desktop")]
        if win.ui.confirmed_close {
            continue;
        }
        if win.apply_zoom(&mut screen) {
            reclaim = Some(std::time::Instant::now());
            text.invalidate();
            proc.resize(screen.cols, screen.rows)?;
            #[cfg(feature = "desktop")]
            win.ui.resized(&screen, true);
            draw = true;
        }
        let before = win.input.len();
        #[cfg(feature = "repeat-sync")]
        let mut timeout = conn.repeat_tick(win)?;
        #[cfg(not(feature = "repeat-sync"))]
        let mut timeout = win.keyboard.tick(win.application, &mut win.input);
        #[cfg(feature = "idle-buffers")]
        win.shm.trim_idle(win.focused, &mut timeout);
        if win.input.len() != before {
            draw |= win.on_input(&mut screen);
        }
        // One idle wake after a burst or resize. Keep the hot atlas intact.
        #[cfg(feature = "images")]
        if let Some(start) = image_reclaim {
            let elapsed = std::time::Instant::now().duration_since(start);
            // A short grace period coalesces image replacements. Keep
            // one timer and trim after the burst, outside the decode loop.
            // Large releases retain the short grace. Small bursts share one
            // deadline measured from the first release, including replacements.
            let grace = if credit >= 256 * 1024 { 96 } else { 300 };
            let left = grace - elapsed.as_millis().min(grace as u128) as i32;
            if left == 0 {
                image_reclaim = None;
                credit = 0;
                reclaim = None;
                screen.reclaim();
                #[cfg(feature = "cold-history")]
                {
                    packing = true;
                }
                #[cfg(target_env = "gnu")]
                unsafe {
                    libc::malloc_trim(0);
                }
            } else if timeout < 0 || left < timeout {
                timeout = left;
            }
        }
        if let Some(start) = reclaim {
            let left = 1500 - start.elapsed().as_millis().min(1500) as i32;
            if left == 0 {
                reclaim = None;
                screen.reclaim();
                #[cfg(feature = "cold-history")]
                {
                    packing = true;
                }
                #[cfg(target_env = "gnu")]
                unsafe {
                    libc::malloc_trim(0);
                }
            } else if timeout < 0 || left < timeout {
                timeout = left
            }
        }
        #[cfg(feature = "cold-history")]
        if packing && reclaim.is_none() && !draw && win.input.is_empty() {
            packing = screen.compact_history();
            if packing {
                // Poll for input between bounded pages.
                timeout = 0;
            } else {
                #[cfg(target_env = "gnu")]
                unsafe {
                    libc::malloc_trim(0);
                }
            }
        }
        draw |= win.drag_scroll(&mut screen, &mut timeout);
        #[cfg(feature = "ime")]
        {
            draw |= win.ime.sync(&mut screen);
        }
        // Never let a missing DECRST freeze the window indefinitely.
        // tmux restores the normal screen just before its PTY closes. Keep
        // the last visible frame until EOF, bounded in case it resumes.
        let detach_wait = leaving_tmux.map_or(0, |at| 40 - at.elapsed().as_millis().min(40) as i32);
        if detach_wait > 0 && (timeout < 0 || detach_wait < timeout) {
            timeout = detach_wait;
        }
        let hold = if screen.synchronized() {
            let start = sync_start.get_or_insert_with(std::time::Instant::now);
            let left = 150u128.saturating_sub(start.elapsed().as_millis()) as i32;
            if left > 0 && (timeout < 0 || left < timeout) {
                timeout = left
            }
            left > 0
        } else {
            sync_start = None;
            detach_wait > 0
        };
        #[cfg(feature = "blink")]
        {
            let active =
                screen.blink && screen.cursor_visible() && screen.offset() == 0 && win.focused;
            let reset = std::mem::take(&mut win.key_pressed)
                || win.keyboard.repeat.is_some()
                || screen.dirty.contains(&true);
            let changed = blink.tick(std::time::Instant::now(), active, reset, &mut timeout);
            draw |= changed && screen.visible && screen.offset() == 0;
            {
                win.shm.cursor_off = blink.off;
            }
        }
        #[cfg(feature = "gradient-cursor")]
        if _gradient {
            let active =
                screen.cursor_visible() && !blink.off && win.focused && screen.offset() == 0;
            draw |= gradient.tick(
                std::time::Instant::now(),
                active,
                !hold && win.ready(),
                &mut timeout,
            );
            {
                win.shm.phase = gradient.phase;
            }
        }
        #[cfg(feature = "desktop")]
        {
            #[cfg(feature = "palette-tracking")]
            let before_reload = win.ui.reload.then(|| {
                (
                    trout::track_palette(),
                    trout::appearance(),
                    win.ui.settings.underline,
                    win.ui.settings.exclude,
                )
            });
            if win.ui.reload && win.ui.configure(false) {
                #[cfg(feature = "palette-tracking")]
                let selective = before_reload.is_some_and(|(colors, old, line, exclude)| {
                    let new = trout::appearance();
                    if old.selection != new.selection
                        || old.stroke != new.stroke
                        || line != win.ui.settings.underline
                        || exclude != win.ui.settings.exclude
                    {
                        return false;
                    }
                    screen.palette_changed(colors);
                    true
                });
                #[cfg(not(feature = "palette-tracking"))]
                let selective = false;
                if !selective {
                    text.invalidate();
                    screen.dirty.fill(true);
                }
                draw = true;
            }
            let animate = !hold && win.ready();
            draw |= win.ui.tick(&mut screen, &mut timeout, animate);
        }
        #[cfg(feature = "frame-channel")]
        win.check_frame_size();
        let ready = draw && !hold && win.ready();
        // One nonblocking readiness check. Never hold the first frame for a quiet child.
        let early = std::mem::take(&mut initial) && ready && {
            let mut p = libc::pollfd {
                fd: proc.master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&mut p, 1, 0) > 0 && p.revents & libc::POLLIN != 0 }
        };
        let defer = early || ready && win.input.is_empty() && burst.defer(win.pacing.deadline());
        if ready && !defer {
            burst = Burst::default();
            #[cfg(feature = "desktop")]
            std::mem::swap(&mut win.ui, &mut text.ui);
            #[cfg(feature = "metrics")]
            let feedback = win.feedback;
            conn.present(win, &mut screen, &mut text)?;
            #[cfg(feature = "metrics")]
            launch_trace::commit(feedback != win.feedback, content);
            #[cfg(feature = "compact-shm")]
            {
                draw = win.reveal.is_some();
            }
            #[cfg(not(feature = "compact-shm"))]
            {
                draw = false;
            }
            #[cfg(feature = "desktop")]
            std::mem::swap(&mut win.ui, &mut text.ui);
        }
        let Some(guard) = conn.prepare() else {
            continue;
        };
        let mut display_events = libc::POLLIN;
        match conn.flush() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => display_events |= libc::POLLOUT,
            result => result?,
        }
        proc.ensure_pidfd();
        if !win.input.is_empty() && written == 0 {
            attempt(&mut proc.master, &mut win.input)?;
        }
        let mut pty_events = libc::POLLIN;
        if !win.input.is_empty() {
            pty_events |= libc::POLLOUT
        }
        let pollfd = |fd, events| libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let mut fds = [
            pollfd(conn.fd(), display_events),
            pollfd(proc.master.as_raw_fd(), pty_events),
            pollfd(
                proc.pidfd.as_ref().map_or(-1, AsRawFd::as_raw_fd),
                libc::POLLIN,
            ),
            #[cfg(feature = "clipboard")]
            pollfd(win.clip.fd(), libc::POLLIN),
            #[cfg(feature = "clipboard")]
            pollfd(win.primary.fd(), libc::POLLIN),
            #[cfg(feature = "desktop")]
            pollfd(watch.fd(), libc::POLLIN),
            #[cfg(feature = "frame-channel")]
            pollfd(win.frame_fd(), libc::POLLIN),
        ];
        // All descriptors live across poll. A steady cursor requires no timer.
        if unsafe {
            libc::poll(
                fds.as_mut_ptr(),
                fds.len() as _,
                if defer {
                    0
                } else if draw && !hold && win.ready() {
                    1
                } else {
                    timeout
                },
            )
        } < 0
        {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e.into());
        }
        if fds[0].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0 {
            match guard.read() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                result => {
                    result?;
                }
            }
        } else {
            drop(guard)
        }
        #[cfg(feature = "clipboard")]
        for index in [3, 4] {
            if fds[index].revents != 0
                && let Some(bytes) = (if index == 3 {
                    win.clip.read()
                } else {
                    win.primary.read()
                })
                && !bytes.is_empty()
                && win.input.len() - written <= (1 << 20)
            {
                let clean = if index == 3 {
                    win.clip.clean
                } else {
                    win.primary.clean
                };
                let before = win.input.len();
                #[cfg(feature = "desktop")]
                {
                    if win.ui.mode != ui::Mode::Normal {
                        continue;
                    }
                    if (!clean || bytes.len() > 4096)
                        && win.ui.settings.ask_paste(screen.bracketed, &bytes)
                    {
                        win.confirm(ui::Confirm::Paste(bytes));
                        continue;
                    }
                }
                send_paste(clean, &mut proc.master, &screen, &bytes, &mut win.input)?;
                if win.input.len() != before || before == 0 {
                    draw |= win.on_input(&mut screen);
                }
            }
        }
        #[cfg(feature = "desktop")]
        if fds[5].revents != 0 && watch.changed() {
            win.ui.reload = true;
        }
        #[cfg(feature = "frame-channel")]
        if fds.last().unwrap().revents & libc::POLLIN != 0 {
            conn.receive_frame(win)?;
        }
        let events = fds[1].revents;
        if events & libc::POLLOUT != 0 {
            match proc.master.write(&win.input[written..]) {
                Ok(0) if written < win.input.len() => {
                    return Err(io::Error::from(io::ErrorKind::WriteZero).into());
                }
                Ok(n) => {
                    written += n;
                    // Each moved byte is charged to an already consumed byte.
                    if written >= win.input.len() - written {
                        win.input.drain(..written);
                        written = 0;
                        if win.input.is_empty() && win.input.capacity() > 65536 {
                            win.input = Vec::new()
                        }
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) if e.raw_os_error() == Some(libc::EIO) => (),
                Err(e) => return Err(e.into()),
            }
        }
        let before = (screen.x, screen.y, screen.visible, screen.cursor_shape);
        let mut eof = false;
        burst.full = false;
        if events & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            // Bound each batch to keep keyboard and resize responsive.
            #[cfg(feature = "images")]
            let uploaded = screen.images.decoded;
            let limit = if !win.input.is_empty() || win.keyboard.repeat.is_some() {
                4
            } else {
                16
            };
            for read in 1..=limit {
                match proc.master.read(&mut buffer) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(n) => {
                        burst.full = read == limit;
                        let before = (screen.history_len(), screen.alternate());

                        #[cfg(feature = "metrics")]
                        launch_trace::stamp(5);
                        parser.advance(&mut screen, &buffer[..n]);
                        #[cfg(feature = "metrics")]
                        if !content && screen.dirty.contains(&true) {
                            content = (0..screen.rows)
                                .any(|y| screen.row(y).iter().any(|c| c.ch != ' ' && c.ch != '\0'));
                        }
                        if tmux_drawer && before.1 != screen.alternate() {
                            leaving_tmux = before.1.then(std::time::Instant::now);
                        }
                        #[cfg(feature = "images")]
                        if std::mem::take(&mut screen.images.released) {
                            credit = credit
                                .saturating_add(std::mem::take(&mut screen.images.release_bytes));
                            image_reclaim.get_or_insert_with(std::time::Instant::now);
                        }
                        #[cfg(feature = "cold-history")]
                        if screen.history_len() >= 256
                            && (before.0 != screen.history_len() || packing)
                        {
                            reclaim = Some(std::time::Instant::now());
                        }
                        if burst.full
                            || before.0 > screen.history_len()
                            || before.1 && !screen.alternate()
                            || reclaim.is_some()
                        {
                            reclaim = Some(std::time::Instant::now());
                        }
                        win.application = screen.application;
                        win.keyboard.newline = screen.newline_mode();
                        #[cfg(feature = "kitty-keyboard")]
                        {
                            win.keyboard.flags = screen.keyboard_flags();
                        }
                        if screen.replies.len() <= 65536usize.saturating_sub(win.input.len()) {
                            if !screen.replies.is_empty() && win.input.is_empty() {
                                attempt(&mut proc.master, &mut screen.replies)?;
                                #[cfg(feature = "metrics")]
                                if screen.replies.is_empty() {
                                    launch_trace::stamp(6)
                                }
                            }
                            win.input
                                .try_reserve(screen.replies.len())
                                .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
                            win.input.append(&mut screen.replies)
                        }
                        screen.replies.clear();
                        #[cfg(feature = "images")]
                        if screen.images.decoded.wrapping_sub(uploaded) >= 1 << 20 {
                            burst.full = true;
                            break;
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        break;
                    }
                    Err(e) if e.raw_os_error() == Some(libc::EIO) => {
                        eof = true;
                        break;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        #[cfg(feature = "desktop")]
        {
            if events & libc::POLLIN != 0 {
                win.ui.content_changed()
            }
            if let Some(dir) = parser.cwd.take() {
                win.ui.cwd = Some(dir);
            }
            if let Some(value) = parser.clipboard.take()
                && win.ui.settings.osc52
                && win.ui.mode == ui::Mode::Normal
            {
                win.confirm(ui::Confirm::Clipboard(value));
            }
            if let Some(title) = parser.title.take() {
                win.title(&title);
            }
            if std::mem::take(&mut parser.bell) {
                win.ui.ring()
            }
            if let Some((seconds, status)) = parser.completed.take()
                && win.ui.settings.alerts
                && seconds >= win.ui.settings.min_seconds
            {
                let msg = format!("Command finished in {seconds}s · exit {status}");
                #[cfg(any(feature = "notifications", feature = "command-notify"))]
                if !win.focused {
                    desktop.notify(String::new(), msg.clone())
                }
                win.ui.notice(msg);
            }
        }
        #[cfg(feature = "notifications")]
        if let Some((title, body)) = parser.take_notification() {
            desktop.notify(title, body);
        }
        // CSI queries and partial image chunks can be answered without a frame.
        if !draw && events & libc::POLLIN != 0 {
            draw = before != (screen.x, screen.y, screen.visible, screen.cursor_shape)
                || screen.dirty.contains(&true);
        }
        // A child may exit with more than one fairness batch still queued.
        if eof || (fds[2].revents != 0 && !burst.full) {
            let status = proc.child.wait()?;
            drop(state);
            #[cfg(feature = "compact-shm")]
            if drawer.is_some() {
                conn.hide_drawer()?;
            }
            return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
        }
    }
}

// After a saturated batch, repoll without sleeping. A short batch ends
// coalescing immediately. Time is measured from the first deferred frame,
// never from the latest read, so a continuous writer cannot renew the budget.
#[derive(Default)]
struct Burst {
    full: bool,
    start: Option<std::time::Instant>,
}

impl Burst {
    fn defer(&mut self, budget: u64) -> bool {
        if !self.full {
            return false;
        }
        let now = std::time::Instant::now();
        now.duration_since(*self.start.get_or_insert(now))
            < std::time::Duration::from_micros(budget)
    }
}

#[test]
fn continuous_writes_cannot_renew_frame_budget() {
    let mut burst = Burst::default();
    assert!(!burst.defer(4000));
    burst.full = true;
    assert!(burst.defer(4000));
    burst.start = Some(std::time::Instant::now() - std::time::Duration::from_millis(4));
    assert!(!burst.defer(4000));
    assert!(!burst.defer(4000));
}

#[cfg(all(test, feature = "clipboard"))]
#[test]
fn scatter_paste_prefixes() {
    struct Partial(Vec<u8>, usize);
    impl Write for Partial {
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            unreachable!()
        }
        fn write_vectored(&mut self, parts: &[io::IoSlice<'_>]) -> io::Result<usize> {
            self.0
                .extend(parts.iter().flat_map(|p| p.iter().copied()).take(self.1));
            Ok(self.0.len())
        }
    }
    let mut s = trout::Screen::new(20, 2);
    for bracketed in [false, true] {
        s.bracketed = bracketed;
        for data in [vec![b'a'; 256], b"a\nb\x1b".repeat(75)] {
            let mut expected = Vec::new();
            s.paste(&data, &mut expected);
            for n in 0..=expected.len() {
                let mut w = Partial(Vec::new(), n);
                let mut queue = vec![];
                send_paste(
                    data.iter().all(|b| matches!(b,9|32..=126|128..=255)),
                    &mut w,
                    &s,
                    &data,
                    &mut queue,
                )
                .unwrap();
                w.0.extend(queue);
                assert_eq!(w.0, expected)
            }
        }
    }
}

// Only used on a fresh, unconsumed queue. A short write leaves a FIFO suffix.
fn attempt(w: &mut impl Write, queue: &mut Vec<u8>) -> io::Result<()> {
    match w.write(queue) {
        Ok(0) if !queue.is_empty() => return Err(io::ErrorKind::WriteZero.into()),
        Ok(n) => {
            queue.drain(..n);
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) || e.raw_os_error() == Some(libc::EIO) => {}
        Err(e) => return Err(e),
    }
    Ok(())
}
#[test]
fn direct_write_preserves_every_suffix() {
    struct Short(usize);
    impl Write for Short {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                Ok(self.0.min(b.len()))
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    for n in 0..=6 {
        let mut v = b"abcdef".to_vec();
        attempt(&mut Short(n), &mut v).unwrap();
        assert_eq!(v, &b"abcdef"[n..]);
    }
}

#[test]
fn nonblocking_write_failures_preserve_order() {
    struct Fail(io::ErrorKind);
    impl Write for Fail {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            if self.0 == io::ErrorKind::WriteZero {
                Ok(0)
            } else {
                Err(self.0.into())
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    use io::ErrorKind::*;
    for kind in [WouldBlock, Interrupted, WriteZero, BrokenPipe] {
        let mut q = b"abc".to_vec();
        let result = attempt(&mut Fail(kind), &mut q);
        assert_eq!(
            result.err().map(|e| e.kind()),
            (!matches!(kind, WouldBlock | Interrupted)).then_some(kind)
        );
        assert_eq!(q, b"abc");
    }
}
#[test]
fn reject_overlarge_window() {
    assert!(dimensions((65536, 1)).is_err());
    assert!(dimensions((65535, 65535)).is_err());
    assert_eq!(dimensions((1, 1)).unwrap(), (1, 1));
}
