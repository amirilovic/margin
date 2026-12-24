//! Margin's editor protocol (`designs/PROTOCOL.md`), shared by the host (Margin) and the editor
//! processes it starts. No GPUI and no egui, so both sides can depend on it.
//!
//! - [`protocol`]: the messages, as JSON objects with a `type` tag.
//! - [`transport`]: the control channel framing, a 4-byte little-endian length plus JSON, with
//!   raw `bytesLen` payloads after the JSON.
//! - `mach` (macOS only): the surface channel, which moves IOSurfaces from the host to the
//!   editor as Mach send rights after a bootstrap-name rendezvous.
//! - [`surface`]: BGRA surfaces of a given size, which the host allocates. IOSurfaces on macOS,
//!   shared D3D11 textures on Windows, whose handles travel in a `surfaces` message.

#[cfg(target_os = "macos")]
pub mod mach;
pub mod protocol;
pub mod surface;
pub mod transport;

pub use protocol::{API, EditorMessage, HostMessage};
