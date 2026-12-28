#![allow(non_snake_case)]
//! Per-user cache of the automatic monospace choice. Explicit fonts skip it.
//! Fontconfig provides its dependency lists on a miss only. Keep fc-match as
//! a fallback when caching or native matching is unavailable.
use std::{
    ffi::{CStr, OsStr, c_char, c_void},
    fs::{self, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

type Ptr = *mut c_void;
type List = unsafe extern "C" fn(Ptr) -> Ptr;
crate::optional::library!(Api, c"libfontconfig.so.1", {
    FcNameParse:unsafe extern "C" fn(*const c_char)->Ptr,
    FcConfigSubstitute:unsafe extern "C" fn(Ptr,Ptr,i32)->i32,
    FcDefaultSubstitute:unsafe extern "C" fn(Ptr),
    FcFontMatch:unsafe extern "C" fn(Ptr,Ptr,*mut i32)->Ptr,
    FcPatternGetString:unsafe extern "C" fn(Ptr,*const c_char,i32,*mut *const c_char)->i32,
    FcPatternDestroy:unsafe extern "C" fn(Ptr),
    FcInitLoadConfigAndFonts: unsafe extern "C" fn() -> Ptr,
    FcConfigGetConfigFiles: List,
    FcConfigGetConfigDirs: List,
    FcConfigGetFontDirs: List,
    FcStrListNext: unsafe extern "C" fn(Ptr) -> *const c_char,
    FcStrListDone: unsafe extern "C" fn(Ptr),
    FcConfigDestroy: unsafe extern "C" fn(Ptr),
});

const LIMIT: usize = 65536;

fn location() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))?;
    if !dir.is_absolute() {
        return None;
    }
    let dir = dir.join("trout");
    if !dir.exists() {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .ok()?;
    }
    let m = dir.symlink_metadata().ok()?;
    (m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0)
        .then(|| dir.join("monospace-v2"))
}

struct Config(&'static Api, Ptr);
impl Drop for Config {
    fn drop(&mut self) {
        unsafe { (self.0.FcConfigDestroy)(self.1) }
    }
}
impl Config {
    fn matching(&self, pattern: &CStr) -> Option<PathBuf> {
        let api = self.0;
        // SAFETY: Fontconfig owns the pattern strings. Copy the path before
        // releasing the match. Both patterns are owned by this call.
        unsafe {
            let p = (api.FcNameParse)(pattern.as_ptr());
            if p.is_null() {
                return None;
            }
            let mut result = None;
            if (api.FcConfigSubstitute)(self.1, p, 0) != 0 {
                (api.FcDefaultSubstitute)(p);
                let mut code = 0;
                let m = (api.FcFontMatch)(self.1, p, &mut code);
                if !m.is_null() {
                    let mut path = std::ptr::null();
                    if (api.FcPatternGetString)(m, c"file".as_ptr(), 0, &mut path) == 0
                        && !path.is_null()
                    {
                        result = Some(PathBuf::from(OsStr::from_bytes(
                            CStr::from_ptr(path).to_bytes(),
                        )));
                    }
                    (api.FcPatternDestroy)(m);
                }
            }
            (api.FcPatternDestroy)(p);
            result
        }
    }
}
fn dependencies() -> Option<(Config, Vec<u8>)> {
    let config;
    let api = Api::get()?;
    let mut bytes = Vec::new();
    // SAFETY: consume each C list before destroying the owning configuration.
    // Copy strings while the list is live, even on a truncated record.
    unsafe {
        let cfg = (api.FcInitLoadConfigAndFonts)();
        if cfg.is_null() {
            return None;
        }
        let mut ok = true;
        for get in [
            api.FcConfigGetConfigFiles,
            api.FcConfigGetConfigDirs,
            api.FcConfigGetFontDirs,
        ] {
            let list = get(cfg);
            if list.is_null() {
                ok = false;
                break;
            }
            loop {
                let p = (api.FcStrListNext)(list);
                if p.is_null() {
                    break;
                }
                let path = CStr::from_ptr(p).to_bytes();
                if bytes.len() + path.len() + 9 > LIMIT {
                    ok = false;
                    break;
                }
                bytes.push(0);
                bytes.extend(path);
            }
            (api.FcStrListDone)(list);
        }
        config = Config(api, cfg);
        if !ok {
            return None;
        }
    }
    // Also cover optional includes which did not exist at cache creation.
    for (var, default, paths) in [
        (
            "XDG_CONFIG_HOME",
            ".config",
            &["fontconfig/fonts.conf", "fontconfig/conf.d"][..],
        ),
        ("XDG_DATA_HOME", ".local/share", &["fonts"][..]),
        ("HOME", "", &[".fonts", ".fonts.conf", ".fonts.conf.d"][..]),
    ] {
        let base = std::env::var_os(var)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(default)))?;
        for path in paths {
            bytes.push(0);
            bytes.extend(base.join(path).as_os_str().as_bytes())
        }
    }
    (bytes.len() + 24 <= LIMIT).then_some((config, bytes))
}

