//! Where things sit next to the running program, and the system tools Margin runs.
//!
//! `macos.rs` knows the `Margin.app` bundle. `windows.rs` knows the `Margin` folder of the zip.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
