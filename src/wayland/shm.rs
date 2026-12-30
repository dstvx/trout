//! XRGB8888 main surfaces and ARGB8888 text overlays. Only the last submitted
//! buffer has valid incremental contents, and only after wl_buffer.release.
use super::*;
#[cfg(feature = "images")]
#[path = "images.rs"]
mod images;
#[cfg(feature = "damage-history")]
#[path = "repair.rs"]
mod repair;
#[cfg(feature = "blend-cache")]
#[path = "tables.rs"]
mod tables;
use crate::damage::{Plan, Rect, Tracker};
use crate::text::Text;
#[cfg(test)]
use crate::text::{H, W};
use std::os::fd::AsRawFd;
use trout::{CursorShape, Screen};

#[cfg(feature = "compact-shm")]
#[path = "crop.rs"]
pub(super) mod crop;
#[cfg(feature = "compact-shm")]
#[path = "plane.rs"]
mod plane;

pub(super) struct Buffer {
    pub(super) proxy: Proxy,
    pixels: *mut u32,
    size: (u32, u32),
    busy: bool,
    #[cfg(feature = "damage-history")]
    overlay: bool,
}
fn frame_bytes(w: u32, h: u32) -> io::Result<i32> {
    w.checked_mul(h)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n != 0 && n <= i32::MAX as u32)
        .map(|n| n as i32)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid SHM dimensions"))
}
#[test]
fn frame_accounting() {
    for (w, h) in [(0, 1), (1, 0), (u32::MAX, u32::MAX), (32768, 16384)] {
        assert!(frame_bytes(w, h).is_err());
    }
    assert_eq!(frame_bytes(536870911, 1).unwrap(), 2147483644);
}
// The compositor may map the pool writable. Seal its size before sharing it.
#[inline]
pub(super) fn pool_file(bytes: u64) -> io::Result<File> {
    unsafe {
        let fd = libc::memfd_create(
            c"trout".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        );
        checked(fd)?;
        let file = File::from_raw_fd(fd);
        file.set_len(bytes)?;
        checked(libc::fcntl(
            file.as_raw_fd(),
            libc::F_ADD_SEALS,
            libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL,
        ))?;
        Ok(file)
    }
}

impl Buffer {
    pub(super) fn new(
        global: Proxy,
        size: (u32, u32),
        data: *const c_void,
        overlay: bool,
    ) -> Result<Self> {
        let (w, h) = size;
        let bytes = frame_bytes(w, h)?;
        // The fd is private until the pool request. Prevent truncation of
        // the shared mapping, then let libwayland duplicate the descriptor.
        unsafe {
            let file = pool_file(bytes as u64)?;
            let fd = file.as_raw_fd();
            let pool = create(
                global,
                0,
                (&raw const wl_shm_pool_interface).cast(),
                1,
                &mut [NEW, Arg { i: fd }, Arg { i: bytes }],
                data,
            )?;
            let proxy = create(
                pool,
                0,
                (&raw const wl_buffer_interface).cast(),
                1,
                &mut [
                    NEW,
                    Arg { i: 0 },
                    Arg { u: w },
                    Arg { u: h },
                    Arg { u: w * 4 },
                    Arg {
                        u: u32::from(!overlay),
                    },
                ],
                data,
            );
            release(pool, 1, 1);
            let proxy = proxy?;
            let ptr = libc::mmap(
                null_mut(),
                bytes as usize,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if ptr == libc::MAP_FAILED {
                let err = io::Error::last_os_error();
                release(proxy, 0, 1);
                return Err(err.into());
            }
            Ok(Self {
                proxy,
                pixels: ptr.cast(),
                size,
                busy: false,
                #[cfg(feature = "damage-history")]
                overlay,
            })
        }
    }
    fn len(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize
    }
    fn write(&mut self) -> &mut [u32] {
        assert!(!self.busy);
        // Only the event loop can call this, and the compositor has
        // released the buffer or has never seen it attached.
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.len()) }
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            release(self.proxy, 0, 1);
            libc::munmap(self.pixels.cast(), self.len() * 4);
        }
    }
}

#[derive(Default)]
pub struct Renderer {
    pub(super) global: Proxy,
    #[cfg(feature = "compact-shm")]
    pub(super) crop: crop::Crop,
    pub cursor_off: bool,
    #[cfg(feature = "compact-shm")]
    on_child: bool,
    #[cfg(feature = "compact-shm")]
    outline: Option<Box<(Drawer, [plane::Plane; 3])>>,
    #[cfg(feature = "idle-buffers")]
    last_frame: Option<std::time::Instant>,
    current: Option<Buffer>,
    retired: Option<Buffer>,
    #[cfg(feature = "damage-history")]
    prior: Plan,
    #[cfg(feature = "damage-history")]
    spare: Option<Buffer>,
    data: Vec<u8>,
    tracker: Tracker,
    #[cfg(feature = "clip-rows")]
    clipped: Option<(usize, usize)>,
    #[cfg(feature = "images")]
    image_bounds: Option<Rect>,
    #[cfg(all(feature = "images", feature = "clip-rows"))]
    hidden: Vec<Rect>,
    #[cfg(all(feature = "images", feature = "clip-rows"))]
    hidden_origin: usize,
    patch: Option<Box<CursorPatch>>,
    #[cfg(feature = "desktop")]
    revision: u32,
    pub phase: u16,
}
// Cache one normal glyph beneath a translated cursor. Compare coverage
// and both colors, since an atlas address alone can be recycled.
#[derive(Default)]
struct CursorPatch {
    colors: (u32, u32),
    mask: Vec<u8>,
    pixels: Vec<u32>,
}
impl CursorPatch {
    fn restore(&mut self, fg: u32, bg: u32, mask: &[u8]) -> &[u32] {
        if self.colors != (fg, bg) || self.mask != mask {
            self.colors = (fg, bg);
            self.mask.clear();
            self.mask.extend_from_slice(mask);
            self.pixels.clear();
            self.pixels
                .extend(mask.iter().map(|&v| ink(fg, bg, v.into())));
        }
        &self.pixels
    }
}
impl Renderer {
    // A released buffer is only a repaint cache. A missing current buffer
    // forces a full paint on next use. Always leave attached storage alone.
    #[cfg(feature = "idle-buffers")]
    pub fn trim_idle(&mut self, focused: bool, timeout: &mut i32) {
        let Some(last) = self.last_frame else { return };
        let Some(b) = &self.current else { return };
        if b.busy || b.len() < 256 * 1024 {
            return;
        }
        let grace = if focused { 20_000 } else { 2_000 };
        let left = grace - last.elapsed().as_millis().min(grace as u128) as i32;
        if left == 0 {
            self.current = None;
            self.last_frame = None;
        } else if *timeout < 0 || left < *timeout {
            *timeout = left;
        }
    }

