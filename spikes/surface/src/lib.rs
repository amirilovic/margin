//! Surface spike: a child process draws an egui UI into IOSurfaces that a GPUI window shows
//! and drives. See `README.md` for what works and how to run it.
//!
//! `protocol`, `transport` and `mach` are shared by both sides and now live in the
//! `margin-editor-protocol` crate. `child` is the editor side and `host` the GPUI side.

#![cfg(target_os = "macos")]

pub mod child;
pub mod host;
pub use margin_editor_protocol::{mach, protocol, transport};
