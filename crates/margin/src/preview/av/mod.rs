//! The audio and video player and the picture decoder behind the media preview.
//!
//! `macos.rs` wraps `AVPlayer` and ImageIO. `windows.rs` wraps Media Foundation and WIC. Both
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

pub use system::{Frame, Player, frame_element, frame_rgba, image_upright_tiff};

/// Where loading the file stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Loading,
    Ready,
    Failed(String),
}