    #[cfg(feature = "compact-shm")]
    pub(super) fn edges(&mut self, data: *const c_void, width: u32, visible: u32) -> Result<()> {
        #[cfg(feature = "compact-shm")]
        if let Some((style, edges)) = self.outline.as_deref_mut() {
            // Synchronized with the parent's viewport. Only the bottom edge
            // owns the corners, so translucent strokes never blend twice.
            let w = width as usize;
            let h = visible as usize;
            let b = (style.border as usize).min(w / 2).min(h);
            let rects = [
                Rect {
                    x: 0,
                    y: 0,
                    right: b,
                    bottom: h - b,
                },
                Rect {
                    x: w - b,
                    y: 0,
                    right: w,
                    bottom: h - b,
                },
                Rect {
                    x: 0,
                    y: h - b,
                    right: w,
                    bottom: h,
                },
            ];
            for (edge, rect) in edges.iter_mut().zip(rects) {
                edge.border(rect, style.colour, self.global, data)?;
            }
        }
        Ok(())
    }

    #[cfg(feature = "compact-shm")]
    pub(super) fn frozen(&self) -> Option<(Proxy, (u32, u32), bool)> {
        self.current
            .as_ref()
            .map(|b| (b.proxy, b.size, self.on_child))
    }

    #[cfg(feature = "compact-shm")]
    pub(super) fn init_outline(
        &mut self,
        drawer: Drawer,
        compositor: Proxy,
        parent: Proxy,
        data: *const c_void,
    ) -> Result<()> {
        let make = || plane::Plane::new(compositor, parent, self.crop.sub, self.crop.manager, data);
        self.outline = Some(Box::new((drawer, [make()?, make()?, make()?])));
        Ok(())
    }

