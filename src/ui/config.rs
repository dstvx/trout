use std::{
    fs::File,
    io::Read,
    os::fd::{AsRawFd, FromRawFd},
    path::Path,
};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ClosePolicy {
    Always,
    Busy,
    Never,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PastePolicy {
    Auto,
    Yes,
    No,
}

pub struct Settings {
    pub bindings: Vec<super::bindings::Binding>,
    pub(super) confirm_paste: PastePolicy,
    pub confirm_close: ClosePolicy,
    pub close_prompt: String,
    pub osc52: bool,
    pub alerts: bool,
    pub min_seconds: u64,
    pub smooth: bool,
    pub bell: bool,
    pub hide: bool,
    pub alpha: u8,
    pub tint: u32,
    pub tint_amount: u8,
    pub underline: usize,
    pub exclude: bool,
    #[cfg(feature = "wallpaper")]
    pub image: Option<trout::png::Image>,
    #[cfg(feature = "wallpaper")]
    pub watermark: Option<trout::png::Image>,
    pub watermark_alpha: u8,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            bindings: vec![],
            confirm_paste: PastePolicy::Auto,
            confirm_close: ClosePolicy::Busy,
            close_prompt: "Close Trout?".into(),
            osc52: false,
            alerts: true,
            min_seconds: 10,
            smooth: true,
            bell: true,
            hide: true,
            alpha: 255,
            tint: 0x111111,
            tint_amount: 0,
            underline: 0,
            exclude: true,
            watermark_alpha: 36,
            #[cfg(feature = "wallpaper")]
            image: None,
            #[cfg(feature = "wallpaper")]
            watermark: None,
        }
    }
}
impl Settings {
    pub fn ask_paste(&self, bracketed: bool, bytes: &[u8]) -> bool {
        (self.confirm_paste == PastePolicy::Yes
            || (self.confirm_paste == PastePolicy::Auto && !bracketed))
            && (bytes.len() > 4096 || bytes.iter().any(|b| matches!(b, b'\r' | b'\n')))
    }
    pub fn ask_close(&self, busy: impl FnOnce() -> bool) -> bool {
        match self.confirm_close {
            ClosePolicy::Always => true,
            ClosePolicy::Busy => busy(),
            ClosePolicy::Never => false,
        }
    }
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut opt = Self::default();
        let text = match crate::read_config(dir.join("trout.conf")) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(opt),
            Err(e) => return Err(e.to_string()),
        };
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let err = || format!("trout.conf line {}", i + 1);
            let (name, value) = line.split_once(char::is_whitespace).ok_or_else(err)?;
            let v = value.trim();
            let flag = || match v {
                "yes" | "on" | "true" => Ok(true),
                "no" | "off" | "false" => Ok(false),
                _ => Err(err()),
            };
            let fraction = || {
                v.parse::<f32>()
                    .ok()
                    .filter(|x| (0.0..=1.0).contains(x))
                    .map(|x| (255. * x).round() as u8)
                    .ok_or_else(err)
            };
            match name {
                "smooth_cursor" | "cursor_trail" => opt.smooth = flag()?,
                "hide_mouse_while_typing" => opt.hide = flag()?,
                "visual_bell" => opt.bell = flag()?,
                "map" => opt
                    .bindings
                    .push(super::bindings::parse(v).ok_or_else(err)?),
                "confirm_paste" => {
                    opt.confirm_paste = match v {
                        "auto" => PastePolicy::Auto,
                        _ if flag()? => PastePolicy::Yes,
                        _ => PastePolicy::No,
                    }
                }
                "confirm_close" => {
                    opt.confirm_close = match v {
                        "always" => ClosePolicy::Always,
                        "busy" | "yes" | "on" | "true" => ClosePolicy::Busy,
                        "never" | "no" | "off" | "false" => ClosePolicy::Never,
                        _ => return Err(err()),
                    }
                }
                "close_prompt" => {
                    if v.is_empty()
                        || v.len() > 256
                        || !v.chars().all(|c| {
                            !c.is_control() && unicode_width::UnicodeWidthChar::width(c) == Some(1)
                        })
                    {
                        return Err(err());
                    }
                    opt.close_prompt = v.to_owned()
                }
                "osc52_write" => opt.osc52 = flag()?,
                "command_notifications" => opt.alerts = flag()?,
                "notification_seconds" => opt.min_seconds = v.parse().map_err(|_| err())?,
                "background_opacity" => opt.alpha = fraction()?,
                "background_tint" => opt.tint_amount = fraction()?,
                "tint_color" => {
                    let hex = v.strip_prefix('#').unwrap_or(v);
                    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(err());
                    }
                    opt.tint = u32::from_str_radix(hex, 16)
                        .ok()
                        .filter(|x| *x <= 0xffffff)
                        .ok_or_else(err)?
                }
                "watermark_opacity" => opt.watermark_alpha = fraction()?,
                "underline_thickness" => {
                    opt.underline = v
                        .parse::<usize>()
                        .ok()
                        .filter(|&v| v <= 12)
                        .ok_or_else(err)?
                }
                "underline_exclusion" => opt.exclude = flag()?,
                "background_image" | "watermark" if v == "none" =>
                {
                    #[cfg(feature = "wallpaper")]
                    if name == "background_image" {
                        opt.image = None
                    } else {
                        opt.watermark = None
                    }
                }
                #[cfg(feature = "wallpaper")]
                "background_image" | "watermark" => {
                    let path = dir.join(v);
                    let mut data = vec![];
                    use std::os::unix::fs::OpenOptionsExt;
                    let f = std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK)
                        .open(path)
                        .map_err(|e| e.to_string())?;
                    let meta = f.metadata().map_err(|e| e.to_string())?;
                    const LIMIT: u64 = 16 << 20;
                    if !meta.is_file() || meta.len() > LIMIT {
                        return Err(err());
                    }
                    data.try_reserve_exact(meta.len() as usize)
                        .map_err(|_| err())?;
                    f.take(LIMIT + 1)
                        .read_to_end(&mut data)
                        .map_err(|e| e.to_string())?;
                    if data.len() as u64 > LIMIT {
                        return Err(err());
                    }
                    let image = trout::png::decode(&data, 32 << 20).map_err(str::to_string)?;
                    if name == "background_image" {
                        opt.image = Some(image)
                    } else {
                        opt.watermark = Some(image)
                    }
                }
                _ => return Err(err()),
            }
        }
        Ok(opt)
    }
}
pub struct Watch(Option<File>);
impl Watch {
    pub fn new() -> Self {
        let Some(dir) = crate::config_dir() else {
            return Self(None);
        };
        if !dir.exists() && std::fs::create_dir_all(&dir).is_err() {
            return Self(None);
        }
        let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()) else {
            return Self(None);
        };
        unsafe {
            let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
            if fd < 0 {
                return Self(None);
            }
            let f = File::from_raw_fd(fd);
            if libc::inotify_add_watch(
                fd,
                path.as_ptr(),
                libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_DELETE,
            ) < 0
            {
                return Self(None);
            }
            Self(Some(f))
        }
    }
    pub fn fd(&self) -> i32 {
        self.0.as_ref().map_or(-1, AsRawFd::as_raw_fd)
    }
    pub fn changed(&mut self) -> bool {
        let Some(f) = &mut self.0 else { return false };
        let mut buf = [0; 4096];
        let mut changed = false;
        while let Ok(n) = f.read(&mut buf) {
            if n == 0 {
                break;
            }
            changed |= buf[..n].windows(10).any(|v| v == b"trout.conf")
                || buf[..n].windows(11).any(|v| v == b"colors.conf");
        }
        changed
    }
}

