//! Windows surfaces: BGRA D3D11 textures that two processes share through NT handles.
//!
//! The host creates a texture with `D3D11_RESOURCE_MISC_SHARED_NTHANDLE`, makes a handle with
//! `IDXGIResource1::CreateSharedHandle` and duplicates it into the editor's process with
//! `DuplicateHandle`. The duplicated handle's value goes to the editor in a
//! [`crate::HostMessage::Surfaces`] message. The editor opens it on its own device.
//!
//! Frame sync follows the macOS rule: the editor finishes its GPU work (a flush and a wait on a
//! fence) before it sends `frame`, and the host reads the surface only after that message. If
//! tearing shows on a real GPU, the textures gain a keyed mutex.

use std::collections::HashMap;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use windows::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11Device1, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIResource1,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE};
use windows::core::{Interface as _, PCWSTR};

/// A BGRA texture the host allocated, with the NT handle that other processes open it by.
pub struct SharedSurface {
    pub texture: ID3D11Texture2D,
    handle: OwnedHandle,
    pub width: u32,
    pub height: u32,
}

impl SharedSurface {
    /// Creates a shared BGRA texture of `width` by `height` device pixels on `device`.
    pub fn create(device: &ID3D11Device, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("surface size {width}x{height} is empty");
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        let mut texture = None;
        // SAFETY: `desc` is a valid description and `texture` a valid out slot.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .context("CreateTexture2D")?;
        let texture = texture.context("CreateTexture2D returned no texture")?;
        let resource: IDXGIResource1 = texture
            .cast()
            .context("the texture is not a DXGI resource")?;
        // SAFETY: No security attributes and no name: the handle is private to this process
        // until it is duplicated into the editor.
        let raw = unsafe {
            resource.CreateSharedHandle(
                None,
                DXGI_SHARED_RESOURCE_READ.0 | DXGI_SHARED_RESOURCE_WRITE.0,
                PCWSTR::null(),
            )
        }
        .context("CreateSharedHandle")?;
        // SAFETY: CreateSharedHandle returned a new handle that nothing else owns.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        Ok(Self {
            texture,
            handle,
            width,
            height,
        })
    }

    /// The handle's value in this process, for a renderer that opens the texture itself.
    pub fn raw_handle(&self) -> usize {
        self.handle.as_raw_handle() as usize
    }

    /// Duplicates the shared handle into `target` and returns its value there.
    pub fn duplicate_into(&self, target: &TargetProcess) -> Result<u64> {
        duplicate(self.handle.as_raw_handle(), target.raw())
    }

    /// Reads the surface on the CPU as tightly packed RGBA rows. For evidence and tests.
    pub fn read_rgba(&self, device: &ID3D11Device) -> Result<Vec<u8>> {
        read_rgba(device, &self.texture)
    }
}

/// The editor's process, opened to receive duplicated handles.
pub struct TargetProcess {
    process: Option<OwnedHandle>,
}

impl TargetProcess {
    /// Opens the process with this id. It needs the right to duplicate handles into it, which
    /// a process has over its own children.
    pub fn open(pid: u32) -> Result<Self> {
        // SAFETY: A plain OpenProcess call with the least access that DuplicateHandle needs.
        let raw = unsafe { OpenProcess(PROCESS_DUP_HANDLE, false, pid) }
            .with_context(|| format!("OpenProcess({pid})"))?;
        // SAFETY: OpenProcess returned a new handle that nothing else owns.
        Ok(Self {
            process: Some(unsafe { OwnedHandle::from_raw_handle(raw.0) }),
        })
    }

    /// This process itself, for tests that run both ends in one process.
    pub fn current() -> Self {
        Self { process: None }
    }

    fn raw(&self) -> *mut core::ffi::c_void {
        match &self.process {
            Some(handle) => handle.as_raw_handle(),
            // SAFETY: GetCurrentProcess returns a pseudo handle and cannot fail.
            None => unsafe { GetCurrentProcess() }.0,
        }
    }
}

fn duplicate(source: *mut core::ffi::c_void, target: *mut core::ffi::c_void) -> Result<u64> {
    let mut out = HANDLE::default();
    // SAFETY: Both handles are valid for the call. The duplicate lands in `target`'s table.
    unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            HANDLE(source),
            HANDLE(target),
            &mut out,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
    }
    .context("DuplicateHandle")?;
    Ok(out.0 as usize as u64)
}

/// A surface the editor opened from a handle the host duplicated into this process.
pub struct OpenedSurface {
    pub texture: ID3D11Texture2D,
    /// The duplicated NT handle. The editor's GPU back end may open it again on another API
    /// (D3D12 `OpenSharedHandle`) while it is alive.
    pub handle: OwnedHandle,
}

/// Opens a duplicated handle value on `device`. The handle stays open in the result.
pub fn open_shared(device: &ID3D11Device, handle: u64) -> Result<OpenedSurface> {
    // SAFETY: The host duplicated this handle into our process, so we own it from now on.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle as usize as *mut core::ffi::c_void) };
    let device1: ID3D11Device1 = device.cast().context("the device lacks ID3D11Device1")?;
    // SAFETY: `handle` is a live NT handle to a shared texture.
    let texture: ID3D11Texture2D =
        unsafe { device1.OpenSharedResource1(HANDLE(handle.as_raw_handle())) }
            .context("OpenSharedResource1")?;
    Ok(OpenedSurface { texture, handle })
}