    pub(crate) fn render(
        &mut self,
        (width, height): (u32, u32),
        s: &mut Screen,
        text: &mut Text,
        dst: &mut [u32],
        fresh: bool,
    ) -> Plan {
        let bytes = 12 * s.cols * s.rows + crate::text::atlas_bytes(s);
        if self.data.len() != bytes {
            self.data = vec![0; bytes];
            text.invalidate();
            s.dirty.fill(true);
        }
        let origin = s.view_origin();
        let off = self.cursor_off;
        #[cfg(feature = "compact-shm")]
        let off = off || self.crop.separate_cursor();
        let cursor = (s.cursor_visible() && !off && s.offset() == 0).then_some(s.y * s.cols + s.x);
        #[cfg(feature = "desktop")]
        let motion = cursor.and(s.glide);
        #[cfg(not(feature = "desktop"))]
        let motion: Option<(usize, usize)> = None;
        #[cfg(feature = "scrollbar-plane")]
        {
            self.tracker.detached = self.crop.detached
        }
        let mut plan = self.tracker.changes(s, off, self.phase, (width, height));
        let a = trout::appearance();
        let shift = self.tracker.shift;
        #[cfg(feature = "clip-rows")]
        let visible = (height as usize).saturating_sub(a.pad) / a.pitch;
        #[cfg(feature = "clip-rows")]
        {
            let current = (visible < s.rows).then_some((visible, origin));
            if self.clipped != current {
                s.dirty.fill(true)
            }
            self.clipped = current;
        }
        let can_move = a.pad + s.rows * a.pitch <= height as usize
            && a.pad + s.cols * a.width <= width as usize;
        #[cfg(feature = "wallpaper")]
        let can_move =
            can_move && text.ui.settings.image.is_none() && text.ui.settings.watermark.is_none();
        #[cfg(feature = "images")]
        let can_move =
            can_move && self.image_bounds.is_none() && s.images.layers().next().is_none();
        let full =
            fresh || plan.rects() == [Rect::surface((width, height))] || (shift != 0 && !can_move);
        if motion.is_none() {
            self.patch = None
        }
        #[cfg(all(feature = "images", feature = "clip-rows"))]
        let hidden = {
            let mut cells = [Rect::default(); 8];
            let mut n = 0;
            #[cfg(feature = "compact-shm")]
            let separate = self.crop.separate_image();
            #[cfg(not(feature = "compact-shm"))]
            let separate = false;
            if !separate && images::bounds(s).is_some() {
                for r in images::opaque(s) {
                    let c = Rect {
                        x: r.x.saturating_sub(a.pad).div_ceil(a.width),
                        right: r.right.saturating_sub(a.pad) / a.width,
                        y: r.y.saturating_sub(a.pad).div_ceil(a.pitch),
                        bottom: r.bottom.saturating_sub(a.pad) / a.pitch,
                    };
                    if c.x < c.right && c.y < c.bottom {
                        cells[n] = c;
                        n += 1
                    }
                }
            }
            if self.hidden != cells[..n] || (n != 0 && (shift != 0 || self.hidden_origin != origin))
            {
                self.hidden_origin = origin;
                self.hidden.clear();
                self.hidden.extend_from_slice(&cells[..n]);
                s.dirty.fill(true)
            }
            &self.hidden[..]
        };
        #[cfg(not(all(feature = "images", feature = "clip-rows")))]
        let hidden = &[];
        let rebuilt = text.update_spans(
            s,
            &mut self.data,
            !full,
            #[cfg(feature = "clip-rows")]
            visible,
            hidden,
            |y, l, r| {
                let bottom = a.pad + (y + 1) * a.pitch;
                let right = (a.pad + r * a.width).min(width as usize);
                let x = a.pad + l * a.width;
                if bottom <= height as usize && x < right {
                    plan.add(Rect {
                        x,
                        y: bottom - a.pitch,
                        right,
                        bottom,
                    });
                }
            },
        );
        let blit = shift != 0 && !full && !rebuilt;
        if blit {
            let stride = width as usize;
            for y in a.pad..a.pad + s.rows * a.pitch - shift {
                let at = y * stride + a.pad;
                let from = at + shift * stride;
                dst.copy_within(from..from + s.cols * a.width, at);
            }
        }
        if rebuilt || full {
            plan = Plan::one(Rect::surface((width, height)));
        }
        #[cfg(feature = "images")]
        {
            #[cfg(not(feature = "compact-shm"))]
            let separate = false;
            #[cfg(feature = "compact-shm")]
            let separate = self.crop.separate_image();
            images::damage(
                s,
                &mut self.image_bounds,
                &mut plan,
                (width, height),
                separate,
            );
        }
        #[cfg(feature = "images")]
        let mut witnesses = [Rect {
            x: 0,
            y: 0,
            right: 0,
            bottom: 0,
        }; 8];
        #[cfg(feature = "images")]
        let cover = if self.image_bounds.is_some() {
            let mut n = 0;
            for r in images::opaque(s) {
                witnesses[n] = r;
                n += 1
            }
            &witnesses[..n]
        } else {
            &[]
        };
        #[cfg(not(feature = "images"))]
        let cover: &[Rect] = &[];
        // Every fresh cell is painted below. Only margins need clearing.
        let cols = s
            .cols
            .min((width as usize - trout::appearance().pad) / trout::appearance().width);
        let rows = s
            .rows
            .min((height as usize - trout::appearance().pad) / trout::appearance().pitch);
        if fresh || plan.rects() == [Rect::surface((width, height))] {
            let pitch = width as usize;
            let bottom = (trout::appearance().pad + trout::appearance().pitch * rows) * pitch;
            dst[..trout::appearance().pad * pitch].fill(trout::BG);
            dst[bottom..].fill(trout::BG);
            for line in dst[trout::appearance().pad * pitch..bottom].chunks_exact_mut(pitch) {
                line[..trout::appearance().pad].fill(trout::BG);
                line[trout::appearance().pad + cols * trout::appearance().width..].fill(trout::BG);
            }
        }
        for &rect in plan.rects() {
            let x0 = rect.x.saturating_sub(trout::appearance().pad) / trout::appearance().width;
            let x1 = (rect.right - trout::appearance().pad)
                .div_ceil(trout::appearance().width)
                .min(cols);
            let y0 = rect.y.saturating_sub(trout::appearance().pad) / trout::appearance().pitch;
            let y1 = (rect.bottom - trout::appearance().pad)
                .div_ceil(trout::appearance().pitch)
                .min(rows);
            for y in y0..y1 {
                let p = (origin + y) % s.rows;
                let top = trout::appearance().pad + y * trout::appearance().pitch;
                #[cfg(feature = "row-replay")]
                if y > y0
                    && cover.is_empty()
                    && motion.is_none()
                    && !cursor.is_some_and(|v| matches!(v/s.cols,q if q==y||q+1==y))
                    && top >= rect.y + a.pitch
                    && top + a.pitch <= rect.bottom
                {
                    // The display list is the retained 12-byte cell stream.
                    let row = |i: usize| &self.data[(i * s.cols + x0) * 12..(i * s.cols + x1) * 12];
                    if row(p) == row((p + s.rows - 1) % s.rows) {
                        let l = rect.x.max(a.pad + x0 * a.width);
                        let r = rect.right.min(a.pad + x1 * a.width);
                        if l < r {
                            let stride = width as usize;
                            for iy in top..top + a.pitch {
                                let src = (iy - a.pitch) * stride;
                                dst.copy_within(src + l..src + r, iy * stride + l);
                            }
                            continue;
                        }
                    }
                }
                let mut next = x0;
                while next < x1 {
                    let x = next;
                    next += 1;
                    let left = trout::appearance().pad + x * trout::appearance().width;
                    let a = trout::appearance();
                    if let Some(r) = cover.iter().find(|r| {
                        r.x <= left
                            && left + a.width <= r.right
                            && r.y <= top
                            && top + a.pitch <= r.bottom
                    }) {
                        next = ((r.right - a.pad) / a.width).min(x1);
                        continue;
                    }
                    // Fuse uniform blank tiles into contiguous scanline fills.
                    #[cfg(all(feature = "glyph-prefetch", target_arch = "x86_64"))]
                    if x1 - x > 4 {
                        // Skip blanks, out-of-range masks and the end of each span.
                        let j = 12 * (p * s.cols + x + 4);
                        let addr = (u32::from_ne_bytes(self.data[j..j + 4].try_into().unwrap())
                            & 0x1fff_ffff) as usize
                            * 4;
                        if addr != 0
                            && let Some(byte) = self.data.get(addr)
                        {
                            use std::arch::x86_64::*;
                            unsafe {
                                _mm_prefetch::<_MM_HINT_T0>(std::ptr::from_ref(byte).cast());
                            }
                        }
                    }
                    let at = 12 * (p * s.cols + x);
                    if motion.is_none()
                        && cursor != Some(y * s.cols + x)
                        && self.data[at..at + 4] == [0; 4]
                    {
                        let bg = &self.data[at + 8..at + 12];
                        while next < x1 && cursor != Some(y * s.cols + next) {
                            let j = 12 * (p * s.cols + next);
                            if self.data[j..j + 4] != [0; 4] || &self.data[j + 8..j + 12] != bg {
                                break;
                            }
                            next += 1
                        }
                        let color = u32::from_ne_bytes(bg.try_into().unwrap());
                        let l = rect.x.max(left);
                        let r = rect.right.min(a.pad + next * a.width);
                        for iy in top.max(rect.y)..(top + a.pitch).min(rect.bottom) {
                            let start = iy * width as usize;
                            dst[start + l..start + r].fill(color);
                        }
                        continue;
                    }
                    let offset = motion
                        .filter(|&(cx, cy)| {
                            cx.abs_diff(x * a.width) < a.width && cy.abs_diff(y * a.pitch) < a.pitch
                        })
                        .map(|(cx, cy)| {
                            (
                                (x * a.width).wrapping_sub(cx),
                                (y * a.pitch).wrapping_sub(cy),
                            )
                        });
                    let shape = (offset.is_some()
                        || motion.is_none() && cursor == Some(y * s.cols + x))
                    .then_some(s.cursor());
                    let clip = Rect {
                        x: rect.x.saturating_sub(left),
                        y: rect.y.saturating_sub(top),
                        right: (rect.right - left).min(trout::appearance().width),
                        bottom: (rect.bottom - top).min(trout::appearance().pitch),
                    };
                    let glyph = u32::from_ne_bytes(self.data[at..at + 4].try_into().unwrap());
                    let restored = if offset.is_some()
                        && glyph != 0
                        && glyph >> 29 == 0
                        && a.width * a.height <= 512
                    {
                        let m = glyph as usize * 4;
                        let fg = u32::from_ne_bytes(self.data[at + 4..at + 8].try_into().unwrap());
                        let bg = u32::from_ne_bytes(self.data[at + 8..at + 12].try_into().unwrap());
                        Some(self.patch.get_or_insert_with(Default::default).restore(
                            fg,
                            bg,
                            &self.data[m..m + 2 * a.width * a.height],
                        ))
                    } else {
                        None
                    };
                    paint(
                        restored,
                        #[cfg(feature = "ink-bounds")]
                        Some((&text.ink, 12 * s.cols * s.rows)),
                        dst,
                        width as usize,
                        top * width as usize + left,
                        &self.data,
                        12 * (p * s.cols + x),
                        shape,
                        clip,
                        self.phase,
                        offset,
                    );

                    // Identical records reference the same immutable atlas pixels.
                    // Seed a complete tile and double the filled span per copy.
                    if motion.is_none() && shape.is_none() && left >= rect.x && next < x1 {
                        while next < x1 && cursor != Some(y * s.cols + next) {
                            let j = 12 * (p * s.cols + next);
                            if self.data[j..j + 12] != self.data[at..at + 12] {
                                break;
                            }
                            next += 1;
                        }
                        if next > x + 1 {
                            let total = rect.right.min(a.pad + next * a.width) - left;
                            for iy in top.max(rect.y)..(top + a.pitch).min(rect.bottom) {
                                let start = iy * width as usize + left;
                                let mut n = a.width;
                                while n < total {
                                    let k = n.min(total - n);
                                    dst.copy_within(start..start + k, start + n);
                                    n += k;
                                }
                            }
                        }
                    }
                }
            }
        }
        // Postprocessing is idempotent only for raw pixels. Restrict
        // postprocessing to repairs and publish the moved area separately.
        self.tracker.shift = if blit { shift } else { 0 };
        plan
    }
    pub(super) fn blocked(&self) -> bool {
        self.retired.is_some() && self.current.as_ref().is_some_and(|b| b.busy)
    }
    pub(super) fn released(&mut self, obj: Proxy) -> bool {
        if self.retired.as_ref().is_some_and(|b| b.proxy == obj) {
            #[cfg(not(feature = "damage-history"))]
            {
                self.retired = None;
            }
            #[cfg(feature = "damage-history")]
            {
                let mut retired = self.retired.take().unwrap();
                retired.busy = false;
                if self.current.as_ref().is_some_and(|b| {
                    b.busy && b.size == retired.size && b.overlay == retired.overlay
                }) {
                    self.spare = Some(retired);
                }
            }
        } else if let Some(b) = &mut self.current
            && b.proxy == obj
        {
            b.busy = false;
            #[cfg(feature = "damage-history")]
            {
                self.spare = None;
            }
        } else {
            return false;
        }
        true
    }
}

