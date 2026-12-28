//! The PTY owns DECTCEM. Only presentation uses this phase.
use std::time::{Duration, Instant};

const HALF: Duration = Duration::from_millis(500);
#[derive(Default)]
pub struct Blink {
    next: Option<Instant>,
    pub off: bool,
}
impl Blink {
    pub fn tick(&mut self, now: Instant, active: bool, reset: bool, timeout: &mut i32) -> bool {
        let old = self.off;
        if !active {
            self.next = None;
            self.off = false;
        } else {
            let next = self.next.get_or_insert(now + HALF);
            if reset {
                self.off = false;
                *next = now + HALF;
            } else if now >= *next {
                self.off = !self.off;
                *next = now + HALF;
            }
            let ms = (*next - now).as_nanos().div_ceil(1_000_000) as i32;
            if *timeout < 0 || ms < *timeout {
                *timeout = ms;
            }
        }
        old != self.off
    }
}

#[test]
fn deadlines() {
    let t = Instant::now();
    let mut blink = Blink::default();
    let mut wait = -1;
    assert!(!blink.tick(t, true, false, &mut wait));
    assert_eq!(wait, 500);
    wait = 7;
    assert!(!blink.tick(t + Duration::from_millis(100), true, false, &mut wait));
    assert_eq!(wait, 7);
    assert!(blink.tick(t + HALF, true, false, &mut wait) && blink.off);
    assert!(blink.tick(t + HALF, true, true, &mut wait) && !blink.off);
    assert!(blink.tick(t + HALF * 2, true, false, &mut wait));
    wait = -1;
    assert!(blink.tick(t + HALF * 2, false, false, &mut wait) && !blink.off);
    assert_eq!(wait, -1);
}

#[cfg(feature = "gradient-cursor")]
#[derive(Default)]
pub struct Gradient {
    start: Option<Instant>,
    pub phase: u16,
}

#[cfg(feature = "gradient-cursor")]
impl Gradient {
    // Absolute phase prevents drift. A pending frame callback will wake us
    // itself, so never arm an animation timer while backpressured.
    pub fn tick(&mut self, now: Instant, active: bool, ready: bool, timeout: &mut i32) -> bool {
        let old = self.phase;
        if !active {
            self.phase = 0;
        } else if ready {
            const STEP: u128 = 16_666_667;
            let elapsed = now
                .duration_since(*self.start.get_or_insert(now))
                .as_nanos();
            self.phase = 1 + ((elapsed / STEP) % 256) as u16;
            let ms = (STEP - elapsed % STEP).div_ceil(1_000_000) as i32;
            if *timeout < 0 || *timeout > ms {
                *timeout = ms;
            }
        }
        self.phase != old
    }
}

#[cfg(all(test, feature = "gradient-cursor"))]
#[test]
fn gradient_pauses_without_timer() {
    let mut g = Gradient::default();
    let mut wait = -1;
    let now = Instant::now();
    assert!(g.tick(now, true, true, &mut wait));
    assert_eq!((wait, g.phase), (17, 1));
    wait = -1;
    assert!(!g.tick(now + HALF, true, false, &mut wait));
    assert_eq!(wait, -1);
    assert!(g.tick(now + HALF, true, true, &mut wait));
    assert_eq!(g.phase, 30);
    wait = -1;
    assert!(g.tick(now, false, true, &mut wait));
    assert_eq!((wait, g.phase), (-1, 0));
}
