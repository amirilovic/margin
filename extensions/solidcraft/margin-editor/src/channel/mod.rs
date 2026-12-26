//! How the editor reaches Margin: the control channel and the surface inbox.
//!
//! `macos.rs`: file descriptor 3 and the Mach rendezvous. The trial is macOS only.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