impl Connection {
    pub fn present(&self, win: &mut Window, s: &mut Screen, text: &mut Text) -> Result<()> {
        let data = std::ptr::from_ref(&*self.client).cast();
        let r = &mut win.shm;
        // Cropping must see this frame's viewport and virtual image runs.
        #[cfg(feature = "images")]
        s.prepare_images();
        #[cfg(feature = "compact-shm")]
        let visible = win.reveal.as_mut().map_or(win.pending.1, |opening| {
            opening.apply(r.crop.viewport, win.size, win.pending)
        });
        #[cfg(feature = "compact-shm")]
        let (surface, size) = if visible < win.pending.1 {
            // A single clipped parent keeps every layer inside the moving edge.
            (self.surface, win.size)
        } else {
            win.reveal = None;
            r.crop.prepare(
                self.surface,
                r.global,
                data,
                win.size,
                s,
                r.cursor_off,
                r.phase,
                #[cfg(feature = "fractional-scale")]
                win.scale.logical,
                #[cfg(feature = "desktop")]
                &text.ui,
            )?
        };
        #[cfg(not(feature = "compact-shm"))]
        let (surface, size) = (self.surface, win.size);
        #[cfg(feature = "compact-shm")]
        r.edges(data, win.pending.0, visible)?;
        #[cfg(feature = "damage-history")]
        if let Some(mut spare) = r.spare.take()
            && let Some(current) = r.current.as_ref()
            && current.busy
            && current.size == size
            && spare.size == size
            && spare.overlay == (cfg!(feature = "desktop") || surface != self.surface)
            && current.overlay == spare.overlay
        {
            // The busy mapping is immutable. The compositor only reads
            // it and cleanup cannot run during this synchronous copy.
            let src = unsafe { std::slice::from_raw_parts(current.pixels, current.len()) };
            repair::copy(spare.write(), src, size.0 as usize, &r.prior);
            debug_assert!(r.retired.is_none());
            r.retired = r.current.replace(spare);
            r.prior = Plan::default();
        }
        let fresh = r.current.as_ref().is_none_or(|b| b.busy || b.size != size);
        // A child buffer contains transparent paper. The parent must repaint
        // the entire extent even when switching surfaces at equal dimensions.
        #[cfg(feature = "compact-shm")]
        let fresh = (std::mem::replace(&mut r.on_child, surface != self.surface)
            != (surface != self.surface))
            || fresh;
        if fresh {
            if let Some(old) = r.current.take()
                && old.busy
            {
                debug_assert!(r.retired.is_none());
                r.retired = Some(old);
                #[cfg(feature = "damage-history")]
                {
                    r.prior = Plan::default();
                }
            }
            r.current = Some(Buffer::new(
                r.global,
                size,
                data,
                cfg!(feature = "desktop") || surface != self.surface,
            )?);
        }
        let mut b = r.current.take().unwrap();
        #[cfg(feature = "desktop")]
        let fresh =
            (std::mem::replace(&mut r.revision, text.ui.revision) != text.ui.revision) || fresh;
        let plan = r.render(size, s, text, b.write(), fresh);
        #[cfg(feature = "compact-shm")]
        if surface != self.surface {
            crop::overlay(b.write(), size, &plan);
        }
        #[cfg(feature = "desktop")]
        if surface == self.surface {
            let pixels = b.write();
            for r in plan.rects() {
                for y in r.y..r.bottom {
                    let start = y * size.0 as usize;
                    for x in r.x..r.right {
                        let p = &mut pixels[start + x];
                        *p = if *p == trout::BG {
                            text.ui.settings.pixel(x as u32, y as u32, size)
                        } else {
                            *p | 0xff000000
                        };
                    }
                }
            }
        }
        #[cfg(feature = "images")]
        if r.image_bounds.is_some() {
            images::composite(
                s,
                b.write(),
                size.0 as usize,
                &plan,
                surface != self.surface || cfg!(feature = "desktop"),
            );
        }
        #[cfg(feature = "history")]
        if let Some((thumb, shade)) = r.tracker.thumb
            && plan.rects() == [Rect::surface(size)]
        {
            let stride = size.0 as usize;
            let color = 0xff000000 | (u32::from(shade) * 0x010101);
            let pixels = b.write();
            for y in thumb.y..thumb.bottom {
                pixels[y * stride + thumb.x..y * stride + thumb.right].fill(color);
            }
        }
        #[cfg(feature = "idle-buffers")]
        {
            r.last_frame = Some(std::time::Instant::now());
        }
        let mut plan = plan;
        if r.tracker.shift != 0 {
            let a = trout::appearance();
            plan.add(Rect {
                x: a.pad,
                y: a.pad,
                right: a.pad + s.cols * a.width,
                bottom: a.pad + s.rows * a.pitch,
            });
        }
        #[cfg(feature = "damage-history")]
        if r.retired.is_some() {
            // The newer buffer can be released first and reused again.
            // Retain all intervening damage until the older one returns.
            for &rect in plan.rects() {
                r.prior.add(rect)
            }
        }
        r.current = Some(b);
        let proxy = r.current.as_ref().unwrap().proxy;
        self.request_frame(win)?;
        // A synchronized plane can move without touching the text buffer.
        // A parent commit latches every pending child change together.
        #[cfg(feature = "compact-shm")]
        if surface != self.surface && plan.rects().is_empty() && win.shm.crop.has_plane() {
            unsafe {
                send(self.surface, 6, &mut []);
            }
            #[cfg(feature = "metrics")]
            {
                text.metrics.frames += 1;
            }
            return Ok(());
        }
        win.shm.current.as_mut().unwrap().busy = true;
        unsafe {
            send(
                surface,
                1,
                &mut [Arg { obj: proxy }, Arg { i: 0 }, Arg { i: 0 }],
            );
            for &r in plan.rects() {
                send(
                    surface,
                    if wl_proxy_get_version(surface) >= 4 {
                        9
                    } else {
                        2
                    },
                    &mut [
                        Arg { u: r.x as u32 },
                        Arg { u: r.y as u32 },
                        Arg {
                            u: r.width() as u32,
                        },
                        Arg {
                            u: r.height() as u32,
                        },
                    ],
                );
            }
            send(surface, 6, &mut []);
            if surface != self.surface {
                send(self.surface, 6, &mut []);
            }
        }
        #[cfg(feature = "metrics")]
        {
            text.metrics.frames += 1;
        }
        Ok(())
    }
}

