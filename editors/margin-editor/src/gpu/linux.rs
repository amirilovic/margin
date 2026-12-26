//! wgpu on Vulkan with no window. Render targets are the host's surfaces.
//!
//! A dma-buf surface is imported as a Vulkan image on this process's device, so egui draws
//! straight into the host's memory. A memfd surface cannot be drawn into by the GPU, so egui
//! draws into a private texture, which is copied to a buffer and written into the memfd after
//! each frame. The device is opened on the GPU the host's renderer uses (its Vulkan device UUID
//! is in the environment), with the external memory extensions when the driver has them.

use std::os::fd::{AsRawFd as _, OwnedFd};

use anyhow::{Context as _, Result, anyhow, bail};
use margin_editor_protocol::protocol::{SURFACE_ADAPTER_ENV, SurfaceMode};
use margin_editor_protocol::surface::{ReceivedSurfaces, fd, vk};
use wgpu::hal::api::Vulkan;

/// The texture format of every surface: BGRA, 8 bits per channel, not sRGB-encoded. egui's
/// colours are already gamma-encoded, and the host samples the surface as `BGRA8Unorm`.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// The largest texture side the device takes, which egui needs to know.
    pub max_texture_side: usize,
    /// Whether the device was opened with what importing a dma-buf takes.
    dmabuf: Result<(), String>,
}

/// The adapter with the Vulkan device UUID the host named, or the first one.
fn pick_adapter(instance: &wgpu::Instance, wanted: Option<[u8; 16]>) -> Option<wgpu::Adapter> {
    let adapters = futures::executor::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    if let Some(uuid) = wanted {
        for adapter in &adapters {
            // SAFETY: `as_hal` only reads the adapter's raw handles.
            let found = unsafe { adapter.as_hal::<Vulkan>() }.map(|hal| {
                vk::device_uuid(
                    hal.shared_instance().raw_instance(),
                    hal.raw_physical_device(),
                )
            });
            if found == Some(uuid) {
                return Some(adapter.clone());
            }
        }
        log::warn!(
            "no adapter has the host's device UUID {}, using the first",
            vk::uuid_hex(&uuid)
        );
    }
    adapters.into_iter().next()
}

impl Gpu {
    pub fn new() -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // Vulkan is what a dma-buf needs. GL is for a machine without Vulkan, which can only
        // use memfd surfaces.
        descriptor.backends = wgpu::Backends::VULKAN | wgpu::Backends::GL;
        let instance = wgpu::Instance::new(descriptor);
        let wanted = std::env::var(SURFACE_ADAPTER_ENV)
            .ok()
            .and_then(|hex| vk::uuid_from_hex(&hex));
        let adapter = pick_adapter(&instance, wanted)
            .context("no Vulkan or OpenGL adapter, not even a software one")?;
        let info = adapter.get_info();
        log::info!("adapter: {} on {:?}", info.name, info.backend);

