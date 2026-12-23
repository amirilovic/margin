//! Capture steps that only the macOS platform layer can do. On Windows they report that.

use anyhow::{Result, anyhow};
use gpui::{AnyWindowHandle, AsyncApp};

pub fn window_zoom(window: &gpui::Window) -> f32 {
    crate::zoom::window_zoom(window)
}

/// `sheetok`, `sheetcancel`, `nsclick` and `nsdrag` go through AppKit and have no Windows form.
pub async fn native_step(
    verb: &str,
    _arg: &str,
    _window: AnyWindowHandle,
    _cx: &mut AsyncApp,
) -> Result<()> {
    Err(anyhow!("{verb} is a macOS-only capture step"))
}