#[cfg(feature = "gradient-cursor")]
fn gradient(phase: u16, x: usize, y: usize) -> u32 {
    let t = (usize::from(phase) - 1 + 7 * x + 4 * y) & 255;
    blend(0xc283ff, 0x39eedc, (2 * t.min(255 - t)) as u32)
}

#[allow(clippy::too_many_arguments)]
fn paint(
    restored: Option<&[u32]>,
    #[cfg(feature = "ink-bounds")] bounds: Option<(&[[u8; 3]], usize)>,
    dst: &mut [u32],
    pitch: usize,
    start: usize,
    data: &[u8],
    at: usize,
    shape: Option<CursorShape>,
    clip: Rect,
    _phase: u16,
    offset: Option<(usize, usize)>,
) {
    let word = |i: usize| u32::from_ne_bytes(data[i..i + 4].try_into().unwrap());
    let glyph = word(at);
    let (mut fg, mut bg) = (word(at + 4), word(at + 8));
    let stroke = trout::appearance()
        .stroke
        .unwrap_or(if fg == bg { fg ^ 0xffffff } else { fg });
    if offset.is_none() && shape == Some(CursorShape::Block) {
        fg = bg;
        bg = stroke;
    }
    let mask =
        ((glyph & 0x1fff_ffff) as usize) * 4 + ((glyph >> 31) as usize) * trout::appearance().width;
    let height = trout::appearance().pitch;
    let tiled = glyph & (1 << 29) != 0;
    let packed = cfg!(feature = "symbols") && tiled;
    let ink_height = trout::appearance().height;
    let rows = if packed {
        height.min(2 * ink_height)
    } else {
        ink_height
    };
    let stride = if packed {
        trout::appearance().width
    } else {
        2 * trout::appearance().width
    };
    // Cairo stores premultiplied ARGB in native byte order. Color tiles
    // have the same two-cell stride as monochrome masks, in pixels.
    #[cfg(feature = "color-emoji")]
    let color = glyph & (1 << 30) != 0;
    #[cfg(feature = "ink-bounds")]
    let summaries = bounds.and_then(|(table, base)| {
        if glyph == 0 || glyph & 0x6000_0000 != 0 || shape.is_some() || offset.is_some() {
            return None;
        }
        let slot =
            (((glyph & 0x1fff_ffff) as usize) * 4).checked_sub(base)? / crate::text::stride();
        let i = (2 * slot + (glyph >> 31) as usize) * rows;
        table.get(i..i + rows)
    });
    let sample = |x: usize, iy: usize, fg: u32, bg: u32| {
        #[cfg(feature = "color-emoji")]
        if color {
            let index = (glyph & 0x3fff_ffff) as usize
                + (glyph >> 31) as usize * trout::appearance().width
                + stride * iy
                + x;
            let pixel = word(index * 4);
            let inv = 255 - (pixel >> 24);
            let channel = |shift: u32| (((bg >> shift & 255) * inv + 127) / 255) << shift;
            return (pixel & 0xffffff) + (channel(16) | channel(8) | channel(0));
        }
        ink(fg, bg, data[mask + stride * iy + x] as u32)
    };
    for y in clip.y..clip.bottom {
        let pos = start + y * pitch;
        let line = &mut dst[pos..pos + trout::appearance().width];
        let iy = if tiled {
            if rows == height { y } else { y * rows / height }
        } else {
            y.wrapping_sub((height - trout::appearance().height) / 2)
        };
        if let Some((dx, dy)) = offset {
            // Glyph coverage stays fixed. Only the cursor footprint moves.
            let cy = y.wrapping_add(dy);
            let w = trout::appearance().width;
            for (x, pixel) in line.iter_mut().enumerate().take(clip.right).skip(clip.x) {
                let cx = x.wrapping_add(dx);
                let inside = cx < w && cy < height;
                #[cfg(feature = "gradient-cursor")]
                let stroke = if inside && _phase != 0 {
                    gradient(_phase, cx, cy)
                } else {
                    stroke
                };
                if inside
                    && match shape {
                        Some(CursorShape::Beam) => cx < 2,
                        Some(CursorShape::Underline) => cy >= height - 2,
                        Some(CursorShape::Outline) => {
                            cx == 0 || cy == 0 || cx + 1 == w || cy + 1 == height
                        }
                        _ => false,
                    }
                {
                    *pixel = stroke;
                    continue;
                }
                let (ink_color, paper) = if inside && shape == Some(CursorShape::Block) {
                    (bg, stroke)
                } else {
                    (fg, bg)
                };
                *pixel = if glyph == 0 || iy >= rows {
                    paper
                } else if let Some(pixels) = restored
                    && (!inside || shape != Some(CursorShape::Block))
                {
                    pixels[iy * stride + x]
                } else {
                    sample(x, iy, ink_color, paper)
                };
            }
            continue;
        }
        let outline = shape == Some(CursorShape::Outline);
        let underline = shape == Some(CursorShape::Underline) && y >= height - 2
            || outline && (y == 0 || y + 1 == height);
        #[cfg(feature = "gradient-cursor")]
        if _phase != 0 && shape.is_some() {
            for (x, pixel) in line.iter_mut().enumerate().take(clip.right).skip(clip.x) {
                let color = gradient(_phase, x, y);
                *pixel = if underline
                    || (outline && (x == 0 || x + 1 == trout::appearance().width))
                    || (shape == Some(CursorShape::Beam) && x < 2)
                {
                    color
                } else {
                    let base = if shape == Some(CursorShape::Block) {
                        color
                    } else {
                        bg
                    };
                    if glyph == 0 || iy >= rows {
                        base
                    } else {
                        sample(x, iy, fg, base)
                    }
                };
            }
            continue;
        }
        #[cfg(feature = "ink-bounds")]
        if let Some([l, r, flags]) = summaries.and_then(|v| v.get(iy)).copied() {
            if flags & 2 != 0 && y > clip.y {
                dst.copy_within(pos - pitch + clip.x..pos - pitch + clip.right, pos + clip.x);
                continue;
            }
            let lo = (l as usize).clamp(clip.x, clip.right);
            let hi = (r as usize).clamp(clip.x, clip.right);
            line[clip.x..lo].fill(bg);
            line[hi..clip.right].fill(bg);
            if lo < hi {
                let at = mask + stride * iy;
                let src = &data[at + lo..at + hi];
                if flags & 1 != 0 {
                    for (p, &v) in line[lo..hi].iter_mut().zip(src) {
                        *p = if v == 0 { bg } else { fg }
                    }
                } else {
                    alpha_span(&mut line[lo..hi], fg, bg, src)
                }
            }
            continue;
        }
        let span = &mut line[clip.x..clip.right];
        if underline {
            span.fill(stroke);
        } else if glyph == 0 || iy >= rows {
            span.fill(bg);
        } else {
            #[cfg(feature = "color-emoji")]
            if color {
                for (x, pixel) in (clip.x..clip.right).zip(span.iter_mut()) {
                    *pixel = sample(x, iy, fg, bg);
                }
            } else {
                alpha_span(
                    span,
                    fg,
                    bg,
                    &data[mask + stride * iy + clip.x..mask + stride * iy + clip.right],
                );
            }
            #[cfg(not(feature = "color-emoji"))]
            alpha_span(
                span,
                fg,
                bg,
                &data[mask + stride * iy + clip.x..mask + stride * iy + clip.right],
            );
        }
        if outline {
            if clip.x == 0 {
                line[0] = stroke
            }
            if clip.right == trout::appearance().width {
                line[trout::appearance().width - 1] = stroke
            }
        }
        if shape == Some(CursorShape::Beam) && clip.x < 2 {
            line[clip.x..2.min(clip.right)].fill(stroke);
        }
    }
}
// The default grayscale palette has only 256 possible coverage values.
// Generate its gamma-2 transfer at compile time with integer half-step
// thresholds. Custom colors still use the general blend below.
const DEFAULT_INK: [u8; 256] = {
    let f = trout::FG & 255;
    let b = trout::BG & 255;
    assert!(trout::FG == f * 0x010101 && trout::BG == b * 0x010101 && f >= b);
    let mut table = [0; 256];
    let mut a = 0;
    let mut k = b;
    while a < 256 {
        let energy = f * f * a + b * b * (255 - a);
        while 255 * (2 * k + 1) * (2 * k + 1) <= 4 * energy {
            k += 1;
        }
        table[a as usize] = k as u8;
        a += 1;
    }
    table
};
fn alpha_span(span: &mut [u32], fg: u32, bg: u32, mask: &[u8]) {
    if (fg, bg) == (trout::FG, trout::BG) {
        for (pixel, &alpha) in span.iter_mut().zip(mask) {
            *pixel = u32::from(DEFAULT_INK[alpha as usize]) * 0x010101;
        }
        return;
    }
    #[cfg(feature = "blend-cache")]
    if tables::apply(span, fg, bg, mask) {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    let (span, mask) = if (fg | bg) >> 24 == 0 && span.len() == mask.len() {
        let (groups, rest) = span.as_chunks_mut::<4>();
        let (samples, tail) = mask.as_chunks::<4>();
        for (out, input) in groups.iter_mut().zip(samples) {
            if *input == [0; 4] {
                *out = [bg; 4]
            } else if *input == [255; 4] {
                *out = [fg; 4]
            } else {
                four(fg, bg, input, out)
            }
        }
        (rest, tail)
    } else {
        (span, mask)
    };
    for (pixel, &alpha) in span.iter_mut().zip(mask) {
        *pixel = ink(fg, bg, alpha as u32);
    }
}
// Gamma 2 transfer for glyphs only. The numerator fits exactly in f32.
fn encode(n: u32) -> u32 {
    ((n as f32 / 255.).sqrt() + 0.5) as u32
}
fn ink(fg: u32, bg: u32, a: u32) -> u32 {
    if a == 0 {
        return bg;
    }
    if a == 255 {
        return fg;
    }
    let channel = |shift: u32| {
        let f = fg >> shift & 255;
        let b = bg >> shift & 255;
        let n = f * f * a + b * b * (255 - a);
        encode(n) << shift
    };
    channel(16) | channel(8) | channel(0)
}
#[cfg(any(feature = "gradient-cursor", test))]
fn blend(fg: u32, bg: u32, a: u32) -> u32 {
    let channel = |shift: u32| {
        (((fg >> shift & 255) * a + (bg >> shift & 255) * (255 - a) + 127) / 255) << shift
    };
    channel(16) | channel(8) | channel(0)
}

#[test]
fn half_masks_and_cursor_shapes() {
    let mut data = vec![0u8; 12 + 2 * W * H];
    data[4..8].copy_from_slice(&0xabcdefu32.to_ne_bytes());
    let mut pixels = [0; W * H];
    for (shape, n) in [
        (CursorShape::Block, 200),
        (CursorShape::Beam, 40),
        (CursorShape::Underline, 20),
        (CursorShape::Outline, 56),
    ] {
        paint(
            None,
            #[cfg(feature = "ink-bounds")]
            None,
            &mut pixels,
            W,
            0,
            &data,
            0,
            Some(shape),
            Rect::surface((10, 20)),
            0,
            None,
        );
        assert_eq!(pixels.iter().filter(|&&c| c == 0xabcdef).count(), n);
    }
    for line in data[12..].chunks_mut(W * 2) {
        line[W..].fill(255);
    }
    for (word, value) in [(3u32, 0), (3 | 1 << 31, 0xabcdef)] {
        data[..4].copy_from_slice(&word.to_ne_bytes());
        paint(
            None,
            #[cfg(feature = "ink-bounds")]
            None,
            &mut pixels,
            W,
            0,
            &data,
            0,
            None,
            Rect::surface((10, 20)),
            0,
            None,
        );
        assert!(pixels.iter().all(|&v| v == value));
    }
    assert_eq!(blend(0xffffff, 0, 128), 0x808080);
}

#[test]
#[ignore = "requires a monospace font"]
fn incremental_pixels_match_repaint() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(20, 5);
    let mut parser = trout::Parser::new();
    let mut renderer = Renderer::default();
    let mut pixels = vec![0; 208 * 108];
    let mut rebuilt = pixels.clone();
    for i in 0..100 {
        match i % 10 {
            0 => parser.advance(&mut s, b"\x1b[?25habc\x1b[31mXYZ\x1b[m"),
            1 => parser.advance(&mut s, b"\x1b[2;4H\x1b[6 q"),
            2 => renderer.cursor_off = true,
            3 => {
                renderer.cursor_off = false;
                parser.advance(&mut s, b"\x1b[4 q")
            }
            4 => s.select(Some((4, 32))),
            5 => parser.advance(&mut s, b"\x1b[5;1Hline\r\nmore\r\n"),
            6 => s.browse(1),
            7 => s.browse(-1),
            8 => parser.advance(&mut s, b"\x1b[?1049h\x1b[?25l!"),
            _ => {
                parser.advance(&mut s, b"\x1b[?1049l");
                // Visibility survives the switch until the shell shows its cursor.
                assert!(!s.visible);
            }
        }
        let plan = renderer.render((208, 108), &mut s, &mut text, &mut pixels, i == 0);
        if i % 10 == 2 {
            assert_eq!(
                plan.rects(),
                &[Rect {
                    x: 34,
                    y: 24,
                    right: 36,
                    bottom: 44
                }]
            );
        }
        s.dirty.fill(true);
        renderer.render((208, 108), &mut s, &mut text, &mut rebuilt, true);
        assert!(pixels == rebuilt, "step {i}");
    }
    Ok(())
}

