//! One synchronized layer above the text. Let the compositor scale immutable
//! source pixels, without allocating a second destination-sized pixel array.
use super::*;
use crop::Mode;

#[derive(Default)]
pub(super) struct Plane {
    surface: Proxy,
    role: Proxy,
    viewport: Proxy,
    cached: Option<(Source, Buffer)>,
    shown: Option<Rect>,
    pub(super) mode: Mode,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Source {
    Border(u32),
    Cursor(u32, (u32, u32)),
    #[cfg(feature = "images")]
    Picture {
        start: usize,
        width: usize,
        height: usize,
        stride: usize,
    },
}

fn cursor_pixels(dst: &mut [u32], (w, h): (u32, u32), color: u32) {
    let stroke = color | 0xff000000;
    for (y, row) in dst.chunks_exact_mut(w as usize).enumerate() {
        if y == 0 || y + 1 == h as usize {
            row.fill(stroke);
        } else {
            row.fill(0);
            row[0] = stroke;
            row[w as usize - 1] = stroke;
        }
    }
}

fn cursor_rect(s: &Screen, phase: u16) -> Option<Rect> {
    // A solid plane cannot invert text, draw a moving cursor over ink,
    // or reproduce selection colors. Keep those effects in the rasterizer.
    if phase != 0
        || !s.cursor_visible()
        || s.offset() != 0
        || s.selection.is_some()
        || s.row(s.y)[s.x] != trout::Cell::default()
    {
        return None;
    }
    #[cfg(feature = "desktop")]
    if s.glide.is_some() || s.overlay != (0, 0) {
        return None;
    }
    let a = trout::appearance();
    let x = a.pad + s.x * a.width;
    let y = a.pad + s.y * a.pitch;
    let mut r = Rect {
        x,
        y,
        right: x + a.width,
        bottom: y + a.pitch,
    };
    match s.cursor() {
        CursorShape::Block => (),
        CursorShape::Beam => r.right = x + 2,
        CursorShape::Underline => r.y = r.bottom - 2,
        CursorShape::Outline => (),
    }
    Some(r)
}

#[cfg(feature = "images")]
fn picture(s: &Screen, size: (u32, u32)) -> Option<(trout::graphics::Layer<'_>, Rect)> {
    #[cfg(feature = "desktop")]
    if s.modal {
        return None;
    }
    if s.offset() != 0 {
        return None;
    }
    let mut layers = s.images.layers();
    let im = layers.next()?;
    // A clipped placement needs the software sampling origin.
    if layers.next().is_some() || im.y < 0 || im.visible_y != (0..im.height) {
        return None;
    }
    let a = trout::appearance();
    let x = im.x + a.pad;
    let y = im.y as usize + a.pad;
    let right = x + im.width;
    let bottom = y + im.height;
    if right > (size.0 as usize).min(a.pad + s.cols * a.width)
        || bottom > (size.1 as usize).min(a.pad + s.rows * a.pitch)
        || im.source_width > 4096
        || im.source_height > 4096
    {
        return None;
    }
    let pixels = im.source_width * im.source_height;
    if pixels > 256 * 1024 || im.width * im.height < 2 * pixels {
        return None;
    }
    #[cfg(feature = "history")]
    if crate::scrollbar::thumb(s, size).is_some() {
        return None;
    }
    let area = |(w, h): (u32, u32)| w as u64 * h as u64;
    // Reject uploads that would increase the total live buffer payload.
    let full = area(crop::extent_for(s, Mode::Composite));
    let text = area(crop::extent_for(s, Mode::Image));
    if full < text + pixels as u64 {
        return None;
    }
    Some((
        im,
        Rect {
            x,
            y,
            right,
            bottom,
        },
    ))
}

impl Plane {
    pub(super) fn new(
        compositor: Proxy,
        parent: Proxy,
        sub: Proxy,
        manager: Proxy,
        data: *const c_void,
    ) -> Result<Self> {
        let mut p = Self::default();
        unsafe {
            (p.surface, p.role) = crop::child_surface(compositor, parent, sub, data)?;
            p.viewport = create(
                manager,
                1,
                (&raw const wp_viewport_interface).cast(),
                1,
                &mut [NEW, Arg { obj: p.surface }],
                data,
            )?;
        }
        Ok(p)
    }
    pub(super) fn hide(&mut self) {
        if self.shown.take().is_some() {
            unsafe {
                send(
                    self.surface,
                    1,
                    &mut [Arg { obj: null_mut() }, Arg { i: 0 }, Arg { i: 0 }],
                );
                send(self.surface, 6, &mut []);
            }
        }
        #[cfg(feature = "images")]
        if self.mode == Mode::Image {
            self.cached = None;
        }
        self.mode = Mode::Composite;
    }

