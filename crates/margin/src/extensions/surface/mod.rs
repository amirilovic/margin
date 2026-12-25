//! The surfaces the host shows for an extension editor: shared BGRA images the editor process
//! draws into and GPUI paints.
//!
//! `macos.rs` makes IOSurfaces and shows them through `CVPixelBuffer`s. `windows.rs` makes shared
//! D3D11 textures and shows them through the vendored `gpui` surface. `linux.rs` has none yet.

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

    /// An element that paints the surface at `width` by `height` points, pinned top left.
    pub fn element(&self, width: f32, height: f32) -> AnyElement {
        self.backing.element(width, height)
    }
}
