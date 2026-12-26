//! Linux surfaces: BGRA frames that the host allocates and the editor draws into.
//!
//! The default is a Vulkan image whose memory is exported as a dma-buf ([`vk`]): the host's
//! renderer makes it on its own device, the editor imports it on its device, and the host's
//! renderer imports it again to draw it. The fallback is a memfd the editor writes after a GPU
//! copy and the host uploads. Both travel as file descriptors on the control socket
//! ([`fd`]), attached to a [`crate::HostMessage::SurfaceFds`] message.
//!
//! Frame sync follows the macOS and Windows rule: the editor waits for its GPU work before it
//! sends `frame`, and the host reads the surface only after that message.

use std::collections::HashMap;
use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd, RawFd};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};

pub use crate::protocol::SurfaceMode as Mode;

pub mod fd;
pub mod vk;

/// What keeps the memory of an exported image alive on the host, and frees it when dropped.
pub type Keeper = Box<dyn std::any::Any + Send>;

/// A surface the host allocated, with the descriptor that other processes open it by.
pub struct Surface {
    pub width: u32,
    pub height: u32,
    /// Row pitch in bytes.
    pub stride: u32,
    pub mode: Mode,
    /// The handle type and layout of a dma-buf, `None` for a memfd.
    pub config: Option<vk::Config>,
    fd: OwnedFd,
    _keeper: Option<Keeper>,
}

impl Surface {
    /// A memfd of `width * height * 4` bytes, which the editor writes and the host uploads.
    pub fn memfd(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("surface size {width}x{height} is empty");
        }
        let stride = width * 4;
        let fd = fd::memfd("margin-surface", u64::from(stride) * u64::from(height))
            .context("memfd_create")?;
        Ok(Self {
            width,
            height,
            stride,
            mode: Mode::Memfd,
            config: None,
            fd,
            _keeper: None,
        })
    }

    /// A surface over an image the renderer exported. `keeper` frees the image when it drops.
    pub fn dmabuf(
        exported: vk::Exported,
        config: vk::Config,
        width: u32,
        height: u32,
        keeper: Keeper,
    ) -> Self {
        Self {
            width,
            height,
            stride: exported.stride,
            mode: Mode::Dmabuf,
            config: Some(config),
            fd: exported.fd,
            _keeper: Some(keeper),
        }
    }

    /// The descriptor in this process, owned by the surface. The renderer reads from it.
    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// A duplicate of the descriptor, for a message to the editor.
    pub fn duplicate_fd(&self) -> io::Result<OwnedFd> {
        fd::dup(self.fd.as_raw_fd())
    }

    /// The pixels as tightly packed RGBA rows. For evidence and tests. A dma-buf is mapped as
    /// it is, which is only right for a linear image.
    pub fn read_rgba(&self) -> Result<Vec<u8>> {
        let len = self.stride as usize * self.height as usize;
        let map = fd::Mapping::new(self.fd.as_raw_fd(), len, false).context("mmap")?;
        let mut rgba = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for row in map.as_slice().chunks(self.stride as usize) {
            for pixel in row[..self.width as usize * 4].as_chunks::<4>().0 {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        Ok(rgba)
    }
}

/// A pair of surfaces received from the host.
pub struct ReceivedSurfaces {
    pub ids: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub mode: Mode,
    pub config: Option<vk::Config>,
    pub fds: [OwnedFd; 2],
}

/// The editor's end of the surface channel. A pair arrives in a `surfaceFds` message ahead of
/// the `init` or `resize` that names it, and waits here until it asks.
#[derive(Default)]
pub struct SurfaceInbox {
    pairs: HashMap<[u32; 2], ReceivedSurfaces>,
}

/// How many pairs that arrived ahead of their control message are kept.
const KEPT_PAIRS: usize = 16;

impl SurfaceInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps a pair that a `surfaceFds` message announced.
    pub fn insert(&mut self, pair: ReceivedSurfaces) {
        if self.pairs.len() >= KEPT_PAIRS {
            // The oldest ids are the smallest, because the host counts up.
            if let Some(oldest) = self.pairs.keys().min().copied() {
                self.pairs.remove(&oldest);
            }
        }
        self.pairs.insert(pair.ids, pair);
    }

    /// The pair with these ids. The control channel is ordered, so the pair is already here
    /// when its `init` or `resize` is read, and `timeout` is not used.
    pub fn take(&mut self, ids: [u32; 2], _timeout: Duration) -> Result<ReceivedSurfaces> {
        self.pairs
            .remove(&ids)
            .with_context(|| format!("no surfaces {ids:?} were sent"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_memfd_surface_reads_back_as_rgba() {
        let surface = Surface::memfd(2, 1).unwrap();
        let mut map = fd::Mapping::new(surface.raw_fd(), 8, true).unwrap();
        // BGRA: blue, then a half-transparent red.
        map.as_mut_slice()
            .copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 128]);
        let rgba = surface.read_rgba().unwrap();
        assert_eq!(rgba, vec![0, 0, 255, 255, 255, 0, 0, 128]);
        assert!(Surface::memfd(0, 4).is_err());
    }

    #[test]
    fn the_inbox_keeps_a_pair_until_its_message_asks() {
        let a = Surface::memfd(8, 8).unwrap();
        let b = Surface::memfd(8, 8).unwrap();
        let mut inbox = SurfaceInbox::new();
        inbox.insert(ReceivedSurfaces {
            ids: [1, 2],
            width: 8,
            height: 8,
            stride: 32,
            mode: Mode::Memfd,
            config: None,
            fds: [a.duplicate_fd().unwrap(), b.duplicate_fd().unwrap()],
        });
        let got = inbox.take([1, 2], Duration::from_secs(1)).unwrap();
        assert_eq!((got.ids, got.width, got.stride), ([1, 2], 8, 32));
        assert!(inbox.take([1, 2], Duration::from_secs(1)).is_err());
    }
}
