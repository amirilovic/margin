//! Margin: window zoom.
//!
//! A window with zoom `z` tells GPUI its scale factor is the display's times `z`. Content size
//! in GPUI's pixels is the window's size divided by `z`, so every `px()` value, font and hit test
//! scales by `z` while the drawable keeps the display's real resolution. Pointer positions are
//! divided by `z` before they reach GPUI.
//!
//! Each back end registers its windows here under a key the app can read from the window's
//! raw handle: the `wl_surface` pointer on Wayland, the window id on X11.

use gpui::{Pixels, Size, size};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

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

/// What a back end lets the app do with one window.
pub(crate) struct Handle {
    pub set: Box<dyn Fn(f32)>,
    pub get: Box<dyn Fn() -> f32>,
}

thread_local! {
    /// The windows of this thread, which is the one GPUI runs windows on.
    static WINDOWS: RefCell<HashMap<usize, Rc<Handle>>> = RefCell::new(HashMap::new());
}

pub(crate) fn register(key: usize, handle: Handle) {
    WINDOWS.with(|windows| windows.borrow_mut().insert(key, Rc::new(handle)));
}

pub(crate) fn unregister(key: usize) {
    WINDOWS.with(|windows| windows.borrow_mut().remove(&key));
}

fn lookup(key: usize) -> Option<Rc<Handle>> {
    WINDOWS.with(|windows| windows.borrow().get(&key).cloned())
}

/// Zooms the window with `key` to `zoom`. Cheap when nothing changed. Call it on the thread that
/// runs the window. A key no window has is ignored.
pub fn set_window_zoom(key: usize, zoom: f32) {
    if let Some(handle) = lookup(key) {
        (handle.set)(clamp(zoom));
    }
}

/// The zoom of the window with `key`, 1 when there is none.
pub fn window_zoom(key: usize) -> f32 {
    lookup(key).map_or(1.0, |handle| (handle.get)())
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
        assert_eq!(default_zoom(), 1.0);
    }

    #[test]
    fn a_registered_window_hears_of_its_zoom() {
        use std::cell::Cell;
        let zoom = Rc::new(Cell::new(1.0));
        let (set, get) = (zoom.clone(), zoom.clone());
        register(
            7,
            Handle {
                set: Box::new(move |z| set.set(z)),
                get: Box::new(move || get.get()),
            },
        );
        set_window_zoom(7, 1.5);
        assert_eq!(window_zoom(7), 1.5);
        set_window_zoom(8, 2.0);
        assert_eq!(window_zoom(8), 1.0);
        unregister(7);
        assert_eq!(window_zoom(7), 1.0);
    }
}

/// `value` with both sides multiplied by `by`. `Size<Pixels>` has no `Mul<f32>` that keeps
/// pixels, so this does it by side.
pub(crate) fn scale_size(value: Size<Pixels>, by: f32) -> Size<Pixels> {
    size(value.width * by, value.height * by)
}
