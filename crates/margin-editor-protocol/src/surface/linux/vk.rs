//! A linear BGRA8 Vulkan image whose memory is exported as a dma-buf by one process and imported
//! by another. Everything here works on raw `ash` handles, so the host (wgpu 31) and the child
//! (wgpu 30) share it: both versions of wgpu-hal use ash 0.38 and expose their raw handles.

pub use ash;
use ash::{ext, khr, vk};

use std::collections::HashSet;
use std::ffi::CStr;
use std::os::fd::{FromRawFd, OwnedFd};

pub const FORMAT: vk::Format = vk::Format::B8G8R8A8_UNORM;
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
        | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// What kind of descriptor the image's memory is exported as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// `VK_EXT_external_memory_dma_buf`: works between any two drivers that speak dma-buf.
    DmaBuf,
    /// `VK_KHR_external_memory_fd` with an opaque descriptor: both sides must be the same
    /// driver on the same device. Only chosen when `SURFACE_ALLOW_OPAQUE_FD` is set, as a stand-in
    /// where the driver cannot export dma-bufs.
    OpaqueFd,
}

impl Handle {
    fn flag(self) -> vk::ExternalMemoryHandleTypeFlags {
        match self {
            Handle::DmaBuf => vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
            Handle::OpaqueFd => vk::ExternalMemoryHandleTypeFlags::OPAQUE_FD,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Handle::DmaBuf => "dmabuf",
            Handle::OpaqueFd => "opaque-fd",
        }
    }
}

/// The handle type and layout both processes use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub handle: Handle,
    pub tiling: Tiling,
}

impl Config {
    pub fn name(self) -> String {
        format!("{}/{}", self.handle.name(), self.tiling.name())
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let (handle, tiling) = name.split_once('/')?;
        Some(Self {
            handle: match handle {
                "dmabuf" => Handle::DmaBuf,
                "opaque-fd" => Handle::OpaqueFd,
                _ => return None,
            },
            tiling: Tiling::from_name(tiling)?,
        })
    }
}

/// How the image is laid out in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tiling {
    /// `VK_IMAGE_TILING_LINEAR`: rows follow each other at the row pitch.
    Linear,
    /// `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT` with the single modifier `DRM_FORMAT_MOD_LINEAR`.
    DrmModifierLinear,
}

impl Tiling {
    pub fn name(self) -> &'static str {
        match self {
            Tiling::Linear => "linear",
            Tiling::DrmModifierLinear => "drm-modifier-linear",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "linear" => Some(Tiling::Linear),
            "drm-modifier-linear" => Some(Tiling::DrmModifierLinear),
            _ => None,
        }
    }
}

/// What a physical device offers for sharing, as text for the logs.
#[derive(Clone, Debug)]
pub struct Probe {
    pub config: Config,
    pub extensions: Vec<String>,
}

fn device_extension_set(
    instance: &ash::Instance,
    phys: vk::PhysicalDevice,
) -> Result<HashSet<String>, String> {
    let props = unsafe { instance.enumerate_device_extension_properties(phys) }
        .map_err(|e| format!("enumerate_device_extension_properties: {e}"))?;
    Ok(props
        .iter()
        .filter_map(|p| p.extension_name_as_c_str().ok())
        .map(|c| c.to_string_lossy().into_owned())
        .collect())
}

fn ext_name(name: &CStr) -> String {
    name.to_string_lossy().into_owned()
}

/// The device extensions to add when the wgpu device is created, among the ones `phys` has.
pub fn wanted_device_extensions(
    instance: &ash::Instance,
    phys: vk::PhysicalDevice,
) -> Vec<&'static CStr> {
    let have = device_extension_set(instance, phys).unwrap_or_default();
    [
        khr::external_memory::NAME,
        khr::external_memory_fd::NAME,
        ext::external_memory_dma_buf::NAME,
        khr::image_format_list::NAME,
        ext::image_drm_format_modifier::NAME,
    ]
    .into_iter()
    .filter(|n| have.contains(&ext_name(n)))
    .collect()
}

/// The 16-byte device UUID of `phys`.
pub fn device_uuid(instance: &ash::Instance, phys: vk::PhysicalDevice) -> [u8; 16] {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    unsafe { instance.get_physical_device_properties2(phys, &mut props) };
    id.device_uuid
}

