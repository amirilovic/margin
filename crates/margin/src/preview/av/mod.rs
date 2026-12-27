//! The audio and video player and the picture decoder behind the media view.
//!
//! `macos.rs` wraps `AVPlayer` and ImageIO. `windows.rs` wraps Media Foundation and WIC. `linux.rs` wraps the system's GStreamer, loaded at run time, and the
//! `image` crate reads pictures. Each
//! give the same names: a [`Player`] that reports its status and time and hands out video frames,
//! a [`Frame`] GPUI can paint, and [`image_upright_tiff`] for pictures GPUI cannot read.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;
#[cfg(target_os = "linux")]
mod gst;
// The card's package command and the player's state rules have no system calls, so their tests
// run on every system.
#[cfg(any(target_os = "linux", test))]
mod hint;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", test))]
mod transport;
#[cfg(target_os = "linux")]
use linux as system;

pub use system::{
    Frame, Player, frame_element, frame_rgba, image_upright_tiff, image_upright_tiff_from_bytes,
};

/// Where loading the file stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    Failed(String),
}
