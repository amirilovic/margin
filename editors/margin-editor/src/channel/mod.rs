//! How the editor reaches Margin: the control channel and the surface inbox.
//!
//! `macos.rs`: file descriptor 3 and the Mach rendezvous. `windows.rs`: two inherited pipe
//! handles named in the environment, and `surfaces` messages on the control channel.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
