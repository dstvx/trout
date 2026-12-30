use crate::xkb;
mod actions;
mod drawer;
#[cfg(feature = "frame-channel")]
mod frames;
pub use drawer::Drawer;
#[cfg(feature = "ime")]
mod ime;
#[cfg(feature = "fractional-scale")]
mod scale;
pub(crate) mod shm;
mod sys;
use actions::{Action, Mouse};
#[cfg(feature = "clipboard")]
mod clipboard;

use crate::{Result, input::Keyboard};
use std::{
    cell::{RefCell, RefMut},
    ffi::{CStr, c_void},
    fs::File,
    io,
    os::{fd::FromRawFd, unix::fs::FileExt},
    ptr::{null, null_mut},
};
use sys::*;

pub struct Window {
    #[cfg(feature = "fractional-scale")]
    scale: scale::Scale,
    #[cfg(feature = "desktop")]
    pub ui: crate::ui::Ui,
    #[cfg(feature = "desktop")]
    capture: bool,
    #[cfg(feature = "desktop")]
    top: Proxy,
    #[cfg(feature = "desktop")]
    pointer_serial: Option<u32>,
    #[cfg(feature = "desktop")]
    hidden: bool,
    #[cfg(feature = "desktop")]
    shape_device: Proxy,
    #[cfg(feature = "desktop")]
    pointer_icon: u32,
    #[cfg(feature = "frame-channel")]
    stream: Option<Box<frames::Stream>>,
    #[cfg(feature = "dmabuf")]
    dma: frames::Dma,
    pub shm: shm::Renderer,
    pub pacing: FrameClock,
    #[cfg(feature = "metrics")]
    presentation: Proxy,
    #[cfg(feature = "metrics")]
    pub(crate) feedback: Proxy,
    #[cfg(feature = "metrics")]
    monotonic: bool,
    #[cfg(feature = "repeat-sync")]
    repeat_sync: Proxy,
    #[cfg(feature = "repeat-sync")]
    repeat_request: Option<(u32, std::time::Instant, std::time::Instant, bool)>,
    frame: Proxy,
    pub resized: bool,
    #[cfg(feature = "ime")]
    pub ime: ime::Ime,
    pub focused: bool,
    pub zoom_target: Option<usize>,
    #[cfg(feature = "kitty-keyboard")]
    consumed: Vec<u32>,
    #[cfg(feature = "blink")]
    pub key_pressed: bool,
    #[cfg(feature = "clipboard")]
    pub clip: clipboard::Clipboard,
    #[cfg(feature = "clipboard")]
    pub primary: clipboard::Clipboard,
    gesture: actions::Gesture,
    actions: Vec<Action>,
    pointer: (i32, i32),
    anchor: Option<usize>,
    // Bit per button whose press was delivered to the application.
    held: u8,
    pub size: (u32, u32),
    pending: (u32, u32),
    configured: bool,
    #[cfg(feature = "compact-shm")]
    pub(super) reveal: Option<drawer::Reveal>,
    pub close: bool,
    #[cfg(feature = "desktop")]
    pub close_requested: bool,
    pub keyboard: Keyboard,
    pub input: Vec<u8>,
    pub application: bool,
}

#[derive(Default)]
struct Objects {
    registry_done: Proxy,
    shm: Proxy,
    registry: Proxy,
    compositor: Proxy,
    seat: Proxy,
    keyboard: Proxy,
    pointer: Proxy,
    #[cfg(feature = "desktop")]
    shape_manager: Proxy,

    drawer: Option<Drawer>,
    #[cfg(feature = "compact-shm")]
    backdrop: Option<Box<drawer::Backdrop>>,
    #[cfg(feature = "compact-shm")]
    drawer_output: Proxy,
    #[cfg(feature = "compact-shm")]
    refresh_mhz: u32,
    layer_shell: Proxy,
    layer: Proxy,
    wm: Proxy,
    surface: Proxy,
    shell: Proxy,
    top: Proxy,
}
struct Client {
    objects: Objects,
    window: Window,
}

