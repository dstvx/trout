//! Optional top drawer. The first empty commit asks for the usable output
//! bounds. The second pins the height before any terminal pixels are mapped.
use super::*;

unsafe extern "C" {
    #[cfg(feature = "compact-shm")]
    pub(super) static wl_output_interface: u8;
    pub(super) static zwlr_layer_shell_v1_interface: u8;
    static zwlr_layer_surface_v1_interface: u8;
}

#[derive(Clone, Copy, Debug)]
pub struct Drawer {
    percent: u32,
    left: i32,
    right: i32,
    pull: u32,
    pub(super) border: u32,
    pub(super) colour: u32,
}

impl Drawer {
    pub fn parse(value: &str) -> Result<Self> {
        let mut fields = value.split(',');
        let mut next = || fields.next().ok_or("expected PERCENT,LEFT,RIGHT");
        let percent = next()?.parse()?;
        let left = next()?.parse()?;
        let right = next()?.parse()?;
        let pull = fields.next().unwrap_or("0").parse()?;
        let (border, colour) = match fields.next() {
            None => (0, 0),
            Some(raw) => {
                let (width, argb) = raw.split_once(':').ok_or("expected border width:ARGB")?;
                let width = width.parse::<u32>()?;
                if width > 65535 || argb.len() != 8 || !argb.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err("invalid drawer border".into());
                }
                (width, u32::from_str_radix(argb, 16)?)
            }
        };
        if fields.next().is_some()
            || !(1..=100).contains(&percent)
            || !(0..=65535).contains(&left)
            || !(0..=65535).contains(&right)
        {
            return Err(
                "drawer requires 1-100 percent and nonnegative pixel margins up to 65535".into(),
            );
        }
        Ok(Self {
            percent,
            left,
            right,
            pull,
            border,
            colour,
        })
    }

    pub(super) unsafe fn create(self, o: &mut Objects, data: *const c_void) -> Result<()> {
        if o.layer_shell.is_null() || unsafe { wl_proxy_get_version(o.layer_shell) } < 4 {
            return Err("drawer requires wlr-layer-shell v4".into());
        }
        unsafe {
            o.layer = overlay(o, o.surface, c"dstbar-terminal", data)?;
            send(o.layer, 4, &mut [Arg { u: 1 }]); // focus only until keyboard enter
        }
        Ok(())
    }

    fn size(self, width: u32, height: u32) -> Option<(u32, u32)> {
        let width = width.checked_sub((self.left + self.right) as u32)?;
        let height = height.checked_mul(self.percent)?.div_ceil(100);
        let height = if self.pull == 0 {
            height
        } else {
            height.min(self.pull)
        };
        (width > 0 && height > 0).then_some((width, height))
    }

    pub(super) unsafe fn constrain(
        self,
        o: &Objects,
        width: u32,
        height: u32,
    ) -> Option<(u32, u32)> {
        let size = self.size(width, height)?;
        unsafe {
            send(o.layer, 1, &mut [Arg { u: 13 }]); // top, left, right
            send(
                o.layer,
                3,
                &mut [
                    // Cover the bar's lower stroke only inside the drawer.
                    Arg {
                        i: if cfg!(feature = "compact-shm") {
                            -(self.border as i32)
                        } else {
                            0
                        },
                    },
                    Arg { i: self.right },
                    Arg { i: 0 },
                    Arg { i: self.left },
                ],
            );
            send(o.layer, 0, &mut [Arg { u: 0 }, Arg { u: size.1 }]);
        }
        Some(size)
    }
}