/// A pair of surfaces received from the host.
pub struct ReceivedSurfaces {
    pub ids: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub handles: [OwnedHandle; 2],
}

/// The editor's end of the surface channel. Pairs arrive in `surfaces` messages on the control
/// channel, ahead of the `init` or `resize` that names them, and wait here until it asks.
#[derive(Default)]
pub struct SurfaceInbox {
    pairs: HashMap<[u32; 2], ReceivedSurfaces>,
}

/// How many pairs that arrived ahead of their control message are kept.
const KEPT_PAIRS: usize = 16;

impl SurfaceInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps a pair that a `surfaces` message announced.
    pub fn insert(&mut self, ids: [u32; 2], handles: [u64; 2], width: u32, height: u32) {
        // SAFETY: The host duplicated these handles into this process for us.
        let own = |v: u64| unsafe { OwnedHandle::from_raw_handle(v as usize as *mut _) };
        if self.pairs.len() >= KEPT_PAIRS {
            // The oldest ids are the smallest, because the host counts up.
            if let Some(oldest) = self.pairs.keys().min().copied() {
                self.pairs.remove(&oldest);
            }
        }
        self.pairs.insert(
            ids,
            ReceivedSurfaces {
                ids,
                width,
                height,
                handles: [own(handles[0]), own(handles[1])],
            },
        );
    }

    /// The pair with these ids. The control channel is ordered, so the pair is already here
    /// when its `init` or `resize` is read, and `timeout` is not used.
    pub fn take(&mut self, ids: [u32; 2], _timeout: Duration) -> Result<ReceivedSurfaces> {
        self.pairs
            .remove(&ids)
            .with_context(|| format!("no surfaces {ids:?} were sent"))
    }
}

/// Copies `texture` to a staging texture and reads it as RGBA rows.
pub fn read_rgba(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<Vec<u8>> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` is a valid out value.
    unsafe { texture.GetDesc(&mut desc) };
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging = None;
    // SAFETY: Valid description and out slot.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
        .context("CreateTexture2D (staging)")?;
    let staging = staging.context("no staging texture")?;
    // SAFETY: Immediate context calls on the thread that owns the device.
    let context = unsafe { device.GetImmediateContext() }.context("GetImmediateContext")?;
    // SAFETY: Both textures have the same size and format.
    unsafe { context.CopyResource(&staging, texture) };
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    // SAFETY: The staging texture allows CPU reads.
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.context("Map")?;
    let (width, height) = (desc.Width as usize, desc.Height as usize);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        // SAFETY: The mapping has `height` rows of `RowPitch` bytes, each holding `width` pixels.
        let line = unsafe {
            std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add(row * mapped.RowPitch as usize),
                width * 4,
            )
        };
        for pixel in line.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    // SAFETY: Matches the Map above.
    unsafe { context.Unmap(&staging, 0) };
    Ok(rgba)
}

/// A device on the hardware adapter, or WARP where there is none (a machine without a GPU).
pub fn create_device() -> Result<ID3D11Device> {
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        // SAFETY: Valid out slot; no adapter, no software module.
        let made = unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if made.is_ok()
            && let Some(device) = device
        {
            return Ok(device);
        }
    }
    bail!("no D3D11 device, not even WARP")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> Result<ID3D11Device> {
        create_device()
    }

    #[test]
    fn a_shared_texture_opens_on_a_second_device_through_a_duplicated_handle() -> Result<()> {
        let host = device()?;
        let editor = device()?;
        let surface = SharedSurface::create(&host, 64, 32)?;
        let value = surface.duplicate_into(&TargetProcess::current())?;
        let opened = open_shared(&editor, value)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Valid out value.
        unsafe { opened.texture.GetDesc(&mut desc) };
        assert_eq!((desc.Width, desc.Height), (64, 32));
        assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
        let rgba = read_rgba(&editor, &opened.texture)?;
        assert_eq!(rgba.len(), 64 * 32 * 4);
        assert!(SharedSurface::create(&host, 0, 10).is_err());
        Ok(())
    }

    #[test]
    fn the_inbox_keeps_a_pair_until_its_message_asks() -> Result<()> {
        let host = device()?;
        let a = SharedSurface::create(&host, 8, 8)?;
        let b = SharedSurface::create(&host, 8, 8)?;
        let target = TargetProcess::current();
        let mut inbox = SurfaceInbox::new();
        inbox.insert(
            [1, 2],
            [a.duplicate_into(&target)?, b.duplicate_into(&target)?],
            8,
            8,
        );
        let got = inbox.take([1, 2], Duration::from_secs(1))?;
        assert_eq!((got.ids, got.width, got.height), ([1, 2], 8, 8));
        assert!(inbox.take([1, 2], Duration::from_secs(1)).is_err());
        Ok(())
    }
}
