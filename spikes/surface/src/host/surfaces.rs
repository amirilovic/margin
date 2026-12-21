//! IOSurfaces the host allocates for the child to draw into.

use anyhow::{Context as _, Result, bail};
use objc2_core_foundation::{CFNumber, CFRetained, CFString};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreateWithIOSurface, kCVPixelFormatType_32BGRA, kCVReturnSuccess,
};
use objc2_io_surface::{
    IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat,
    kIOSurfaceWidth,
};
use std::ptr::{self, NonNull};

/// One BGRA IOSurface plus the `CVPixelBuffer` view of it that GPUI's `surface()` paints.
pub struct SharedSurface {
    pub id: u32,
    pub surface: CFRetained<IOSurfaceRef>,
    pub pixel_buffer: CFRetained<CVPixelBuffer>,
}

impl SharedSurface {
    /// Creates a BGRA surface of `width` by `height` device pixels.
    pub fn new(id: u32, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("surface size {width}x{height} is empty");
        }
        let width_value = CFNumber::new_i32(i32::try_from(width)?);
        let height_value = CFNumber::new_i32(i32::try_from(height)?);
        let bytes_per_element = CFNumber::new_i32(4);
        let pixel_format = CFNumber::new_i32(kCVPixelFormatType_32BGRA as i32);
        // SAFETY: These are immutable CFString constants from IOSurface.framework.
        let keys: [&CFString; 4] = unsafe {
            [
                kIOSurfaceWidth,
                kIOSurfaceHeight,
                kIOSurfaceBytesPerElement,
                kIOSurfacePixelFormat,
            ]
        };
        let values: [&CFNumber; 4] = [&width_value, &height_value, &bytes_per_element, &pixel_format];
        let properties = objc2_core_foundation::CFDictionary::from_slices(&keys, &values);
        // SAFETY: The dictionary maps IOSurface property keys to CFNumbers.
        let surface = unsafe { IOSurfaceRef::new(properties.as_opaque()) }
            .context("IOSurfaceCreate returned null")?;

        let mut pixel_buffer: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: The surface is valid and the out pointer is writable.
        let status = unsafe {
            CVPixelBufferCreateWithIOSurface(
                None,
                &surface,
                None,
                NonNull::from(&mut pixel_buffer),
            )
        };
        if status != kCVReturnSuccess {
            bail!("CVPixelBufferCreateWithIOSurface failed: {status}");
        }
        let pixel_buffer = NonNull::new(pixel_buffer).context("CVPixelBuffer is null")?;
        // SAFETY: The create call returned a +1 reference.
        let pixel_buffer = unsafe { CFRetained::from_raw(pixel_buffer) };
        Ok(Self {
            id,
            surface,
            pixel_buffer,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_video::{CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth};

    #[test]
    fn creates_bgra_pixel_buffer() -> Result<()> {
        let surface = SharedSurface::new(7, 64, 32)?;
        assert_eq!(CVPixelBufferGetWidth(&surface.pixel_buffer), 64);
        assert_eq!(CVPixelBufferGetHeight(&surface.pixel_buffer), 32);
        assert_eq!(
            CVPixelBufferGetPixelFormatType(&surface.pixel_buffer),
            kCVPixelFormatType_32BGRA
        );
        Ok(())
    }

    #[test]
    fn rejects_empty_size() {
        assert!(SharedSurface::new(1, 0, 10).is_err());
    }
}
