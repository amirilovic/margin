//! What differs by system in the window's frame: the title bar options. `macos.rs` keeps the
//! traffic lights and lets AppKit draw them over Margin's tabs. `windows.rs` has no system title
//! bar at all, because Margin draws the menu button, the tabs and the caption buttons itself.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