#[cfg(all(test, feature = "gradient-cursor"))]
#[test]
#[ignore = "requires a monospace font"]
fn animated_cursor_matches_full_repaint() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(20, 5);
    let mut parser = trout::Parser::new();
    let mut r = Renderer::default();
    let mut dst = vec![0; 208 * 108];
    let mut reference = dst.clone();
    parser.advance(&mut s, b"ABCDEFG\x1b[2;1H\x1b[30;40mabc\x1b[0m");
    #[cfg(feature = "desktop")]
    for shape in [
        CursorShape::Block,
        CursorShape::Underline,
        CursorShape::Beam,
        CursorShape::Outline,
    ] {
        s.cursor_shape = shape;
        for pos in [(103, 43), (109, 49), (115, 52)] {
            s.glide = Some(pos);
            r.render((208, 108), &mut s, &mut text, &mut dst, false);
            for y in 40usize..80 {
                for x in 90usize..160 {
                    let dx = x.wrapping_sub(pos.0);
                    let dy = y.wrapping_sub(pos.1);
                    let lit = dx < 10
                        && dy < 20
                        && match shape {
                            CursorShape::Block => true,
                            CursorShape::Beam => dx < 2,
                            CursorShape::Underline => dy >= 18,
                            CursorShape::Outline => dx == 0 || dx == 9 || dy == 0 || dy == 19,
                        };
                    assert_eq!(
                        dst[(4 + y) * 208 + x + 4],
                        if lit { trout::FG } else { trout::BG }
                    );
                }
            }
        }
        s.glide = None;
    }
    for (style, n) in [(6, 40), (4, 20), (2, 200)] {
        parser.advance(&mut s, format!("\x1b[2;2H\x1b[{style} q").as_bytes());
        for phase in [1, 36, 124, 255, 256, 1, 0] {
            r.phase = phase;
            let prev = dst.clone();
            let plan = r.render(
                (208, 108),
                &mut s,
                &mut text,
                &mut dst,
                phase == 1 && style == 6,
            );
            if phase == 36 {
                let [rect] = plan.rects() else {
                    panic!("expected one region")
                };
                assert_eq!(rect.width() * rect.height(), n);
                assert_ne!(dst, prev);
            }
            for (i, (&a, &b)) in dst.iter().zip(&prev).enumerate() {
                if a != b {
                    assert!(
                        plan.rects()
                            .iter()
                            .any(|r| (r.x..r.right).contains(&(i % 208))
                                && (r.y..r.bottom).contains(&(i / 208)))
                    );
                }
            }
            s.dirty.fill(true);
            r.render((208, 108), &mut s, &mut text, &mut reference, true);
            assert!(dst == reference, "style {style} phase {phase}");
        }
    }
    Ok(())
}

