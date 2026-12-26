//! Shared D3D11 textures. The host makes a texture the editor draws into, and GPUI paints it
//! through the vendored `gpui` surface (`vendor/gpui/PATCHES.md`).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, IntoElement as _, ObjectFit, SharedSurface as Painted, Styled as _, px, surface,
};
use margin_editor_protocol::surface::{SharedSurface, create_device};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

/// The image the editor draws into.
pub type Native = SharedSurface;

/// The device the host makes its textures on and reads them with. One for the process, because a
/// texture belongs to the device that made it.
fn device() -> Result<&'static ID3D11Device> {
    struct Device(ID3D11Device);
    // SAFETY: A D3D11 device is free-threaded.
    unsafe impl Send for Device {}
    unsafe impl Sync for Device {}
    static DEVICE: OnceLock<Device> = OnceLock::new();
    if let Some(device) = DEVICE.get() {
        return Ok(&device.0);
    }
    let made = create_device()?;
    Ok(&DEVICE.get_or_init(|| Device(made)).0)
}

/// Ids for the surfaces the renderer caches its opened textures by.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub struct Backing {
    surface: SharedSurface,
    id: u64,
}

impl Backing {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let surface = SharedSurface::create(device()?, width, height)?;
        Ok(Self {
            surface,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        })
    }

    /// Nothing to do: the shared image is read as it is.
    pub fn frame_arrived(&self) {}

    pub fn native(&self) -> &Native {
        &self.surface
    }

    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        let rgba = self.surface.read_rgba(device().context("no device")?)?;
        Ok((self.surface.width, self.surface.height, rgba))
    }

    /// Drawn at the surface's own pixel size, pinned top left, so a frame is never scaled (and
    /// blurred) while a resize is in flight.
    pub fn element(&self, width: f32, height: f32) -> AnyElement {
        surface(Painted {
            id: self.id,
            handle: self.surface.raw_handle(),
            width: self.surface.width,
            height: self.surface.height,
        })
        .object_fit(ObjectFit::Fill)
        .absolute()
        .top_0()
        .left_0()
        .w(px(width))
        .h(px(height))
        .into_any_element()
    }
}

/// Windows has no call to hide the pointer while typing that GPUI exposes; the pointer stays.
pub fn hide_cursor_until_mouse_moves() {}
