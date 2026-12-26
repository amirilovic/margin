//! Margin patch: draws `PaintSurface`s that another process fills, on Linux.
//!
//! A surface is a dma-buf (a linear BGRA8 Vulkan image the renderer imports on its own device)
//! or a memfd (the renderer maps it and uploads it with `queue.write_texture` when its frame
//! counter changes). Imported textures are cached by surface id and dropped when a frame does not
//! paint them.

use gpui::{PaintSurface, SharedSurface, SharedSurfaceMode};
use gpui_util::collections::FxHashMap;
use margin_editor_protocol::surface::{Surface, fd as ipc, vk};
use vk::Config;
use parking_lot::Mutex;
use std::collections::HashSet;
use std::sync::OnceLock;
use wgpu::hal::api::Vulkan;

/// What the renderer's device can do for shared surfaces. Read by the host to choose a mode.
#[derive(Clone, Debug)]
pub struct SurfaceSupport {
    /// The Vulkan device UUID, so the host allocates on the same GPU. `None` off Vulkan.
    pub device_uuid: Option<[u8; 16]>,
    pub adapter_name: String,
    pub backend: wgpu::Backend,
    /// The tiling both processes use, or why a dma-buf cannot be shared.
    pub dmabuf: Result<Config, String>,
}

static SUPPORT: Mutex<Option<SurfaceSupport>> = Mutex::new(None);

/// The renderer's own device, on which the host allocates the images it shares. Set only when
/// the device is Vulkan and can share dma-bufs.
static ALLOCATOR: Mutex<Option<wgpu::Device>> = Mutex::new(None);

/// Frees an image made by [`allocate`] when dropped. It holds the device, so the image outlives
/// no device it belongs to.
struct Keeper {
    device: wgpu::Device,
    image: vk::Image,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        // SAFETY: The image was made on this device. The renderer's own import is a separate
        // image over the same memory, and the memory stays while a descriptor of it is open.
        if let Some(hal) = unsafe { self.device.as_hal::<Vulkan>() } {
            unsafe { vk::destroy(hal.raw_device(), self.image) };
        }
    }
}

/// Makes a dma-buf surface of `width` by `height` pixels on the renderer's own device. The error
/// says why the renderer cannot share dma-bufs; the host then uses a memfd.
pub fn allocate(width: u32, height: u32) -> Result<Surface, String> {
    let support = surface_support().ok_or("the renderer has no device yet")?;
    let config = support.dmabuf?;
    let device = ALLOCATOR
        .lock()
        .clone()
        .ok_or("the renderer's device cannot allocate shared images")?;
    let exported = {
        let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or("the renderer is not on Vulkan")?;
        // SAFETY: The device was opened with the extensions of `wanted_device_extensions`.
        unsafe {
            vk::export(
                hal.shared_instance().raw_instance(),
                hal.raw_device(),
                hal.raw_physical_device(),
                config,
                width,
                height,
            )
        }?
    };
    let keeper = Keeper {
        device,
        image: exported.image,
    };
    Ok(Surface::dmabuf(
        exported,
        config,
        width,
        height,
        Box::new(keeper),
    ))
}

/// The support of the device the renderer selected, once it has one.
pub fn surface_support() -> Option<SurfaceSupport> {
    SUPPORT.lock().clone()
}

/// Called when a native adapter and device are chosen.
pub(crate) fn record_support(adapter: &wgpu::Adapter, device: &wgpu::Device) {
    let info = adapter.get_info();
    let mut support = SurfaceSupport {
        device_uuid: None,
        adapter_name: info.name.clone(),
        backend: info.backend,
        dmabuf: Err(format!("the {:?} back end cannot share dma-bufs", info.backend)),
    };
    if info.backend == wgpu::Backend::Vulkan
        && let Some(hal) = unsafe { device.as_hal::<Vulkan>() }
    {
        let instance = hal.shared_instance().raw_instance();
        let phys = hal.raw_physical_device();
        support.device_uuid = Some(vk::device_uuid(instance, phys));
        log::info!("shared surface: adapter {}", vk::describe(instance, phys));
        let enabled = |name: &std::ffi::CStr| {
            hal.enabled_device_extensions().iter().any(|n| *n == name)
        };
        support.dmabuf = match vk::probe(instance, phys) {
            Err(reason) => Err(reason),
            Ok(probe) => {
                let needs_dma_buf = probe.config.handle == vk::Handle::DmaBuf;
                if !enabled(vk::ash::khr::external_memory_fd::NAME)
                    || (needs_dma_buf && !enabled(vk::ash::ext::external_memory_dma_buf::NAME))
                {
                    Err("the device was created without the external memory extensions".into())
                } else {
                    Ok(probe.config)
                }
            }
        };
    }
    log::info!("shared surface: {support:?}");
    *ALLOCATOR.lock() = support.dmabuf.is_ok().then(|| device.clone());
    *SUPPORT.lock() = Some(support);
}