    pub(super) fn border(
        &mut self,
        rect: Rect,
        colour: u32,
        global: Proxy,
        data: *const c_void,
    ) -> Result<()> {
        if rect.width() == 0 || rect.height() == 0 {
            self.hide();
            return Ok(());
        }
        self.show(rect, Source::Border(colour), false, || {
            let mut buffer = Buffer::new(global, (1, 1), data, true)?;
            let [b, g, r, a] = colour.to_le_bytes();
            let premul = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
            buffer.write()[0] = u32::from_le_bytes([premul(b), premul(g), premul(r), a]);
            Ok(buffer)
        })
    }

    fn show(
        &mut self,
        rect: Rect,
        key: Source,
        changed: bool,
        make: impl FnOnce() -> Result<Buffer>,
    ) -> Result<()> {
        let fresh = changed || self.cached.as_ref().is_none_or(|(k, _)| *k != key);
        if fresh {
            let mut buffer = make()?;
            // Never mutate an attached source. Its shared storage survives
            // local unmapping until the compositor drops its last reference.
            buffer.busy = true;
            self.cached = Some((key, buffer));
        }
        if !fresh && self.shown == Some(rect) {
            return Ok(());
        }
        let obj = self.cached.as_ref().unwrap().1.proxy;
        unsafe {
            send(
                self.role,
                1,
                &mut [Arg { i: rect.x as i32 }, Arg { i: rect.y as i32 }],
            );
            send(
                self.viewport,
                2,
                &mut [
                    Arg {
                        i: rect.width() as i32,
                    },
                    Arg {
                        i: rect.height() as i32,
                    },
                ],
            );
            send(
                self.surface,
                1,
                &mut [Arg { obj }, Arg { i: 0 }, Arg { i: 0 }],
            );
            send(
                self.surface,
                2,
                &mut [
                    Arg { i: 0 },
                    Arg { i: 0 },
                    Arg {
                        i: rect.width() as i32,
                    },
                    Arg {
                        i: rect.height() as i32,
                    },
                ],
            );
            send(self.surface, 6, &mut []);
        }
        self.shown = Some(rect);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn update(
        &mut self,
        global: Proxy,
        data: *const c_void,
        s: &Screen,
        size: (u32, u32),
        off: bool,
        phase: u16,
        #[cfg(feature = "desktop")] ui: &crate::ui::Ui,
    ) {
        #[cfg(feature = "images")]
        if let Some((im, rect)) = picture(s, size) {
            let (width, height, stride) = (im.source_width, im.source_height, im.stride);
            // The address is only an identity token. Graphics::changed also
            // invalidates a replacement reusing the same allocator address.
            let key = Source::Picture {
                start: im.rgba.as_ptr() as usize,
                width,
                height,
                stride,
            };
            if self
                .show(rect, key, s.images.changed, || {
                    let mut b = Buffer::new(global, (width as u32, height as u32), data, true)?;
                    for (y, row) in b.write().chunks_exact_mut(width).enumerate() {
                        let start = y * stride * 4;
                        for (dst, src) in row
                            .iter_mut()
                            .zip(im.rgba[start..start + width * 4].chunks_exact(4))
                        {
                            *dst = images::over(0, src, true);
                        }
                    }
                    Ok(b)
                })
                .is_ok()
            {
                self.mode = Mode::Image;
                return;
            }
        }
        #[cfg(feature = "images")]
        if images::bounds(s).is_some() {
            self.hide();
            return;
        }
        if let Some(rect) = cursor_rect(s, phase)
            && rect.right <= size.0 as usize
            && rect.bottom <= size.1 as usize
        {
            #[cfg(feature = "desktop")]
            if ui.paint(s, s.x, s.y, trout::Cell::default()) != trout::Cell::default() {
                self.hide();
                return;
            }
            let color = trout::appearance().stroke.unwrap_or(trout::FG);
            if color != trout::BG {
                if off {
                    self.hide();
                    self.mode = Mode::Cursor;
                    return;
                }
                // An unfocused outline needs only one cell at native size.
                // Solid shapes all share a single scaled pixel.
                let dims = if s.cursor() == CursorShape::Outline {
                    (rect.width() as u32, rect.height() as u32)
                } else {
                    (1, 1)
                };
                if self
                    .show(rect, Source::Cursor(color, dims), false, || {
                        let mut b = Buffer::new(global, dims, data, true)?;
                        cursor_pixels(b.write(), dims, color);
                        Ok(b)
                    })
                    .is_ok()
                {
                    self.mode = Mode::Cursor;
                    return;
                }
            }
        }
        self.hide();
    }
}

impl Drop for Plane {
    fn drop(&mut self) {
        for obj in [self.viewport, self.role, self.surface] {
            if !obj.is_null() {
                unsafe { wl_proxy_destroy(obj) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn outline_keeps_the_inside_transparent() {
        let mut pixels = [1; 200];
        cursor_pixels(&mut pixels, (10, 20), trout::FG);
        assert_eq!(pixels.iter().filter(|&&x| x != 0).count(), 56);
        cursor_pixels(&mut pixels[..1], (1, 1), trout::FG);
        assert_eq!(pixels[0], trout::FG | 0xff000000);
    }
    #[test]
    fn blank_cursor_only() {
        let mut s = Screen::new(80, 24);
        let mut parser = trout::Parser::new();
        parser.advance(&mut s, b"\x1b[20;61H\x1b[6 q");
        assert_eq!(cursor_rect(&s, 0).unwrap().width(), 2);
        assert!(cursor_rect(&s, 1).is_none());
        assert!(crop::extent_for(&s, Mode::Cursor).1 < crop::extent_for(&s, Mode::Composite).1);
        parser.advance(&mut s, b"x\x08");
        assert!(cursor_rect(&s, 0).is_none());
        parser.advance(&mut s, b"\r\x1b[?25l");
        assert!(cursor_rect(&s, 0).is_none());
    }
    #[test]
    fn composite_row_reserve_is_bounded() {
        let mut s = Screen::new(80, 129);
        let a = trout::appearance();
        for n in 1..=s.rows {
            s.y = n - 1;
            let h = crop::extent_for(&s, Mode::Composite).1;
            let rows = (h as usize - a.pad) / a.pitch;
            assert!((n..=s.rows.min(n + 7)).contains(&rows));
            assert!(h <= crop::extent_for(&s, Mode::Classic).1);
        }
    }
    #[cfg(feature = "images")]
    #[test]
    fn promote_only_a_single_uncut_image_that_saves_memory() {
        let mut s = Screen::new(80, 24);
        let mut parser = trout::Parser::new();
        let size = (2000, 1200);
        parser.advance(
            &mut s,
            b"\x1b_Ga=T,i=1,C=1,f=24,s=1,v=1,c=40,r=12;/wAA\x1b\\",
        );
        assert!(picture(&s, size).is_some());
        assert!(picture(&s, (100, 100)).is_none());
        parser.advance(&mut s, b"\x1b[24;80H");
        assert!(picture(&s, size).is_none());
        parser.advance(
            &mut s,
            b"\x1b[H\x1b_Ga=T,i=2,C=1,f=24,s=1,v=1,c=30,r=10;AP8A\x1b\\",
        );
        assert!(picture(&s, size).is_none());
    }
}
