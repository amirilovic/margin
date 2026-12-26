//! wgpu on Metal with no window. Render targets are Metal textures backed by the IOSurfaces
//! the host sent.

use anyhow::{Context as _, Result};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{
    MTLDevice as _, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use wgpu::hal::api::Metal;

/// The texture format of every surface: BGRA, 8 bits per channel, not sRGB-encoded. egui's
/// colours are already gamma-encoded, and the host samples the surface as `BGRA8Unorm`.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

/// How an editor asks for its device: the features and limits it needs, given the adapter. `None`
/// in [`crate::Options`] means wgpu's defaults, which the plain egui editors use.
pub type DeviceRequest = fn(&wgpu::Adapter) -> wgpu::DeviceDescriptor<'static>;

pub struct Gpu {
    /// Kept, not dropped as before, because an editor that draws 3D needs them to build an
    /// `egui_wgpu::RenderState` (`Editor::set_render_state`).
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The largest texture side the device takes, which egui needs to know.
    pub max_texture_side: usize,
}

impl Gpu {
    pub fn new(request: Option<DeviceRequest>) -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::METAL;
        let instance = wgpu::Instance::new(descriptor);
        let adapter =
            futures::executor::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                force_fallback_adapter: false,
                compatible_surface: None,
                ..Default::default()
            }))
            .context("no Metal adapter")?;
        let descriptor = match request {
            Some(request) => request(&adapter),
            None => wgpu::DeviceDescriptor {
                label: Some("margin-editor"),
                ..Default::default()
            },
        };
        let (device, queue) = futures::executor::block_on(adapter.request_device(&descriptor))
            .context("requesting device")?;
        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            max_texture_side,
        })
    }

    /// Wraps the pair of IOSurfaces the host sent as render targets.
    pub fn targets(
        &self,
        received: margin_editor_protocol::mach::ReceivedSurfaces,
    ) -> Result<[Target; 2]> {
        let [a, b] = received.surfaces;
        Ok([
            self.target(received.ids[0], a)?,
            self.target(received.ids[1], b)?,
        ])
    }

    /// Wraps an IOSurface from the host as a render target.
    fn target(&self, id: u32, surface: CFRetained<IOSurfaceRef>) -> Result<Target> {
        let width = surface.width() as u32;
        let height = surface.height() as u32;
        // SAFETY: The device is a Metal device because the instance only enables Metal.
        let hal_device = unsafe { self.device.as_hal::<Metal>() }.context("device is not Metal")?;
        let raw_device = hal_device.raw_device();
        // SAFETY: Plain descriptor setup on a fresh object.
        let raw_texture = unsafe {
            let descriptor =
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::BGRA8Unorm,
                    width as usize,
                    height as usize,
                    false,
                );
            descriptor.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
            raw_device.newTextureWithDescriptor_iosurface_plane(&descriptor, &surface, 0)
        }
        .context("newTextureWithDescriptor:iosurface:plane: returned nil")?;
        drop(hal_device);

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: The raw texture was made on this device with exactly this format and size.
        let hal_texture = unsafe {
            wgpu::hal::metal::Device::texture_from_raw(
                raw_texture,
                FORMAT,
                MTLTextureType::Type2D,
                1,
                1,
                wgpu::hal::CopyExtent {
                    width,
                    height,
                    depth: 1,
                },
                None,
            )
        };
        // SAFETY: As above; the contents may be discarded, so the state is uninitialized.
        let texture = unsafe {
            self.device.create_texture_from_hal::<Metal>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("iosurface"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                },
                wgpu::wgt::TextureUses::UNINITIALIZED,
            )
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Target {
            id,
            width,
            height,
            view,
            _texture: texture,
            _surface: surface,
        })
    }
}

/// One render target: an IOSurface, its Metal texture and the wgpu view of it.
pub struct Target {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub view: wgpu::TextureView,
    _texture: wgpu::Texture,
    _surface: CFRetained<IOSurfaceRef>,
}
