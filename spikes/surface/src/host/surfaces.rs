//! IOSurfaces the host allocates for the child to draw into.

use anyhow::{Context as _, Result, bail};
use objc2_core_foundation::{CFNumber, CFRetained, CFString};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreateWithIOSurface, kCVPixelFormatType_32BGRA, kCVReturnSuccess,
};
use objc2_io_surface::{
    IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight,
    kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use std::{
    path::Path,
    ptr::{self, NonNull},
};

/// One BGRA IOSurface plus the `CVPixelBuffer` view of it that GPUI's `surface()` paints.
pub struct SharedSurface {
    pub id: u32,
    /// Size in device pixels and the backing scale it was made for.
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub surface: CFRetained<IOSurfaceRef>,
    pub pixel_buffer: CFRetained<CVPixelBuffer>,
}

impl SharedSurface {
    /// Creates a BGRA surface of `width` by `height` device pixels for a view at `scale`.
    pub fn new(id: u32, width: u32, height: u32, scale: f32) -> Result<Self> {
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
        let values: [&CFNumber; 4] = [
            &width_value,
            &height_value,
            &bytes_per_element,
            &pixel_format,
        ];
        let properties = objc2_core_foundation::CFDictionary::from_slices(&keys, &values);
        // SAFETY: The dictionary maps IOSurface property keys to CFNumbers.
        let surface = unsafe { IOSurfaceRef::new(properties.as_opaque()) }
            .context("IOSurfaceCreate returned null")?;

        let mut pixel_buffer: *mut CVPixelBuffer = ptr::null_mut();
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
            id,
            width,
            height,
            scale,
            surface,
            pixel_buffer,
        })
    }
}

impl SharedSurface {
    /// Reads the surface on the CPU and writes it as an RGBA PNG. Test and report use only.
    pub fn write_png(&self, path: &Path) -> Result<()> {
        let surface = &self.surface;
        // SAFETY: A read-only lock with no seed.
        let kr = unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, ptr::null_mut()) };
        if kr != 0 {
            bail!("IOSurfaceLock failed: {kr:#x}");
        }
        let width = surface.width();
        let height = surface.height();
        let stride = surface.bytes_per_row();
        let base = surface.base_address().cast::<u8>();
        let mut rgba = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            // SAFETY: The surface is locked and each row has `stride` readable bytes.
            let line =
                unsafe { std::slice::from_raw_parts(base.as_ptr().add(row * stride), width * 4) };
            for pixel in line.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        // SAFETY: Matches the lock above.
        unsafe { surface.unlock(IOSurfaceLockOptions::ReadOnly, ptr::null_mut()) };
        let file =
            std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
        let mut encoder =
            png::Encoder::new(std::io::BufWriter::new(file), width as u32, height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_video::{
        CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    };

    #[test]
    fn creates_bgra_pixel_buffer() -> Result<()> {
        if std::env::var_os("MARGIN_CI_NO_GUI").is_some_and(|v| !v.is_empty()) {
            eprintln!("skipped: MARGIN_CI_NO_GUI is set (it creates an IOSurface)");
            return Ok(());
        }
        let surface = SharedSurface::new(7, 64, 32, 2.0)?;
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
        assert!(SharedSurface::new(1, 0, 10, 1.0).is_err());
    }
}
