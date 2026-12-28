//! Demand-page installed fallback fonts. Font updates must use replacement
//! (rename), never truncate or rewrite a mapped inode in place.
use std::{fs::File, os::fd::AsRawFd, ptr::NonNull};
pub struct FontFile {
    ptr: NonNull<u8>,
    len: usize,
}
impl FontFile {
    pub fn len(&self) -> usize {
        self.len
    }
    /// Safety: the font file must remain immutable for the mapping's lifetime.
    pub unsafe fn map(file: File, limit: usize) -> Option<Self> {
        let meta = file.metadata().ok()?;
        let len = usize::try_from(meta.len()).ok()?;
        if !meta.is_file() || len == 0 || len > limit {
            return None;
        }
        unsafe {
            let p = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            );
            if p == libc::MAP_FAILED {
                return None;
            }
            let Some(ptr) = NonNull::new(p.cast()) else {
                libc::munmap(p, len);
                return None;
            };
            // Table probes are sparse in large CJK collections.
            libc::madvise(p, len, libc::MADV_RANDOM);
            Some(Self { ptr, len })
        }
    }
    pub fn discard_pages(&mut self) {
        // Glyphs are already in the atlas. Drop the process's page-table
        // entries for the read-only font. The kernel owns the file cache.
        unsafe {
            libc::madvise(self.ptr.as_ptr().cast(), self.len, libc::MADV_DONTNEED);
        }
    }
    pub fn bytes(&self) -> &[u8] {
        // The mapping is read-only and outlives the returned slice.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}
impl Drop for FontFile {
    fn drop(&mut self) {
        unsafe {
            libc::munmap(self.ptr.as_ptr().cast(), self.len);
        }
    }
}
