//! Shared D3D11 textures. The painting side needs the vendored `gpui` patch and arrives with
//! the surface host milestone; until then creating one fails with a clear error and the tab
//! shows the editor's error banner.

use anyhow::{Result, bail};
use gpui::{AnyElement, IntoElement as _};
use margin_editor_protocol::surface::SharedSurface;

/// The image the editor draws into.
pub type Native = SharedSurface;

pub struct Backing {
    surface: SharedSurface,
}

impl Backing {
    pub fn new(_width: u32, _height: u32) -> Result<Self> {
        bail!("extension editors are not available on Windows yet")
    }

    pub fn native(&self) -> &Native {
        &self.surface
    }

    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        bail!("extension editors are not available on Windows yet")
    }

    pub fn element(&self, _width: f32, _height: f32) -> AnyElement {
        gpui::Empty.into_any_element()
    }
}

/// Windows has no call to hide the pointer while typing that GPUI exposes; the pointer stays.
pub fn hide_cursor_until_mouse_moves() {}
