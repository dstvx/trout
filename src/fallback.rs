//! Resolve missing glyphs on demand. Limit both lookup attempts and retained data.
use crate::font_file::FontFile;
use std::os::unix::ffi::OsStrExt;
use ttf_parser::Face;

#[derive(Default)]
pub struct Fallback {
    files: Vec<FontFile>,
    // The list only grows at the end. Collisions fall back to a full lookup.
    winners: [Option<(char, u8)>; 32],
    accessed: bool,
    attempts: Attempts,
}

// The query budget is also a hard capacity. No allocation or hash state.
#[derive(Default)]
struct Attempts {
    seen: [char; 8],
    len: u8,
}
impl Attempts {
    fn admit(&mut self, ch: char) -> bool {
        let n = self.len as usize;
        if n == self.seen.len() || self.seen[..n].contains(&ch) {
            return false;
        }
        self.seen[n] = ch;
        self.len += 1;
        true
    }
}

fn resolve(ch: char) -> Option<std::path::PathBuf> {
    let pattern = format!("monospace:charset={:x}", ch as u32);
    #[cfg(feature = "font-cache")]
    if let Some(path) =
        crate::font_cache::fallback(ch, &std::ffi::CString::new(pattern.as_bytes()).ok()?)
    {
        return Some(path);
    }
    let out = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", &pattern])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| std::ffi::OsStr::from_bytes(&out.stdout).into())
}

#[test]
fn admission_is_bounded_and_handles_nul() {
    let mut attempts = Attempts::default();
    for c in "\0界abcdef".chars() {
        assert!(attempts.admit(c));
        assert!(!attempts.admit(c));
    }
    assert!(!attempts.admit('g'));
}
impl Fallback {
    pub fn finish_batch(&mut self) {
        if std::mem::take(&mut self.accessed) {
            for file in &mut self.files {
                file.discard_pages();
            }
        }
    }
    pub fn face(&mut self, ch: char) -> Option<Face<'_>> {
        {
            self.accessed = true;
        }
        let entry = &mut self.winners[ch as usize % 32];
        if let Some((c, i)) = *entry
            && c == ch
        {
            return Face::parse(self.files[i as usize].bytes(), 0).ok();
        }
        let index = self.files.iter().position(|bytes| {
            Face::parse(bytes.bytes(), 0)
                .ok()
                .and_then(|f| f.glyph_index(ch))
                .is_some()
        });
        if let Some(i) = index {
            *entry = Some((ch, i as u8));
            return Face::parse(self.files[i].bytes(), 0).ok();
        }
        if !self.attempts.admit(ch) {
            return None;
        }
        let path = resolve(ch)?;
        let used: usize = self.files.iter().map(FontFile::len).sum();
        let file = std::fs::File::open(path).ok()?;
        // Fontconfig resolves installed fonts. As with shared libraries,
        // installed files must be replaced atomically when updated.
        let font = unsafe { FontFile::map(file, (32 << 20) - used) }?;
        Face::parse(font.bytes(), 0).ok()?.glyph_index(ch)?;
        *entry = Some((ch, self.files.len() as u8));
        self.files.push(font);
        Face::parse(self.files.last()?.bytes(), 0).ok()
    }
}

#[test]
#[ignore = "requires an installed font containing 界"]
fn live_fallback() {
    let mut fonts = Fallback::default();
    let font = fonts.face('界').unwrap();
    let mut pixels = [0; 400];
    crate::raster::draw(&font, '界', true, 20, false, &mut pixels);
    assert!(pixels.iter().any(|&v| v != 0));
    fonts.finish_batch();
    assert!(fonts.face('語').is_some());
    assert_eq!(fonts.files.len(), 1);
}
