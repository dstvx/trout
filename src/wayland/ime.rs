//! Version 1 of zwp_text_input_v3. The foreground process owns editable text,
//! so we do not advertise surrounding text or synthesize destructive edits.
use super::*;
use trout::Screen;

#[derive(Default)]
struct Batch {
    text: String,
    range: (i32, i32),
    commit: String,
}

#[derive(Default)]
pub(crate) struct Ime {
    pub(super) manager: Proxy,
    pub(super) input: Proxy,
    entered: bool,
    serial: u32,
    stale: bool,
    sent: Option<(usize, usize, usize)>,
    pending: Batch,
    current: Batch,
}
impl Ime {
    pub(super) unsafe fn init(&mut self, seat: Proxy, data: *const c_void) -> io::Result<()> {
        if !self.manager.is_null() && !seat.is_null() {
            self.input = unsafe {
                create(
                    self.manager,
                    1,
                    (&raw const zwp_text_input_v3_interface).cast(),
                    1,
                    &mut [NEW, Arg { obj: seat }],
                    data,
                )?
            };
        }
        Ok(())
    }
    pub(super) fn destroy(&mut self) {
        for p in [self.input, self.manager] {
            if !p.is_null() {
                unsafe { wl_proxy_destroy(p) }
            }
        }
    }
    pub(super) unsafe fn event(
        &mut self,
        op: u32,
        args: *mut Arg,
        surface: Proxy,
        out: &mut Vec<u8>,
    ) -> bool {
        // Event strings live only until dispatch returns.
        let arg = |i| unsafe { *args.add(i) };
        let string = || {
            let p = unsafe { arg(0).s };
            if p.is_null() {
                return String::new();
            }
            unsafe { CStr::from_ptr(p) }
                .to_str()
                .ok()
                .filter(|v| v.len() <= 4000)
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        };
        match op {
            0 | 1 => {
                self.entered = op == 0 && unsafe { arg(0).obj } == surface;
                self.sent = None;
                self.stale = false;
                self.pending = Batch::default();
                self.current = Batch::default();
            }
            _ if !self.entered => (),
            2 => {
                self.pending.text = string();
                self.pending.range = unsafe { (arg(1).i, arg(2).i) };
            }
            3 => self.pending.commit = string(),
            5 => {
                self.stale = unsafe { arg(0).u } != self.serial;
                self.current = std::mem::take(&mut self.pending);
                let commit = std::mem::take(&mut self.current.commit);
                if !commit.is_empty() && out.len() + commit.len() <= 1 << 20 {
                    out.extend(commit.as_bytes());
                    return true;
                }
            }
            _ => (),
        }
        false
    }
    pub fn sync(&mut self, s: &mut Screen) -> bool {
        if self.input.is_null() {
            return false;
        }
        let draw = s.set_preedit(&self.current.text, self.current.range);
        let pos = (s.ime_column(), s.y, trout::appearance().half_px);
        if self.entered && !self.stale && self.sent != Some(pos) {
            let ui = trout::appearance();
            let w = trout::appearance().width;
            unsafe {
                if self.sent.is_none() {
                    send(self.input, 1, &mut []); // enable
                    send(self.input, 5, &mut [Arg { u: 0 }, Arg { u: 13 }]); // terminal
                }
                send(
                    self.input,
                    6,
                    &mut [
                        Arg {
                            i: trout::logical_px(ui.pad + pos.0 * w),
                        },
                        Arg {
                            i: trout::logical_px(ui.pad + pos.1 * ui.pitch),
                        },
                        Arg {
                            i: trout::logical_px(w),
                        },
                        Arg {
                            i: trout::logical_px(ui.pitch),
                        },
                    ],
                );
                send(self.input, 7, &mut []);
            }
            self.serial = self.serial.wrapping_add(1);
            self.sent = Some(pos);
        }
        draw
    }
}

#[test]
fn done_is_atomic_and_leave_discards_pending_text() {
    let mut ime = Ime::default();
    let mut out = Vec::new();
    let surface = std::ptr::dangling_mut::<c_void>();
    let mut event = |ime: &mut Ime, op, args: &mut [Arg]| unsafe {
        ime.event(op, args.as_mut_ptr(), surface, &mut out)
    };
    event(&mut ime, 0, &mut [Arg { obj: surface }]);
    event(
        &mut ime,
        2,
        &mut [Arg { s: c"に".as_ptr() }, Arg { i: 3 }, Arg { i: 3 }],
    );
    assert!(ime.current.text.is_empty());
    assert!(!event(&mut ime, 5, &mut [Arg { u: 0 }]));
    assert_eq!(ime.current.text, "に");
    event(&mut ime, 3, &mut [Arg { s: c"日".as_ptr() }]);
    assert!(event(&mut ime, 5, &mut [Arg { u: 0 }]));
    assert!(ime.current.text.is_empty());
    event(
        &mut ime,
        3,
        &mut [Arg {
            s: c"lost".as_ptr(),
        }],
    );
    event(&mut ime, 1, &mut [Arg { obj: surface }]);
    assert!(!event(&mut ime, 5, &mut [Arg { u: 0 }]));
    assert_eq!(out, "日".as_bytes());
}
