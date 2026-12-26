//! A memfd both processes map: the frame the helper draws.

use std::ffi::CString;

use anyhow::{Result, bail};

use crate::SHM_BYTES;

/// A mapped memfd of [`SHM_BYTES`].
pub struct Shm {
    pub fd: i32,
    ptr: *mut u8,
}

// SAFETY: the mapping lives as long as the value. The two processes take turns on it through the
// frame and ack messages (see the crate docs), and this process reads and writes only through
// raw pointers inside the bounds checked here.
unsafe impl Send for Shm {}
unsafe impl Sync for Shm {}

impl Shm {
    /// Creates a new memfd and maps it.
    pub fn create() -> Result<Shm> {
        let name = CString::new("margin-webview-frame")?;
        // SAFETY: plain syscalls with valid arguments.
        let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            bail!("memfd_create: {}", std::io::Error::last_os_error());
        }
        // SAFETY: `fd` is the memfd made above.
        if unsafe { libc::ftruncate(fd, SHM_BYTES as libc::off_t) } != 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: `fd` is ours and not used again.
            unsafe { libc::close(fd) };
            bail!("ftruncate: {err}");
        }
        Self::map(fd)
    }

    /// Maps an existing memfd of [`SHM_BYTES`].
    pub fn map(fd: i32) -> Result<Shm> {
        // SAFETY: maps the whole file read-write and shared.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                SHM_BYTES,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            bail!("mmap: {}", std::io::Error::last_os_error());
        }
        // Keep the descriptor out of any process this one starts later. The host clears the flag
        // in the one child that needs it, between fork and exec.
        // SAFETY: plain fcntl on a descriptor the caller owns.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        Ok(Shm {
            fd,
            ptr: ptr.cast(),
        })
    }

    /// The first `len` bytes. Valid between a frame message and its ack.
    pub fn bytes(&self, len: usize) -> &[u8] {
        let len = len.min(SHM_BYTES);
        // SAFETY: the mapping is `SHM_BYTES` long and lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, len) }
    }

    /// Copies `rh` rows of `rw` pixels from `src` (rows `src_stride` bytes apart) to row `y`,
    /// column `x` of a frame `w` pixels wide. With `opaque` the alpha byte becomes 255.
    #[allow(clippy::too_many_arguments)]
    pub fn write_rect(
        &self,
        w: u32,
        (x, y, rw, rh): (u32, u32, u32, u32),
        src: &[u8],
        src_stride: usize,
        opaque: bool,
    ) {
        let n = rw as usize * 4;
        for row in 0..rh as usize {
            let dst = ((y as usize + row) * w as usize + x as usize) * 4;
            let from = row * src_stride;
            if dst + n > SHM_BYTES || from + n > src.len() {
                return;
            }
            // SAFETY: both ranges were checked just above, and they do not overlap.
            unsafe {
                std::ptr::copy_nonoverlapping(src.as_ptr().add(from), self.ptr.add(dst), n);
                if opaque {
                    for px in 0..rw as usize {
                        *self.ptr.add(dst + px * 4 + 3) = 255;
                    }
                }
            }
        }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from mmap, and `fd` is owned by this value (the host made it, the
        // helper inherited it) and is not used after this.
        unsafe {
            libc::munmap(self.ptr.cast(), SHM_BYTES);
            libc::close(self.fd);
        }
    }
}