pub struct Connection {
    surface: Proxy,
    display: Proxy,
    // Stable callback target. Only the default queue can invoke dispatch.
    client: Box<RefCell<Client>>,
}
fn checked(rc: i32) -> io::Result<()> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
const NEW: Arg = Arg { obj: null_mut() };
// Callers match opcode, interface and argument order to the generated headers.
unsafe fn send(obj: Proxy, op: u32, args: &mut [Arg]) {
    unsafe {
        wl_proxy_marshal_array_flags(
            obj,
            op,
            null(),
            wl_proxy_get_version(obj),
            0,
            args.as_mut_ptr(),
        );
    }
}
unsafe fn create(
    obj: Proxy,
    op: u32,
    ty: Interface,
    version: u32,
    args: &mut [Arg],
    data: *const c_void,
) -> io::Result<Proxy> {
    unsafe {
        let p = wl_proxy_marshal_array_flags(obj, op, ty, version, 0, args.as_mut_ptr());
        if p.is_null() {
            return Err(io::Error::last_os_error());
        }
        checked(wl_proxy_add_dispatcher(p, dispatch, data, null_mut()))?;
        Ok(p)
    }
}
unsafe fn release(obj: Proxy, op: u32, since: u32) {
    unsafe {
        let v = wl_proxy_get_version(obj);
        if v >= since {
            wl_proxy_marshal_array_flags(obj, op, null(), v, 1, null_mut());
        } else {
            wl_proxy_destroy(obj)
        }
    }
}
impl Connection {
    #[cfg(test)]
    pub fn open(backend: crate::Backend) -> Result<Self> {
        Self::begin(None)?
            .finish(backend, None, c"trout", || Ok(()))
            .map(|(c, _)| c)
    }
    // Send both registry requests before font discovery and parsing.
    pub fn begin(drawer: Option<Drawer>) -> Result<Self> {
        let window = Window::new();
        let display = unsafe { wl_display_connect(null()) };
        if display.is_null() {
            return Err("could not connect to Wayland".into());
        }
        let conn = Self {
            surface: null_mut(),
            display,
            client: Box::new(RefCell::new(Client {
                objects: Objects {
                    drawer,
                    ..Objects::default()
                },
                window,
            })),
        };
        let data = std::ptr::from_ref(&*conn.client).cast();
        unsafe {
            let registry = create(
                display,
                1,
                (&raw const wl_registry_interface).cast(),
                1,
                &mut [NEW],
                data,
            )?;
            conn.client.borrow_mut().objects.registry = registry;
            conn.client.borrow_mut().objects.registry_done = create(
                display,
                0,
                (&raw const wl_callback_interface).cast(),
                1,
                &mut [NEW],
                data,
            )?;
        }
        conn.start_flush()?;
        #[cfg(feature = "metrics")]
        crate::launch_trace::stamp(1);
        Ok(conn)
    }
    fn start_flush(&self) -> io::Result<()> {
        match self.flush() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            result => result,
        }
    }
    pub fn finish<T>(
        self,
        _backend: crate::Backend,
        drawer: Option<Drawer>,
        app_id: &CStr,
        prepare: impl FnOnce() -> Result<T>,
    ) -> Result<(Self, T)> {
        let mut conn = self;
        let display = conn.display;
        let data = std::ptr::from_ref(&*conn.client).cast();
        let prepared;
        unsafe {
            while !conn.client.borrow().objects.registry_done.is_null() {
                checked(wl_display_dispatch(display))?;
            }
            {
                let mut client = conn.client.borrow_mut();
                #[cfg(feature = "clipboard")]
                {
                    let seat = client.objects.seat;
                    if !seat.is_null() {
                        client.window.clip.init(seat, data)?;
                        client.window.primary.init(seat, data)?
                    }
                }
                {
                    if client.objects.shm.is_null() {
                        return Err("need wl_shm".into());
                    }
                    client.window.shm.global = client.objects.shm;
                }
                #[cfg(feature = "ime")]
                {
                    let seat = client.objects.seat;
                    client.window.ime.init(seat, data)?;
                }
                #[cfg(feature = "compact-shm")]
                let manager = client.window.shm.crop.manager;
                let o = &mut client.objects;
                if o.compositor.is_null() || (drawer.is_none() && o.wm.is_null()) {
                    return Err("need wl_compositor and xdg_wm_base".into());
                }
                o.surface = create(
                    o.compositor,
                    0,
                    (&raw const wl_surface_interface).cast(),
                    wl_proxy_get_version(o.compositor),
                    &mut [NEW],
                    data,
                )?;
                conn.surface = o.surface;

                if let Some(drawer) = drawer {
                    #[cfg(feature = "compact-shm")]
                    if !manager.is_null()
                        && !o.layer_shell.is_null()
                        && wl_proxy_get_version(o.layer_shell) >= 4
                    {
                        o.backdrop = Some(Box::new(drawer::Backdrop::new(o, manager, data)?));
                    }
                    drawer.create(o, data)?;
                } else {
                    o.shell = create(
                        o.wm,
                        2,
                        (&raw const xdg_surface_interface).cast(),
                        1,
                        &mut [NEW, Arg { obj: o.surface }],
                        data,
                    )?;
                    o.top = create(
                        o.shell,
                        1,
                        (&raw const xdg_toplevel_interface).cast(),
                        1,
                        &mut [NEW],
                        data,
                    )?;
                    send(o.top, 3, &mut [Arg { s: app_id.as_ptr() }]);
                    send(
                        o.top,
                        2,
                        &mut [Arg {
                            s: c"trout".as_ptr(),
                        }],
                    );
                    send(
                        o.top,
                        8,
                        &mut [
                            Arg {
                                i: (2 * trout::appearance().width + 2 * trout::appearance().pad)
                                    as i32,
                            },
                            Arg {
                                i: (trout::appearance().pitch + 2 * trout::appearance().pad) as i32,
                            },
                        ],
                    );
                }
                #[cfg(feature = "compact-shm")]
                {
                    let (compositor, surface) = (o.compositor, o.surface);
                    client.window.shm.crop.init(compositor, surface, data)?;
                    if drawer.is_some() && !client.window.shm.crop.viewport.is_null() {
                        client.window.reveal = Some(drawer::Reveal::default());
                    }
                    if _backend == crate::Backend::Composite {
                        client
                            .window
                            .shm
                            .crop
                            .enable_layers(compositor, surface, data)?;
                    }
                    if let Some(style) = drawer.filter(|d| d.border > 0) {
                        if client.window.shm.crop.viewport.is_null() {
                            if let Some(opts) = client.objects.drawer.as_mut() {
                                opts.border = 0;
                            }
                        } else {
                            client
                                .window
                                .shm
                                .init_outline(style, compositor, surface, data)?;
                        }
                    }
                }
                #[cfg(feature = "desktop")]
                {
                    client.window.top = client.objects.top;
                }
                #[cfg(feature = "fractional-scale")]
                {
                    #[cfg(not(feature = "compact-shm"))]
                    let existing = null_mut();
                    #[cfg(feature = "compact-shm")]
                    let existing = client.window.shm.crop.viewport;
                    client.window.scale.init(conn.surface, data, existing)?;
                }
                send(conn.surface, 6, &mut []);
            }
            conn.start_flush()?;
            prepared = prepare()?;
            while !conn.client.borrow().window.configured && !conn.client.borrow().window.close {
                checked(wl_display_dispatch(display))?;
            }
        }
        Ok((conn, prepared))
    }
    // Only a due repeat requests a barrier. New key presses and normal
    // rendering never wait. A delayed callback can precede a queued release.
    #[cfg(feature = "repeat-sync")]
    pub fn repeat_tick(&self, win: &mut Window) -> io::Result<i32> {
        let Some((key, due)) = win.keyboard.repeat else {
            return Ok(-1);
        };
        let now = std::time::Instant::now();
        if due > now {
            return Ok((due - now).as_millis() as i32 + 1);
        }
        if !win.repeat_sync.is_null() {
            return Ok(-1);
        }
        let mut retry = false;
        if let Some((requested, deadline, start, again)) = win.repeat_request.take()
            && (requested, deadline) == (key, due)
        {
            if again || now.duration_since(start) <= std::time::Duration::from_millis(5) {
                return Ok(win.keyboard.tick(win.application, &mut win.input));
            }
            retry = true;
        }
        // wl_display.sync (opcode 0) creates a one-shot callback.
        win.repeat_sync = unsafe {
            create(
                self.display,
                0,
                (&raw const wl_callback_interface).cast(),
                1,
                &mut [NEW],
                std::ptr::from_ref(&*self.client).cast(),
            )?
        };
        win.repeat_request = Some((key, due, now, retry));
        Ok(-1)
    }

    pub fn request_frame(&self, win: &mut Window) -> io::Result<()> {
        debug_assert!(win.ready());
        // Resize can require a commit while occluded. Reuse the outstanding
        // callback: destroying a client proxy cannot cancel server work.
        win.resized = false;
        if !win.frame.is_null() {
            return Ok(());
        }
        let surface = self.surface;
        let data = std::ptr::from_ref(&*self.client).cast();
        // Bound diagnostics to one outstanding feedback on occluded surfaces.
        #[cfg(feature = "metrics")]
        if win.monotonic && win.feedback.is_null() {
            win.feedback = unsafe {
                create(
                    win.presentation,
                    1,
                    (&raw const wp_presentation_feedback_interface).cast(),
                    1,
                    &mut [Arg { obj: surface }, NEW],
                    data,
                )?
            };
        }
        // wl_surface.frame creates a one-shot wl_callback.
        win.frame = unsafe {
            create(
                surface,
                3,
                (&raw const wl_callback_interface).cast(),
                wl_proxy_get_version(surface),
                &mut [NEW],
                data,
            )?
        };
        Ok(())
    }
    pub fn fd(&self) -> i32 {
        unsafe { wl_display_get_fd(self.display) }
    }
    pub fn pending(&self) -> io::Result<RefMut<'_, Window>> {
        checked(unsafe { wl_display_dispatch_pending(self.display) })?;
        Ok(RefMut::map(self.client.borrow_mut(), |c| &mut c.window))
    }
    pub fn prepare(&self) -> Option<Guard<'_>> {
        (unsafe { wl_display_prepare_read(self.display) } == 0)
            .then_some(())
            .map(|_| Guard(self))
    }
    pub fn flush(&self) -> io::Result<()> {
        checked(unsafe { wl_display_flush(self.display) })
    }
    #[cfg(test)]
    pub fn roundtrip(&self) -> io::Result<()> {
        checked(unsafe { wl_display_roundtrip(self.display) })
    }
}
pub struct Guard<'a>(&'a Connection);
impl Guard<'_> {
    pub fn read(self) -> io::Result<()> {
        let result = unsafe { wl_display_read_events(self.0.display) };
        std::mem::forget(self);
        checked(result)
    }
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        unsafe { wl_display_cancel_read(self.0.display) }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        #[cfg(feature = "clipboard")]
        {
            self.client.get_mut().window.clip.destroy();
            self.client.get_mut().window.primary.destroy();
        }
        #[cfg(feature = "ime")]
        self.client.get_mut().window.ime.destroy();
        #[cfg(feature = "fractional-scale")]
        {
            self.client.get_mut().window.scale = Default::default();
        }
        #[cfg(feature = "repeat-sync")]
        if !self.client.get_mut().window.repeat_sync.is_null() {
            unsafe {
                wl_proxy_destroy(self.client.get_mut().window.repeat_sync);
            }
        }
        #[cfg(feature = "frame-channel")]
        self.client.get_mut().window.stream.take();
        #[cfg(feature = "dmabuf")]
        {
            self.client.get_mut().window.dma = Default::default();
        }
        self.client.get_mut().window.cancel_frame();
        {
            self.client.get_mut().window.shm = Default::default();
        }
        let client = self.client.get_mut();
        #[cfg(feature = "compact-shm")]
        client.objects.backdrop.take();
        let o = &client.objects;
        unsafe {
            for obj in [
                o.shm,
                #[cfg(feature = "metrics")]
                client.window.feedback,
                #[cfg(feature = "metrics")]
                client.window.presentation,
                o.keyboard,
                #[cfg(feature = "desktop")]
                client.window.shape_device,
                #[cfg(feature = "desktop")]
                o.shape_manager,
                o.pointer,
                o.top,
                o.shell,
                o.layer,
                o.layer_shell,
                #[cfg(feature = "compact-shm")]
                o.drawer_output,
                o.surface,
                o.wm,
                o.seat,
                o.compositor,
                o.registry_done,
                o.registry,
            ] {
                if !obj.is_null() {
                    wl_proxy_destroy(obj)
                }
            }
            wl_display_disconnect(self.display)
        }
    }
}

