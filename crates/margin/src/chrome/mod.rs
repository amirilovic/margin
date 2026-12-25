//! What differs by system in the window's frame. `macos.rs` keeps the traffic lights, which
//! AppKit draws over Margin's tabs, and the system menu bar. `windows.rs` has no system title
//! bar: Margin draws the menu button, the tabs and the caption buttons, and tells the system
//! which parts are the caption (`WindowControlArea`). `linux.rs` draws the same bar with client-side
//! decorations and moves, resizes and closes the window through GPUI's own calls.
//!
//! Both export `Chrome`, `titlebar_options` and `APP_OWNS_TITLEBAR_DRAG` with the same shape.

pub mod menu;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "linux")]
pub mod resize;

/// The font of the title bar's glyphs on Windows (menu, minimize, maximize, restore, close).
#[cfg(not(target_os = "linux"))]
pub const ICON_FONT: &str = "Segoe Fluent Icons";
/// The menu button's glyph on Windows (GlobalNavButton).
#[cfg(not(target_os = "linux"))]
pub const MENU_GLYPH: &str = "\u{E700}";
/// Linux has no icon font to count on, so the title bar's glyphs are common Unicode ones, which
/// DejaVu Sans has and other fonts fall back to.
#[cfg(target_os = "linux")]
pub const ICON_FONT: &str = "DejaVu Sans";
/// The menu button's glyph on Linux (trigram for heaven).
#[cfg(target_os = "linux")]
pub const MENU_GLYPH: &str = "\u{2630}";