impl Settings {
    #[cfg(feature = "compact-shm")]
    pub fn textured(&self) -> bool {
        #[cfg(feature = "wallpaper")]
        {
            self.image.is_some() || self.watermark.is_some()
        }
        #[cfg(not(feature = "wallpaper"))]
        {
            false
        }
    }
    pub fn pixel(&self, _x: u32, _y: u32, _size: (u32, u32)) -> u32 {
        use super::mix;
        let rgb = trout::BG;
        #[cfg(feature = "wallpaper")]
        let rgb = self
            .image
            .as_ref()
            .map_or(rgb, |img| layer(rgb, img, _x, _y, _size, 255, true));
        let rgb = mix(rgb, self.tint, self.tint_amount.into());
        #[cfg(feature = "wallpaper")]
        let rgb = self.watermark.as_ref().map_or(rgb, |img| {
            layer(rgb, img, _x, _y, _size, self.watermark_alpha, false)
        });
        mix(0, rgb, self.alpha.into()) | (u32::from(self.alpha) << 24)
    }
    #[cfg(feature = "compact-shm")]
    pub fn fill(&self, pixels: &mut [u32], size: (u32, u32)) {
        for (y, row) in pixels.chunks_mut(size.0 as usize).enumerate() {
            for (x, p) in row.iter_mut().enumerate() {
                *p = self.pixel(x as u32, y as u32, size)
            }
        }
    }
}
#[cfg(feature = "wallpaper")]
fn layer(
    base: u32,
    img: &trout::png::Image,
    x: u32,
    y: u32,
    (w, h): (u32, u32),
    strength: u8,
    cover: bool,
) -> u32 {
    let sx = w as f64 / img.width as f64;
    let sy = h as f64 / img.height as f64;
    let scale = if cover {
        sx.max(sy)
    } else {
        sx.min(sy).min(1.)
    };
    let coord = |p: u32, screen: u32, src: u32| {
        ((p as f64 + 0.5 - screen as f64 / 2.) / scale + src as f64 / 2.).floor() as i64
    };
    let x = coord(x, w, img.width);
    let y = coord(y, h, img.height);
    if x < 0 || y < 0 || x >= img.width as i64 || y >= img.height as i64 {
        return base;
    }
    let i = (y as usize * img.width as usize + x as usize) * 4;
    let [r, g, b, a] = img.rgba[i..i + 4].try_into().unwrap();
    super::mix(
        base,
        u32::from_be_bytes([0, r, g, b]),
        (u32::from(a) * u32::from(strength) + 127) / 255,
    )
}

