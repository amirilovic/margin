//! Margin: window zoom.
//!
//! A window with zoom `z` tells GPUI its scale factor is the display's times `z`. Content size
//! in GPUI's pixels is the client area divided by that, so every `px()` value, font and hit test
//! scales by `z` while the swap chain keeps the display's real resolution. Mouse positions
//! already divide by the scale factor, so they need no other change.

use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::GetClientRect},
};

use gpui::{DevicePixels, size};

use crate::window_from_hwnd;

pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 5.0;

/// The zoom new windows open with, as `f32` bits. 1.0 until the app sets it.
static DEFAULT_ZOOM: AtomicU32 = AtomicU32::new(0x3f80_0000);

pub(crate) fn clamp(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(MIN_ZOOM, MAX_ZOOM)
    } else {
        1.0
    }
}

pub(crate) fn default_zoom() -> f32 {
    f32::from_bits(DEFAULT_ZOOM.load(Ordering::Relaxed))
}

/// Sets the zoom windows open with.
pub fn set_default_zoom(zoom: f32) {
    DEFAULT_ZOOM.store(clamp(zoom).to_bits(), Ordering::Relaxed);
}

/// Zooms the window `hwnd` to `zoom`. Cheap when nothing changed.
///
/// # Safety
/// `hwnd` must be a window GPUI created, and this must run on its thread.
pub unsafe fn set_window_zoom(hwnd: isize, zoom: f32) {
    let hwnd = HWND(hwnd as *mut _);
    let Some(inner) = window_from_hwnd(hwnd) else {
        return;
    };
    let zoom = clamp(zoom);
    if inner.state.zoom.get() == zoom {
        return;
    }
    inner.state.zoom.set(zoom);
    let dpi = unsafe { GetDpiForWindow(hwnd) } as f32;
    let scale_factor = dpi / 96.0 * zoom;
    inner.state.scale_factor.set(scale_factor);
    inner.state.direct_manipulation.set_scale_factor(scale_factor);
    let mut rect = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
        let device = size(
            DevicePixels(rect.right - rect.left),
            DevicePixels(rect.bottom - rect.top),
        );
        inner.handle_size_change(device, scale_factor, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_is_clamped_and_defaults_to_one() {
        assert_eq!(clamp(f32::NAN), 1.0);
        assert_eq!(clamp(100.0), MAX_ZOOM);
        assert_eq!(clamp(0.0), MIN_ZOOM);
        assert_eq!(clamp(1.5), 1.5);
    }
}
