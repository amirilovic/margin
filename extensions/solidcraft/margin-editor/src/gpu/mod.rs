//! The GPU the editor draws with, and the render targets made from the surfaces the host sent:
//! `macos.rs` is wgpu on Metal over IOSurfaces. The trial is macOS only.

mod macos;
pub use macos::*;