/// Callbacks into the host: a frame with surfaces was presented, or a surface could not be used.
pub struct SurfaceHooks {
    /// `(surface id, frame counter)`, once per surface in a frame, after the frame is presented.
    pub presented: Box<dyn Fn(u64, u64) + Send + Sync>,
    /// `(surface id, reason)`, once per surface that could not be imported or mapped.
    pub failed: Box<dyn Fn(u64, String) + Send + Sync>,
}

static HOOKS: OnceLock<SurfaceHooks> = OnceLock::new();

/// Sets the hooks. Only the first call has an effect.
pub fn set_surface_hooks(hooks: SurfaceHooks) {
    let _ = HOOKS.set(hooks);
}

pub(crate) fn notify_presented(surfaces: &[PaintSurface]) {
    if let Some(hooks) = HOOKS.get() {
        for surface in surfaces {
            (hooks.presented)(surface.shared.id, surface.shared.frame);
        }
    }
}

/// Creates the device. On Vulkan, and unless `SURFACE_SIM_NO_DMABUF` is set, the device gets the
/// dma-buf extensions, so that the renderer can import the host's images.
pub(crate) async fn request_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> anyhow::Result<(wgpu::Device, wgpu::Queue)> {
    let plain = || async {
        adapter
            .request_device(descriptor)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to create wgpu device: {e}"))
    };
    if adapter.get_info().backend != wgpu::Backend::Vulkan
        || std::env::var_os("SURFACE_SIM_NO_DMABUF").is_some()
    {
        return plain().await;
    }
    let open = {
        let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
            return plain().await;
        };
        let instance = hal.shared_instance().raw_instance();
        let phys = hal.raw_physical_device();
        if let Err(reason) = vk::probe(instance, phys) {
            log::info!("shared surface: no dma-buf on this adapter: {reason}");
            return plain().await;
        }
        let extensions = vk::wanted_device_extensions(instance, phys);
        let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
            for name in extensions {
                if !args.extensions.contains(&name) {
                    args.extensions.push(name);
                }
            }
        };
        unsafe {
            hal.open_with_callback(
                descriptor.required_features,
                &descriptor.required_limits,
                &descriptor.memory_hints,
                Some(Box::new(callback)),
            )
        }
    };
    match open {
        Ok(open) => unsafe { adapter.create_device_from_hal::<Vulkan>(open, descriptor) }
            .map_err(|e| anyhow::anyhow!("Failed to create wgpu device from hal: {e}")),
        Err(e) => {
            log::warn!("shared surface: opening the device with dma-buf extensions failed: {e:?}");
            plain().await
        }
    }
}

enum Source {
    DmaBuf,
    Memfd { map: ipc::Mapping },
}

struct Entry {
    texture: wgpu::Texture,
    params: wgpu::Buffer,
    group: wgpu::BindGroup,
    source: Source,
    uploaded: Option<u64>,
}

/// The textures of the surfaces a window paints.
#[derive(Default)]
pub(crate) struct SharedSurfaces {
    entries: FxHashMap<u64, Entry>,
    failed: HashSet<u64>,
}

impl SharedSurfaces {
    pub(crate) fn bind_group(&self, id: u64) -> Option<&wgpu::BindGroup> {
        self.entries.get(&id).map(|entry| &entry.group)
    }

