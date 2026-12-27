//! Windows back end: the Media Foundation media engine plays audio and video, and WIC decodes
//! the pictures GPUI cannot read.
//!
//! The media engine renders the sound itself. For video it draws each frame into a BGRA
//! Direct3D texture, which [`Player::new_frame`] copies to memory as a GPUI image. A file Windows
//! has no codec for (HEIC and HEVC without the Store extensions, AVIF, VP9 in WebM) ends in
//! `Status::Failed` with the engine's own message.

use std::path::Path;
use std::sync::{Arc, Mutex, Once};

use anyhow::{Context as _, Result, anyhow, bail};
use gpui::{AnyElement, RenderImage};
use windows::Win32::Foundation::{GENERIC_READ, HMODULE, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatTiff, GUID_WICPixelFormat32bppRGBA,
    IWICBitmapSource, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapPaletteTypeCustom, WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical,
    WICBitmapTransformOptions, WICBitmapTransformRotate90, WICBitmapTransformRotate180,
    WICBitmapTransformRotate270, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFAttributes, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineEx, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MF_MEDIA_ENGINE_AUDIOONLY, MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER,
    MF_MEDIA_ENGINE_EVENT_ERROR, MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA,
    MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, MF_VERSION, MFCreateAttributes, MFCreateDXGIDeviceManager,
    MFSTARTUP_FULL, MFStartup,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STATSTG,
    STREAM_SEEK_SET,
};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{BSTR, Interface as _, PCWSTR, implement};

use super::Status;

/// A video frame GPUI paints: decoded BGRA pixels.
pub type Frame = Arc<RenderImage>;

/// The element that paints `frame` fitted into its parent with the aspect ratio kept.
pub fn frame_element(frame: Frame) -> AnyElement {
    use gpui::{IntoElement as _, ObjectFit, Styled as _, StyledImage as _, img};
    img(frame)
        .object_fit(ObjectFit::Contain)
        .size_full()
        .into_any_element()
}

/// The frame's pixels as RGBA rows with their size, for captures.
pub fn frame_rgba(frame: &Frame) -> Option<(u32, u32, Vec<u8>)> {
    let size = frame.size(0);
    let bgra = frame.as_bytes(0)?;
    let mut rgba = bgra.to_vec();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((size.width.0 as u32, size.height.0 as u32, rgba))
}

/// What the engine's callback tells the player, from whatever thread the engine runs it on.
#[derive(Default)]
struct Shared {
    loaded: bool,
    error: Option<String>,
}

#[implement(IMFMediaEngineNotify)]
struct Notify(Arc<Mutex<Shared>>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _param1: usize, param2: u32) -> windows::core::Result<()> {
        if let Ok(mut shared) = self.0.lock() {
            if event == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0 as u32 {
                shared.loaded = true;
            } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
                shared.error = Some(error_text(param2));
            }
        }
        Ok(())
    }
}

/// The engine's MF_MEDIA_ENGINE_ERR code in words.
fn error_text(code: u32) -> String {
    match code {
        2 => "Windows could not load the file (network error)".into(),
        3 => "Windows could not decode the file".into(),
        4 => "Windows has no codec for this file".into(),
        5 => "The file is encrypted".into(),
        _ => "Windows can't play this file".into(),
    }
}

fn start_media_foundation() -> Result<()> {
    static START: Once = Once::new();
    static mut RESULT: bool = false;
    // SAFETY: `RESULT` is written once inside `call_once` and read after it.
    unsafe {
        START.call_once(|| {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            RESULT = MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok();
        });
        if RESULT {
            Ok(())
        } else {
            bail!("Media Foundation did not start")
        }
    }
}