pub fn uuid_hex(uuid: &[u8; 16]) -> String {
    uuid.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn uuid_from_hex(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// A one-line description of `phys`, with the driver version.
pub fn describe(instance: &ash::Instance, phys: vk::PhysicalDevice) -> String {
    let mut driver = vk::PhysicalDeviceDriverProperties::default();
    let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut driver);
    unsafe { instance.get_physical_device_properties2(phys, &mut props) };
    let name = props
        .properties
        .device_name_as_c_str()
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_default();
    let driver_name = driver
        .driver_name_as_c_str()
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_default();
    let driver_info = driver
        .driver_info_as_c_str()
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{name}, driver {driver_name} {driver_info}")
}

fn image_info<'a>(width: u32, height: u32, tiling: vk::ImageTiling) -> vk::ImageCreateInfo<'a> {
    vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(tiling)
        .usage(USAGE)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
}

/// Says whether `phys` can export and import a BGRA8 image as a dma-buf (or, when
/// `SURFACE_ALLOW_OPAQUE_FD` is set, as an opaque descriptor), and which layout to use. The error
/// says what is missing.
pub fn probe(instance: &ash::Instance, phys: vk::PhysicalDevice) -> Result<Probe, String> {
    let have = device_extension_set(instance, phys)?;
    let mut sorted: Vec<String> = have
        .iter()
        .filter(|n| n.contains("external_memory") || n.contains("drm_format") || n.contains("dma"))
        .cloned()
        .collect();
    sorted.sort();
    if !have.contains(&ext_name(khr::external_memory_fd::NAME)) {
        return Err(format!(
            "the device lacks {} (it has: {})",
            ext_name(khr::external_memory_fd::NAME),
            sorted.join(", ")
        ));
    }
    let mut handles = vec![Handle::DmaBuf];
    if std::env::var_os("SURFACE_ALLOW_OPAQUE_FD").is_some() {
        handles.push(Handle::OpaqueFd);
    }
    let mut reasons = Vec::new();
    for handle in handles {
        if handle == Handle::DmaBuf && !have.contains(&ext_name(ext::external_memory_dma_buf::NAME))
        {
            reasons.push(format!(
                "the device lacks {} (it has: {})",
                ext_name(ext::external_memory_dma_buf::NAME),
                sorted.join(", ")
            ));
            continue;
        }
        for tiling in [Tiling::Linear, Tiling::DrmModifierLinear] {
            let label = format!("{}/{}", handle.name(), tiling.name());
            if tiling == Tiling::DrmModifierLinear
                && (handle != Handle::DmaBuf
                    || !have.contains(&ext_name(ext::image_drm_format_modifier::NAME)))
            {
                reasons.push(format!(
                    "{label}: needs dma-buf and VK_EXT_image_drm_format_modifier"
                ));
                continue;
            }
            let mut external =
                vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(handle.flag());
            let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
                .drm_format_modifier(0)
                .sharing_mode(vk::SharingMode::EXCLUSIVE);
            let mut info = vk::PhysicalDeviceImageFormatInfo2::default()
                .format(FORMAT)
                .ty(vk::ImageType::TYPE_2D)
                .usage(USAGE)
                .push_next(&mut external);
            info = match tiling {
                Tiling::Linear => info.tiling(vk::ImageTiling::LINEAR),
                Tiling::DrmModifierLinear => info
                    .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                    .push_next(&mut modifier_info),
            };
            let mut external_props = vk::ExternalImageFormatProperties::default();
            let mut out = vk::ImageFormatProperties2::default().push_next(&mut external_props);
            let result = unsafe {
                instance.get_physical_device_image_format_properties2(phys, &info, &mut out)
            };
            match result {
                Ok(()) => {
                    let features = external_props
                        .external_memory_properties
                        .external_memory_features;
                    let need = vk::ExternalMemoryFeatureFlags::EXPORTABLE
                        | vk::ExternalMemoryFeatureFlags::IMPORTABLE;
                    if features.contains(need) {
                        return Ok(Probe {
                            config: Config { handle, tiling },
                            extensions: sorted,
                        });
                    }
                    reasons.push(format!(
                        "{label}: image features are {features:?}, not exportable and importable"
                    ));
                }
                Err(e) => reasons.push(format!("{label}: image format query: {e}")),
            }
        }
    }
    Err(reasons.join("; "))
}

fn pick_memory_type(
    instance: &ash::Instance,
    phys: vk::PhysicalDevice,
    allowed_bits: u32,
) -> Option<u32> {
    let mem = unsafe { instance.get_physical_device_memory_properties(phys) };
    let types = &mem.memory_types[..mem.memory_type_count as usize];
    let device_local = types.iter().enumerate().find(|(i, t)| {
        allowed_bits & (1 << i) != 0
            && t.property_flags
                .contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
    });
    device_local
        .or_else(|| {
            types
                .iter()
                .enumerate()
                .find(|(i, _)| allowed_bits & (1 << i) != 0)
        })
        .map(|(i, _)| i as u32)
}

/// An image and its memory. The caller destroys it with [`destroy`] after every wgpu object that
/// uses it is gone.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub image: vk::Image,
    pub memory: vk::DeviceMemory,
}