    /// Imports new surfaces, uploads changed memfd frames and writes each surface's bounds.
    pub(crate) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        surfaces: &[PaintSurface],
        params: impl Fn(&PaintSurface) -> Vec<u8>,
    ) {
        for surface in surfaces {
            let shared = &surface.shared;
            if self.failed.contains(&shared.id) {
                continue;
            }
            if !self.entries.contains_key(&shared.id) {
                match Entry::new(device, layout, sampler, shared) {
                    Ok(entry) => {
                        log::info!(
                            "shared surface: opened surface {} {}x{} {:?}",
                            shared.id,
                            shared.width,
                            shared.height,
                            shared.mode
                        );
                        self.entries.insert(shared.id, entry);
                    }
                    Err(reason) => {
                        log::error!("shared surface: surface {} failed: {reason}", shared.id);
                        self.failed.insert(shared.id);
                        if let Some(hooks) = HOOKS.get() {
                            (hooks.failed)(shared.id, reason);
                        }
                        continue;
                    }
                }
            }
            let Some(entry) = self.entries.get_mut(&shared.id) else {
                continue;
            };
            queue.write_buffer(&entry.params, 0, &params(surface));
            if let Source::Memfd { map } = &entry.source
                && entry.uploaded != Some(shared.frame)
            {
                queue.write_texture(
                    entry.texture.as_image_copy(),
                    map.as_slice(),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(shared.stride),
                        rows_per_image: Some(shared.height),
                    },
                    wgpu::Extent3d {
                        width: shared.width,
                        height: shared.height,
                        depth_or_array_layers: 1,
                    },
                );
                entry.uploaded = Some(shared.frame);
            }
        }
    }

    /// Drops what this frame did not paint, which closes the imported descriptors.
    pub(crate) fn retain_painted(&mut self, surfaces: &[PaintSurface]) {
        let painted: HashSet<u64> = surfaces.iter().map(|s| s.shared.id).collect();
        self.entries.retain(|id, _| painted.contains(id));
        self.failed.retain(|id| painted.contains(id));
    }
}

impl Entry {
    fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        shared: &SharedSurface,
    ) -> Result<Self, String> {
        let size = wgpu::Extent3d {
            width: shared.width,
            height: shared.height,
            depth_or_array_layers: 1,
        };
        let (texture, source) = match shared.mode {
            SharedSurfaceMode::DmaBuf => (import_dmabuf(device, shared)?, Source::DmaBuf),
            SharedSurfaceMode::Memfd => {
                let len = shared.stride as usize * shared.height as usize;
                let map = ipc::Mapping::new(shared.fd, len, false)
                    .map_err(|e| format!("mmap of the memfd: {e}"))?;
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("memfd_surface"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Bgra8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                (texture, Source::Memfd { map })
            }
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("surface_params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // The BGRA shader reads only `t_y`. The layout is the YCbCr one, so binding 2 gets the
        // same view.
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("surface_bind_group"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        Ok(Self {
            texture,
            params,
            group,
            source,
            uploaded: None,
        })
    }
}

fn import_dmabuf(device: &wgpu::Device, shared: &SharedSurface) -> Result<wgpu::Texture, String> {
    let fd = ipc::dup(shared.fd).map_err(|e| format!("dup of the dma-buf: {e}"))?;
    let hal_texture = {
        let hal = unsafe { device.as_hal::<Vulkan>() }.ok_or("the renderer is not on Vulkan")?;
        let instance = hal.shared_instance().raw_instance();
        let phys = hal.raw_physical_device();
        let config = vk::probe(instance, phys)?.config;
        let image = unsafe {
            vk::import(
                instance,
                hal.raw_device(),
                phys,
                config,
                vk::Extent {
                    width: shared.width,
                    height: shared.height,
                    stride: shared.stride,
                },
                fd,
            )
        }?;
        let desc = wgpu::hal::TextureDescriptor {
            label: Some("dmabuf_surface"),
            size: wgpu::Extent3d {
                width: shared.width,
                height: shared.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUses::RESOURCE,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: vec![],
            texture_binding_view_dimension: None,
        };
        let raw_device = hal.raw_device().clone();
        unsafe {
            hal.texture_from_raw(
                image.image,
                &desc,
                Some(Box::new(move || vk::destroy(&raw_device, image))),
                wgpu::hal::vulkan::TextureMemory::External,
            )
        }
    };
    Ok(unsafe {
        device.create_texture_from_hal::<Vulkan>(
            hal_texture,
            &wgpu::TextureDescriptor {
                label: Some("dmabuf_surface"),
                size: wgpu::Extent3d {
                    width: shared.width,
                    height: shared.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::TextureUses::UNINITIALIZED,
            // The content comes from the other process. Do not let wgpu clear it first.
            true,
        )
    })
}