fn environment() -> [u8; 8] {
    let mut h = DefaultHasher::new();

    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_DATA_DIRS",
        "XDG_CONFIG_DIRS",
        "XDG_CACHE_HOME",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "LANGUAGE",
        "FC_LANG",
        "FONTCONFIG_FILE",
        "FONTCONFIG_PATH",
        "FONTCONFIG_SYSROOT",
        "PATH",
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
    ] {
        std::env::var_os(key).hash(&mut h)
    }
    h.finish().to_le_bytes()
}
fn tag(data: &[u8]) -> Option<[u8; 8]> {
    tag_checked(data, None).map(|(_, t)| t)
}
fn tag_checked(data: &[u8], selected: Option<&[u8]>) -> Option<([u8; 8], [u8; 8])> {
    let mut first = [0; 8];
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    for (i, b) in data.split(|&b| b == 0).enumerate() {
        let path = Path::new(OsStr::from_bytes(b));
        if !path.is_absolute() {
            return None;
        }
        match path.metadata() {
            Ok(m) if i != 0 || m.is_file() => {
                (m.dev(), m.ino(), m.ctime(), m.ctime_nsec(), m.len()).hash(&mut h)
            }
            Err(e) if i != 0 && e.kind() == std::io::ErrorKind::NotFound => 0u8.hash(&mut h),
            _ => return None,
        }
        if i == 0 {
            first = h.finish().to_le_bytes();
            if selected.is_some_and(|s| s != first) {
                return None;
            }
        }
    }
    Some((first, h.finish().to_le_bytes()))
}

fn read(path: &Path, key: &[u8]) -> Option<PathBuf> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let m = file.metadata().ok()?;
    if !m.is_file()
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
        || m.len() > LIMIT as u64
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(m.len() as usize + 1);
    file.take(LIMIT as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    let (env, rest) = bytes.strip_prefix(key)?.split_at_checked(8)?;
    if env != environment() {
        return None;
    }
    let (selected, rest) = rest.split_at_checked(8)?;
    let (stored, data) = rest.split_at_checked(8)?;
    if stored != tag_checked(data, Some(selected))?.1 {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(
        data.split(|&b| b == 0).next()?,
    )))
}

fn save(path: &Path, key: &[u8], data: &[u8], (first, stamp): ([u8; 8], [u8; 8])) {
    let tmp = path.with_extension(std::process::id().to_string());
    if let Ok(mut f) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
    {
        if f.write_all(key)
            .and_then(|_| f.write_all(&environment()))
            .and_then(|_| f.write_all(&first))
            .and_then(|_| f.write_all(&stamp))
            .and_then(|_| f.write_all(data))
            .and_then(|_| fs::rename(&tmp, path))
            .is_err()
        {
            let _ = fs::remove_file(tmp);
        }
    }
}

pub fn resolve(find: impl Fn() -> crate::Result<PathBuf>) -> crate::Result<PathBuf> {
    match location().and_then(|path| lookup(path, &[], c"monospace")) {
        Some(font) => Ok(font),
        None => find(),
    }
}

#[cfg(feature = "fallback")]
pub fn fallback(ch: char, pattern: &CStr) -> Option<PathBuf> {
    // The slot bounds disk usage. Check the full scalar on every hit.
    let path = location()?.with_file_name(format!("fallback-v1-{}", ch as u32 % 32));
    lookup(path, &(ch as u32).to_le_bytes(), pattern)
}

fn lookup(path: PathBuf, key: &[u8], pattern: &CStr) -> Option<PathBuf> {
    if let Some(font) = read(&path, key) {
        return Some(font);
    }
    let (cfg, deps) = dependencies()?;
    let snapshot = tag(&deps[1..]);
    let font = cfg.matching(pattern)?;
    let mut data = font.as_os_str().as_bytes().to_vec();
    data.extend(&deps);
    if data.len() + key.len() + 24 <= LIMIT
        && snapshot.is_some()
        && snapshot == tag(&deps[1..])
        && let Some(stamp) = tag_checked(&data, None)
    {
        save(&path, key, &data, stamp)
    }
    Some(font)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};

    #[test]
    fn cache_requires_current_snapshot_and_private_file() {
        let root = std::env::temp_dir().join(format!("trout-resolution-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let font = root.join("font");
        let dep = root.join("settings");
        let file = root.join("cache");
        fs::write(&font, b"v1").unwrap();
        let mut data = font.as_os_str().as_bytes().to_vec();
        data.push(0);
        data.extend(dep.as_os_str().as_bytes());
        let key = 65u32.to_le_bytes();
        save(&file, &key, &data, tag_checked(&data, None).unwrap());
        assert_eq!(read(&file, &key), Some(font.clone()));
        assert_eq!(read(&file, &97u32.to_le_bytes()), None);
        let store = || save(&file, &[], &data, tag_checked(&data, None).unwrap());
        store();
        assert_eq!(read(&file, &[]), Some(font.clone()));
        fs::write(&dep, b"new config").unwrap();
        assert_eq!(read(&file, &[]), None);
        store();
        fs::write(&font, b"updated").unwrap();
        assert_eq!(read(&file, &[]), None);
        store();
        let link = root.join("link");
        symlink(&file, &link).unwrap();
        assert_eq!(read(&link, &[]), None);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read(&file, &[]), None);
        store();
        fs::write(&file, b"partial").unwrap();
        assert_eq!(read(&file, &[]), None);
        fs::write(&file, vec![0; LIMIT + 1]).unwrap();
        assert_eq!(read(&file, &[]), None);
        fs::remove_dir_all(root).unwrap();
    }
}