/// An exported image: the dma-buf and what the importer needs to know.
pub struct Exported {
    pub image: Image,
    pub fd: OwnedFd,
    pub stride: u32,
    pub size: u64,
    pub modifier: u64,
}

/// Destroys the image and frees its memory.
///
/// # Safety
/// The device must be the one that made them and nothing may use them any more.
pub unsafe fn destroy(device: &ash::Device, image: Image) {
    unsafe {
        device.destroy_image(image.image, None);
        device.free_memory(image.memory, None);
    }
}

fn row_pitch(
    instance: &ash::Instance,
    device: &ash::Device,
    image: vk::Image,
    tiling: Tiling,
) -> Result<(u32, u64), String> {
    let (aspect, modifier) = match tiling {
        Tiling::Linear => (vk::ImageAspectFlags::COLOR, 0),
        Tiling::DrmModifierLinear => {
            let loader = ext::image_drm_format_modifier::Device::new(instance, device);
            let mut props = vk::ImageDrmFormatModifierPropertiesEXT::default();
            unsafe { loader.get_image_drm_format_modifier_properties(image, &mut props) }
                .map_err(|e| format!("get_image_drm_format_modifier_properties: {e}"))?;
            (
                vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
                props.drm_format_modifier,
            )
        }
    };
    let layout = unsafe {
        device.get_image_subresource_layout(
            image,
            vk::ImageSubresource {
                aspect_mask: aspect,
                mip_level: 0,
                array_layer: 0,
            },
        )
    };
    Ok((layout.row_pitch as u32, modifier))
}

/// Creates an image whose memory can be exported, and exports it as a dma-buf.
///
/// # Safety
/// `device` must belong to `phys` and have the extensions of [`wanted_device_extensions`].
pub unsafe fn export(
    instance: &ash::Instance,
    device: &ash::Device,
    phys: vk::PhysicalDevice,
    config: Config,
    width: u32,
    height: u32,
) -> Result<Exported, String> {
    let tiling = config.tiling;
    let handle = config.handle.flag();
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(handle);
    let modifiers = [0u64];
    let mut modifier_list =
        vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&modifiers);
    let mut info = image_info(
        width,
        height,
        match tiling {
            Tiling::Linear => vk::ImageTiling::LINEAR,
            Tiling::DrmModifierLinear => vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
        },
    )
    .push_next(&mut external);
    if tiling == Tiling::DrmModifierLinear {
        info = info.push_next(&mut modifier_list);
    }
    let image = unsafe { device.create_image(&info, None) }
        .map_err(|e| format!("create_image {width}x{height}: {e}"))?;
    let fail = |what: String, image: vk::Image, memory: Option<vk::DeviceMemory>| {
        unsafe {
            device.destroy_image(image, None);
            if let Some(m) = memory {
                device.free_memory(m, None);
            }
        }
        Err(what)
    };
    let reqs = unsafe { device.get_image_memory_requirements(image) };
    let Some(type_index) = pick_memory_type(instance, phys, reqs.memory_type_bits) else {
        return fail("no memory type for the image".into(), image, None);
    };
    let mut export_info = vk::ExportMemoryAllocateInfo::default().handle_types(handle);
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(reqs.size)
        .memory_type_index(type_index)
        .push_next(&mut export_info)
        .push_next(&mut dedicated);
    let memory = match unsafe { device.allocate_memory(&alloc, None) } {
        Ok(m) => m,
        Err(e) => {
            return fail(
                format!("allocate_memory ({} bytes): {e}", reqs.size),
                image,
                None,
            );
        }
    };
    if let Err(e) = unsafe { device.bind_image_memory(image, memory, 0) } {
        return fail(format!("bind_image_memory: {e}"), image, Some(memory));
    }
    let loader = khr::external_memory_fd::Device::new(instance, device);
    let fd = match unsafe {
        loader.get_memory_fd(
            &vk::MemoryGetFdInfoKHR::default()
                .memory(memory)
                .handle_type(handle),
        )
    } {
        Ok(fd) => fd,
        Err(e) => return fail(format!("get_memory_fd: {e}"), image, Some(memory)),
    };
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let (stride, modifier) = match row_pitch(instance, device, image, tiling) {
        Ok(v) => v,
        Err(e) => return fail(e, image, Some(memory)),
    };
    Ok(Exported {
        image: Image { image, memory },
        fd,
        stride,
        size: reqs.size,
        modifier,
    })
}

