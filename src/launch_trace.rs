//! Opt-in, single-threaded first-event trace. No I/O until shutdown.
use std::cell::RefCell;
#[derive(Default)]
struct Trace {
    slots: [(i64, i64, i64); 12],
    feedback: u8,
    first: bool,
    prompt: bool,
}
const LABELS: [&str; 12] = [
    "entry",
    "registry",
    "configure",
    "pty",
    "exec",
    "read",
    "reply",
    "commit",
    "content_commit",
    "presented",
    "content_presented",
    "exit",
];
thread_local! {static TRACE:RefCell<Trace>=RefCell::new(Trace::default());}
pub struct Report;
impl Drop for Report {
    fn drop(&mut self) {
        stamp(11);
        TRACE.with_borrow(|t| {
            for (i, &(ns, min, maj)) in t.slots.iter().enumerate() {
                if ns != 0 {
                    eprintln!("trout_start {} {} {} {}", LABELS[i], ns, min, maj)
                }
            }
        })
    }
}
pub fn stamp(i: usize) {
    TRACE.with_borrow_mut(|t| {
        if t.slots[i].0 != 0 {
            return;
        }
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        unsafe {
            let mut usage = std::mem::zeroed();
            if libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) == 0
                && libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0
            {
                t.slots[i] = (
                    time.tv_sec as i64 * 1_000_000_000 + time.tv_nsec as i64,
                    usage.ru_minflt as i64,
                    usage.ru_majflt as i64,
                )
            }
        }
    })
}
pub fn commit(requested: bool, content: bool) {
    stamp(7);
    if content {
        stamp(8)
    }
    TRACE.with_borrow_mut(|t| {
        if requested {
            t.feedback = u8::from(!t.first) | (u8::from(content && !t.prompt) << 1)
        }
        t.first = true;
        t.prompt |= content;
    });
}
pub fn feedback(ns: i64) {
    TRACE.with_borrow_mut(|t| {
        for i in 0..2 {
            if t.feedback & (1 << i) != 0 {
                t.slots[9 + i] = (ns, 0, 0)
            }
        }
        t.feedback = 0;
    })
}
