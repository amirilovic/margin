//! wgpu on Direct3D 12 with no window. Render targets are D3D12 resources opened from the
//! shared NT handles the host sent. The host made them as D3D11 textures with
//! `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`.

use std::os::windows::io::AsRawHandle as _;

use anyhow::{Context as _, Result};
use margin_editor_protocol::surface::ReceivedSurfaces;
use wgpu::hal::api::Dx12;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// The texture format of every surface: BGRA, 8 bits per channel, not sRGB-encoded. egui's
/// colours are already gamma-encoded, and the host samples the surface as `BGRA8Unorm`.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The largest texture side the device takes, which egui needs to know.
    pub max_texture_side: usize,
}

impl Gpu {
    pub fn new() -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = wgpu::Backends::DX12;
        let instance = wgpu::Instance::new(descriptor);
        // A machine with no GPU has only the software adapter (WARP), which the first request
        // may skip as a fallback.
        let adapter = [false, true]
            .into_iter()
            .find_map(|fallback| {
                futures::executor::block_on(instance.request_adapter(
                    &wgpu::RequestAdapterOptions {
                        power_preference: wgpu::PowerPreference::LowPower,
                        force_fallback_adapter: fallback,
                        compatible_surface: None,
                        ..Default::default()
                    },
                ))
                .ok()
            })
            .context("no Direct3D 12 adapter, not even WARP")?;
        log::debug!("adapter: {:?}", adapter.get_info());
        let (device, queue) =
            futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("margin-editor"),
                ..Default::default()
            }))
            .context("requesting device")?;
        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        Ok(Self {
            device,
            queue,
            max_texture_side,
        })
    }

    /// Wraps the pair of shared textures the host sent as render targets.
    pub fn targets(&self, received: ReceivedSurfaces) -> Result<[Target; 2]> {
        let ReceivedSurfaces {
            ids,
            width,
            height,
            handles,
        } = received;
        let [a, b] = handles;
        Ok([
            self.target(ids[0], width, height, a)?,
            self.target(ids[1], width, height, b)?,
        ])
    }

    fn target(
        &self,
        id: u32,
        width: u32,
        height: u32,
        handle: std::os::windows::io::OwnedHandle,
    ) -> Result<Target> {
        // SAFETY: The device is a Direct3D 12 device because the instance only enables DX12.
        let hal_device = unsafe { self.device.as_hal::<Dx12>() }.context("device is not DX12")?;
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: `handle` is an NT handle to a shared texture, duplicated into this process.
        unsafe {
            hal_device
                .raw_device()
                .OpenSharedHandle(HANDLE(handle.as_raw_handle()), &mut resource)
        }
        .context("OpenSharedHandle")?;
        let resource = resource.context("OpenSharedHandle returned no resource")?;
        drop(hal_device);

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // SAFETY: The resource is a 2D BGRA texture of this size, made to be a render target.
        let hal_texture = unsafe {
            wgpu::hal::dx12::Device::texture_from_raw(
                resource,
                FORMAT,
                wgpu::TextureDimension::D2,
                size,
                1,
                1,
            )
        };
        // SAFETY: As above; the contents may be discarded, so the state is uninitialized.
        let texture = unsafe {
            self.device.create_texture_from_hal::<Dx12>(
                hal_texture,
                &wgpu::TextureDescriptor {
                    label: Some("shared surface"),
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
            _handle: handle,
        })
    }
}

/// One render target: a shared texture and the wgpu view of it.
pub struct Target {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub view: wgpu::TextureView,
    _texture: wgpu::Texture,
    _handle: std::os::windows::io::OwnedHandle,
}

impl Target {
    /// Nothing to copy: the GPU drew into the host's surface itself.
    pub fn copy_out(&self, _encoder: &mut wgpu::CommandEncoder) {}

    /// Nothing to write: the GPU drew into the host's surface itself.
    pub fn write_out(&mut self, _device: &wgpu::Device) -> Result<()> {
        Ok(())
    }
}
