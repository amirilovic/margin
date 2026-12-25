//! Linux: no shared surfaces yet. Making one fails with the protocol's message, so a surface
//! extension shows that it is not available on Linux yet.

use anyhow::{Result, anyhow};
use gpui::{AnyElement, IntoElement as _, div};
use margin_editor_protocol::surface::{Surface, UNAVAILABLE};

/// The image the editor draws into.
pub type Native = Surface;

pub struct Backing {
    surface: Surface,
}

impl Backing {
    pub fn new(_width: u32, _height: u32) -> Result<Self> {
        Err(anyhow!(UNAVAILABLE))
    }

    pub fn native(&self) -> &Native {
        &self.surface
    }

    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        Err(anyhow!(UNAVAILABLE))
    }

    pub fn element(&self, _width: f32, _height: f32) -> AnyElement {
        div().into_any_element()
    }
}

/// The pointer stays where it is: GPUI has no call to hide it while typing.
pub fn hide_cursor_until_mouse_moves() {}
