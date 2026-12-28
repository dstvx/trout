//! Fixed slots in the per-login page cache. Never map mutable file contents.
//! A short, stale or torn record is a miss. No text, positions or colors.
use std::{
    fs::{File, OpenOptions},
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

const RECORD: usize = if cfg!(feature = "mask-runs") {
    208
} else {
    408
};
pub struct Cache {
    file: File,
    font: u64,
}
impl Cache {
    pub fn open(bytes: &[u8]) -> Option<Self> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
        Self::at(Path::new(&dir), bytes)
    }
    fn at(dir: &Path, bytes: &[u8]) -> Option<Self> {
        let uid = unsafe { libc::geteuid() };
        let meta = dir.symlink_metadata().ok()?;
        if !dir.is_absolute() || !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
            return None;
        }
        // Bump the filename when mask generation changes.
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join(
                if cfg!(all(feature = "mono-advance", feature = "mask-runs")) {
                    "trout-masks-rle-v2"
                } else if cfg!(feature = "mono-advance") {
                    "trout-masks-v3"
                } else if cfg!(feature = "mask-runs") {
                    "trout-masks-rle-v1"
                } else if cfg!(feature = "font-metadata") {
                    "trout-masks-v2"
                } else {
                    "trout-masks-v1"
                },
            ))
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != uid
            || meta.mode() & 0o077 != 0
            || meta.len() > 94 * RECORD as u64 + 31
        {
            return None;
        }
        let mut h = DefaultHasher::new();
        bytes.hash(&mut h);
        Some(Self {
            font: h.finish(),
            file,
        })
    }
    fn offset(ch: u8) -> u64 {
        debug_assert!(ch.is_ascii_graphic());
        u64::from(ch - b'!') * RECORD as u64
    }
    fn tag(&self, ch: u8, mask: &[u8]) -> [u8; 8] {
        let mut h = DefaultHasher::new();
        (self.font, ch, mask).hash(&mut h);
        h.finish().to_le_bytes()
    }
    pub fn read(&self, ch: u8, mask: &mut [u8]) -> bool {
        let mut buf = [0; RECORD];
        if self.file.read_exact_at(&mut buf, Self::offset(ch)).is_err()
            || self.tag(ch, &buf[8..]) != buf[..8]
        {
            return false;
        }
        #[cfg(feature = "mask-runs")]
        {
            let mut at = 0;
            for pair in buf[8..].chunks_exact(2) {
                let n = pair[0] as usize;
                if n == 0 {
                    break;
                }
                if at + n > mask.len() {
                    return false;
                }
                mask[at..at + n].fill(pair[1]);
                at += n;
            }
            return at == mask.len();
        }
        #[cfg(not(feature = "mask-runs"))]
        mask.copy_from_slice(&buf[8..]);
        #[cfg(not(feature = "mask-runs"))]
        true
    }
    pub fn write(&self, ch: u8, mask: &[u8]) {
        let mut buf = [0; RECORD];
        #[cfg(feature = "mask-runs")]
        {
            let mut at = 8;
            for &v in mask {
                if at > 8 && buf[at - 1] == v && buf[at - 2] < 255 {
                    buf[at - 2] += 1
                } else if at < RECORD {
                    buf[at] = 1;
                    buf[at + 1] = v;
                    at += 2
                } else {
                    return;
                } // incompressible mask remains private
            }
        }
        #[cfg(not(feature = "mask-runs"))]
        buf[8..].copy_from_slice(mask);
        let tag = self.tag(ch, &buf[8..]);
        buf[..8].copy_from_slice(&tag);
        let _ = self.file.write_all_at(&buf, Self::offset(ch));
    }
}
#[test]
fn masks_share_and_reject_corruption() {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("trout-glyph-test-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let a = Cache::at(&dir, b"font").unwrap();
    let b = Cache::at(&dir, b"font").unwrap();
    let mut tile = [0; 400];
    a.write(b'~', &[45; 400]);
    assert!(b.read(b'~', &mut tile));
    assert_eq!(tile, [45; 400]);
    assert_eq!(a.file.metadata().unwrap().len(), (94 * RECORD) as u64);
    assert!(!Cache::at(&dir, b"other").unwrap().read(b'~', &mut tile));
    a.file
        .write_all_at(&[99], (94 * RECORD - 1) as u64)
        .unwrap();
    assert!(!b.read(b'~', &mut tile));
    #[cfg(feature = "mono-advance")]
    {
        assert_eq!(a.advance(|| Some(900)), Some(900));
        assert_eq!(b.advance(|| panic!("missed cached advance")), Some(900));
        let other = Cache::at(&dir, b"other").unwrap();
        assert_eq!(other.advance(|| None), None);
        assert_eq!(
            other.advance(|| panic!("missed cached nonuniform face")),
            None
        );
        assert_eq!(a.advance(|| Some(800)), Some(800));
        a.file
            .write_all_at(&[0xff], 94 * RECORD as u64 + 30)
            .unwrap();
        assert_eq!(b.advance(|| Some(600)), Some(600));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "font-metadata")]
impl Cache {
    // One bit per printable ASCII code. The tag binds the map to the
    // complete font bytes and validates a full read before using it.
    pub fn coverage(&self, face: &ttf_parser::Face<'_>) -> [u8; 12] {
        let at = 94 * RECORD as u64;
        let mut record = [0u8; 20];
        let mut map = [0u8; 12];
        if self.file.read_exact_at(&mut record, at).is_ok()
            && self.tag(0, &record[8..]) == record[..8]
        {
            map.copy_from_slice(&record[8..]);
            return map;
        }
        for i in 0..94 {
            if face.glyph_index((33 + i as u8) as char).is_some() {
                map[i / 8] |= 1 << (i % 8);
            }
        }
        record[..8].copy_from_slice(&self.tag(0, &map));
        record[8..].copy_from_slice(&map);
        let _ = self.file.write_all_at(&record, at);
        map
    }
}

#[cfg(feature = "mono-advance")]
impl Cache {
    pub fn advance(&self, measure: impl FnOnce() -> Option<u16>) -> Option<u16> {
        // Leave the optional ASCII coverage record intact. The tag includes
        // the entire font fingerprint and a domain separate from glyphs.
        let at = 94 * RECORD as u64 + 20;
        let mut buf = [0u8; 11];
        if self.file.read_exact_at(&mut buf, at).is_ok() && self.tag(1, &buf[8..]) == buf[..8] {
            return (buf[8] == 1).then(|| u16::from_le_bytes([buf[9], buf[10]]));
        }
        let result = measure();
        buf[8] = result.is_some() as u8;
        buf[9..].copy_from_slice(&result.unwrap_or_default().to_le_bytes());
        let tag = self.tag(1, &buf[8..]);
        buf[..8].copy_from_slice(&tag);
        let _ = self.file.write_all_at(&buf, at);
        result
    }
}
