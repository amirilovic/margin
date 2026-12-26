//! BGRA surfaces: the host allocates them and the editor draws into them.
//!
//! `macos.rs` makes IOSurfaces, which travel to the editor as Mach ports (see [`crate::mach`]).
//! `windows.rs` makes D3D11 textures with NT shared handles, which travel as duplicated handle
//! values in a [`crate::HostMessage::Surfaces`] message. `linux.rs` makes dma-buf or memfd surfaces, which travel as file descriptors on the control socket.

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