        let device_descriptor = wgpu::DeviceDescriptor {
            label: Some("margin-editor"),
            ..Default::default()
        };
        let mut dmabuf: Result<(), String> = Err(format!(
            "the {:?} back end cannot share dma-bufs",
            info.backend
        ));
        let mut opened = None;
        if info.backend == wgpu::Backend::Vulkan
            && std::env::var_os("SURFACE_SIM_NO_DMABUF").is_none()
        {
            // SAFETY: `as_hal` only reads the adapter's raw handles.
            if let Some(hal) = unsafe { adapter.as_hal::<Vulkan>() } {
                let instance = hal.shared_instance().raw_instance();
                let phys = hal.raw_physical_device();
                log::info!("adapter: {}", vk::describe(instance, phys));
                match vk::probe(instance, phys) {
                    Err(reason) => dmabuf = Err(reason),
                    Ok(_) => {
                        dmabuf = Ok(());
                        let extensions = vk::wanted_device_extensions(instance, phys);
                        let callback =
                            move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
                                for name in extensions {
                                    if !args.extensions.contains(&name) {
                                        args.extensions.push(name);
                                    }
                                }
                            };
                        // SAFETY: Opens a device on the adapter's own physical device with
                        // the extensions the probe found.
                        match unsafe {
                            hal.open_with_callback(
                                device_descriptor.required_features,
                                &device_descriptor.required_limits,
                                &device_descriptor.memory_hints,
                                Some(Box::new(callback)),
                            )
                        } {
                            Ok(open) => opened = Some(open),
                            Err(error) => {
                                dmabuf = Err(format!(
                                    "opening the device with dma-buf support: {error:?}"
                                ));
                            }
                        }
                    }
                }
            }
        } else if std::env::var_os("SURFACE_SIM_NO_DMABUF").is_some() {
            dmabuf = Err("dma-buf support switched off by SURFACE_SIM_NO_DMABUF".into());
        }
        let (device, queue) = match opened {
            // SAFETY: `open` came from this adapter.
            Some(open) => {
                unsafe { adapter.create_device_from_hal::<Vulkan>(open, &device_descriptor) }
                    .context("creating the device from the Vulkan one")?
            }
            None => futures::executor::block_on(adapter.request_device(&device_descriptor))
                .context("requesting device")?,
        };
        match &dmabuf {
            Ok(()) => log::info!("dma-buf surfaces can be imported on this device"),
            Err(reason) => log::info!("no dma-buf import on this device: {reason}"),
        }
        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        Ok(Self {
            device,
            queue,
            max_texture_side,
            dmabuf,
        })
    }

    /// Wraps the pair of surfaces the host sent as render targets.
    pub fn targets(&self, received: ReceivedSurfaces) -> Result<[Target; 2]> {
        let ReceivedSurfaces {
            ids,
            width,
            height,
            stride,
            mode,
            config,
            fds,
        } = received;
        let [a, b] = fds;
        let make = |id: u32, fd: OwnedFd| match mode {
            SurfaceMode::Dmabuf => {
                let config = config.context("a dma-buf surface came without its layout")?;
                self.import_dmabuf(id, fd, width, height, stride, config)
            }
            SurfaceMode::Memfd => self.open_memfd(id, fd, width, height, stride),
        };
        Ok([make(ids[0], a)?, make(ids[1], b)?])
    }

    fn import_dmabuf(
        &self,
        id: u32,
        fd: OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
        config: vk::Config,
    ) -> Result<Target> {
        if let Err(reason) = &self.dmabuf {
            bail!("this device cannot import a dma-buf: {reason}");
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let hal_texture = {
            // SAFETY: `as_hal` only reads the device's raw handles.
            let hal = unsafe { self.device.as_hal::<Vulkan>() }
                .context("the device is not a Vulkan device")?;
            // SAFETY: The device was opened with the extensions of `wanted_device_extensions`.
            let image = unsafe {
                vk::import(
                    hal.shared_instance().raw_instance(),
                    hal.raw_device(),
                    hal.raw_physical_device(),
                    config,
                    vk::Extent {
                        width,
                        height,
                        stride,
                    },
                    fd,
                )
            }
            .map_err(|reason| anyhow!(reason))?;
            let hal_desc = wgpu::hal::TextureDescriptor {
                label: Some("shared surface"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUses::COLOR_TARGET,
                memory_flags: wgpu::hal::MemoryFlags::empty(),
                view_formats: vec![],
            };
            let destroy_device = hal.raw_device().clone();
            // SAFETY: The image has this size and format and was made to be a render target.
            // wgpu frees it through the callback when the texture drops.
            unsafe {
                hal.texture_from_raw(
                    image.image,
                    &hal_desc,
                    Some(Box::new(move || vk::destroy(&destroy_device, image))),
                    wgpu::hal::vulkan::TextureMemory::External,
                )
            }
        };
        // SAFETY: As above; the contents may be discarded, so the state is uninitialized.
        let texture = unsafe {
            self.device.create_texture_from_hal::<Vulkan>(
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
            texture,
            copy: None,
        })
    }

    fn open_memfd(
        &self,
        id: u32,
        fd: OwnedFd,
        width: u32,
        height: u32,
        stride: u32,
    ) -> Result<Target> {
        let row_bytes = u64::from(width) * 4;
        if u64::from(stride) < row_bytes {
            anyhow::bail!("stride {stride} is below the row size {row_bytes}");
        }
        let len = usize::try_from(u64::from(stride) * u64::from(height))
            .context("the surface is too large")?;
        let map = fd::Mapping::new(fd.as_raw_fd(), len, true).context("mapping the memfd")?;
        // The mapping stays valid after the descriptor is closed, so nothing stays open here.
        drop(fd);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("private surface"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let padded_row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded_row) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Target {
            id,
            width,
            height,
            view,
            texture,
            copy: Some(MemfdCopy {
                readback,
                padded_row,
                stride,
                map,
            }),
        })
    }
}

/// Where the frames of a memfd surface go after the GPU drew them.
struct MemfdCopy {
    readback: wgpu::Buffer,
    padded_row: u32,
    stride: u32,
    map: fd::Mapping,
}

/// One render target: the imported dma-buf, or a private texture for a memfd.
pub struct Target {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub view: wgpu::TextureView,
    texture: wgpu::Texture,
    copy: Option<MemfdCopy>,
}

impl Target {
    /// Records the copy of the finished frame into the readback buffer. Only a memfd needs it.
    pub fn copy_out(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(copy) = &self.copy else {
            return;
        };
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &copy.readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(copy.padded_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// After the GPU finished: writes the copied rows into the memfd. Only a memfd needs it.
    pub fn write_out(&mut self, device: &wgpu::Device) -> Result<()> {
        let Some(copy) = &mut self.copy else {
            return Ok(());
        };
        let (tx, rx) = std::sync::mpsc::channel();
        copy.readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("waiting for the readback")?;
        rx.recv()
            .context("the readback callback never ran")?
            .context("mapping the readback buffer")?;
        {
            let data = copy
                .readback
                .slice(..)
                .get_mapped_range()
                .context("reading the readback buffer")?;
            let out = copy.map.as_mut_slice();
            let row_bytes = self.width as usize * 4;
            for y in 0..self.height as usize {
                let src = y * copy.padded_row as usize;
                let dst = y * copy.stride as usize;
                out[dst..dst + row_bytes].copy_from_slice(&data[src..src + row_bytes]);
            }
        }
        copy.readback.unmap();
        Ok(())
    }
}