#[cfg(feature = "wallpaper")]
#[test]
fn wallpaper_covers_the_surface_but_watermarks_stay_centered() {
    let solid = |rgba: [u8; 4]| trout::png::Image {
        width: 1,
        height: 1,
        rgba: rgba.into(),
    };
    let cfg = Settings {
        image: Some(solid([255, 0, 0, 255])),
        watermark: Some(solid([0, 0, 255, 128])),
        watermark_alpha: 128,
        ..Settings::default()
    };
    for y in 0..3 {
        for x in 0..5 {
            let expected = if (x, y) == (2, 1) {
                0xffbf0040
            } else {
                0xffff0000
            };
            assert_eq!(cfg.pixel(x, y, (5, 3)), expected);
        }
    }
}

#[cfg(feature = "wallpaper")]
#[test]
fn wallpaper_paths_are_relative_to_config_and_reject_oversized_files() {
    let dir = std::env::temp_dir().join(format!("trout-paper-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("paper.png");
    std::fs::write(&path, include_bytes!("../../packaging/trout.png")).unwrap();
    std::fs::write(
        dir.join("trout.conf"),
        "background_image paper.png\nwatermark paper.png",
    )
    .unwrap();
    let cfg = Settings::load(&dir).unwrap();
    assert!(cfg.image.is_some() && cfg.watermark.is_some());
    File::create(&path)
        .unwrap()
        .set_len((16 << 20) + 1)
        .unwrap();
    assert_eq!(
        Settings::load(&dir).err().as_deref(),
        Some("trout.conf line 1")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn close_settings_and_legacy_flags() {
    let dir = std::env::temp_dir().join(format!("trout-close-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("trout.conf");
    for (setting, idle, job) in [
        ("always", true, true),
        ("busy", false, true),
        ("never", false, false),
        ("yes", false, true),
        ("no", false, false),
    ] {
        std::fs::write(
            &path,
            format!("confirm_close {setting}\nclose_prompt Exit this session?\n"),
        )
        .unwrap();
        let cfg = Settings::load(&dir).unwrap();
        assert_eq!(cfg.ask_close(|| false), idle);
        assert_eq!(cfg.ask_close(|| true), job);
        assert_eq!(cfg.close_prompt, "Exit this session?");
    }
    std::fs::write(&path, "confirm_close sometimes").unwrap();
    assert!(Settings::load(&dir).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn paste_policy_follows_current_application_mode() {
    let mut s = Settings::default();
    assert!(!s.ask_paste(false, &[32; 4096]));
    for bytes in [&b"one\ntwo"[..], &b"a\rb"[..], &[32; 4097][..]] {
        s.confirm_paste = PastePolicy::Auto;
        assert!(s.ask_paste(false, bytes));
        assert!(!s.ask_paste(true, bytes));
        s.confirm_paste = PastePolicy::Yes;
        assert!(s.ask_paste(true, bytes));
        s.confirm_paste = PastePolicy::No;
        assert!(!s.ask_paste(false, bytes));
    }
}

#[test]
fn stable_v1_settings_and_errors() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for path in ["packaging", "tests/fixtures/v1"] {
        let cfg = Settings::load(&root.join(path)).unwrap();
        assert_eq!(cfg.smooth, path == "packaging");
        assert!(cfg.confirm_close == ClosePolicy::Busy);
        assert!(!cfg.osc52);
        assert_eq!(cfg.bindings.len(), if path == "packaging" { 0 } else { 2 });
    }
    let dir = std::env::temp_dir().join(format!("trout-settings-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("trout.conf");
    for bad in [
        "unknown_option yes",
        "background_opacity NaN",
        "underline_thickness 13",
        "confirm_close sometimes",
        "map Ctrl+F bad",
    ] {
        std::fs::write(&file, format!("visual_bell yes\n{bad}")).unwrap();
        assert_eq!(
            Settings::load(&dir).err().as_deref(),
            Some("trout.conf line 2")
        );
    }
    File::create(&file).unwrap().set_len((1 << 20) + 1).unwrap();
    assert!(Settings::load(&dir).is_err());
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
