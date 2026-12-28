//! One bounded desktop request at a time, outside the PTY and rendering loop.
use std::{
    ffi::{CString, c_char, c_void},
    ptr::null_mut,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Desktop {
    last: Option<Instant>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Desktop {
    pub fn notify(&mut self, title: String, body: String) {
        if self
            .last
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            || self.worker.as_ref().is_some_and(|w| !w.is_finished())
        {
            return;
        }
        self.last = Some(Instant::now());
        self.worker = std::thread::Builder::new()
            .name("trout-notify".into())
            .spawn(move || {
                if !send(&title, &body) {
                    eprintln!("trout: desktop notification unavailable")
                }
            })
            .ok();
    }
}

type Handle = *mut c_void;
crate::optional::library!(Gio, c"libgio-2.0.so.0", {
    g_bus_get_sync: unsafe extern "C" fn(bus: i32, cancel: Handle, error: Handle) -> Handle,
    g_dbus_connection_call_sync: unsafe extern "C" fn(
        bus: Handle,
        name: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        method: *const c_char,
        parameters: Handle,
        reply_type: Handle,
        flags: i32,
        timeout: i32,
        cancel: Handle,
        error: Handle,
    ) -> Handle,
    g_variant_new: unsafe extern "C" fn(format: *const c_char, ...) -> Handle,
    g_variant_unref: unsafe extern "C" fn(v: Handle),
    g_object_unref: unsafe extern "C" fn(v: Handle),
});

fn send(title: &str, body: &str) -> bool {
    let Some(&Gio {
        g_bus_get_sync,
        g_dbus_connection_call_sync,
        g_variant_new,
        g_variant_unref,
        g_object_unref,
    }) = Gio::get()
    else {
        return false;
    };
    let summary = if title.is_empty() {
        "Trout".into()
    } else {
        format!("Trout — {title}")
    };
    let Ok(summary) = CString::new(summary) else {
        return false;
    };
    let Ok(body) = CString::new(
        body.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;"),
    ) else {
        return false;
    };
    // G_BUS_TYPE_SESSION. GVariant copies the UTF-8 strings, null builders
    // produce empty actions and hints. The call consumes the floating tuple.
    unsafe {
        let bus = g_bus_get_sync(2, null_mut(), null_mut());
        if bus.is_null() {
            return false;
        }
        let name = c"org.freedesktop.Notifications".as_ptr();
        let params = g_variant_new(
            c"(susssasa{sv}i)".as_ptr(),
            c"Trout".as_ptr(),
            0u32,
            c"trout".as_ptr(),
            summary.as_ptr(),
            body.as_ptr(),
            null_mut::<c_void>(),
            null_mut::<c_void>(),
            -1i32,
        );
        let reply = g_dbus_connection_call_sync(
            bus,
            name,
            c"/org/freedesktop/Notifications".as_ptr(),
            name,
            c"Notify".as_ptr(),
            params,
            null_mut(),
            0,
            1500,
            null_mut(),
            null_mut(),
        );
        g_object_unref(bus);
        if reply.is_null() {
            return false;
        }
        g_variant_unref(reply);
        true
    }
}
