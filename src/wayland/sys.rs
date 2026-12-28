//! libwayland-client ABI. No protocol objects cross threads.
use std::ffi::{c_char, c_void};
pub type Proxy = *mut c_void;
pub type Interface = *const c_void;
#[repr(C)]
#[derive(Clone, Copy)]
pub union Arg {
    pub u: u32,
    pub i: i32,
    pub s: *const c_char,
    pub obj: Proxy,
}
pub type Dispatch = unsafe extern "C" fn(*const c_void, Proxy, u32, *const c_void, *mut Arg) -> i32;
#[link(name = "wayland-client")]
unsafe extern "C" {
    #[cfg(feature = "metrics")]
    pub static wp_presentation_interface: u8;
    #[cfg(feature = "metrics")]
    pub static wp_presentation_feedback_interface: u8;
    pub static wl_registry_interface: u8;
    pub static wl_compositor_interface: u8;
    pub static wl_surface_interface: u8;
    pub static wl_callback_interface: u8;
    pub static wl_seat_interface: u8;
    pub static wl_keyboard_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static zwp_primary_selection_device_manager_v1_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static zwp_primary_selection_device_v1_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static zwp_primary_selection_source_v1_interface: u8;
    #[cfg(feature = "ime")]
    pub static zwp_text_input_manager_v3_interface: u8;
    #[cfg(feature = "ime")]
    pub static zwp_text_input_v3_interface: u8;
    pub static xdg_wm_base_interface: u8;
    pub static xdg_surface_interface: u8;
    pub static xdg_toplevel_interface: u8;
    pub fn wl_display_connect(name: *const c_char) -> Proxy;
    pub fn wl_display_disconnect(display: Proxy);
    pub fn wl_display_get_fd(display: Proxy) -> i32;
    #[cfg(test)]
    pub fn wl_display_roundtrip(display: Proxy) -> i32;
    pub fn wl_display_dispatch(display: Proxy) -> i32;
    pub fn wl_display_dispatch_pending(display: Proxy) -> i32;
    pub fn wl_display_flush(display: Proxy) -> i32;
    pub fn wl_display_prepare_read(display: Proxy) -> i32;
    pub fn wl_display_cancel_read(display: Proxy);
    pub fn wl_display_read_events(display: Proxy) -> i32;
    pub fn wl_proxy_get_version(obj: Proxy) -> u32;
    pub fn wl_proxy_add_dispatcher(
        obj: Proxy,
        dispatch: Dispatch,
        data: *const c_void,
        user: Proxy,
    ) -> i32;
    pub fn wl_proxy_marshal_array_flags(
        obj: Proxy,
        op: u32,
        interface: Interface,
        version: u32,
        flags: u32,
        args: *mut Arg,
    ) -> Proxy;
    pub fn wl_proxy_destroy(obj: Proxy);
}

unsafe extern "C" {
    pub static wl_pointer_interface: u8;
    #[cfg(feature = "desktop")]
    pub static wp_cursor_shape_manager_v1_interface: u8;
    #[cfg(feature = "desktop")]
    pub static wp_cursor_shape_device_v1_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static wl_data_device_manager_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static wl_data_device_interface: u8;
    #[cfg(feature = "clipboard")]
    pub static wl_data_source_interface: u8;
}

unsafe extern "C" {
    pub static wl_shm_interface: u8;
    pub static wl_shm_pool_interface: u8;
    pub static wl_buffer_interface: u8;
}

#[cfg(feature = "compact-shm")]
unsafe extern "C" {
    pub static wl_subcompositor_interface: u8;
    pub static wl_subsurface_interface: u8;
    pub static wl_region_interface: u8;
}
#[cfg(feature = "fractional-scale")]
unsafe extern "C" {
    pub static wp_fractional_scale_manager_v1_interface: u8;
    pub static wp_fractional_scale_v1_interface: u8;
}
#[cfg(any(feature = "fractional-scale", feature = "compact-shm"))]
unsafe extern "C" {
    pub static wp_viewporter_interface: u8;
    pub static wp_viewport_interface: u8;
}