#[test]
fn gamma_rounding() {
    assert_eq!(ink(0xffffff, 0, 128), 0xb5b5b5);
    for a in 0..=255 {
        assert_eq!(ink(0x43a601, 0xfa9202, a), ink(0xfa9202, 0x43a601, 255 - a));
        assert_eq!(ink(0x812a47, 0x812a47, a), 0x812a47);
    }
    // Check the exact half-step thresholds of Trout.Ink.nearest for
    // every possible numerator, including unreachable intermediate ones.
    for n in 0..=255 * 255 * 255 {
        let k = encode(n);
        assert!(
            255 * (2 * k).saturating_sub(1).pow(2) <= 4 * n && 4 * n < 255 * (2 * k + 1).pow(2),
            "{n}: {k}"
        );
    }
}

#[cfg(all(test, feature = "color-emoji"))]
#[test]
fn color_tile_halves_and_cursor() {
    let mut data = vec![0u8; 12 + 8 * W * H];
    data[8..12].copy_from_slice(&0x0000ffu32.to_ne_bytes());
    data[12..16].copy_from_slice(&0x80800000u32.to_ne_bytes());
    data[12 + W * 4..16 + W * 4].copy_from_slice(&0xff00ff00u32.to_ne_bytes());
    for (flags, expected) in [(0, 0x80007f), (1u32 << 31, 0x00ff00)] {
        data[..4].copy_from_slice(&(flags | 1 << 30 | 3).to_ne_bytes());
        for offset in [None, Some((0, 0))] {
            let mut pixels = [0; W * H];
            paint(
                None,
                #[cfg(feature = "ink-bounds")]
                None,
                &mut pixels,
                W,
                0,
                &data,
                0,
                None,
                Rect::surface((10, 20)),
                0,
                offset,
            );
            assert_eq!(pixels[0], expected);
            assert_eq!(pixels[1], 0x0000ff);
        }
    }
}

#[test]
fn default_ink_matches_every_coverage() {
    let mut pixels = [0; 256];
    alpha_span(
        &mut pixels,
        trout::FG,
        trout::BG,
        &std::array::from_fn::<_, 256, _>(|a| a as u8),
    );
    for (a, pixel) in pixels.into_iter().enumerate() {
        assert_eq!(pixel, ink(trout::FG, trout::BG, a as u32));
    }
}

#[cfg(all(test, feature = "idle-buffers"))]
#[test]
#[ignore = "allocates a Wayland SHM buffer"]
fn live_idle_buffer_ownership() {
    let conn = Connection::open(crate::Backend::preferred()).unwrap();
    let data = std::ptr::from_ref(&*conn.client).cast();
    let mut window = conn.pending().unwrap();
    let renderer = &mut window.shm;
    renderer.current = Some(Buffer::new(renderer.global, (1024, 512), data, false).unwrap());
    renderer.last_frame = Some(std::time::Instant::now() - std::time::Duration::from_secs(4));
    let mut timeout = -1;
    renderer.trim_idle(true, &mut timeout);
    assert!(timeout > 0 && renderer.current.is_some());
    renderer.current.as_mut().unwrap().busy = true;
    renderer.trim_idle(false, &mut timeout);
    assert!(renderer.current.is_some());
    renderer.current.as_mut().unwrap().busy = false;
    renderer.trim_idle(false, &mut timeout);
    assert!(renderer.current.is_none());
}
// Four independent coverage samples. Color components are exact up to
// the same division and square root as encode(). No approximate rsqrt.
#[cfg(target_arch = "x86_64")]
#[inline]
fn four(fg: u32, bg: u32, mask: &[u8; 4], out: &mut [u32; 4]) {
    use std::arch::x86_64::*;
    // All four inputs and outputs are in bounds, unaligned store permitted.
    unsafe {
        let a = _mm_set_ps(
            mask[3] as f32,
            mask[2] as f32,
            mask[1] as f32,
            mask[0] as f32,
        );
        let scale = _mm_set1_ps(255.);
        let inv = _mm_sub_ps(scale, a);
        let channel = |shift: u32| {
            let f = ((fg >> shift) & 255) as f32;
            let b = ((bg >> shift) & 255) as f32;
            let n = _mm_add_ps(
                _mm_mul_ps(a, _mm_set1_ps(f * f)),
                _mm_mul_ps(inv, _mm_set1_ps(b * b)),
            );
            _mm_cvttps_epi32(_mm_add_ps(
                _mm_sqrt_ps(_mm_div_ps(n, scale)),
                _mm_set1_ps(0.5),
            ))
        };
        let v = _mm_or_si128(
            _mm_slli_epi32::<16>(channel(16)),
            _mm_slli_epi32::<8>(channel(8)),
        );
        _mm_storeu_si128(out.as_mut_ptr().cast(), _mm_or_si128(v, channel(0)));
    }
}
#[test]
#[cfg(target_arch = "x86_64")]
fn four_matches_scalar() {
    for f in 0..256u32 {
        for b in 0..256u32 {
            for a in (0..=252u8).step_by(4) {
                let mut pixels = [0; 4];
                let mask = [a, a + 1, a + 2, a + 3];
                four(f * 0x010101, b * 0x010101, &mask, &mut pixels);
                assert_eq!(
                    pixels,
                    mask.map(|v| ink(f * 0x010101, b * 0x010101, v.into()))
                );
            }
        }
    }
}

