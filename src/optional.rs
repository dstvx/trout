//! Load optional desktop libraries on first use. Function pointers and
//! callbacks (including GLib worker threads) have process lifetime.
macro_rules! library {
    ($api:ident, $soname:literal, { $($(#[$meta:meta])* $name:ident : $signature:ty),+ $(,)? }) => {
        struct $api { $( $(#[$meta])* $name: $signature, )+ }
        impl $api {
            fn get() -> Option<&'static Self> {
                static API: std::sync::OnceLock<Option<$api>> = std::sync::OnceLock::new();
                API.get_or_init(|| {
                    // SAFETY: the declarations at each invocation give the C ABI
                    // of the named functions for this specific library version.
                    unsafe {
                        let lib = libc::dlopen($soname.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW);
                        if lib.is_null() { return None }
                        Some($api {
                            $($(#[$meta])* $name: {
                                let ptr = libc::dlsym(lib, concat!(stringify!($name), "\0").as_ptr().cast());
                                if ptr.is_null() { return None }
                                std::mem::transmute::<*mut std::ffi::c_void, $signature>(ptr)
                            },)+
                        })
                    }
                }).as_ref()
            }
        }
    };
}
pub(crate) use library;
