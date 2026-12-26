//! How the editor reaches Margin: the control channel and the surface inbox.
//!
//! `macos.rs`: file descriptor 3 and the Mach rendezvous. `windows.rs`: two inherited pipe
//! handles named in the environment, and `surfaces` messages on the control channel. `linux.rs`:
//! file descriptor 3, with the surfaces' descriptors attached to `surfaceFds` messages.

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
