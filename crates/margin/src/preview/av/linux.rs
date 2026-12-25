//! Linux: no decoder yet. A later task adds GStreamer. Until then no audio or video file opens
//! in Margin, so the media view shows its card with "Open with default app" (`xdg-open`), and a
//! picture GPUI cannot read reports the same.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use gpui::{AnyElement, RenderImage};

use super::Status;

/// What the media view says when a file needs a decoder.
pub const UNAVAILABLE: &str = "The preview is not available on Linux yet.";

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
pub fn frame_rgba(frame: &Frame) -> Option<(u32, u32, Vec<u8>)> {
    let size = frame.size(0);
    let bgra = frame.as_bytes(0)?;
    let mut rgba = bgra.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((size.width.0 as u32, size.height.0 as u32, rgba))
}

/// Nothing can make a player, so there is no value of this type.
enum Never {}

/// The player the media view drives. It cannot be made on Linux yet: [`Player::open`] fails.
pub struct Player(Never);

impl Player {
    pub fn open(_path: &Path, _video: bool) -> Result<Self> {
        Err(anyhow!(UNAVAILABLE))
    }

    pub fn status(&self) -> Status {
        match self.0 {}
    }

    pub fn duration(&self) -> Option<f64> {
        match self.0 {}
    }

    pub fn position(&self) -> f64 {
        match self.0 {}
    }

    pub fn is_playing(&self) -> bool {
        match self.0 {}
    }

    pub fn is_rolling(&self) -> bool {
        match self.0 {}
    }

    pub fn play(&self) {
        match self.0 {}
    }

    pub fn pause(&self) {
        match self.0 {}
    }

    pub fn seek(&self, _seconds: f64) {
        match self.0 {}
    }

    pub fn is_muted(&self) -> bool {
        match self.0 {}
    }

    pub fn set_muted(&self, _muted: bool) {
        match self.0 {}
    }

    pub fn video_size(&self) -> Option<(f32, f32)> {
        match self.0 {}
    }

    pub fn new_frame(&self) -> Option<Frame> {
        match self.0 {}
    }

    pub fn stop(&self) {
        match self.0 {}
    }
}

/// HEIC and other pictures GPUI cannot read need a decoder Linux does not have yet.
pub fn image_upright_tiff(_path: &Path) -> Result<Vec<u8>> {
    Err(anyhow!(UNAVAILABLE))
}