/// A Direct3D device the engine draws video frames on: hardware, or WARP when there is no GPU.
fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut last = None;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let mut context = None;
        let mut level = D3D_FEATURE_LEVEL::default();
        // SAFETY: Out pointers to locals that live through the call.
        let result = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                Some(&mut level),
                Some(&mut context),
            )
        };
        match (result, device, context) {
            (Ok(()), Some(device), Some(context)) => return Ok((device, context)),
            (Err(e), ..) => last = Some(e),
            _ => {}
        }
    }
    Err(anyhow!(
        "no Direct3D device for video: {}",
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

struct VideoOutput {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The texture the engine draws into and the CPU-readable copy, at `size`.
    target: Option<(ID3D11Texture2D, ID3D11Texture2D, (u32, u32))>,
    last_pts: i64,
}

pub struct Player {
    engine: IMFMediaEngine,
    shared: Arc<Mutex<Shared>>,
    video: Option<std::cell::RefCell<VideoOutput>>,
}

impl Player {
    /// Opens `path`, paused at the start. `video` adds the frame output.
    pub fn open(path: &Path, video: bool) -> Result<Self> {
        start_media_foundation()?;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let notify: IMFMediaEngineNotify = Notify(shared.clone()).into();
        // SAFETY: Plain COM calls with valid arguments on a thread that started COM.
        unsafe {
            let mut attributes: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attributes, 4)?;
            let attributes = attributes.context("no attributes")?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            attributes.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;
            let mut output = None;
            if video {
                let (device, context) = create_device()?;
                if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
                    let _ = multithread.SetMultithreadProtected(true);
                }
                let mut token = 0;
                let mut manager: Option<IMFDXGIDeviceManager> = None;
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let manager = manager.context("no device manager")?;
                manager.ResetDevice(&device, token)?;
                attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
                output = Some(std::cell::RefCell::new(VideoOutput {
                    device,
                    context,
                    target: None,
                    last_pts: i64::MIN,
                }));
            }
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let flags = if video {
                0
            } else {
                MF_MEDIA_ENGINE_AUDIOONLY.0 as u32
            };
            let engine = factory.CreateInstance(flags, &attributes)?;
            engine.SetSource(&BSTR::from(file_url(path)))?;
            engine.SetPreload(
                windows::Win32::Media::MediaFoundation::MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC,
            )?;
            engine.Load()?;
            Ok(Self {
                engine,
                shared,
                video: output,
            })
        }
    }

    pub fn status(&self) -> Status {
        let Ok(shared) = self.shared.lock() else {
            return Status::Loading;
        };
        if let Some(error) = &shared.error {
            Status::Failed(error.clone())
        } else if shared.loaded {
            Status::Ready
        } else {
            Status::Loading
        }
    }

    /// The length in seconds, once known.
    pub fn duration(&self) -> Option<f64> {
        // SAFETY: Reading a property of a valid engine.
        let seconds = unsafe { self.engine.GetDuration() };
        (seconds.is_finite() && seconds >= 0.).then_some(seconds)
    }

    /// The play position in seconds.
    pub fn position(&self) -> f64 {
        // SAFETY: As above.
        let seconds = unsafe { self.engine.GetCurrentTime() };
        if seconds.is_finite() { seconds } else { 0. }
    }

    /// Whether the player is playing or waiting to play.
    pub fn is_playing(&self) -> bool {
        // SAFETY: As above.
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    /// Whether frames are moving now: playing, not waiting for data.
    pub fn is_rolling(&self) -> bool {
        // SAFETY: As above.
        unsafe { self.is_playing() && !self.engine.IsSeeking().as_bool() }
    }

    pub fn play(&self) {
        // At the end, play starts over.
        if let Some(duration) = self.duration()
            && self.position() >= duration - 0.05
        {
            self.seek(0.);
        }
        // SAFETY: A valid engine.
        unsafe {
            let _ = self.engine.Play();
        }
    }

    pub fn pause(&self) {
        // SAFETY: As above.
        unsafe {
            let _ = self.engine.Pause();
        }
    }

    pub fn seek(&self, seconds: f64) {
        // SAFETY: As above.
        unsafe {
            let _ = self.engine.SetCurrentTime(seconds.max(0.));
        }
    }

    pub fn is_muted(&self) -> bool {
        // SAFETY: As above.
        unsafe { self.engine.GetMuted().as_bool() }
    }

    pub fn set_muted(&self, muted: bool) {
        // SAFETY: As above.
        unsafe {
            let _ = self.engine.SetMuted(muted);
        }
    }

    /// The video's display size in pixels, once known; `None` for audio.
    pub fn video_size(&self) -> Option<(f32, f32)> {
        self.video.as_ref()?;
        let (mut w, mut h) = (0u32, 0u32);
        // SAFETY: Out pointers to locals.
        unsafe { self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)) }.ok()?;
        (w > 0 && h > 0).then_some((w as f32, h as f32))
    }

    /// The frame for the current play position, when the engine has a new one.
    pub fn new_frame(&self) -> Option<Frame> {
        let output = self.video.as_ref()?;
        let mut output = output.borrow_mut();
        let (w, h) = {
            let (w, h) = self.video_size()?;
            (w as u32, h as u32)
        };
        // SAFETY: Valid engine and device objects; the out pointers are locals.
        unsafe {
            let pts = self.engine.OnVideoStreamTick().ok()?;
            if pts == output.last_pts {
                return None;
            }
            if output.target.as_ref().is_none_or(|t| t.2 != (w, h)) {
                let desc = |usage, bind, cpu| D3D11_TEXTURE2D_DESC {
                    Width: w,
                    Height: h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: usage,
                    BindFlags: bind,
                    CPUAccessFlags: cpu,
                    MiscFlags: 0,
                };
                let mut target = None;
                let mut staging = None;
                output
                    .device
                    .CreateTexture2D(
                        &desc(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0),
                        None,
                        Some(&mut target),
                    )
                    .ok()?;
                output
                    .device
                    .CreateTexture2D(
                        &desc(D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32),
                        None,
                        Some(&mut staging),
                    )
                    .ok()?;
                output.target = Some((target?, staging?, (w, h)));
            }
            let (target, staging, _) = output.target.as_ref()?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: w as i32,
                bottom: h as i32,
            };
            self.engine
                .TransferVideoFrame(target, None, &rect, None)
                .ok()?;
            output.context.CopyResource(staging, target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            output
                .context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .ok()?;
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            for row in 0..h as usize {
                let src = (mapped.pData as *const u8).add(row * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(
                    src,
                    bgra.as_mut_ptr().add(row * w as usize * 4),
                    w as usize * 4,
                );
            }
            output.context.Unmap(staging, 0);
            output.last_pts = pts;
            let image = image::RgbaImage::from_raw(w, h, bgra)?;
            Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
        }
    }

    /// Stops playback and lets go of the file.
    pub fn stop(&self) {
        // SAFETY: A valid engine.
        unsafe {
            let _ = self.engine.Pause();
            if let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() {
                let _ = ex.Shutdown();
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// `file:///C:/dir/name.mp4` for the engine, with the characters a URL cannot hold encoded.
fn file_url(path: &Path) -> String {
    let mut url = String::from("file:///");
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// Decodes a picture through WIC, turned upright by its orientation tag, and encodes it as an
/// uncompressed TIFF GPUI can draw. For HEIC, which GPUI can't read, and JPEG, whose orientation
/// GPUI ignores, so a portrait photo would show on its side.
pub fn image_upright_tiff(path: &Path) -> Result<Vec<u8>> {
    // SAFETY: Plain COM calls with valid arguments. The decode runs off the main thread, so COM
    // starts here; "already started in another mode" is fine.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let wide: Vec<u16> = path
            .as_os_str()
            .to_string_lossy()
            .encode_utf16()
            .chain([0])
            .collect();
        let decoder = factory
            .CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .map_err(|e| anyhow!("Windows can't decode this picture: {e}"))?;
        upright_tiff_of(&factory, &decoder)
    }
}

/// The same conversion for bytes in memory: an editor's unsaved picture, not the file on disk.
pub fn image_upright_tiff_from_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    // SAFETY: Plain COM calls with valid arguments. `SHCreateMemStream` copies the bytes.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let input = SHCreateMemStream(Some(bytes)).context("no memory stream")?;
        let decoder = factory
            .CreateDecoderFromStream(&input, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| anyhow!("Windows can't decode this picture: {e}"))?;
        upright_tiff_of(&factory, &decoder)
    }
}

/// # Safety
/// COM is started on this thread and `decoder` was made by `factory`.
unsafe fn upright_tiff_of(
    factory: &IWICImagingFactory,
    decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder,
) -> Result<Vec<u8>> {
    unsafe {
        let frame = decoder.GetFrame(0)?;
        let mut source: IWICBitmapSource = frame.cast()?;
        if let Some(options) = orientation(&frame).and_then(transform_for) {
            let rotator = factory.CreateBitmapFlipRotator()?;
            rotator.Initialize(&source, options)?;
            source = rotator.cast()?;
        }
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut w, mut h) = (0u32, 0u32);
        converter.GetSize(&mut w, &mut h)?;

        let stream = SHCreateMemStream(None).context("no memory stream")?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatTiff, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut out = None;
        let mut options = None;
        encoder.CreateNewFrame(&mut out, &mut options)?;
        let out = out.context("no frame encoder")?;
        out.Initialize(options.as_ref())?;
        out.SetSize(w, h)?;
        let mut format = GUID_WICPixelFormat32bppRGBA;
        out.SetPixelFormat(&mut format)?;
        out.WriteSource(&converter, std::ptr::null())?;
        out.Commit()?;
        encoder.Commit()?;

        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, windows::Win32::System::Com::STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0u8; stat.cbSize as usize];
        let mut read = 0u32;
        stream
            .Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut read),
            )
            .ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