// libwayland dispatches synchronously on the default queue. No handler
// recursively dispatches. Argument lifetimes end when this callback returns.
unsafe extern "C" fn dispatch(
    data: *const c_void,
    obj: Proxy,
    op: u32,
    _msg: *const c_void,
    args: *mut Arg,
) -> i32 {
    unsafe {
        let client = &*data.cast::<RefCell<Client>>();
        let Client {
            objects: o,
            window: w,
        } = &mut *client.borrow_mut();
        let arg = |i: usize| *args.add(i);
        #[cfg(feature = "compact-shm")]
        if obj == o.drawer_output {
            if op == 1 && arg(0).u & 1 != 0 && arg(3).i > 0 {
                o.refresh_mhz = arg(3).u;
            }
            return 0;
        }
        #[cfg(feature = "compact-shm")]
        if let Some(bg) = &mut o.backdrop {
            if obj == bg.layer {
                if op == 0 {
                    bg.configure(arg(0).u, arg(1).u, arg(2).u);
                } else {
                    w.close = true;
                }
                return 0;
            }
            if obj == o.pointer && bg.pointer_event(op, args, &mut w.close) {
                return 0;
            }
        }
        if w.shm.released(obj) {
            return 0;
        }
        #[cfg(feature = "ime")]
        if obj == w.ime.input {
            if w.ime.event(op, args, o.surface, &mut w.input) {
                w.actions.push(Action::Input);
                #[cfg(feature = "blink")]
                {
                    w.key_pressed = true;
                }
            }
            return 0;
        }
        #[cfg(feature = "fractional-scale")]
        if obj == w.scale.object && op == 0 {
            w.scale.preferred = arg(0).u.clamp(120, 480);
            return 0;
        }
        #[cfg(feature = "metrics")]
        if obj == w.presentation {
            w.monotonic = arg(0).u == libc::CLOCK_MONOTONIC as u32;
            return 0;
        } else if obj == w.feedback {
            if op == 1 || op == 2 {
                if op == 1 {
                    let sec = ((arg(0).u as u64) << 32) | arg(1).u as u64;
                    crate::launch_trace::feedback(
                        (sec as i64)
                            .saturating_mul(1_000_000_000)
                            .saturating_add(arg(2).u as i64),
                    );
                    eprintln!("trout_present {}.{:09} {}", sec, arg(2).u, arg(6).u);
                }
                if op == 2 {
                    crate::launch_trace::feedback(-1)
                }
                wl_proxy_destroy(obj);
                w.feedback = null_mut();
            }
            return 0;
        }
        #[cfg(feature = "repeat-sync")]
        if obj == w.repeat_sync {
            wl_proxy_destroy(obj);
            w.repeat_sync = null_mut();
            return 0;
        }
        #[cfg(feature = "dmabuf")]
        if obj == w.dma.manager {
            if op == 1 && arg(0).u == frames::XRGB && arg(1).u == 0 && arg(2).u == 0 {
                w.dma.linear = true;
            }
            return 0;
        }
        #[cfg(feature = "frame-channel")]
        if let Some(stream) = &mut w.stream
            && stream.event(obj, op, args, data)
        {
            return 0;
        }
        if obj == o.registry_done {
            wl_proxy_destroy(obj);
            o.registry_done = null_mut();
        } else if obj == w.frame {
            w.pacing.sample(arg(0).u);
            w.cancel_frame();
            if w.keyboard.pending_map.is_some() {
                w.keyboard.warm()
            }
        } else if obj == o.registry && op == 0 {
            let name = arg(1).s;
            #[cfg(feature = "fractional-scale")]
            if CStr::from_ptr(name) == c"wp_viewporter" && w.scale.viewporter.is_null() {
                let ty = &raw const wp_viewporter_interface;
                w.scale.viewporter = create(
                    obj,
                    0,
                    ty.cast(),
                    1,
                    &mut [arg(0), arg(1), Arg { u: 1 }, NEW],
                    data,
                )
                .unwrap_or(null_mut());
            }
            let (slot, ty, limit) = match CStr::from_ptr(name).to_bytes() {
                #[cfg(feature = "metrics")]
                b"wp_presentation" => {
                    (&mut w.presentation, &raw const wp_presentation_interface, 1)
                }
                #[cfg(feature = "fractional-scale")]
                b"wp_fractional_scale_manager_v1" => (
                    &mut w.scale.manager,
                    &raw const wp_fractional_scale_manager_v1_interface,
                    1,
                ),
                #[cfg(feature = "clipboard")]
                b"zwp_primary_selection_device_manager_v1" => (
                    &mut w.primary.manager,
                    &raw const zwp_primary_selection_device_manager_v1_interface,
                    1,
                ),
                #[cfg(feature = "clipboard")]
                b"wl_data_device_manager" => (
                    &mut w.clip.manager,
                    &raw const wl_data_device_manager_interface,
                    1,
                ),
                #[cfg(feature = "dmabuf")]
                b"zwp_linux_dmabuf_v1" if arg(2).u >= 3 => (
                    &mut w.dma.manager,
                    &raw const frames::zwp_linux_dmabuf_v1_interface,
                    3,
                ),
                b"wl_shm" => (&mut o.shm, &raw const wl_shm_interface, 1),
                #[cfg(feature = "compact-shm")]
                b"wp_viewporter" => (
                    &mut w.shm.crop.manager,
                    &raw const wp_viewporter_interface,
                    1,
                ),
                #[cfg(feature = "compact-shm")]
                b"wl_subcompositor" => (
                    &mut w.shm.crop.sub,
                    &raw const wl_subcompositor_interface,
                    1,
                ),
                #[cfg(feature = "ime")]
                b"zwp_text_input_manager_v3" => (
                    &mut w.ime.manager,
                    &raw const zwp_text_input_manager_v3_interface,
                    1,
                ),
                #[cfg(feature = "desktop")]
                b"wp_cursor_shape_manager_v1" => (
                    &mut o.shape_manager,
                    &raw const wp_cursor_shape_manager_v1_interface,
                    1,
                ),
                #[cfg(feature = "compact-shm")]
                b"wl_output" if o.drawer.is_some() => (
                    &mut o.drawer_output,
                    &raw const drawer::wl_output_interface,
                    1,
                ),
                b"wl_compositor" => (&mut o.compositor, &raw const wl_compositor_interface, 4),
                b"wl_seat" => (&mut o.seat, &raw const wl_seat_interface, 7),
                b"zwlr_layer_shell_v1" if o.drawer.is_some() => (
                    &mut o.layer_shell,
                    &raw const drawer::zwlr_layer_shell_v1_interface,
                    4,
                ),
                b"xdg_wm_base" => (&mut o.wm, &raw const xdg_wm_base_interface, 1),
                _ => return 0,
            };
            if slot.is_null() {
                let version = arg(2).u.min(limit);
                match create(
                    obj,
                    0,
                    ty.cast(),
                    version,
                    &mut [arg(0), arg(1), Arg { u: version }, NEW],
                    data,
                ) {
                    Ok(p) => *slot = p,
                    Err(_) => w.close = true,
                }
            }
        } else if obj == o.wm && op == 0 {
            send(obj, 3, &mut [arg(0)])
        } else if obj == o.layer && op == 1 {
            w.close = true;
        } else if (obj == o.shell || obj == o.layer) && op == 0 {
            if obj == o.layer {
                send(obj, 6, &mut [arg(0)]);
                let size = (arg(1).u, arg(2).u);
                if let Some(drawer) = o.drawer.take() {
                    let Some(target) = drawer.constrain(o, size.0, size.1) else {
                        eprintln!("drawer margins leave no usable area");
                        w.close = true;
                        return 0;
                    };
                    if target != size {
                        send(o.surface, 6, &mut []);
                        return 0;
                    }
                }
                w.pending = size;
            } else {
                send(obj, 4, &mut [arg(0)]);
            }
            #[cfg(feature = "fractional-scale")]
            {
                if w.scale.factor() == 120 {
                    w.size = w.pending;
                }
                w.scale.logical = w.pending;
                w.scale.changed = true;
            }
            #[cfg(not(feature = "fractional-scale"))]
            {
                w.size = w.pending;
            }
            #[cfg(feature = "metrics")]
            crate::launch_trace::stamp(2);
            w.configured = true;
        } else if obj == o.top {
            if op == 1 {
                #[cfg(feature = "desktop")]
                {
                    if w.configured {
                        w.close_requested = true
                    } else {
                        w.close = true
                    }
                }
                #[cfg(not(feature = "desktop"))]
                {
                    w.close = true
                }
            }
            if op == 0 {
                if arg(0).i > 0 {
                    w.pending.0 = arg(0)
                        .u
                        .max((2 * trout::appearance().width + 2 * trout::appearance().pad) as u32)
                }
                if arg(1).i > 0 {
                    w.pending.1 = arg(1)
                        .u
                        .max((trout::appearance().pitch + 2 * trout::appearance().pad) as u32)
                }
            }
        } else if obj == o.seat && op == 0 {
            if arg(0).u & 1 != 0 && o.pointer.is_null() {
                if let Ok(p) = create(
                    obj,
                    0,
                    (&raw const wl_pointer_interface).cast(),
                    wl_proxy_get_version(obj),
                    &mut [NEW],
                    data,
                ) {
                    o.pointer = p
                }
            } else if arg(0).u & 1 == 0 && !o.pointer.is_null() {
                w.pointer = (-1, -1);
                #[cfg(feature = "history")]
                w.gesture.bar.release();
                #[cfg(feature = "desktop")]
                {
                    if !w.shape_device.is_null() {
                        release(w.shape_device, 0, 1);

                        w.shape_device = null_mut();
                    }
                    w.pointer_serial = None;
                    w.hidden = false;
                }
                release(o.pointer, 1, 3);
                o.pointer = null_mut();
            }
            let present = arg(0).u & 2 != 0;
            if present && o.keyboard.is_null() {
                match create(
                    obj,
                    1,
                    (&raw const wl_keyboard_interface).cast(),
                    wl_proxy_get_version(obj),
                    &mut [NEW],
                    data,
                ) {
                    Ok(p) => o.keyboard = p,
                    Err(_) => w.close = true,
                }
            } else if !present && !o.keyboard.is_null() {
                release(o.keyboard, 0, 3);
                o.keyboard = null_mut();
                w.keyboard.leave();
                #[cfg(feature = "kitty-keyboard")]
                w.consumed.clear();
                {
                    w.focused = false;
                    w.actions.push(Action::Leave);
                }
            }
        } else if obj == o.pointer {
            #[cfg(feature = "desktop")]
            {
                if op == 0 {
                    w.pointer_serial = Some(arg(0).u);
                    w.pointer_icon = 0;
                    if w.shape_device.is_null() && !o.shape_manager.is_null() {
                        w.shape_device = create(
                            o.shape_manager,
                            1,
                            (&raw const wp_cursor_shape_device_v1_interface).cast(),
                            1,
                            &mut [NEW, Arg { obj: o.pointer }],
                            data,
                        )
                        .unwrap_or(null_mut());
                    }
                }

                if op <= 3 {
                    w.ui.pointer_changed = true;
                    if op == 1 {
                        w.pointer_serial = None;
                        w.hidden = false;
                    } else if w.hidden {
                        w.pointer_icon = 0;
                        w.hidden = false;
                    }
                }
            }
            #[cfg(feature = "fractional-scale")]
            let point = |v: i32| w.scale.pointer(v);
            #[cfg(not(feature = "fractional-scale"))]
            let point = |v: i32| v / 256;
            let event = match op {
                0 => {
                    w.pointer = (point(arg(2).i), point(arg(3).i));
                    return 0;
                }
                1 => {
                    w.actions.push(Action::PointerLeave(w.pointer));
                    w.pointer = (-1, -1);
                    return 0;
                }
                2 => {
                    w.pointer = (point(arg(1).i), point(arg(2).i));
                    Mouse::Move
                }
                3 => Mouse::Button(
                    match arg(2).u {
                        272 => 0,
                        273 => 2,
                        274 => 1,
                        _ => return 0,
                    },
                    arg(3).u != 0,
                ),
                4 if arg(1).u == 0 && arg(2).i != 0 => Mouse::Wheel(arg(2).i < 0),
                _ => return 0,
            };
            #[cfg(feature = "desktop")]
            if w.ui.closing() {
                w.actions
                    .push(Action::Pointer(w.pointer.0, w.pointer.1, event, false));
                return 0;
            }
            let shift = w
                .keyboard
                .state
                .as_ref()
                .is_some_and(|s| s.active(c"Shift"));
            if let Mouse::Wheel(up) = event
                && w.zoom_wheel(up, shift)
            {
                return 0;
            }
            #[cfg(all(feature = "links", feature = "clipboard"))]
            if matches!(event, Mouse::Button(0, true))
                && w.keyboard
                    .state
                    .as_ref()
                    .is_some_and(|s| s.active(c"Control"))
            {
                w.actions
                    .push(Action::Link(w.pointer.0, w.pointer.1, arg(0).u, shift));
                return 0;
            }
            if op == 3 {
                let alt = w.keyboard.state.as_ref().is_some_and(|s| s.active(c"Mod1"));
                w.actions.push(Action::Stamp(arg(0).u, arg(1).u, alt));
            }
            w.actions
                .push(Action::Pointer(w.pointer.0, w.pointer.1, event, shift));
        } else if obj == o.keyboard {
            // Compile before any consumer reads key symbols or modifier masks.
            // A fresh XKB state already has the all-zero modifier mask.
            if op == 3 || (op == 4 && (1..=4).any(|i| arg(i).u != 0)) {
                w.keyboard.materialize()
            }

            match op {
                1 => {
                    w.focused = true;
                    if !o.layer.is_null() {
                        // Allow compositor shortcuts and ordinary click-to-focus.
                        send(o.layer, 4, &mut [Arg { u: 2 }]);
                        send(o.surface, 6, &mut []);
                    }
                }
                2 => {
                    w.focused = false;
                    w.actions.push(Action::Leave)
                }
                #[cfg(feature = "blink")]
                3 if arg(3).u == 1 => w.key_pressed = true,
                _ => (),
            }
            if op == 3 && arg(3).u == 1 {
                #[cfg(feature = "desktop")]
                if w.ui.settings.hide
                    && !w.hidden
                    && !w.shape_device.is_null()
                    && let Some(serial) = w.pointer_serial
                    && w.keyboard
                        .state
                        .as_ref()
                        .is_some_and(|k| !matches!(k.sym(arg(2).u + 8), 0xffe1..=0xffee))
                {
                    send(
                        o.pointer,
                        0,
                        &mut [
                            Arg { u: serial },
                            Arg { obj: null_mut() },
                            Arg { i: 0 },
                            Arg { i: 0 },
                        ],
                    );
                    w.hidden = true;
                    w.ui.pointer_changed = true;
                }
                w.press(arg(2).u, arg(0).u);
                return 0;
            }
            let k = &mut w.keyboard;
            match op {
                0 => {
                    let file = File::from_raw_fd(arg(1).i);
                    k.cancel_input();
                    if arg(0).u == 0 {
                        k.state = None;
                        k.pending_map = None;
                        return 0;
                    }
                    let n = arg(2).u as usize;
                    if arg(0).u == 1 && (1..=8 << 20).contains(&n) {
                        let mut bytes = Vec::new();
                        if bytes.try_reserve_exact(n).is_ok() {
                            bytes.resize(n, 0);
                        }
                        if bytes.len() == n && file.read_exact_at(&mut bytes, 0).is_ok() {
                            k.pending_map = Some(bytes);
                        }
                    }
                    if k.pending_map.is_none() {
                        eprintln!("trout: could not read Wayland keymap")
                    }
                }
                2 => {
                    #[cfg(feature = "kitty-keyboard")]
                    w.consumed.clear();
                    k.leave()
                }
                3 => {
                    let key = arg(2).u;
                    #[cfg(feature = "kitty-keyboard")]
                    if let Some(i) = w.consumed.iter().position(|&v| v == key) {
                        w.consumed.swap_remove(i);
                        return 0;
                    }
                    if k.repeat.is_some_and(|(code, _)| key == code) {
                        k.repeat = None
                    }
                    #[cfg(feature = "kitty-keyboard")]
                    if let Some(s) = &k.state {
                        crate::kitty_keys::encode(
                            s,
                            key.saturating_add(8),
                            k.flags,
                            3,
                            &mut w.input,
                        );
                    }
                }
                4 => {
                    if let Some(s) = &mut k.state {
                        s.update(arg(1).u, arg(2).u, arg(3).u, arg(4).u);
                    }
                }
                5 => {
                    k.rate = arg(0).i;
                    k.delay = arg(1).i;
                    k.repeat = None
                }
                _ => (),
            }
        } else {
            #[cfg(feature = "clipboard")]
            {
                w.clip.event(obj, op, args);
                w.primary.event(obj, op, args);
            }
        }
    }
    0
}
#[test]
#[ignore = "opens a window and reads the compositor keymap"]
fn live_keyboard() {
    let conn = Connection::open(crate::Backend::preferred()).unwrap();
    conn.roundtrip().unwrap();
    conn.roundtrip().unwrap();
    let mut win = conn.pending().unwrap();
    let mut bytes = vec![];
    let first = std::time::Instant::now();
    win.keyboard.press(28, false, &mut bytes, true);
    eprintln!("early key handling {:?}", first.elapsed());
    assert!(win.keyboard.state.is_some());
    assert!(win.keyboard.pending_map.is_none());
    let warm = std::time::Instant::now();
    win.keyboard.warm();
    eprintln!("repeated keyboard initialization {:?}", warm.elapsed());
    win.keyboard.press(103, false, &mut bytes, true);
    win.keyboard.press(103, true, &mut bytes, true);
    assert_eq!(bytes, b"\r\x1b[A\x1bOA");
}