#[test]
#[ignore = "requires a monospace font"]
fn retained_cell_and_rotation_budget() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(102, 50);
    let mut renderer = Renderer::default();
    let mut parser = trout::Parser::new();
    let mut dst = vec![0; 1028 * 1008];
    let mut reference = dst.clone();
    let size = (1028, 1008);
    parser.advance(&mut s, b"\x1b[?25l");
    for i in 0..50 {
        parser.advance(&mut s, format!("\x1b[{};1Hrow {i}", i + 1).as_bytes());
    }
    renderer.render(size, &mut s, &mut text, &mut dst, true);
    for (data, area) in [
        (b"\x1b[4;50HZ".as_slice(), 200),
        (b"\x1b[4;50HZ", 0),
        (b"\x1b[50;1H\r\n", 20400),
    ] {
        parser.advance(&mut s, data);
        let plan = renderer.render(size, &mut s, &mut text, &mut dst, false);
        assert_eq!(
            plan.rects()
                .iter()
                .map(|r| r.width() * r.height())
                .sum::<usize>(),
            area
        );
        s.dirty.fill(true);
        renderer.render(size, &mut s, &mut text, &mut reference, true);
        assert!(reference == dst);
    }
    Ok(())
}

#[test]
#[ignore = "requires a monospace font"]
fn randomized_retained_repair() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let (mut text, mut full) = (Text::new(&bytes)?, Text::new(&bytes)?);
    let (mut a, mut b) = (Renderer::default(), Renderer::default());
    let mut s = Screen::new(19, 7);
    let mut p = trout::Parser::new();
    let size = (198, 148);
    let mut actual = vec![0; 198 * 148];
    let mut expected = actual.clone();
    let mut seed = 211u32;
    for step in 0..1200 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let n = (seed >> 16) as usize;
        match n % 12 {
            0 => p.advance(&mut s, b"\x1b[7;1H\r\n"),
            1 => p.advance(&mut s, b"\x1b[K"),
            2 => p.advance(&mut s, b"\x1b[2J"),
            3 => p.advance(
                &mut s,
                format!("\x1b[{};{}H", 1 + n % 7, 1 + n % 19).as_bytes(),
            ),
            4 => p.advance(&mut s, b"\x1b[6 q"),
            5 => p.advance(&mut s, b"\x1b[2 q"),
            6 => s.browse(if seed & 1 == 0 { 1 } else { -1 }),
            7 => s.select(Some((n % 133, seed as usize % 133))),
            8 => s.select(None),
            9 => p.advance(
                &mut s,
                format!("\x1b[48;5;{}m    \x1b[m", n % 256).as_bytes(),
            ),
            _ => p.advance(
                &mut s,
                format!("{}界", char::from_u32(0x391 + (n % 45) as u32).unwrap()).as_bytes(),
            ),
        }
        a.render(size, &mut s, &mut text, &mut actual, step == 0);
        s.dirty.fill(true);
        b.render(size, &mut s, &mut full, &mut expected, true);
        if let Some(i) = actual.iter().zip(&expected).position(|(x, y)| x != y) {
            panic!(
                "step {step} op {} mismatch at {},{} got {:x} want {:x}",
                n % 12,
                i % 198,
                i / 198,
                actual[i],
                expected[i]
            );
        }
    }
    Ok(())
}

#[test]
fn cursor_patch_validates_coverage_and_colors() {
    let mut patch = CursorPatch::default();
    for (fg, bg, mask) in [
        (0xffffff, 0, [0, 11, 255]),
        (0xffffff, 0, [0, 99, 255]),
        (0, 0xff8800, [0, 99, 255]),
        (0, 0xff8800, [0, 99, 255]),
    ] {
        assert_eq!(
            patch.restore(fg, bg, &mask),
            mask.map(|v| ink(fg, bg, v.into()))
        );
    }
}

#[cfg(all(test, feature = "images"))]
#[test]
#[ignore = "requires a monospace font"]
fn covered_text_returns_when_image_is_removed() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(20, 5);
    let mut p = trout::Parser::new();
    let mut r = Renderer::default();
    let mut pixels = vec![0; 208 * 108];
    p.advance(
        &mut s,
        b"\x1b[?25l\x1b_Ga=T,i=1,f=24,s=1,v=1,c=4,r=1,C=1;/wAA\x1b\\",
    );
    p.advance(&mut s, "─────".as_bytes());
    r.render((208, 108), &mut s, &mut text, &mut pixels, true);
    p.advance(&mut s, b"\x1b[HABCD");
    r.render((208, 108), &mut s, &mut text, &mut pixels, false);
    p.advance(&mut s, b"\x1b_Ga=d,d=A\x1b\\");
    r.render((208, 108), &mut s, &mut text, &mut pixels, false);
    let mut fresh = vec![0; pixels.len()];
    s.dirty.fill(true);
    Renderer::default().render(
        (208, 108),
        &mut s,
        &mut Text::new(&bytes)?,
        &mut fresh,
        true,
    );
    assert!(pixels == fresh);
    Ok(())
}

#[test]
#[ignore = "requires a monospace font"]
fn repeated_tiles_match_individual_paints() -> Result<()> {
    let font = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&font)?;
    let mut s = Screen::new(19, 2);
    let mut renderer = Renderer::default();
    let mut parser = trout::Parser::new();
    parser.advance(&mut s, b"\x1b[31mXXXXXXXXXXX\x1b[32mXXXXXXXX\x1b[1;6H");
    let a = trout::appearance();
    let width = 2 * a.pad + s.cols * a.width;
    let height = 2 * a.pad + s.rows * a.pitch;
    let mut pixels = vec![0; width * height];
    renderer.render(
        (width as u32, height as u32),
        &mut s,
        &mut text,
        &mut pixels,
        true,
    );
    let mut reference = vec![0; a.width * a.pitch];
    for x in 0..s.cols {
        paint(
            None,
            #[cfg(feature = "ink-bounds")]
            None,
            &mut reference,
            a.width,
            0,
            &renderer.data,
            x * 12,
            (x == s.x).then_some(s.cursor()),
            Rect::surface((a.width as u32, a.pitch as u32)),
            0,
            None,
        );
        for (y, scan) in reference.chunks_exact(a.width).enumerate() {
            let start = (a.pad + y) * width + a.pad + x * a.width;
            assert_eq!(
                &pixels[start..start + a.width],
                scan,
                "column {x} scanline {y}"
            );
        }
    }
    Ok(())
}
