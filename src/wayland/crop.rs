//! Scale a one-pixel background across the window. Only the child surface
//! carries text. Its default synchronized mode makes the parent commit atomic.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    Classic,
    #[default]
    Composite,
    Cursor,
    #[cfg(feature = "images")]
    Image,
}

pub(in crate::wayland) fn child_surface(
    compositor: Proxy,
    parent: Proxy,
    sub: Proxy,
    data: *const c_void,
) -> Result<(Proxy, Proxy)> {
    unsafe {
        let version = wl_proxy_get_version(compositor);
        let surface = create(
            compositor,
            0,
            (&raw const wl_surface_interface).cast(),
            version,
            &mut [NEW],
            data,
        )?;
        let role = create(
            sub,
            1,
            (&raw const wl_subsurface_interface).cast(),
            1,
            &mut [NEW, Arg { obj: surface }, Arg { obj: parent }],
            data,
        )?;
        // Pointer coordinates and keyboard focus stay on the toplevel.
        let region = create(
            compositor,
            1,
            (&raw const wl_region_interface).cast(),
            version,
            &mut [NEW],
            data,
        )?;
        send(surface, 5, &mut [Arg { obj: region }]);
        release(region, 0, 1);
        Ok((surface, role))
    }
}

#[derive(Default)]
pub(in crate::wayland) struct Crop {
    pub(in crate::wayland) manager: Proxy,
    pub(in crate::wayland) sub: Proxy,
    pub(in crate::wayland) viewport: Proxy,
    plane: Option<Box<plane::Plane>>,
    #[cfg(feature = "scrollbar-plane")]
    scrollbar: Option<Box<plane::Plane>>,
    #[cfg(feature = "scrollbar-plane")]
    pub(super) detached: bool,
    pub(in crate::wayland) child: Proxy,
    role: Proxy,
    #[cfg(feature = "desktop")]
    revision: u32,
    background: Option<Buffer>,
    window: (u32, u32),
    previous: (u32, u32),
}
impl Crop {
    pub(in crate::wayland) fn freeze(&mut self) -> Option<(Proxy, (u32, u32))> {
        if let Some(p) = &mut self.plane {
            p.hide();
        }
        #[cfg(feature = "scrollbar-plane")]
        if let Some(p) = &mut self.scrollbar {
            p.hide()
        }
        self.background.as_ref().map(|b| (b.proxy, b.size))
    }
    pub(super) fn has_plane(&self) -> bool {
        self.plane.is_some()
    }
    fn mode(&self) -> Mode {
        self.plane.as_ref().map_or(Mode::Classic, |p| p.mode)
    }
    pub(super) fn separate_cursor(&self) -> bool {
        self.mode() == Mode::Cursor
    }
    #[cfg(feature = "images")]
    pub(super) fn separate_image(&self) -> bool {
        self.mode() == Mode::Image
    }
    pub(in crate::wayland) fn enable_layers(
        &mut self,
        compositor: Proxy,
        parent: Proxy,
        data: *const c_void,
    ) -> Result<()> {
        if !self.child.is_null() {
            #[cfg(feature = "scrollbar-plane")]
            {
                self.scrollbar =
                    plane::Plane::new(compositor, parent, self.sub, self.manager, data)
                        .ok()
                        .map(Box::new);
            }
            self.plane = Some(Box::new(plane::Plane::new(
                compositor,
                parent,
                self.sub,
                self.manager,
                data,
            )?));
        }
        Ok(())
    }
    pub(in crate::wayland) fn init(
        &mut self,
        compositor: Proxy,
        parent: Proxy,
        data: *const c_void,
    ) -> Result<()> {
        if self.manager.is_null() || self.sub.is_null() {
            return Ok(());
        }
        unsafe {
            self.viewport = create(
                self.manager,
                1,
                (&raw const wp_viewport_interface).cast(),
                1,
                &mut [NEW, Arg { obj: parent }],
                data,
            )?;
            (self.child, self.role) = child_surface(compositor, parent, self.sub, data)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        parent: Proxy,
        global: Proxy,
        data: *const c_void,
        size: (u32, u32),
        screen: &Screen,
        off: bool,
        phase: u16,
        #[cfg(feature = "fractional-scale")] logical: (u32, u32),
        #[cfg(feature = "desktop")] ui: &crate::ui::Ui,
    ) -> Result<(Proxy, (u32, u32))> {
        #[cfg(feature = "scrollbar-plane")]
        {
            self.detached = false;
        }
        if self.child.is_null() {
            return Ok((parent, size));
        }
        #[cfg(feature = "fractional-scale")]
        if logical != (0, 0) && logical != size {
            if let Some(p) = &mut self.plane {
                p.hide();
            }
            #[cfg(feature = "scrollbar-plane")]
            if let Some(p) = &mut self.scrollbar {
                p.hide()
            }
            // One physical buffer avoids rounding seams between subsurfaces.
            unsafe {
                if self.previous != (0, 0) {
                    send(
                        self.child,
                        1,
                        &mut [Arg { obj: null_mut() }, Arg { i: 0 }, Arg { i: 0 }],
                    );
                    send(self.child, 6, &mut []);
                    self.previous = (0, 0);
                }
                if self.window != logical || self.background.is_some() {
                    send(
                        self.viewport,
                        2,
                        &mut [Arg { u: logical.0 }, Arg { u: logical.1 }],
                    );
                    self.window = logical;
                }
            }
            self.background = None;
            return Ok((parent, size));
        }
        #[cfg(feature = "desktop")]
        if self.background.as_ref().is_none_or(|b| !b.busy)
            || self.revision != ui.revision
            || (ui.settings.textured() && self.window != size)
        {
            let dims = if ui.settings.textured() { size } else { (1, 1) };
            let mut bg = if self
                .background
                .as_ref()
                .is_some_and(|b| !b.busy && b.size == dims)
            {
                self.background.take().unwrap()
            } else {
                Buffer::new(global, dims, data, true)?
            };
            ui.settings.fill(bg.write(), dims);
            bg.busy = true;
            self.background = Some(bg);
            self.window = (0, 0);
            self.revision = ui.revision;
        }
        #[cfg(not(feature = "desktop"))]
        if self.background.as_ref().is_none_or(|b| !b.busy) {
            let mut bg = if let Some(b) = self.background.take() {
                b
            } else {
                Buffer::new(global, (1, 1), data, false)?
            };
            self.window = (0, 0);
            bg.write()[0] = trout::BG;
            bg.busy = true;
            self.background = Some(bg);
        }
        if self.window != size {
            self.window = size;
            // A viewport-only commit may leave the old scaled image cached.
            // Reattach the same immutable pixel whenever the window changes.
            let pixel = self.background.as_ref().unwrap().proxy;
            unsafe {
                send(
                    parent,
                    1,
                    &mut [Arg { obj: pixel }, Arg { i: 0 }, Arg { i: 0 }],
                );
                send(
                    self.viewport,
                    2,
                    &mut [Arg { u: size.0 }, Arg { u: size.1 }],
                );
                send(
                    parent,
                    2,
                    &mut [
                        Arg { i: 0 },
                        Arg { i: 0 },
                        Arg { u: size.0 },
                        Arg { u: size.1 },
                    ],
                );
            }
        }
        if let Some(p) = &mut self.plane {
            p.update(
                global,
                data,
                screen,
                size,
                off,
                phase,
                #[cfg(feature = "desktop")]
                ui,
            );
        }
        let next = extent_for(screen, self.mode());
        #[cfg(feature = "history")]
        #[allow(unused_mut)]
        let mut thumb = crate::scrollbar::thumb(screen, size);
        #[cfg(feature = "scrollbar-plane")]
        if let Some(p) = &mut self.scrollbar {
            if let Some(rect) = thumb {
                let color = 0xff000000 | u32::from(crate::scrollbar::shade(screen)) * 0x010101;
                if p.border(rect, color, global, data).is_ok() {
                    thumb = None;
                    self.detached = true;
                } else {
                    p.hide()
                }
            } else {
                p.hide()
            }
        }
        #[cfg(feature = "history")]
        let next = match thumb {
            Some(r) => (
                if r.right > next.0 as usize {
                    size.0
                } else {
                    next.0
                },
                size.1,
            ),
            None => next,
        };
        if let Some((w, h)) = exposed(self.previous, next) {
            // Damage on the child is clipped to the new buffer. Request a
            // repaint on the parent and reaffirm the child position before
            // latching the smaller buffer. This also invalidates the old
            // subtree on dstwm, which skips bufferless parent damage.
            unsafe {
                send(
                    parent,
                    2,
                    &mut [Arg { i: 0 }, Arg { i: 0 }, Arg { u: w }, Arg { u: h }],
                );
                send(self.role, 1, &mut [Arg { i: 0 }, Arg { i: 0 }]);
            }
        }
        self.previous = next;
        Ok((self.child, next))
    }
}
impl Drop for Crop {
    fn drop(&mut self) {
        #[cfg(feature = "scrollbar-plane")]
        self.scrollbar.take();
        self.plane.take();
        for obj in [self.role, self.child, self.viewport, self.sub, self.manager] {
            if !obj.is_null() {
                unsafe { wl_proxy_destroy(obj) }
            }
        }
    }
}

// The parent already paints the default background. Source-over must be
// the identity there even when the compositor fades each surface separately.
// Encode only newly painted RGB spans. Margins are initialized only on fresh
// buffers, so leave them transparent even on later full-grid invalidations.
pub(super) fn overlay(pixels: &mut [u32], size: (u32, u32), plan: &Plan) {
    let pitch = size.0 as usize;
    for r in plan.rects() {
        for y in r.y..r.bottom {
            let row = &mut pixels[y * pitch + r.x..y * pitch + r.right];
            if y < trout::appearance().pad {
                row.fill(0);
                continue;
            }
            let margin = trout::appearance().pad.saturating_sub(r.x).min(row.len());
            row[..margin].fill(0);
            for p in &mut row[margin..] {
                *p = if *p == trout::BG { 0 } else { *p | 0xff000000 };
            }
        }
    }
}

fn exposed(old: (u32, u32), new: (u32, u32)) -> Option<(u32, u32)> {
    (new.0 < old.0 || new.1 < old.1).then_some(old)
}

#[test]
fn shrinking_text_invalidates_previous_footprint() {
    let mut screen = Screen::new(102, 50);
    let mut parser = trout::Parser::new();
    parser.advance(&mut screen, b"\x1b[?25l");
    for i in 0..60 {
        parser.advance(&mut screen, format!("\x1b[31m{i:080}\x1b[m\r\n").as_bytes());
    }
    let wide = extent(&screen, false);
    for i in 0..60 {
        parser.advance(
            &mut screen,
            format!("{i:08} π café Ω пример\r\n").as_bytes(),
        );
    }
    let narrow = extent(&screen, false);
    assert_eq!(wide, (964, 1004));
    assert_eq!(narrow, (324, 1004));
    assert_eq!(exposed(wide, narrow), Some(wide));
    assert_eq!(exposed(narrow, (964, 24)), Some(narrow));
    assert_eq!(exposed(narrow, wide), None);
    assert_eq!(exposed(wide, wide), None);
    for y in 0..screen.rows {
        assert!(
            screen.row(y)[32..]
                .iter()
                .all(|c| *c == trout::Cell::default())
        );
    }
}

#[cfg(test)]
pub(super) fn extent(s: &Screen, _off: bool) -> (u32, u32) {
    extent_for(s, Mode::Classic)
}
pub(super) fn extent_for(s: &Screen, mode: Mode) -> (u32, u32) {
    let (mut cols, mut rows) = s.occupied();
    #[cfg(feature = "images")]
    if mode != Mode::Image
        && let Some(b) = super::images::bounds(s)
    {
        let a = trout::appearance();
        cols = cols.max((b.right - a.pad).div_ceil(a.width));
        rows = rows.max((b.bottom - a.pad).div_ceil(a.pitch));
    }
    // Keep the cursor footprint stable across blink phases.
    if mode != Mode::Cursor && s.visible && s.offset() == 0 {
        cols = cols.max(s.x + 1);
        rows = rows.max(s.y + 1);
    }
    // Grow in blocks so typing a character rarely needs a new buffer.
    let w = cols.max(1).next_multiple_of(16).min(s.cols);
    // Keep small crops and amortize growth, but bound composite slack to seven rows.
    let h = if mode != Mode::Classic && rows > 8 {
        rows.next_multiple_of(8)
    } else {
        rows.max(1).next_power_of_two()
    }
    .min(s.rows);
    (
        (trout::appearance().pad + w * trout::appearance().width) as u32,
        (trout::appearance().pad + h * trout::appearance().pitch) as u32,
    )
}

#[test]
#[ignore = "requires a monospace font"]
fn cropped_matches_full_window() -> Result<()> {
    let bytes = std::fs::read(crate::text::font_path(
        std::env::var_os("TROUT_FONT").map(Into::into),
    )?)?;
    let mut text = Text::new(&bytes)?;
    let mut s = Screen::new(102, 50);
    let mut parser = trout::Parser::new();
    let mut r = Renderer::default();
    let mut full = vec![0; 1030 * 1014];
    let mut cropped = Vec::new();
    let mut prev = (0, 0);
    for (i, line) in [
        "\x1b[?25ltrout $ ",
        "π\u{301}界",
        "\x1b[?25h\x1b[50;102H",
        "\x1b[?25l",
        "\x1b[41m\x1b[2J",
        "\x1b[m\x1b[2J\x1b[H",
        "\x1b[20;60H界",
        "\x1b[50;1H\r\n",
        "",
        "",
        "",
        "",
        "\x1b[?1049h\x1b[2;3Hhello",
        "\x1b[?1049l",
    ]
    .iter()
    .enumerate()
    {
        parser.advance(&mut s, line.as_bytes());
        match i {
            8 => s.select(Some((0, 5080))),
            9 => s.select(None),
            10 => s.browse(1),
            11 => s.browse(-1),
            _ => (),
        }
        let size = extent(&s, false);
        if i == 0 {
            assert_eq!(size, (164, 24));
        }
        let (w, h) = (size.0 as usize, size.1 as usize);
        cropped.resize(w * h, 0);
        let plan = r.render(size, &mut s, &mut text, &mut cropped, prev != size);
        overlay(&mut cropped, size, &plan);
        prev = size;
        s.dirty.fill(true);
        r.render((1030, 1014), &mut s, &mut text, &mut full, true);
        for (y, row) in full.as_chunks::<1030>().0.iter().enumerate() {
            let end = if y < h { w } else { 0 };
            if end > 0 {
                for (x, &rgb) in row[..w].iter().enumerate() {
                    let expected = if rgb == trout::BG {
                        0
                    } else {
                        rgb | 0xff000000
                    };
                    assert_eq!(cropped[y * w + x], expected, "frame {i}, {x},{y}");
                }
            }
            assert!(
                row[end..].iter().all(|&c| c == trout::BG),
                "frame {i}, y={y}"
            );
        }
    }
    Ok(())
}