impl Window {
    #[cfg(feature = "desktop")]
    pub fn confirm(&mut self, request: crate::ui::Confirm) {
        self.keyboard.repeat = None;
        self.ui.ask(request);
        self.capture = true;
    }
    pub fn ready(&self) -> bool {
        if self.shm.blocked() {
            return false;
        }
        self.resized || self.frame.is_null()
    }
    pub fn cancel_frame(&mut self) {
        if !self.frame.is_null() {
            unsafe { wl_proxy_destroy(self.frame) }
            self.frame = null_mut();
        }
    }
    #[cfg(feature = "desktop")]
    pub fn title(&self, value: &str) {
        if self.top.is_null() {
            return;
        }
        if let Ok(title) = std::ffi::CString::new(if value.is_empty() { "trout" } else { value }) {
            unsafe {
                send(self.top, 2, &mut [Arg { s: title.as_ptr() }]);
            }
        }
    }
    fn new() -> Self {
        Self {
            #[cfg(feature = "desktop")]
            ui: Default::default(),
            #[cfg(feature = "desktop")]
            capture: false,
            #[cfg(feature = "fractional-scale")]
            scale: Default::default(),
            #[cfg(feature = "desktop")]
            top: null_mut(),
            #[cfg(feature = "desktop")]
            pointer_serial: None,
            #[cfg(feature = "desktop")]
            hidden: false,
            #[cfg(feature = "desktop")]
            shape_device: null_mut(),
            #[cfg(feature = "desktop")]
            pointer_icon: 0,
            #[cfg(feature = "clipboard")]
            clip: Default::default(),
            #[cfg(feature = "clipboard")]
            primary: clipboard::Clipboard::primary(),
            gesture: Default::default(),
            shm: Default::default(),
            pacing: FrameClock::default(),
            #[cfg(feature = "metrics")]
            presentation: null_mut(),
            #[cfg(feature = "metrics")]
            feedback: null_mut(),
            #[cfg(feature = "metrics")]
            monotonic: false,
            #[cfg(feature = "repeat-sync")]
            repeat_sync: null_mut(),
            #[cfg(feature = "repeat-sync")]
            repeat_request: None,
            #[cfg(feature = "frame-channel")]
            stream: None,
            #[cfg(feature = "dmabuf")]
            dma: Default::default(),
            frame: null_mut(),
            resized: false,
            #[cfg(feature = "ime")]
            ime: Default::default(),
            focused: false,
            zoom_target: None,
            #[cfg(feature = "kitty-keyboard")]
            consumed: vec![],
            #[cfg(feature = "blink")]
            key_pressed: false,
            actions: vec![],
            pointer: (0, 0),
            anchor: None,
            held: 0,
            size: (
                (800 + 2 * trout::appearance().pad) as u32,
                (24 * trout::appearance().pitch + 2 * trout::appearance().pad) as u32,
            ),
            pending: (
                (800 + 2 * trout::appearance().pad) as u32,
                (24 * trout::appearance().pitch + 2 * trout::appearance().pad) as u32,
            ),
            configured: false,
            #[cfg(feature = "compact-shm")]
            reveal: None,
            close: false,
            #[cfg(feature = "desktop")]
            close_requested: false,
            keyboard: Keyboard::new(),
            input: vec![],
            application: false,
        }
    }
}