#[test]
fn drawer_geometry() {
    let d = Drawer::parse("35,80,160").unwrap();
    assert_eq!(d.size(1920, 1080), Some((1680, 378)));
    assert_eq!(d.size(240, 1080), None);
    assert_eq!(
        Drawer::parse("35,80,160,240").unwrap().size(1920, 1080),
        Some((1680, 240))
    );
    assert_eq!(
        Drawer::parse("35,80,160,900").unwrap().size(1920, 1080),
        Some((1680, 378))
    );
    assert_eq!(d.border, 0);
    let outlined = Drawer::parse("35,80,160,0,2:ff606060").unwrap();
    assert_eq!((outlined.border, outlined.colour), (2, 0xff606060));
    for bad in [
        "35,0,0,0,2:ff",
        "35,0,0,0,-1:ff606060",
        "0,0,0",
        "101,0,0",
        "35,-1,0",
        "35,0",
        "35,0,0,0,0",
    ] {
        assert!(Drawer::parse(bad).is_err());
    }
}

#[cfg(feature = "compact-shm")]
#[derive(Default)]
pub(crate) struct Reveal {
    started: Option<std::time::Instant>,
    visible: u32,
}

#[cfg(feature = "compact-shm")]
impl Reveal {
    // Match dst_motion, cubic-bezier(0.25, 0.55, 0.5, 1). Invert x first:
    // x(t) = .75t + .25t³, y(t) = 1.65t - .30t² - .35t³.
    fn height(elapsed: std::time::Duration, full: u32) -> u32 {
        let x = elapsed.as_secs_f32() / 0.220;
        if x >= 1.0 || full <= 1 {
            return full;
        }
        let mut t = x;
        for _ in 0..4 {
            t -= (t * (0.75 + 0.25 * t * t) - x) / (0.75 + 0.75 * t * t);
        }
        ((full as f32 * (t * (1.65 - t * (0.30 + 0.35 * t)))).round() as u32).clamp(1, full)
    }

    // Only the visible extent changes. Keep one grid, one PTY size, and
    // reveal source rows at native scale instead of stretching the text.
    pub(super) fn apply(
        &mut self,
        viewport: Proxy,
        pixels: (u32, u32),
        logical: (u32, u32),
    ) -> u32 {
        let started = self.started.get_or_insert_with(std::time::Instant::now);
        let h = Self::height(started.elapsed(), logical.1);
        self.visible = h;
        unsafe {
            if h == logical.1 {
                // Unset the source before compact mode attaches a 1x1 background.
                send(viewport, 1, &mut [Arg { i: -256 }; 4]);
                send(
                    viewport,
                    2,
                    &mut [Arg { u: logical.0 }, Arg { u: logical.1 }],
                );
                return h;
            }
            let src_h = u64::from(pixels.1) * 256 * u64::from(h) / u64::from(logical.1);
            send(
                viewport,
                1,
                &mut [
                    Arg { i: 0 },
                    Arg { i: 0 },
                    Arg { u: pixels.0 * 256 },
                    Arg { u: src_h as u32 },
                ],
            );
            send(viewport, 2, &mut [Arg { u: logical.0 }, Arg { u: h }]);
        }
        h
    }
}

#[cfg(feature = "compact-shm")]
#[test]
fn reveal_grows_without_overshooting() {
    let at = |ms| Reveal::height(std::time::Duration::from_millis(ms), 367);
    assert_eq!(at(0), 1);
    assert!((20..=23).contains(&at(6)));
    assert!((170..=190).contains(&at(55)));
    assert!((0..220).all(|i| at(i) <= at(i + 1)));
    assert_eq!(at(220), 367);
}

unsafe fn overlay(o: &Objects, surface: Proxy, name: &CStr, data: *const c_void) -> Result<Proxy> {
    unsafe {
        let layer = create(
            o.layer_shell,
            0,
            (&raw const zwlr_layer_surface_v1_interface).cast(),
            4,
            &mut [
                NEW,
                Arg { obj: surface },
                Arg { obj: null_mut() },
                Arg { u: 3 },
                Arg { s: name.as_ptr() },
            ],
            data,
        )?;
        send(layer, 1, &mut [Arg { u: 15 }]); // stretch to all four edges
        send(layer, 0, &mut [Arg { u: 0 }, Arg { u: 0 }]);

        Ok(layer)
    }
}

