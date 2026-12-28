//! Wayland reports the preferred scale in 120ths. Only buffer coordinates
//! are physical. The configured window and pointer stay in surface units.
use super::*;
#[derive(Default)]
pub(super) struct Scale {
    pub manager: Proxy,
    pub viewporter: Proxy,
    pub object: Proxy,
    pub viewport: Proxy,
    pub preferred: u32,
    pub applied: u32,
    pub logical: (u32, u32),
    pub changed: bool,
}
impl Scale {
    pub unsafe fn init(
        &mut self,
        surface: Proxy,
        data: *const c_void,
        existing: Proxy,
    ) -> Result<()> {
        if self.manager.is_null() || self.viewporter.is_null() {
            return Ok(());
        }
        unsafe {
            self.object = create(
                self.manager,
                1,
                (&raw const wp_fractional_scale_v1_interface).cast(),
                1,
                &mut [NEW, Arg { obj: surface }],
                data,
            )?;
            if existing.is_null() {
                self.viewport = create(
                    self.viewporter,
                    1,
                    (&raw const wp_viewport_interface).cast(),
                    1,
                    &mut [NEW, Arg { obj: surface }],
                    data,
                )?;
            }
        }
        Ok(())
    }
    pub fn factor(&self) -> u32 {
        if self.applied == 0 { 120 } else { self.applied }
    }
    pub fn pointer(&self, fixed: i32) -> i32 {
        ((fixed as i64 * self.factor() as i64).div_euclid(120 * 256)) as i32
    }
}
impl Drop for Scale {
    fn drop(&mut self) {
        for p in [self.object, self.viewport, self.manager, self.viewporter] {
            if !p.is_null() {
                unsafe { wl_proxy_destroy(p) }
            }
        }
    }
}
impl Window {
    pub fn apply_scale(&mut self) -> bool {
        let logical = self.scale.logical;
        if logical.0 == 0 || logical.1 == 0 {
            return false;
        }
        let scale = self.scale.preferred.max(120);
        let changed = self.scale.factor() != scale;
        if changed {
            self.scale.applied = scale;
            trout::set_scale(scale as usize);
            self.pointer = (-1, -1);
            #[cfg(feature = "desktop")]
            {
                self.ui.pointer_changed = true;
            }
        }
        if self.scale.changed || changed {
            self.scale.changed = false;
            let px = |n: u32| ((n as u64 * scale as u64 + 60) / 120).min(65536) as u32;
            let a = trout::appearance();
            self.size = (
                px(logical.0).max((2 * a.width + 2 * a.pad) as u32),
                px(logical.1).max((a.pitch + 2 * a.pad) as u32),
            );
            if !self.scale.viewport.is_null() {
                unsafe {
                    send(
                        self.scale.viewport,
                        2,
                        &mut [Arg { u: logical.0 }, Arg { u: logical.1 }],
                    );
                }
            }
        }
        changed
    }
}
#[test]
fn scale_and_pointer_agree() {
    let mut win = Window::new();
    win.scale.logical = (800, 600);
    win.scale.preferred = 150;
    assert!(win.apply_scale());
    assert_eq!(win.size, (1000, 750));
    assert_eq!(win.scale.pointer(256 * 400), 500);
    assert_eq!(trout::appearance().half_px, 40);
    win.scale.preferred = 120;
    win.apply_scale();
    assert_eq!(win.size, (800, 600));
    assert_eq!(trout::appearance().half_px, 32);
}
