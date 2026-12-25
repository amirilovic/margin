//! The wire format and shared memory between the host (a GPUI window) and the helper (WebKitGTK
//! drawing offscreen). Control messages are one JSON object per line on a Unix socket. Pixels go
//! through a memfd both processes map: packed BGRA rows of the current frame size, stride
//! `w * 4`. The helper writes only the damaged rows and then sends `Frame`. It sends the next
//! `Frame` only after the host answers with `Ack`, so the host never reads a half-written frame.

use std::io::{BufRead, Write};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The largest frame the shared memory holds.
pub const MAX_W: u32 = 2560;
pub const MAX_H: u32 = 1600;
pub const SHM_BYTES: usize = (MAX_W * MAX_H * 4) as usize;

/// Messages from the host to the helper.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHelper {
    Resize { w: u32, h: u32 },
    Load { url: String },
    MouseMove { x: f64, y: f64, state: u32 },
    MouseButton { x: f64, y: f64, button: u32, down: bool, state: u32 },
    Wheel { x: f64, y: f64, dx: f64, dy: f64, state: u32 },
    Key { down: bool, keyval: u32, state: u32 },
    Focus { on: bool },
    /// Runs a script and answers with `EvalResult`.
    Eval { id: u64, js: String },
    /// Reads the helper's own clipboard and answers with `Clipboard`.
    ReadClipboard { id: u64 },
    Ack { seq: u64 },
    Quit,
}

/// Messages from the helper to the host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ToHost {
    Ready { webkit: String, gtk: String, hw: String, display: String },
    /// A frame is in the shared memory. `x, y, rw, rh` is the rectangle that changed.
    Frame { seq: u64, w: u32, h: u32, x: u32, y: u32, rw: u32, rh: u32, copy_us: u64 },
    /// The page called `window.ipc.postMessage`.
    Ipc { body: String },
    EvalResult { id: u64, value: String },
    Clipboard { id: u64, text: Option<String> },
    Log { msg: String },
}

pub fn send<T: Serialize>(out: &mut impl Write, msg: &T) -> Result<()> {
    let mut line = serde_json::to_vec(msg).context("encode message")?;
    line.push(b'\n');
    out.write_all(&line).context("write message")?;
    out.flush().context("flush message")
}

/// Reads one message. `Ok(None)` is end of stream.
pub fn recv<T: DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = String::new();
    if input.read_line(&mut line).context("read message")? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(line.trim_end()).context("decode message")?))
}

#[cfg(target_os = "linux")]
pub use shm::Shm;

#[cfg(target_os = "linux")]
mod shm {
    use super::SHM_BYTES;
    use anyhow::{Result, bail};
    use std::ffi::CString;

    /// A mapped memfd.
    pub struct Shm {
        pub fd: i32,
        ptr: *mut u8,
    }

    // SAFETY: the mapping lives as long as the value and is only read or written through raw
    // pointers under the ack protocol in the module docs.
    unsafe impl Send for Shm {}
    unsafe impl Sync for Shm {}

    impl Shm {
        /// Creates a new memfd of `SHM_BYTES` and maps it.
        pub fn create() -> Result<Shm> {
            let name = CString::new("linux-webview-frame")?;
            // SAFETY: plain syscalls with valid arguments.
            let fd = unsafe { libc::memfd_create(name.as_ptr(), 0) };
            if fd < 0 {
                bail!("memfd_create: {}", std::io::Error::last_os_error());
            }
            // SAFETY: fd is the memfd made above.
            if unsafe { libc::ftruncate(fd, SHM_BYTES as libc::off_t) } != 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: fd is the memfd made above and is not used again.
                unsafe { libc::close(fd) };
                bail!("ftruncate: {err}");
            }
            Self::map(fd)
        }

        /// Maps an existing memfd of `SHM_BYTES`.
        pub fn map(fd: i32) -> Result<Shm> {
            // SAFETY: maps the whole file read-write, shared.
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
            Ok(Shm { fd, ptr: ptr.cast() })
        }

        /// The mapping as a slice. Valid between a `Frame` and its `Ack`.
        pub fn bytes(&self, len: usize) -> &[u8] {
            let len = len.min(SHM_BYTES);
            // SAFETY: the mapping is SHM_BYTES long and lives as long as self.
            unsafe { std::slice::from_raw_parts(self.ptr, len) }
        }

        /// Copies `src` into row `y`, column `x` of a frame `w` pixels wide.
        pub fn write_rect(&self, w: u32, x: u32, y: u32, rw: u32, rh: u32, src: &[u8], src_stride: usize) {
            for row in 0..rh as usize {
                let dst_off = ((y as usize + row) * w as usize + x as usize) * 4;
                let src_off = row * src_stride;
                let n = rw as usize * 4;
                if dst_off + n > SHM_BYTES || src_off + n > src.len() {
                    return;
                }
                // SAFETY: bounds checked just above.
                unsafe {
                    std::ptr::copy_nonoverlapping(src.as_ptr().add(src_off), self.ptr.add(dst_off), n);
                }
            }
        }
    }

    impl Shm {
        /// Sets the alpha byte of every pixel in the rectangle to 255.
        pub fn set_opaque(&self, w: u32, x: u32, y: u32, rw: u32, rh: u32) {
            for row in 0..rh as usize {
                for col in 0..rw as usize {
                    let off = ((y as usize + row) * w as usize + x as usize + col) * 4 + 3;
                    if off >= SHM_BYTES {
                        return;
                    }
                    // SAFETY: bounds checked just above.
                    unsafe { *self.ptr.add(off) = 255 };
                }
            }
        }
    }

    impl Drop for Shm {
        fn drop(&mut self) {
            // SAFETY: ptr and fd came from mmap and memfd_create.
            unsafe {
                libc::munmap(self.ptr.cast(), SHM_BYTES);
            }
        }
    }
}