#[derive(Default)]
pub struct FrameClock {
    #[cfg(feature = "phase-clock")]
    phase: Option<std::time::Instant>,
    last: Option<u32>,
    micros: u64,
}
impl FrameClock {
    fn sample(&mut self, stamp: u32) {
        #[cfg(feature = "phase-clock")]
        {
            self.phase = Some(std::time::Instant::now())
        }
        let Some(last) = self.last.replace(stamp) else {
            return;
        };
        let dt = stamp.wrapping_sub(last);
        if (4..=50).contains(&dt) {
            let sample = u64::from(dt) * 1000;
            self.micros = if self.micros == 0 {
                sample
            } else {
                (3 * self.micros + sample) / 4
            };
        }
    }
    pub fn deadline(&self) -> u64 {
        let cap = self.budget();
        #[cfg(feature = "phase-clock")]
        if let Some(t) = self.phase
            && self.micros > 0
        {
            let elapsed = t.elapsed().as_micros() as u64;
            if elapsed < self.micros * 2 {
                return cap.min((self.micros - elapsed % self.micros).saturating_sub(1200));
            }
        }
        cap
    }
    pub fn budget(&self) -> u64 {
        if self.micros == 0 {
            4000
        } else {
            (self.micros / 4).clamp(1000, 4000)
        }
    }
}
#[test]
fn callback_clock_handles_wrap_and_idle() {
    let mut clock = FrameClock::default();
    clock.sample(u32::MAX - 3);
    clock.sample(4);
    assert_eq!(clock.budget(), 2000);
    clock.sample(1000);
    assert_eq!(clock.budget(), 2000);
    clock.sample(1016);
    assert_eq!(clock.budget(), 2500);
}

