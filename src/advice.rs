//! Optional Linux x86-64 io_uring readahead. One producer, the kernel
//! consumes. No Rust buffer address or borrowed memory enters an SQE.
//! Only hints are queued and dropping a completion cannot lose user data.
use std::{
    cell::RefCell,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr::NonNull,
    sync::atomic::{
        AtomicU32,
        Ordering::{Acquire, Release},
    },
};
struct Mapping(NonNull<u8>, usize);
impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.0.as_ptr().cast(), self.1);
        }
    }
}
impl Mapping {
    fn new(fd: i32, n: usize, offset: i64) -> Option<Self> {
        unsafe {
            let p = libc::mmap(
                std::ptr::null_mut(),
                n,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                offset,
            );
            if p == libc::MAP_FAILED {
                return None;
            }
            let Some(ptr) = NonNull::new(p.cast()) else {
                libc::munmap(p, n);
                return None;
            };
            Some(Self(ptr, n))
        }
    }
    fn word(&self, at: usize) -> &AtomicU32 {
        assert!(at.is_multiple_of(4) && at + 4 <= self.1);
        unsafe { &*self.0.as_ptr().add(at).cast() }
    }
}
// Linux io_uring_params uses ten initial u32 fields and two 40-byte
// offset records. No SQPOLL, no extra SQE or CQE fields.
#[repr(C, align(8))]
#[derive(Default)]
struct Params([u32; 30]);
struct Ring {
    fd: OwnedFd,
    shared: Mapping,
    entries: Mapping,
    p: Params,
}
impl Ring {
    fn open() -> Option<Self> {
        let mut p = Params::default();
        let raw = unsafe { libc::syscall(libc::SYS_io_uring_setup, 4u32, &mut p) };
        if raw < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
        if p.0[5] & 1 == 0 || p.0[0] != 4 {
            return None;
        }
        let n = (p.0[16] as usize + 16).max(p.0[25] as usize + p.0[1] as usize * 16);
        let shared = Mapping::new(fd.as_raw_fd(), n, 0)?;
        let entries = Mapping::new(fd.as_raw_fd(), 4 * 64, 0x10000000)?;
        Some(Self {
            fd,
            shared,
            entries,
            p,
        })
    }
    fn word(&self, i: usize) -> &AtomicU32 {
        self.shared.word(self.p.0[i] as usize)
    }
    fn submit(&mut self, fd: i32, len: usize) -> bool {
        // Discard completed hints. Admission is bounded even on a stalled device.
        self.word(20).store(self.word(21).load(Acquire), Release);
        let tail = self.word(11).load(Acquire);
        if tail.wrapping_sub(self.word(10).load(Acquire)) >= 4 {
            return false;
        }
        let slot = (tail & 3) as usize;
        let mut sqe = [0u32; 16];
        sqe[0] = 24 | (16 << 8); // IORING_OP_FADVISE, IOSQE_ASYNC
        sqe[1] = fd as u32;
        sqe[6] = len as u32;
        sqe[7] = libc::POSIX_FADV_WILLNEED as u32;
        unsafe {
            self.entries
                .0
                .as_ptr()
                .add(slot * 64)
                .cast::<[u32; 16]>()
                .write_volatile(sqe);
        }
        self.shared
            .word(self.p.0[16] as usize + slot * 4)
            .store(slot as u32, Release);
        self.word(11).store(tail.wrapping_add(1), Release);
        unsafe {
            libc::syscall(
                libc::SYS_io_uring_enter,
                self.fd.as_raw_fd(),
                1u32,
                0u32,
                0u32,
                0usize,
                0usize,
            ) == 1
        }
    }
}
thread_local! {static RING:RefCell<Option<Ring>>=RefCell::new(Ring::open());}
pub(super) fn submit(fd: i32, len: usize) -> bool {
    RING.with_borrow_mut(|ring| {
        if ring.as_mut().is_some_and(|r| r.submit(fd, len)) {
            return true;
        }
        // Never resubmit a failed entry after its descriptor can be recycled.
        *ring = None;
        false
    })
}
#[test]
fn hints() {
    let Some(mut r) = Ring::open() else {
        eprintln!("io_uring unavailable, fallback active");
        return;
    };
    let page = super::Page::new(&[7; 16384]).unwrap();
    assert!(r.submit(page.file.as_raw_fd(), page.len));
    let now = std::time::Instant::now();
    while r.word(21).load(Acquire) == 0 {
        assert!(now.elapsed().as_secs() < 2);
        std::thread::yield_now();
    }
    let result = r.shared.word(r.p.0[25] as usize + 8).load(Acquire) as i32;
    assert_eq!(result, 0);
}
