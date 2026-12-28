//! Render color glyphs into premultiplied ARGB32 tiles via HarfBuzz and Cairo.
use std::{
    collections::HashMap,
    ffi::{CString, c_char, c_ulong, c_void},
};
type Handle = *mut c_void;
#[repr(C)]
struct Glyph {
    index: c_ulong,
    x: f64,
    y: f64,
}
#[link(name = "harfbuzz")]
unsafe extern "C" {
    fn hb_blob_create_from_file_or_fail(path: *const c_char) -> Handle;
    fn hb_blob_destroy(blob: Handle);
    fn hb_face_create(blob: Handle, index: u32) -> Handle;
    fn hb_face_destroy(face: Handle);
    fn hb_font_create(face: Handle) -> Handle;
    fn hb_font_destroy(font: Handle);
    fn hb_buffer_create() -> Handle;
    fn hb_buffer_destroy(buf: Handle);
    fn hb_buffer_add_utf8(buf: Handle, text: *const c_char, len: i32, offset: u32, count: i32);
    fn hb_buffer_guess_segment_properties(buf: Handle);
    fn hb_buffer_get_glyph_infos(buf: Handle, len: *mut u32) -> *const u32;
    fn hb_shape(font: Handle, buf: Handle, features: *const c_void, len: u32);
    fn hb_font_get_nominal_glyph(font: Handle, ch: u32, id: *mut u32) -> i32;
}
#[link(name = "harfbuzz-cairo")]
unsafe extern "C" {
    fn hb_cairo_font_face_create_for_face(face: Handle) -> Handle;
}
#[link(name = "cairo")]
unsafe extern "C" {
    fn cairo_create(surface: Handle) -> Handle;
    fn cairo_destroy(cr: Handle);
    fn cairo_image_surface_create_for_data(
        data: *mut u8,
        format: i32,
        w: i32,
        h: i32,
        stride: i32,
    ) -> Handle;
    fn cairo_surface_flush(surface: Handle);
    fn cairo_surface_destroy(surface: Handle);
    fn cairo_font_face_destroy(face: Handle);
    fn cairo_set_font_face(cr: Handle, face: Handle);
    fn cairo_set_font_size(cr: Handle, size: f64);
    fn cairo_show_glyphs(cr: Handle, glyphs: *const Glyph, n: i32);
}
#[cfg(test)]
const TILE: usize = 20 * 20 * 4;
#[cfg(test)]
pub const BYTES: usize = 256 * TILE;
fn tile() -> usize {
    let ui = trout::appearance();
    2 * ui.width * ui.height * 4
}
pub fn bytes() -> usize {
    tile() * 256
}
#[derive(Default)]
pub struct Emoji {
    font: Handle,
    face: Handle,
    attempted: bool,
    cache: HashMap<Box<str>, usize>,
}
impl Emoji {
    pub fn invalidate(&mut self) {
        self.cache.clear();
    }
    fn load(&mut self) -> Option<()> {
        self.attempted = true;
        let path = std::process::Command::new("fc-match")
            .args(["-f", "%{file}", "emoji:color=true"])
            .output()
            .ok()?;
        let path = CString::new(path.stdout).ok()?;
        unsafe {
            let blob = hb_blob_create_from_file_or_fail(path.as_ptr());
            if blob.is_null() {
                return None;
            }
            let face = hb_face_create(blob, 0);
            self.font = hb_font_create(face);
            self.face = hb_cairo_font_face_create_for_face(face);
            hb_face_destroy(face);
            hb_blob_destroy(blob);
        }
        Some(())
    }
    pub fn offset(&mut self, ch: char, suffix: &str, atlas: &mut [u8]) -> Option<usize> {
        // Lookup on the stack. A cache miss owns the UTF-8 key until atlas invalidation.
        let mut key = [0; 100];
        let n = ch.encode_utf8(&mut key).len();
        key.get_mut(n..n + suffix.len())?
            .copy_from_slice(suffix.as_bytes());
        let sequence = std::str::from_utf8(&key[..n + suffix.len()]).ok()?;
        if let Some(&offset) = self.cache.get(sequence) {
            return Some(offset);
        }
        if !self.attempted {
            self.load()?
        }
        if self.cache.len() == 256 || self.font.is_null() || self.face.is_null() {
            return None;
        }
        let ui = trout::appearance();
        let tile = tile();
        let size = ui.half_px as f64 * 0.5;
        let mut pixels = vec![0u32; tile / 4];
        let mut id = 0;
        // Cairo uses this backing memory only for the lifetime of the surface.
        unsafe {
            if hb_font_get_nominal_glyph(self.font, ch as u32, &mut id) == 0 {
                return None;
            }
            if !suffix.is_empty() {
                let buf = hb_buffer_create();
                let n = sequence.len() as i32;
                hb_buffer_add_utf8(buf, sequence.as_ptr().cast(), n, 0, n);
                hb_buffer_guess_segment_properties(buf);
                hb_shape(self.font, buf, std::ptr::null(), 0);
                let mut count = 0;
                let info = hb_buffer_get_glyph_infos(buf, &mut count);
                // The first field of hb_glyph_info_t is the glyph ID.
                if count == 1 && !info.is_null() && *info != 0 {
                    id = *info
                }
                hb_buffer_destroy(buf);
            }
            let surface = cairo_image_surface_create_for_data(
                pixels.as_mut_ptr().cast(),
                0,
                (2 * ui.width) as i32,
                ui.height as i32,
                (8 * ui.width) as i32,
            );
            let cr = cairo_create(surface);
            cairo_set_font_face(cr, self.face);
            cairo_set_font_size(cr, size);
            cairo_show_glyphs(
                cr,
                &Glyph {
                    index: id as _,
                    x: 0.,
                    y: size,
                },
                1,
            );
            cairo_destroy(cr);
            cairo_surface_flush(surface);
            cairo_surface_destroy(surface);
        }
        if pixels.iter().all(|&v| v == 0) {
            return None;
        }
        let offset = self.cache.len() * tile;
        for (chunk, pixel) in atlas[offset..offset + tile]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixels)
        {
            *chunk = pixel.to_ne_bytes()
        }
        self.cache.insert(sequence.into(), offset);
        Some(offset)
    }
}
impl Drop for Emoji {
    fn drop(&mut self) {
        unsafe {
            if !self.face.is_null() {
                cairo_font_face_destroy(self.face)
            }
            if !self.font.is_null() {
                hb_font_destroy(self.font)
            }
        }
    }
}

#[test]
#[ignore = "needs an installed color emoji font"]
fn live_emoji() {
    let mut pixels = vec![0; BYTES];
    let mut emoji = Emoji::default();
    assert_eq!(emoji.offset('😀', "", &mut pixels), Some(0));
    assert_eq!(emoji.offset('👩', "", &mut pixels), Some(TILE));
    assert_eq!(emoji.offset('👩', "🏽‍💻", &mut pixels), Some(TILE * 2));
    assert_ne!(&pixels[TILE..TILE * 2], &pixels[TILE * 2..TILE * 3]);
    assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[0] != p[2]));
}
