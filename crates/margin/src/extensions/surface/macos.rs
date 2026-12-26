//! IOSurfaces, painted through GPUI's `surface()` as `CVPixelBuffer`s.

use std::ptr::NonNull;

use anyhow::{Context as _, Result, bail};
use gpui::{AnyElement, ObjectFit, prelude::*, px, surface};
use margin_editor_protocol::surface::{bgra_surface, read_rgba};
use objc2_core_foundation::CFRetained;
use objc2_core_video::{CVPixelBuffer, CVPixelBufferCreateWithIOSurface, kCVReturnSuccess};
use objc2_io_surface::IOSurfaceRef;

/// The image the editor draws into.
pub type Native = IOSurfaceRef;

/// One BGRA IOSurface plus the `CVPixelBuffer` view of it that GPUI's `surface()` paints.
pub struct Backing {
    surface: CFRetained<IOSurfaceRef>,
    pixel_buffer: CFRetained<CVPixelBuffer>,
}

impl Backing {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let surface = bgra_surface(width, height)?;
        let mut pixel_buffer: *mut CVPixelBuffer = std::ptr::null_mut();
        // SAFETY: The surface is valid and the out pointer is writable.
        let status = unsafe {
            CVPixelBufferCreateWithIOSurface(None, &surface, None, NonNull::from(&mut pixel_buffer))
        };
        if status != kCVReturnSuccess {
            bail!("CVPixelBufferCreateWithIOSurface failed: {status}");
        }
        let pixel_buffer = NonNull::new(pixel_buffer).context("CVPixelBuffer is null")?;
        // SAFETY: The create call returned a +1 reference.
        let pixel_buffer = unsafe { CFRetained::from_raw(pixel_buffer) };
        Ok(Self {
            surface,
            pixel_buffer,
        })
    }

    /// Nothing to do: the shared image is read as it is.
    pub fn frame_arrived(&self) {}

    pub fn native(&self) -> &Native {
        &self.surface
    }

    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        read_rgba(&self.surface)
    }

    /// Drawn at the surface's own pixel size, pinned top left, so a frame is never scaled (and
    /// blurred) while a resize is in flight.
    pub fn element(&self, width: f32, height: f32) -> AnyElement {
        surface(self.pixel_buffer.clone())
            .object_fit(ObjectFit::Fill)
            .absolute()
            .top_0()
            .left_0()
            .w(px(width))
            .h(px(height))
            .into_any_element()
    }
}

/// Hides the pointer until the mouse moves, as AppKit does while typing.
pub fn hide_cursor_until_mouse_moves() {
    objc2_app_kit::NSCursor::setHiddenUntilMouseMoves(true);
}