#[cfg(all(test, feature = "repeat-sync"))]
#[test]
#[ignore = "opens a window for wl_display.sync"]
fn live_repeat_barrier() {
    let conn = Connection::open(crate::Backend::preferred()).unwrap();
    conn.roundtrip().unwrap();
    {
        let mut w = conn.pending().unwrap();
        w.keyboard.repeat = Some((28, std::time::Instant::now()));
        assert_eq!(conn.repeat_tick(&mut w).unwrap(), -1);
        let sync = w.repeat_sync;
        assert!(!sync.is_null());
        assert_eq!(conn.repeat_tick(&mut w).unwrap(), -1);
        assert_eq!(sync, w.repeat_sync);
        w.keyboard.leave();
    }
    conn.roundtrip().unwrap();
    {
        let mut w = conn.pending().unwrap();
        assert!(w.repeat_sync.is_null());
        assert_eq!(conn.repeat_tick(&mut w).unwrap(), -1);
        assert!(w.input.is_empty());
        w.keyboard.repeat = Some((28, std::time::Instant::now()));
        conn.repeat_tick(&mut w).unwrap();
    }
    for _ in 0..2 {
        conn.roundtrip().unwrap();
        let mut w = conn.pending().unwrap();
        conn.repeat_tick(&mut w).unwrap();
        if !w.input.is_empty() {
            break;
        }
    }
    assert_eq!(conn.pending().unwrap().input, b"\r");
}
