//! Windows back end placeholder: Media Foundation for audio and video and WIC for pictures
//! arrive in the media milestone. Until then every file reports that it cannot be opened.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail};
use gpui::{AnyElement, RenderImage};

use super::Status;

/// A video frame GPUI paints: decoded BGRA pixels.
pub type Frame = Arc<RenderImage>;

/// The element that paints `frame` fitted into its parent with the aspect ratio kept.
pub fn frame_element(frame: Frame) -> AnyElement {
    use gpui::{IntoElement as _, ObjectFit, Styled as _, StyledImage as _, img};
    img(frame)
        .object_fit(ObjectFit::Contain)
        .size_full()
        .into_any_element()
}

/// The frame's pixels as RGBA rows with their size, for captures.
pub fn frame_rgba(_frame: &Frame) -> Option<(u32, u32, Vec<u8>)> {
    None
}

pub struct Player;

impl Player {
    pub fn open(_path: &Path, _video: bool) -> Result<Self> {
        bail!("audio and video are not available on Windows yet")
    }

    pub fn status(&self) -> Status {
        Status::Failed("audio and video are not available on Windows yet".into())
    }

    pub fn duration(&self) -> Option<f64> {
        None
    }

    pub fn position(&self) -> f64 {
        0.
    }

    pub fn is_playing(&self) -> bool {
        false
    }

    pub fn is_rolling(&self) -> bool {
        false
    }

    pub fn play(&self) {}

    pub fn pause(&self) {}

    pub fn seek(&self, _seconds: f64) {}

    pub fn is_muted(&self) -> bool {
        false
    }

    pub fn set_muted(&self, _muted: bool) {}

    pub fn video_size(&self) -> Option<(f32, f32)> {
        None
    }

    pub fn new_frame(&self) -> Option<Frame> {
        None
    }

    pub fn stop(&self) {}
}

/// Decodes a picture GPUI cannot read to an uncompressed TIFF.
pub fn image_upright_tiff(_path: &Path) -> Result<Vec<u8>> {
    bail!("this picture type is not available on Windows yet")
}