/// The EXIF orientation (1 to 8) of a picture, if it has one.
fn orientation(frame: &windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode) -> Option<u16> {
    // SAFETY: A valid frame; the property variant is a local.
    unsafe {
        let reader = frame.GetMetadataQueryReader().ok()?;
        let mut value = windows::Win32::System::Com::StructuredStorage::PROPVARIANT::default();
        reader
            .GetMetadataByName(windows::core::w!("/app1/ifd/{ushort=274}"), &mut value)
            .ok()?;
        u16::try_from(&value).ok()
    }
}

/// The flip and rotation that turn an EXIF orientation upright.
fn transform_for(orientation: u16) -> Option<WICBitmapTransformOptions> {
    Some(match orientation {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(
            WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(
            WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        8 => WICBitmapTransformRotate270,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_use_forward_slashes_and_encode_spaces() {
        assert_eq!(
            file_url(Path::new(r"C:\Users\me\a b.mp4")),
            "file:///C:/Users/me/a%20b.mp4"
        );
    }

    #[test]
    fn exif_orientations_map_to_transforms() {
        assert!(transform_for(1).is_none());
        assert!(transform_for(6).is_some());
        assert!(transform_for(9).is_none());
        assert_eq!(
            transform_for(5).map(|t| t.0),
            Some(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0)
        );
    }
}