// Created first so the drawer wins hit testing. The usable area excludes
// the bar. A single transparent pixel receives outside presses without
// changing keyboard focus when the pointer merely crosses the drawer edge.
#[cfg(feature = "compact-shm")]
pub(super) struct Backdrop {
    pub(super) layer: Proxy,
    surface: Proxy,
    viewport: Proxy,
    pixel: shm::Buffer,
    outside: bool,
}
#[cfg(feature = "compact-shm")]
impl Backdrop {
    pub(super) unsafe fn new(o: &Objects, manager: Proxy, data: *const c_void) -> Result<Self> {
        unsafe {
            let surface = create(
                o.compositor,
                0,
                (&raw const wl_surface_interface).cast(),
                wl_proxy_get_version(o.compositor),
                &mut [NEW],
                data,
            )?;
            let layer = overlay(o, surface, c"dstbar-dismiss", data)?;
            let viewport = create(
                manager,
                1,
                (&raw const wp_viewport_interface).cast(),
                1,
                &mut [NEW, Arg { obj: surface }],
                data,
            )?;
            let pixel = shm::Buffer::new(o.shm, (1, 1), data, true)?;
            send(surface, 6, &mut []);
            Ok(Self {
                surface,
                layer,
                viewport,
                pixel,
                outside: false,
            })
        }
    }
    pub(super) unsafe fn configure(&self, serial: u32, w: u32, h: u32) {
        unsafe {
            send(self.layer, 6, &mut [Arg { u: serial }]);
            if w == 0 || h == 0 {
                return;
            }
            send(self.viewport, 2, &mut [Arg { u: w }, Arg { u: h }]);
            send(
                self.surface,
                1,
                &mut [
                    Arg {
                        obj: self.pixel.proxy,
                    },
                    Arg { i: 0 },
                    Arg { i: 0 },
                ],
            );
            send(
                self.surface,
                2,
                &mut [Arg { i: 0 }, Arg { i: 0 }, Arg { u: w }, Arg { u: h }],
            );
            send(self.surface, 6, &mut []);
        }
    }
    pub(super) unsafe fn pointer_event(
        &mut self,
        op: u32,
        args: *mut Arg,
        close: &mut bool,
    ) -> bool {
        if op == 0 {
            self.outside = unsafe { (*args.add(1)).obj == self.surface };
        }
        if !self.outside {
            return false;
        }
        if op == 1 {
            self.outside = false;
        }
        if op == 3 && unsafe { (*args.add(3)).u } == 1 {
            *close = true;
        }
        true
    }
}
#[cfg(feature = "compact-shm")]
impl Drop for Backdrop {
    fn drop(&mut self) {
        unsafe {
            for p in [self.viewport, self.layer, self.surface] {
                wl_proxy_destroy(p);
            }
        }
    }
}

#[cfg(feature = "compact-shm")]
fn closing_height(elapsed: std::time::Duration, start: u32) -> u32 {
    // Same easing as opening, with a shorter 160 ms return.
    start.saturating_sub(Reveal::height(elapsed.mul_f32(220.0 / 160.0), start))
}

#[cfg(feature = "compact-shm")]
#[test]
fn closing_reverses_from_the_last_visible_height() {
    for start in [1, 2, 83, 367] {
        let at = |ms| closing_height(std::time::Duration::from_millis(ms), start);
        assert!(at(0) < start);
        assert!((0..160).all(|ms| at(ms) >= at(ms + 1)));
        assert_eq!(at(160), 0);
    }
}

