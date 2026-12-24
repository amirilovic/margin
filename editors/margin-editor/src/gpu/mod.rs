//! The GPU the editor draws with, and the render targets made from the surfaces the host sent:
//! `macos.rs` is wgpu on Metal over IOSurfaces, `windows.rs` is wgpu on Direct3D 12 over shared
//! NT handles.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
