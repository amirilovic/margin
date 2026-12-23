//! What differs by system in the window's frame. `macos.rs` keeps the traffic lights, which
//! AppKit draws over Margin's tabs, and the system menu bar. `windows.rs` has no system title
//! bar: Margin draws the menu button, the tabs and the caption buttons, and tells the system
//! which parts are the caption (`WindowControlArea`).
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

/// The font of the title bar's glyphs on Windows (menu, minimize, maximize, restore, close).
pub const ICON_FONT: &str = "Segoe Fluent Icons";
