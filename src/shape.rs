//! Shape runs of adjacent single-column cells. Retain logical cells for copying.
use std::{ffi::c_void, ptr::null};
use trout::Cell;
type Handle = *mut c_void;

#[repr(C)]
struct Info {
    glyph: u32,
    mask: u32,
    cluster: u32,
    private: [u32; 2],
}
#[link(name = "harfbuzz")]
unsafe extern "C" {
    fn hb_blob_create(
        bytes: *const u8,
        len: u32,
        mode: i32,
        user: Handle,
        free: Option<unsafe extern "C" fn(Handle)>,
    ) -> Handle;
    fn hb_blob_destroy(blob: Handle);
    fn hb_face_create(blob: Handle, index: u32) -> Handle;
    fn hb_face_destroy(face: Handle);
    fn hb_font_create(face: Handle) -> Handle;
    fn hb_font_destroy(font: Handle);
    fn hb_buffer_create() -> Handle;
    fn hb_buffer_destroy(buf: Handle);
    fn hb_buffer_reset(buf: Handle);
    fn hb_buffer_add_utf32(buf: Handle, text: *const u32, len: i32, offset: u32, count: i32);
    fn hb_buffer_guess_segment_properties(buf: Handle);
    fn hb_buffer_get_glyph_infos(buf: Handle, len: *mut u32) -> *const u32;
    fn hb_shape(font: Handle, buf: Handle, features: *const c_void, len: u32);
}

pub struct Shaper<'a> {
    font: Handle,
    #[cfg(feature = "bold-font")]
    bold: Option<Handle>,
    buffer: Handle,
    _bytes: &'a [u8],
    previous: Vec<Cell>,
    pub glyphs: Vec<Option<(u16, u16)>>,
}
impl<'a> Shaper<'a> {
    fn load(bytes: &'a [u8]) -> Handle {
        // Blob memory mode READONLY. The slice outlives the font and all shaping.
        unsafe {
            let blob = hb_blob_create(
                bytes.as_ptr(),
                bytes.len() as u32,
                1,
                std::ptr::null_mut(),
                None,
            );
            let face = hb_face_create(blob, 0);
            let font = hb_font_create(face);
            hb_face_destroy(face);
            hb_blob_destroy(blob);
            font
        }
    }
    #[cfg(feature = "bold-font")]
    pub fn set_bold(&mut self, bytes: &'a [u8]) {
        self.previous.clear();
        if let Some(old) = self.bold.replace(Self::load(bytes)) {
            unsafe { hb_font_destroy(old) }
        }
    }
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            font: std::ptr::null_mut(),
            #[cfg(feature = "bold-font")]
            bold: None,
            buffer: std::ptr::null_mut(),
            _bytes: bytes,
            previous: Vec::new(),
            glyphs: vec![],
        }
    }
    pub fn row(&mut self, row: &[Cell]) {
        if !row.is_empty() && self.previous == row {
            return;
        }
        self.previous.clear();
        if row.len() <= 256 {
            self.previous.extend_from_slice(row)
        }
        self.glyphs.clear();
        self.glyphs.resize(row.len(), None);
        let mut start = 0;
        while start < row.len() {
            let mut text = [0u32; 128];
            let mut len = 0;
            for c in row[start..].iter().take(text.len()) {
                #[cfg(feature = "symbols")]
                if crate::symbols::supports(c.ch) {
                    break;
                }
                if c.layout() != 0
                    || matches!(c.ch, '\t' | Cell::TAB_PAD)
                    || c.ch == ' '
                    || matches!(c.ch, '─' | '━')
                    || c.ch == '\0'
                    || c.mark != '\0'
                    || c.wide
                    || c.style != row[start].style
                    || c.underline != row[start].underline
                    || c.bold != row[start].bold
                    || c.fg != row[start].fg
                {
                    break;
                }
                text[len] = c.ch as u32;
                len += 1;
            }
            if len >= 2 {
                // Read glyph infos before the next buffer mutation. Multi-glyph
                // clusters stay on the scalar fallback path.
                unsafe {
                    if self.font.is_null() {
                        self.font = Self::load(self._bytes);
                        self.buffer = hb_buffer_create()
                    }
                    hb_buffer_reset(self.buffer);
                    hb_buffer_add_utf32(self.buffer, text.as_ptr(), len as i32, 0, len as i32);
                    hb_buffer_guess_segment_properties(self.buffer);
                    let font = self.font;
                    #[cfg(feature = "bold-font")]
                    let font = if row[start].bold {
                        self.bold.unwrap_or(font)
                    } else {
                        font
                    };
                    hb_shape(font, self.buffer, null(), 0);
                    let mut count = 0;
                    let ptr = hb_buffer_get_glyph_infos(self.buffer, &mut count).cast::<Info>();
                    if !ptr.is_null() && count != 0 {
                        let infos = std::slice::from_raw_parts(ptr, count as usize);
                        let rtl = infos.first().unwrap().cluster > infos.last().unwrap().cluster;
                        for (j, g) in infos.iter().enumerate() {
                            let a = g.cluster as usize;
                            let next = if rtl { j.checked_sub(1) } else { Some(j + 1) };
                            let b = next
                                .and_then(|i| infos.get(i))
                                .map_or(len, |v| v.cluster as usize);
                            if g.glyph == 0
                                || b > len
                                || a >= b
                                || (j > 0 && infos[j - 1].cluster == g.cluster)
                                || infos.get(j + 1).is_some_and(|v| v.cluster == g.cluster)
                            {
                                continue;
                            }
                            for k in a..b {
                                self.glyphs[start + k] = Some((g.glyph as u16, (k - a) as u16))
                            }
                        }
                    }
                }
            }
            start += len.max(1);
        }
    }
}
impl Drop for Shaper<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.buffer.is_null() {
                hb_buffer_destroy(self.buffer)
            }
            #[cfg(feature = "bold-font")]
            if let Some(font) = self.bold {
                hb_font_destroy(font)
            }
            if !self.font.is_null() {
                hb_font_destroy(self.font)
            }
        }
    }
}

#[test]
#[ignore = "requires a font with ff ligatures in TROUT_LIGATURE_FONT"]
fn live_ligature() {
    let bytes = std::fs::read(std::env::var_os("TROUT_LIGATURE_FONT").unwrap()).unwrap();
    let mut shaper = Shaper::new(&bytes);
    shaper.row(
        &[Cell {
            ch: 'f',
            ..Default::default()
        }; 2],
    );
    let id = shaper.glyphs[0].unwrap().0;
    assert_eq!(shaper.glyphs[1], Some((id, 1)));
}
