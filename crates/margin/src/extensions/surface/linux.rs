//! Linux surfaces: dma-bufs the renderer allocates on its own device, or memfds, which GPUI
//! paints through the vendored `gpui` surface and `gpui_renderer_wgpu` (see their PATCHES.md).
//!
//! The mode is chosen per surface. A dma-buf is used when the renderer's device is Vulkan and
//! can export and import one. Otherwise, and after any failure of a dma-buf, a memfd is used and
//! the log says why. The choice is made once per process: after a failure every new surface is a
//! memfd, and views that hold dma-bufs ask for new pairs (see [`fallback_epoch`]).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Once, OnceLock};

use anyhow::Result;
use gpui::{
    AnyElement, IntoElement as _, ObjectFit, SharedSurface as Painted, SharedSurfaceMode,
    Styled as _, px, surface,
};
use margin_editor_protocol::protocol::SurfaceMode;
use margin_editor_protocol::surface::Surface;

/// The image the editor draws into.
pub type Native = Surface;

/// Ids for the surfaces the renderer caches its imports by.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Set once a dma-buf failed, or the renderer cannot share them.
static MEMFD_ONLY: AtomicBool = AtomicBool::new(false);

/// Counts the times the mode fell back after surfaces were already made, so a view can tell.
static EPOCH: AtomicU64 = AtomicU64::new(0);

static LOGGED: Once = Once::new();
static HOOKS: OnceLock<()> = OnceLock::new();

/// Changes whenever surfaces made earlier cannot be shown and must be replaced.
pub fn fallback_epoch() -> u64 {
    EPOCH.load(Ordering::SeqCst)
}

/// Switches to memfd surfaces for good, and says why. Views see the epoch change. Returns
/// whether this call made the switch: false when surfaces were memfds already.
pub fn fall_back_to_memfd(reason: &str) -> bool {
    if MEMFD_ONLY.swap(true, Ordering::SeqCst) {
        return false;
    }
    log::warn!("shared surfaces: switching to the memfd fallback: {reason}");
    EPOCH.fetch_add(1, Ordering::SeqCst);
    true
}

/// The device UUID of the renderer's GPU as hex, for the editor to open its device on the same
/// GPU. `None` before the renderer has a device, or off Vulkan.
pub fn adapter_uuid() -> Option<String> {
    let uuid = gpui_renderer_wgpu::surface_support()?.device_uuid?;
    Some(
        uuid.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    )
}

fn install_hooks() {
    HOOKS.get_or_init(|| {
        gpui_renderer_wgpu::set_surface_hooks(gpui_renderer_wgpu::SurfaceHooks {
            presented: Box::new(|_, _| {}),
            failed: Box::new(|id, reason| {
                let _ = fall_back_to_memfd(&format!(
                    "the renderer could not use surface {id}: {reason}"
                ));
            }),
        });
    });
}

fn make(width: u32, height: u32) -> Result<Surface> {
    install_hooks();
    if !MEMFD_ONLY.load(Ordering::SeqCst) {
        match gpui_renderer_wgpu::allocate_shared_surface(width, height) {
            Ok(surface) => {
                LOGGED.call_once(|| {
                    log::info!(
                        "shared surfaces: dma-buf mode ({})",
                        surface.config.map(|c| c.name()).unwrap_or_default()
                    );
                });
                return Ok(surface);
            }
            Err(reason) => {
                LOGGED.call_once(|| {
                    log::info!("shared surfaces: memfd mode (fallback: {reason})");
                });
            }
        }
    }
    Surface::memfd(width, height)
}

pub struct Backing {
    surface: Surface,
    id: u64,
    /// Counts the frames the editor announced, so the renderer uploads a memfd again.
    frame: AtomicU64,
}

impl Backing {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        Ok(Self {
            surface: make(width, height)?,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            frame: AtomicU64::new(0),
        })
    }

    pub fn native(&self) -> &Native {
        &self.surface
    }

    /// The editor announced a finished frame in this surface.
    pub fn frame_arrived(&self) {
        self.frame.fetch_add(1, Ordering::SeqCst);
    }

    pub fn read_rgba(&self) -> Result<(u32, u32, Vec<u8>)> {
        let rgba = self.surface.read_rgba()?;
        Ok((self.surface.width, self.surface.height, rgba))
    }

    /// Drawn at the surface's own pixel size, pinned top left, so a frame is never scaled (and
    /// blurred) while a resize is in flight.
    pub fn element(&self, width: f32, height: f32) -> AnyElement {
        surface(Painted {
            id: self.id,
            fd: self.surface.raw_fd(),
            width: self.surface.width,
            height: self.surface.height,
            mode: match self.surface.mode {
                SurfaceMode::Dmabuf => SharedSurfaceMode::DmaBuf,
                SurfaceMode::Memfd => SharedSurfaceMode::Memfd,
            },
            stride: self.surface.stride,
            frame: self.frame.load(Ordering::SeqCst),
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

/// The pointer stays where it is: GPUI has no call to hide it while typing.
pub fn hide_cursor_until_mouse_moves() {}
