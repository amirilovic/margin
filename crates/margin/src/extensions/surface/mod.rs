//! The surfaces the host shows for an extension editor: shared BGRA images the editor process
//! draws into and GPUI paints.
//!
//! `macos.rs` makes IOSurfaces and shows them through `CVPixelBuffer`s. `windows.rs` makes shared
//! D3D11 textures and shows them through the vendored `gpui` surface. `linux.rs` makes dma-bufs or memfds and shows them through the vendored renderer.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

use anyhow::Result;
use gpui::AnyElement;

/// What the process channel sends: the system's shared image type.
pub use system::{Native, hide_cursor_until_mouse_moves};

/// The device UUID of the renderer's GPU as hex, for the editor to open its device on the same
/// GPU (Linux only).
#[cfg(target_os = "linux")]
pub use system::adapter_uuid;

/// Linux: switches every new surface to the memfd fallback, after a dma-buf failed. Returns
/// whether this call made the switch. Other systems have no fallback and return false.
pub fn fall_back_to_memfd(reason: &str) -> bool {
    #[cfg(target_os = "linux")]
    return system::fall_back_to_memfd(reason);
    #[cfg(not(target_os = "linux"))]
    {
        log::warn!("the editor reported a surface failure: {reason}");
        false
    }
}

/// Changes whenever surfaces made earlier cannot be shown and must be replaced (Linux only).
pub fn fallback_epoch() -> u64 {
    #[cfg(target_os = "linux")]
    return system::fallback_epoch();
    #[cfg(not(target_os = "linux"))]
    0
}

/// One BGRA surface of a pair, with the scale it was made for.
pub struct HostSurface {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    backing: system::Backing,
}

impl HostSurface {
    pub fn new(width: u32, height: u32, scale: f32) -> Result<Self> {
        Ok(Self {
            width,
            height,
            scale,
            backing: system::Backing::new(width, height)?,
        })
    }

    /// The shared image, for the channel to the editor.
    pub fn native(&self) -> &Native {
        self.backing.native()
    }

    /// The pixels as tightly packed RGBA rows. For evidence and tests.
    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        self.backing.read_rgba()
    }

    /// The editor announced a finished frame in this surface. Only a memfd needs it: the renderer
    /// uploads the memfd again when the count changes.
    pub fn frame_arrived(&self) {
        self.backing.frame_arrived();
    }

    /// An element that paints the surface at `width` by `height` points, pinned top left.
    pub fn element(&self, width: f32, height: f32) -> AnyElement {
        self.backing.element(width, height)
    }
}
