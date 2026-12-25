//! The host's own wgpu 31 Vulkan device, used to allocate the exported images. The GPUI renderer
//! has its own device on the same GPU (matched by device UUID) and imports what this one exports.

use linux_surface_vk::{self as vk, Config};
use wgpu::hal::api::Vulkan;

pub struct Allocator {
    device: wgpu::Device,
    _queue: wgpu::Queue,
    pub config: Config,
}

impl Allocator {
    /// Opens a device on the adapter whose Vulkan device UUID is `uuid`, with the dma-buf
    /// extensions. The error says why a dma-buf cannot be allocated.
    pub fn new(uuid: [u8; 16]) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::VULKAN));
        let adapter = adapters
            .into_iter()
            .find(|adapter| {
                unsafe { adapter.as_hal::<Vulkan>() }.is_some_and(|hal| {
                    vk::device_uuid(hal.shared_instance().raw_instance(), hal.raw_physical_device())
                        == uuid
                })
            })
            .ok_or_else(|| format!("no Vulkan adapter has the UUID {}", vk::uuid_hex(&uuid)))?;
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("host_allocator"),
            ..Default::default()
        };
        let (config, open) = {
            let hal = unsafe { adapter.as_hal::<Vulkan>() }.ok_or("not a Vulkan adapter")?;
            let raw_instance = hal.shared_instance().raw_instance();
            let phys = hal.raw_physical_device();
            let config = vk::probe(raw_instance, phys)?.config;
            let extensions = vk::wanted_device_extensions(raw_instance, phys);
            let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
                for name in extensions {
                    if !args.extensions.contains(&name) {
                        args.extensions.push(name);
                    }
                }
            };
            let open = unsafe {
                hal.open_with_callback(
                    wgpu::Features::empty(),
                    &wgpu::Limits::default(),
                    &wgpu::MemoryHints::default(),
                    Some(Box::new(callback)),
                )
            }
            .map_err(|e| format!("open_with_callback: {e:?}"))?;
            (config, open)
        };
        let (device, queue) = unsafe { adapter.create_device_from_hal::<Vulkan>(open, &descriptor) }
            .map_err(|e| format!("create_device_from_hal: {e}"))?;
        Ok(Self {
            device,
            _queue: queue,
            config,
        })
    }

    /// A new BGRA8 image of this size whose memory is exported as a dma-buf.
    pub fn export(&self, width: u32, height: u32) -> Result<vk::Exported, String> {
        let hal = unsafe { self.device.as_hal::<Vulkan>() }.ok_or("not a Vulkan device")?;
        unsafe {
            vk::export(
                hal.shared_instance().raw_instance(),
                hal.raw_device(),
                hal.raw_physical_device(),
                self.config,
                width,
                height,
            )
        }
    }

    /// Frees an image from [`Allocator::export`]. The dma-buf stays valid while a descriptor of
    /// it is open anywhere.
    pub fn destroy(&self, image: vk::Image) {
        if let Some(hal) = unsafe { self.device.as_hal::<Vulkan>() } {
            unsafe { vk::destroy(hal.raw_device(), image) };
        }
    }
}
