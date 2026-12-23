//! BGRA IOSurfaces: the host allocates them and the editor draws into them.

use anyhow::{Context as _, Result, bail};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRetained, CFString};
use objc2_io_surface::{
    IOSurfaceLockOptions, IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight,
    kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use std::ptr;

/// `kCVPixelFormatType_32BGRA`, the four characters `BGRA`.
pub const PIXEL_FORMAT_BGRA: u32 = u32::from_be_bytes(*b"BGRA");

/// Creates a BGRA IOSurface of `width` by `height` device pixels.
pub fn bgra_surface(width: u32, height: u32) -> Result<CFRetained<IOSurfaceRef>> {
    if width == 0 || height == 0 {
        bail!("surface size {width}x{height} is empty");
    }
    let width_value = CFNumber::new_i32(i32::try_from(width)?);
    let height_value = CFNumber::new_i32(i32::try_from(height)?);
    let bytes_per_element = CFNumber::new_i32(4);
    let pixel_format = CFNumber::new_i32(PIXEL_FORMAT_BGRA as i32);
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
    let properties = CFDictionary::from_slices(&keys, &values);
    // SAFETY: The dictionary maps IOSurface property keys to CFNumbers.
    unsafe { IOSurfaceRef::new(properties.as_opaque()) }.context("IOSurfaceCreate returned null")
}

/// Reads a BGRA surface on the CPU as tightly packed RGBA rows. For evidence and tests.
pub fn read_rgba(surface: &IOSurfaceRef) -> Result<(u32, u32, Vec<u8>)> {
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
    Ok((u32::try_from(width)?, u32::try_from(height)?, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_bgra_surface_of_the_size() -> Result<()> {
        if std::env::var_os("MARGIN_CI_NO_GUI").is_some_and(|v| !v.is_empty()) {
            eprintln!("skipped: MARGIN_CI_NO_GUI is set (it creates an IOSurface)");
            return Ok(());
        }
        let surface = bgra_surface(64, 32)?;
        assert_eq!((surface.width(), surface.height()), (64, 32));
        assert_eq!(surface.pixel_format(), PIXEL_FORMAT_BGRA);
        let (w, h, rgba) = read_rgba(&surface)?;
        assert_eq!((w, h, rgba.len()), (64, 32, 64 * 32 * 4));
        assert!(bgra_surface(0, 10).is_err());
        Ok(())
    }
}
