pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

type Outcome<T> = Result<T, &'static str>;
fn pixels(w: u32, h: u32, limit: usize) -> Outcome<usize> {
    if w == 0 || h == 0 || w as u64 * h as u64 > (limit / 4) as u64 {
        return Err("EINVAL:dimensions");
    }
    Ok(w as usize * h as usize)
}
#[repr(C)]
#[derive(Default)]
struct Png {
    opaque: *mut std::ffi::c_void,
    version: u32,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    size: u32,
    format: u32,
    flags: u32,
    entries: u32,
    error: u32,
    message: [u32; 16],
}
crate::optional::library!(LibPng, c"libpng16.so.16", {
    png_image_begin_read_from_memory: unsafe extern "C" fn(*mut Png, *const u8, usize) -> i32,
    png_image_finish_read: unsafe extern "C" fn(*mut Png,*const u8,*mut u8,i32,*mut u8)->i32,
    png_image_free: unsafe extern "C" fn(*mut Png),
});
impl Drop for Png {
    fn drop(&mut self) {
        if let Some(api) = LibPng::get() {
            unsafe { (api.png_image_free)(self) }
        }
    }
}
pub fn decode(data: &[u8], limit: usize) -> Result<Image, &'static str> {
    let api = LibPng::get().ok_or("libpng16 unavailable")?;
    let mut im = Png {
        version: 1,
        ..Default::default()
    };
    // libpng simplified API. Check dimensions before allocating the RGBA output.
    unsafe {
        if (api.png_image_begin_read_from_memory)(&mut im, data.as_ptr(), data.len()) == 0 {
            return Err("EINVAL:PNG header");
        }
        let mut rgba = vec![0; pixels(im.width, im.height, limit)? * 4];
        im.format = 3;
        if (api.png_image_finish_read)(
            &mut im,
            std::ptr::null(),
            rgba.as_mut_ptr(),
            0,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err("EINVAL:PNG");
        }
        Ok(Image {
            width: im.width,
            height: im.height,
            rgba,
        })
    }
}