#[cfg(feature = "compact-shm")]
impl Connection {
    // No PTY reads, grid resize or rasterization during dismissal. Reuse the
    // last committed buffers so tmux's detach output cannot erase the view.
    pub fn hide_drawer(&self) -> Result<()> {
        use std::time::{Duration, Instant};
        let data = std::ptr::from_ref(&*self.client).cast();
        let mut client = self.client.borrow_mut();
        let Client {
            window: w,
            objects: o,
        } = &mut *client;
        let Some((buffer, pixels, on_child)) = w.shm.frozen() else {
            return Ok(());
        };
        let (width, full) = w.pending;
        let start = w.reveal.as_ref().map_or(full, |r| r.visible);
        let crop = &mut w.shm.crop;
        if start < 2 || crop.viewport.is_null() || full == 0 {
            return Ok(());
        }
        let parent = crop.viewport;
        let child = crop.child;
        let (paper, dims, clip) = if on_child {
            let Some((paper, dims)) = crop.freeze() else {
                return Ok(());
            };
            let clip = unsafe {
                create(
                    crop.manager,
                    1,
                    (&raw const wp_viewport_interface).cast(),
                    1,
                    &mut [NEW, Arg { obj: child }],
                    data,
                )?
            };
            (paper, dims, clip)
        } else {
            (buffer, pixels, null_mut())
        };
        unsafe {
            send(o.layer, 4, &mut [Arg { u: 0 }]);
        }
        // Headless and damage-free commits can complete immediately. In
        // that case pace against the current mode instead of spinning.
        let period = Duration::from_nanos(1_000_000_000_000 / u64::from(o.refresh_mhz.max(1)))
            .min(Duration::from_millis(33));
        drop(client);
        let begun = Instant::now();
        let limit = Duration::from_millis(160);
        let mut next = Duration::ZERO;
        let mut last = start;
        while begun.elapsed() < limit {
            let mut w = self.pending()?;
            if w.pending != (width, full) {
                break;
            }
            let elapsed = begun.elapsed();
            if w.ready() && elapsed + period / 4 >= next {
                let h = closing_height(begun.elapsed(), start);
                if h == 0 {
                    break;
                }
                if h < last {
                    self.request_frame(&mut w)?;
                    w.shm.edges(data, width, h)?;
                    unsafe {
                        if on_child && h < pixels.1 {
                            clip_buffer(child, clip, buffer, pixels, pixels, h);
                        }
                        clip_buffer(self.surface, parent, paper, dims, (width, full), h);
                    }
                    last = h;
                    next = (next + period).max(elapsed + period / 2);
                }
            }
            drop(w);
            let Some(guard) = self.prepare() else {
                continue;
            };
            self.flush()?;
            let mut fd = libc::pollfd {
                fd: self.fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let now = begun.elapsed();
            let until = if self.client.borrow().window.ready() {
                next.min(limit)
            } else {
                limit
            };
            let delay = until.saturating_sub(now).max(Duration::from_micros(500));
            let timeout = libc::timespec {
                tv_sec: 0,
                tv_nsec: delay.as_nanos() as _,
            };
            if unsafe { libc::ppoll(&mut fd, 1, &timeout, null()) } < 0 {
                break;
            }
            if fd.revents != 0 {
                guard.read()?;
            }
        }
        if !clip.is_null() {
            unsafe {
                release(clip, 0, 1);
            }
        }
        Ok(())
    }
}

#[cfg(feature = "compact-shm")]
unsafe fn clip_buffer(
    surface: Proxy,
    viewport: Proxy,
    buffer: Proxy,
    pixels: (u32, u32),
    logical: (u32, u32),
    h: u32,
) {
    unsafe {
        if pixels != (1, 1) {
            let rows = (u64::from(pixels.1) * 256 * u64::from(h) / u64::from(logical.1)) as u32;
            send(
                viewport,
                1,
                &mut [
                    Arg { i: 0 },
                    Arg { i: 0 },
                    Arg { u: pixels.0 * 256 },
                    Arg { u: rows.max(1) },
                ],
            );
        }
        send(viewport, 2, &mut [Arg { u: logical.0 }, Arg { u: h }]);
        send(
            surface,
            1,
            &mut [Arg { obj: buffer }, Arg { i: 0 }, Arg { i: 0 }],
        );
        // Give compositors that ignore bufferless viewport changes a
        // presentation to pace against even for an immutable 1x1 source.
        send(
            surface,
            2,
            &mut [
                Arg { i: 0 },
                Arg { u: h - 1 },
                Arg { u: logical.0 },
                Arg { u: 1 },
            ],
        );
        send(surface, 6, &mut []);
    }
}
