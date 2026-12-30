//! Shape an explicit OSC 66 block once, sharing positions across its tiles.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use ttf_parser::{Face, GlyphId};
type H = *mut c_void;
#[repr(C)]
struct Info {
    glyph: u32,
    mask: u32,
    cluster: u32,
    private: [u32; 2],
}
#[repr(C)]
struct Pos {
    advance: i32,
    dy: i32,
    x: i32,
    y: i32,
    private: u32,
}
crate::optional::library!(Hb,c"libharfbuzz.so.0",{
 hb_blob_create:unsafe extern "C" fn(*const u8,u32,i32,H,Option<unsafe extern "C" fn(H)>)->H,
 hb_blob_destroy:unsafe extern "C" fn(H),
 hb_face_create:unsafe extern "C" fn(H,u32)->H,
 hb_face_destroy:unsafe extern "C" fn(H),
 hb_font_create:unsafe extern "C" fn(H)->H,
 hb_font_destroy:unsafe extern "C" fn(H),
 hb_buffer_create:unsafe extern "C" fn()->H,
 hb_buffer_destroy:unsafe extern "C" fn(H),
 hb_buffer_add_utf8:unsafe extern "C" fn(H,*const u8,i32,u32,i32),
 hb_buffer_guess_segment_properties:unsafe extern "C" fn(H),
 hb_shape:unsafe extern "C" fn(H,H,*const c_void,u32),
 hb_buffer_get_glyph_infos:unsafe extern "C" fn(H,*mut u32)->*const Info,
 hb_buffer_get_glyph_positions:unsafe extern "C" fn(H,*mut u32)->*const Pos,
});
pub struct Run {
    key: (char, char, bool),
    pub glyphs: Vec<(GlyphId, f32, f32)>,
    pub advance: f32,
}
impl Run {
    fn shape(&mut self, face: &Face<'_>, text: &str) -> Option<()> {
        let api = Hb::get()?;
        let data = face.raw_face().data;
        let len = data.len().try_into().ok()?;
        // SAFETY: mode READONLY borrows the same face-zero bytes as the native
        // rasterizer. Release every reference before returning, including on failure.
        unsafe {
            let blob = (api.hb_blob_create)(data.as_ptr(), len, 1, null_mut(), None);
            let f = (api.hb_face_create)(blob, 0);
            let font = (api.hb_font_create)(f);
            let buf = (api.hb_buffer_create)();
            (api.hb_buffer_add_utf8)(buf, text.as_ptr(), text.len() as i32, 0, text.len() as i32);
            (api.hb_buffer_guess_segment_properties)(buf);
            (api.hb_shape)(font, buf, null(), 0);
            let (mut n, mut m) = (0, 0);
            let pos = (api.hb_buffer_get_glyph_positions)(buf, &mut m);
            let info = (api.hb_buffer_get_glyph_infos)(buf, &mut n);
            if n == m && (1..=256).contains(&n) && !pos.is_null() && !info.is_null() {
                for i in 0..n as usize {
                    let p = &*pos.add(i);
                    let id = (*info.add(i)).glyph;
                    if id == 0 || id > 65535 {
                        self.glyphs.clear();
                        self.advance = 0.;
                        break;
                    }
                    self.glyphs
                        .push((GlyphId(id as u16), self.advance + p.x as f32, p.y as f32));
                    self.advance += p.advance as f32;
                }
            }
            (api.hb_buffer_destroy)(buf);
            (api.hb_font_destroy)(font);
            (api.hb_face_destroy)(f);
            (api.hb_blob_destroy)(blob);
        }
        (!self.glyphs.is_empty()).then_some(())
    }
    pub fn get<'a>(
        cache: &'a mut Option<Box<Self>>,
        face: &Face<'_>,
        key: (char, char, bool),
        suffix: &str,
    ) -> &'a Self {
        let run = cache.get_or_insert_with(|| {
            Box::new(Self {
                key: ('\0', '\0', false),
                glyphs: Vec::new(),
                advance: 0.,
            })
        });
        if run.key != key {
            run.key = key;
            run.glyphs.clear();
            run.advance = 0.;
            let mut bytes = [0; 100];
            let n = key.0.encode_utf8(&mut bytes).len();
            bytes[n..n + suffix.len()].copy_from_slice(suffix.as_bytes());
            let text = std::str::from_utf8(&bytes[..n + suffix.len()]).unwrap();
            if run.shape(face, text).is_none() {
                let mut anchor = 0.;
                for c in text.chars() {
                    if let Some(id) = face.glyph_index(c) {
                        let adv = face.glyph_hor_advance(id).unwrap_or(0);
                        if adv != 0 {
                            anchor = run.advance
                        }
                        run.glyphs.push((id, anchor, 0.));
                        run.advance += adv as f32;
                    }
                }
            }
        }
        run
    }
}
#[test]
#[ignore = "requires HarfBuzz and DejaVu Sans"]
fn contextual_arabic() {
    let bytes = std::fs::read("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")
        .or_else(|_| std::fs::read("/usr/share/fonts/dejavu/DejaVuSans.ttf"))
        .unwrap();
    let f = Face::parse(&bytes, 0).unwrap();
    let mut cache = None;
    let run = Run::get(&mut cache, &f, ('س', 'a', false), "لام");
    assert_eq!(run.glyphs.len(), 3);
    assert_eq!(run.glyphs[0].0, f.glyph_index('م').unwrap());
    assert!(run.glyphs[1].1 > 0. && run.glyphs[2].1 > run.glyphs[1].1);
}
