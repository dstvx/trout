//! Minimal ownership boundary for system libxkbcommon. State owns its keymap.
use std::ffi::{CStr, c_char, c_void};
type Handle = *mut c_void;
// Keep a single set of C signatures for both linkage modes. The context
// constructor checks availability before the first call into either table.
macro_rules! bindings {
    ($api:ident, { $( $(#[$meta:meta])* fn $name:ident($($arg:ident:$ty:ty),* $(,)?) $(-> $ret:ty)?; )* }) => {
        #[cfg(not(feature="lazy-xkb"))]
        #[link(name="xkbcommon")]
        unsafe extern "C" {
            $( $(#[$meta])* fn $name($($arg:$ty),*) $(-> $ret)?; )*
        }
        #[cfg(feature="lazy-xkb")]
        crate::optional::library!($api,c"libxkbcommon.so.0",{
            $( $(#[$meta])* $name:unsafe extern "C" fn($($ty),*) $(-> $ret)? ),*
        });
        $(
            #[cfg(feature="lazy-xkb")]
            $(#[$meta])*
            unsafe fn $name($($arg:$ty),*) $(-> $ret)? {
                let api=$api::get().expect("XKB table unavailable");
                unsafe{(api.$name)($($arg),*)}
            }
        )*
    };
}
bindings!(KeyboardApi, {
    fn xkb_context_new(flags: u32) -> Handle;
    fn xkb_context_unref(c: Handle);
    fn xkb_keymap_new_from_buffer(
        c: Handle,
        bytes: *const u8,
        len: usize,
        format: i32,
        flags: u32,
    ) -> Handle;
    fn xkb_keymap_unref(m: Handle);
    fn xkb_state_new(m: Handle) -> Handle;
    fn xkb_state_unref(s: Handle);
    fn xkb_state_get_keymap(s: Handle) -> Handle;
    fn xkb_keymap_key_repeats(m: Handle, key: u32) -> i32;
    fn xkb_state_key_get_one_sym(s: Handle, key: u32) -> u32;
    fn xkb_state_key_get_utf8(s: Handle, key: u32, buf: *mut u8, n: usize) -> i32;
    fn xkb_state_mod_name_is_active(s: Handle, name: *const c_char, components: u32) -> i32;
    fn xkb_state_update_mask(s: Handle, a: u32, b: u32, c: u32, d: u32, e: u32, f: u32) -> u32;
    #[cfg(feature = "kitty-keyboard")]
    fn xkb_keymap_key_get_syms_by_level(
        m: Handle,
        key: u32,
        layout: u32,
        level: u32,
        syms: *mut *const u32,
    ) -> i32;
    #[cfg(feature = "kitty-keyboard")]
    fn xkb_state_key_get_layout(s: Handle, key: u32) -> u32;
    #[cfg(any(feature = "kitty-keyboard", feature = "desktop"))]
    fn xkb_keysym_to_utf32(sym: u32) -> u32;
    #[cfg(test)]
    fn xkb_keymap_new_from_names(c: Handle, names: *const *const c_char, flags: u32) -> Handle;
});
fn context<T>(make: impl FnOnce(Handle) -> Option<T>) -> Option<T> {
    #[cfg(feature = "lazy-xkb")]
    KeyboardApi::get()?;
    unsafe {
        let c = xkb_context_new(0);
        if c.is_null() {
            return None;
        }
        let result = make(c);
        xkb_context_unref(c);
        result
    }
}
pub struct State(Handle);
impl State {
    fn take(map: Handle) -> Option<Self> {
        if map.is_null() {
            return None;
        }
        unsafe {
            let state = xkb_state_new(map);
            xkb_keymap_unref(map);
            if state.is_null() {
                None
            } else {
                Some(Self(state))
            }
        }
    }
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let data = data.strip_suffix(&[0]).unwrap_or(data);
        context(|c| {
            Self::take(unsafe { xkb_keymap_new_from_buffer(c, data.as_ptr(), data.len(), 1, 0) })
        })
    }
    #[cfg(test)]
    pub fn us() -> Self {
        Self::layout(c"us")
    }
    #[cfg(test)]
    pub fn layout(layout: &CStr) -> Self {
        let mut names = [std::ptr::null(); 5];
        names[2] = layout.as_ptr();
        context(|c| Self::take(unsafe { xkb_keymap_new_from_names(c, names.as_ptr(), 0) })).unwrap()
    }
    pub fn update(&mut self, down: u32, latched: u32, locked: u32, group: u32) {
        unsafe {
            xkb_state_update_mask(self.0, down, latched, locked, 0, 0, group);
        }
    }
    pub fn active(&self, name: &CStr) -> bool {
        unsafe { xkb_state_mod_name_is_active(self.0, name.as_ptr(), 8) > 0 }
    }
    pub fn repeats(&self, key: u32) -> bool {
        unsafe { xkb_keymap_key_repeats(xkb_state_get_keymap(self.0), key) > 0 }
    }
    pub fn sym(&self, key: u32) -> u32 {
        unsafe { xkb_state_key_get_one_sym(self.0, key) }
    }
    pub fn text<'a>(&self, key: u32, buf: &'a mut [u8; 128]) -> &'a str {
        let n = unsafe { xkb_state_key_get_utf8(self.0, key, buf.as_mut_ptr(), buf.len()) };
        buf.get(..n as usize)
            .and_then(|s| std::str::from_utf8(s).ok())
            .unwrap_or_default()
    }
    #[cfg(feature = "kitty-keyboard")]
    pub fn base(&self, key: u32) -> u32 {
        self.level_zero(key, unsafe { xkb_state_key_get_layout(self.0, key) })
    }
    #[cfg(feature = "kitty-keyboard")]
    pub fn level_zero(&self, key: u32, layout: u32) -> u32 {
        unsafe {
            let mut syms = std::ptr::null();
            let n = xkb_keymap_key_get_syms_by_level(
                xkb_state_get_keymap(self.0),
                key,
                layout,
                0,
                &mut syms,
            );
            if n > 0 && !syms.is_null() {
                *syms
            } else {
                self.sym(key)
            }
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        unsafe { xkb_state_unref(self.0) }
    }
}
#[cfg(any(feature = "kitty-keyboard", feature = "desktop"))]
pub fn unicode(sym: u32) -> u32 {
    #[cfg(feature = "lazy-xkb")]
    if KeyboardApi::get().is_none() {
        return 0;
    }
    unsafe { xkb_keysym_to_utf32(sym) }
}

#[cfg(feature = "compose")]
pub mod compose {
    use super::*;
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    bindings!(ComposeApi, {
        fn xkb_compose_table_new_from_locale(c: Handle, s: *const c_char, flags: u32) -> Handle;
        fn xkb_compose_table_unref(t: Handle);
        fn xkb_compose_state_new(t: Handle, flags: u32) -> Handle;
        fn xkb_compose_state_unref(s: Handle);
        fn xkb_compose_state_reset(s: Handle);
        fn xkb_compose_state_feed(s: Handle, sym: u32) -> i32;
        fn xkb_compose_state_get_status(s: Handle) -> i32;
        fn xkb_compose_state_get_utf8(s: Handle, out: *mut u8, size: usize) -> i32;
    });
    pub struct State(Handle);
    impl State {
        pub fn new(locale: &std::ffi::OsStr) -> Option<Self> {
            #[cfg(feature = "lazy-xkb")]
            ComposeApi::get()?;
            let locale = CString::new(locale.as_bytes()).ok()?;
            context(|c| unsafe {
                let table = xkb_compose_table_new_from_locale(c, locale.as_ptr(), 0);
                if table.is_null() {
                    return None;
                }
                let p = xkb_compose_state_new(table, 0);
                xkb_compose_table_unref(table);
                if p.is_null() { None } else { Some(Self(p)) }
            })
        }
        pub fn reset(&mut self) {
            unsafe { xkb_compose_state_reset(self.0) }
        }
        pub fn feed(&mut self, sym: u32, out: &mut Vec<u8>) -> bool {
            unsafe {
                xkb_compose_state_feed(self.0, sym);
                match xkb_compose_state_get_status(self.0) {
                    1 => true,
                    2 => {
                        let mut buf = [0u8; 256];
                        let n = xkb_compose_state_get_utf8(self.0, buf.as_mut_ptr(), buf.len());
                        if let Some(bytes) = buf.get(..n as usize) {
                            out.extend(bytes)
                        }
                        self.reset();
                        true
                    }
                    3 => {
                        self.reset();
                        true
                    }
                    _ => false,
                }
            }
        }
    }
    impl Drop for State {
        fn drop(&mut self) {
            unsafe { xkb_compose_state_unref(self.0) }
        }
    }
}
// Standard XKB keysyms used by this terminal.
#[allow(non_upper_case_globals, dead_code)]
pub mod keysyms {
    pub const KEY_Alt_L: u32 = 0xffe9;
    pub const KEY_Alt_R: u32 = 0xffea;
    pub const KEY_BackSpace: u32 = 0xff08;
    pub const KEY_C: u32 = 0x0043;
    pub const KEY_Control_L: u32 = 0xffe3;
    pub const KEY_Control_R: u32 = 0xffe4;
    pub const KEY_Delete: u32 = 0xffff;
    pub const KEY_Down: u32 = 0xff54;
    pub const KEY_End: u32 = 0xff57;
    pub const KEY_Escape: u32 = 0xff1b;
    pub const KEY_F1: u32 = 0xffbe;
    pub const KEY_F12: u32 = 0xffc9;
    pub const KEY_F2: u32 = 0xffbf;
    pub const KEY_F3: u32 = 0xffc0;
    pub const KEY_F4: u32 = 0xffc1;
    pub const KEY_F5: u32 = 0xffc2;
    pub const KEY_Home: u32 = 0xff50;
    pub const KEY_ISO_Left_Tab: u32 = 0xfe20;
    pub const KEY_Insert: u32 = 0xff63;
    pub const KEY_KP_0: u32 = 0xffb0;
    pub const KEY_KP_9: u32 = 0xffb9;
    pub const KEY_KP_Delete: u32 = 0xff9f;
    pub const KEY_KP_Down: u32 = 0xff99;
    pub const KEY_KP_End: u32 = 0xff9c;
    pub const KEY_KP_Enter: u32 = 0xff8d;
    pub const KEY_KP_Home: u32 = 0xff95;
    pub const KEY_KP_Insert: u32 = 0xff9e;
    pub const KEY_KP_Left: u32 = 0xff96;
    pub const KEY_KP_Page_Down: u32 = 0xff9b;
    pub const KEY_KP_Page_Up: u32 = 0xff9a;
    pub const KEY_KP_Right: u32 = 0xff98;
    pub const KEY_KP_Up: u32 = 0xff97;
    pub const KEY_Left: u32 = 0xff51;
    pub const KEY_Page_Down: u32 = 0xff56;
    pub const KEY_Page_Up: u32 = 0xff55;
    pub const KEY_Return: u32 = 0xff0d;
    pub const KEY_Right: u32 = 0xff53;
    pub const KEY_Shift_L: u32 = 0xffe1;
    pub const KEY_Shift_R: u32 = 0xffe2;
    pub const KEY_Super_L: u32 = 0xffeb;
    pub const KEY_Super_R: u32 = 0xffec;
    pub const KEY_Tab: u32 = 0xff09;
    pub const KEY_Up: u32 = 0xff52;
    pub const KEY_V: u32 = 0x0056;
    pub const KEY_c: u32 = 0x0063;
    pub const KEY_v: u32 = 0x0076;
}
