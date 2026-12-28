//! Large cold blocks only. The private file is sealed before exposing
//! a slice. Any failure retains the heap payload and ordinary page faults.
use std::{
    fs::File,
    io::Write,
    os::fd::{AsRawFd, FromRawFd},
    ptr::NonNull,
};
#[cfg(all(feature = "async-history", target_arch = "x86_64", target_os = "linux"))]
#[path = "advice.rs"]
mod advice;

struct Page {
    file: File,
    data: NonNull<u8>,
    len: usize,
}
// Immutable sealed backing, exclusively unmapped by the final owner.
unsafe impl Send for Page {}
unsafe impl Sync for Page {}
impl Page {
    fn new(bytes: &[u8]) -> Option<Self> {
        let fd = unsafe {
            libc::memfd_create(
                c"trout-history".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return None;
        }
        let mut file = unsafe { File::from_raw_fd(fd) };
        file.write_all(bytes).ok()?;
        let len = bytes.len();
        unsafe {
            if libc::fcntl(
                fd,
                libc::F_ADD_SEALS,
                libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL,
            ) < 0
            {
                return None;
            }
            let ptr = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_SHARED,
                fd,
                0,
            );
            if ptr == libc::MAP_FAILED {
                return None;
            }
            let Some(data) = NonNull::new(ptr.cast()) else {
                libc::munmap(ptr, len);
                return None;
            };
            Some(Self { file, data, len })
        }
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.data.as_ptr().cast(), self.len);
        }
    }
}
pub(super) struct Payload(Result<Page, Box<[u8]>>);
impl Default for Payload {
    fn default() -> Self {
        Self(Err(Box::default()))
    }
}
impl From<Box<[u8]>> for Payload {
    fn from(bytes: Box<[u8]>) -> Self {
        if bytes.len() >= 8192
            && let Some(page) = Page::new(&bytes)
        {
            return Self(Ok(page));
        }
        Self(Err(bytes))
    }
}
impl std::ops::Deref for Payload {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Ok(p) => unsafe { std::slice::from_raw_parts(p.data.as_ptr(), p.len) },
            Err(b) => b,
        }
    }
}
impl super::Screen {
    pub(crate) fn prefetch_history(&self, y: usize) {
        if let Some(super::Line::Cold(block, ..)) = self.history.lines.get(y)
            && let Ok(page) = &block.bytes.0
        {
            let fd = page.file.as_raw_fd();
            #[cfg(all(feature = "async-history", target_arch = "x86_64", target_os = "linux"))]
            if advice::submit(fd, page.len) {
                return;
            }
            unsafe {
                libc::posix_fadvise(fd, 0, page.len as _, libc::POSIX_FADV_WILLNEED);
            }
        }
    }
}
#[test]
fn sealed_bytes() {
    let v: Vec<_> = (0..20000).map(|i| i as u8).collect();
    let p = Payload::from(v.clone().into_boxed_slice());
    assert_eq!(&*p, &v);
    if let Ok(page) = &p.0 {
        assert!(page.file.set_len(1).is_err());
    }
}