/// The size of a shared image and the bytes between the starts of its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

/// Creates an image on `device` backed by the dma-buf `fd`. Vulkan takes ownership of `fd` when
/// the import works, so pass a duplicate. On an error the descriptor is closed here.
///
/// # Safety
/// `device` must belong to `phys` and have the extensions of [`wanted_device_extensions`].
pub unsafe fn import(
    instance: &ash::Instance,
    device: &ash::Device,
    phys: vk::PhysicalDevice,
    config: Config,
    extent: Extent,
    fd: OwnedFd,
) -> Result<Image, String> {
    use std::os::fd::IntoRawFd;
    let Extent {
        width,
        height,
        stride,
    } = extent;
    let tiling = config.tiling;
    let handle = config.handle.flag();
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(handle);
    let layouts = [vk::SubresourceLayout {
        offset: 0,
        size: 0,
        row_pitch: u64::from(stride),
        array_pitch: 0,
        depth_pitch: 0,
    }];
    let mut explicit = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(0)
        .plane_layouts(&layouts);
    let mut info = image_info(
        width,
        height,
        match tiling {
            Tiling::Linear => vk::ImageTiling::LINEAR,
            Tiling::DrmModifierLinear => vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT,
        },
    )
    .push_next(&mut external);
    if tiling == Tiling::DrmModifierLinear {
        info = info.push_next(&mut explicit);
    }
    let image = unsafe { device.create_image(&info, None) }
        .map_err(|e| format!("create_image {width}x{height}: {e}"))?;
    let destroy_image = |image: vk::Image| unsafe { device.destroy_image(image, None) };
    let (got_stride, _) = match row_pitch(instance, device, image, tiling) {
        Ok(v) => v,
        Err(e) => {
            destroy_image(image);
            return Err(e);
        }
    };
    if got_stride != stride {
        destroy_image(image);
        return Err(format!(
            "this device lays the image out with a row pitch of {got_stride}, the exporter used {stride}"
        ));
    }
    let loader = khr::external_memory_fd::Device::new(instance, device);
    let mut fd_props = vk::MemoryFdPropertiesKHR::default().memory_type_bits(u32::MAX);
    // Vulkan only allows this query for dma-bufs. An opaque descriptor takes the image's types.
    if config.handle == Handle::DmaBuf
        && let Err(e) = unsafe {
            use std::os::fd::AsRawFd;
            loader.get_memory_fd_properties(handle, fd.as_raw_fd(), &mut fd_props)
        }
    {
        destroy_image(image);
        return Err(format!("get_memory_fd_properties: {e}"));
    }
    let reqs = unsafe { device.get_image_memory_requirements(image) };
    let allowed = reqs.memory_type_bits & fd_props.memory_type_bits;
    let Some(type_index) = pick_memory_type(instance, phys, allowed) else {
        destroy_image(image);
        return Err(format!(
            "no memory type is allowed by both the image ({:#x}) and the fd ({:#x})",
            reqs.memory_type_bits, fd_props.memory_type_bits
        ));
    };
    let raw = fd.into_raw_fd();
    let mut import_info = vk::ImportMemoryFdInfoKHR::default()
        .handle_type(handle)
        .fd(raw);
    let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(reqs.size)
        .memory_type_index(type_index)
        .push_next(&mut import_info)
        .push_next(&mut dedicated);
    let memory = match unsafe { device.allocate_memory(&alloc, None) } {
        Ok(m) => m,
        Err(e) => {
            // The import did not take the descriptor.
            drop(unsafe { OwnedFd::from_raw_fd(raw) });
            destroy_image(image);
            return Err(format!(
                "allocate_memory (import, {} bytes): {e}",
                reqs.size
            ));
        }
    };
    if let Err(e) = unsafe { device.bind_image_memory(image, memory, 0) } {
        unsafe { device.free_memory(memory, None) };
        destroy_image(image);
        return Err(format!("bind_image_memory: {e}"));
    }
    Ok(Image { image, memory })
}
