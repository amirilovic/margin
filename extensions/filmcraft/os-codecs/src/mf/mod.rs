//! Media Foundation, loaded at run time.
//!
//! `mfplat.dll` and the transforms behind it are not imported: [`api`] loads `mfplat.dll` with
//! `LoadLibraryExW` from the system directory and looks up the few functions this crate calls, so
//! the executable starts on a Windows without the Media Feature Pack (Windows N, Windows Server
//! without the feature) and the editor can say what to install. Everything else is a method of a
//! COM interface, which needs no import.
//!
//! COM is initialised (multithreaded) on every thread that calls in ([`ensure_com`]), and
//! `MFStartup` runs once per process.
//!
//! FFI module: every `unsafe` block has a `// SAFETY:` comment, and the public items are safe.

mod aac;
mod h264;

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HMODULE, RPC_E_CHANGED_MODE};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFMediaBuffer, IMFMediaType, IMFSample, IMFTransform, MF_E_NOTACCEPTING,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_MT_MAJOR_TYPE, MF_VERSION,
    MFAudioFormat_AAC, MFMediaType_Audio, MFMediaType_Video, MFT_CATEGORY_AUDIO_DECODER,
    MFT_CATEGORY_AUDIO_ENCODER, MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG, MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SYNCMFT,
    MFT_FRIENDLY_NAME_Attribute, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFVideoFormat_H264, MFVideoFormat_HEVC,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{GUID, HRESULT, Interface, PCSTR, w};

pub use aac::{MfAacDecoder, MfAacEncoder, aac_decoder_factory, aac_encoder_factory};
pub use h264::{MfAvcEncoder, h264_encoder_factory};

use crate::probe::SystemCodecs;

type StartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
type CreateFn = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type CreateAlignedBufferFn = unsafe extern "system" fn(u32, u32, *mut *mut c_void) -> HRESULT;
type EnumFn = unsafe extern "system" fn(
    GUID,
    u32,
    *const MFT_REGISTER_TYPE_INFO,
    *const MFT_REGISTER_TYPE_INFO,
    *mut *mut *mut c_void,
    *mut u32,
) -> HRESULT;

/// The `mfplat.dll` functions this crate calls, found at run time.
pub(crate) struct Api {
    create_media_type: CreateFn,
    create_sample: CreateFn,
    create_aligned_buffer: CreateAlignedBufferFn,
    enum_transforms: EnumFn,
}

thread_local! {
    /// COM is initialised once per thread that calls in and never undone: the thread ends with
    /// the process or with its use of Media Foundation.
    static COM: Result<(), String> = init_com();
}

fn init_com() -> Result<(), String> {
    // SAFETY: CoInitializeEx has no pointer arguments. Calling it on a thread that already
    // initialised COM, in either apartment model, is allowed and reported through the HRESULT.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // A thread in a single-threaded apartment keeps it: the transforms are free-threaded.
    if hr.is_ok() || hr == RPC_E_CHANGED_MODE {
        Ok(())
    } else {
        Err(format!("COM initialisation failed ({hr:?})"))
    }
}

/// Makes sure the calling thread can use COM objects.
pub(crate) fn ensure_com() -> Result<(), String> {
    COM.with(Clone::clone)
}

/// The exported function `name` of `module` as a function pointer of type `F`.
///
/// # Safety
/// `F` must be the `extern "system" fn` type that `name` really has.
unsafe fn symbol<F: Copy>(module: HMODULE, name: PCSTR) -> Result<F, String> {
    if std::mem::size_of::<F>() != std::mem::size_of::<usize>() {
        return Err("not a function pointer type".into());
    }
    // SAFETY: `module` is a loaded module handle and `name` a NUL-terminated string literal.
    let p = unsafe { GetProcAddress(module, name) }
        .ok_or_else(|| "mfplat.dll lacks an expected function".to_string())?;
    // SAFETY: `F` is pointer-sized (checked above) and, by this function's contract, the type of
    // the exported function `p` points to.
    Ok(unsafe { std::mem::transmute_copy::<_, F>(&p) })
}

/// Media Foundation, loaded and started once for the process. It is never shut down: the
/// threads of its work queues end with the process. The error says Media Foundation is not there.
pub(crate) fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load).as_ref().map_err(Clone::clone)
}

/// Keeps a thread in the process's multithreaded apartment for as long as the process runs. When
/// the last such thread ends, COM tears the apartment down, and Media Foundation objects that
/// other threads still hold (a test run makes one thread per test) fail on their next call.
fn keep_apartment() {
    let _ = std::thread::Builder::new()
        .name("filmcraft-com".into())
        .spawn(|| {
            if ensure_com().is_ok() {
                loop {
                    std::thread::park();
                }
            }
        });
}

fn load() -> Result<Api, String> {
    ensure_com()?;
    keep_apartment();
    // SAFETY: loads a system DLL by name, from the system directory only.
    let module = unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map_err(|_| "Media Foundation is not installed".to_string())?;
    // SAFETY: each symbol is looked up with the signature Microsoft documents for it (MFStartup,
    // MFCreateMediaType, MFCreateSample, MFCreateAlignedMemoryBuffer, MFTEnumEx).
    let (startup, api) = unsafe {
        (
            symbol::<StartupFn>(module, PCSTR(c"MFStartup".as_ptr().cast()))?,
            Api {
                create_media_type: symbol(module, PCSTR(c"MFCreateMediaType".as_ptr().cast()))?,
                create_sample: symbol(module, PCSTR(c"MFCreateSample".as_ptr().cast()))?,
                create_aligned_buffer: symbol(
                    module,
                    PCSTR(c"MFCreateAlignedMemoryBuffer".as_ptr().cast()),
                )?,
                enum_transforms: symbol(module, PCSTR(c"MFTEnumEx".as_ptr().cast()))?,
            },
        )
    };
    // SAFETY: MFSTARTUP_FULL (0) with the version this binding was built for.
    let hr = unsafe { startup(MF_VERSION, 0) };
    if hr.is_err() {
        return Err(format!("MFStartup failed ({hr:?})"));
    }
    Ok(api)
}

/// An out-pointer COM creation function's result as an interface.
fn made<T: Interface>(hr: HRESULT, raw: *mut c_void, what: &str) -> Result<T, String> {
    if hr.is_err() || raw.is_null() {
        return Err(format!("{what} failed ({hr:?})"));
    }
    // SAFETY: the creation function succeeded, so `raw` is a new reference to an object of type
    // `T` that this takes ownership of.
    Ok(unsafe { T::from_raw(raw) })
}

/// Which transforms to look for: synchronous software ones, which is all this crate drives.
const SYNC: MFT_ENUM_FLAG = MFT_ENUM_FLAG_SYNCMFT;

impl Api {
    pub(crate) fn media_type(&self) -> Result<IMFMediaType, String> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the out-pointer refers to a live local.
        let hr = unsafe { (self.create_media_type)(&mut raw) };
        made(hr, raw, "MFCreateMediaType")
    }

    /// An empty sample with room for `size` bytes, aligned as the transform asked.
    pub(crate) fn empty_sample(&self, size: u32, alignment: u32) -> Result<IMFSample, String> {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the out-pointer refers to a live local. The alignment argument is the alignment
        // minus one (`MF_16_BYTE_ALIGNMENT` is 15), and 0 means none.
        let hr =
            unsafe { (self.create_aligned_buffer)(size, alignment.saturating_sub(1), &mut raw) };
        let buffer: IMFMediaBuffer = made(hr, raw, "MFCreateAlignedMemoryBuffer")?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: the out-pointer refers to a live local.
        let hr = unsafe { (self.create_sample)(&mut raw) };
        let sample: IMFSample = made(hr, raw, "MFCreateSample")?;
        // SAFETY: plain COM call on live interfaces.
        unsafe { sample.AddBuffer(&buffer) }
            .map_err(|e| format!("cannot add a buffer to a sample: {e}"))?;
        Ok(sample)
    }

    /// An input sample holding a copy of `data`, at `time` and lasting `duration` (100 ns units).
    pub(crate) fn input_sample(
        &self,
        data: &[u8],
        time: i64,
        duration: i64,
    ) -> Result<IMFSample, String> {
        let len = u32::try_from(data.len()).map_err(|_| "a sample over 4 GiB".to_string())?;
        let sample = self.empty_sample(len.max(1), 16)?;
        // SAFETY: `Lock` gives a writable block of at least `max` bytes valid until `Unlock`; the
        // copy stays within `len <= max` bytes and the buffer is unlocked before it is used.
        unsafe {
            let buffer = sample
                .GetBufferByIndex(0)
                .map_err(|e| format!("a sample has no buffer: {e}"))?;
            let (mut ptr, mut max) = (std::ptr::null_mut::<u8>(), 0u32);
            buffer
                .Lock(&mut ptr, Some(&mut max), None)
                .map_err(|e| format!("cannot lock an input buffer: {e}"))?;
            if ptr.is_null() || max < len {
                let _ = buffer.Unlock();
                return Err("an input buffer is too small".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            buffer
                .Unlock()
                .map_err(|e| format!("cannot unlock an input buffer: {e}"))?;
            buffer
                .SetCurrentLength(len)
                .map_err(|e| format!("cannot size an input buffer: {e}"))?;
            sample
                .SetSampleTime(time)
                .map_err(|e| format!("cannot timestamp an input sample: {e}"))?;
            sample
                .SetSampleDuration(duration)
                .map_err(|e| format!("cannot set an input sample's duration: {e}"))?;
        }
        Ok(sample)
    }

    /// The transforms of `category` that take `input` (and write `output`), as activation objects.
    fn transforms(
        &self,
        category: GUID,
        flags: MFT_ENUM_FLAG,
        input: Option<(GUID, GUID)>,
        output: Option<(GUID, GUID)>,
    ) -> Result<Vec<IMFActivate>, String> {
        let info = |t: (GUID, GUID)| MFT_REGISTER_TYPE_INFO {
            guidMajorType: t.0,
            guidSubtype: t.1,
        };
        let (input, output) = (input.map(info), output.map(info));
        let (mut list, mut count) = (std::ptr::null_mut::<*mut c_void>(), 0u32);
        // SAFETY: the type infos are null or refer to live locals, and so do the out-pointers.
        let hr = unsafe {
            (self.enum_transforms)(
                category,
                flags.0 as u32,
                input.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
                output.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
                &mut list,
                &mut count,
            )
        };
        if hr.is_err() {
            return Err(format!("MFTEnumEx failed ({hr:?})"));
        }
        let mut out = Vec::new();
        if !list.is_null() {
            for i in 0..count as usize {
                // SAFETY: `list` holds `count` pointers in memory allocated with CoTaskMemAlloc,
                // each null or a reference to an `IMFActivate` that this takes over.
                unsafe {
                    let p = *list.add(i);
                    if !p.is_null() {
                        out.push(IMFActivate::from_raw(p));
                    }
                }
            }
            // SAFETY: the array itself was allocated by MFTEnumEx with CoTaskMemAlloc.
            unsafe { CoTaskMemFree(Some(list as *const c_void)) };
        }
        Ok(out)
    }

    /// The first synchronous transform of `category` for the types, activated, with its name.
    pub(crate) fn first_transform(
        &self,
        category: GUID,
        input: Option<(GUID, GUID)>,
        output: Option<(GUID, GUID)>,
        what: &str,
    ) -> Result<(IMFTransform, String), String> {
        let found = self.transforms(category, SYNC, input, output)?;
        let mut reasons = Vec::new();
        for activate in found {
            let name = friendly_name(&activate).unwrap_or_else(|| "a transform".into());
            // SAFETY: plain COM call on a live interface.
            match unsafe { activate.ActivateObject::<IMFTransform>() } {
                Ok(t) => return Ok((t, name)),
                Err(e) => reasons.push(format!("{name}: cannot be created: {e}")),
            }
        }
        if reasons.is_empty() {
            Err(format!("Windows has no {what}"))
        } else {
            Err(reasons.join("; "))
        }
    }

    /// How many transforms of `category` there are for the types, of any kind when `any_kind`.
    fn count(
        &self,
        category: GUID,
        any_kind: bool,
        input: Option<(GUID, GUID)>,
        output: Option<(GUID, GUID)>,
    ) -> usize {
        let flags = if any_kind {
            MFT_ENUM_FLAG(
                MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_ASYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0,
            )
        } else {
            SYNC
        };
        self.transforms(category, flags, input, output)
            .map_or(0, |found| found.len())
    }
}

fn friendly_name(a: &IMFActivate) -> Option<String> {
    // SAFETY: a plain COM call; `GetAllocatedString` returns a CoTaskMem string, which is freed
    // here after it is copied.
    unsafe {
        let mut s = windows::core::PWSTR::null();
        let mut len = 0u32;
        a.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut s, &mut len)
            .ok()?;
        let name = s.to_string().ok();
        CoTaskMemFree(Some(s.0 as *const c_void));
        name
    }
}

/// What asking a transform for output produced.
pub(crate) enum Output {
    Sample(IMFSample),
    /// The transform needs more input (or has finished draining).
    NeedInput,
    /// The output type changed: choose it again, then ask again.
    FormatChanged,
}

/// Asks `transform` for its next output. A transform that does not provide its own samples is
/// given an empty one of the size and alignment it asks for.
pub(crate) fn next_output(api: &Api, transform: &IMFTransform) -> Result<Output, String> {
    // SAFETY: plain COM call on a live interface.
    let info = unsafe { transform.GetOutputStreamInfo(0) }
        .map_err(|e| format!("no output stream info: {e}"))?;
    let given = if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
        Some(api.empty_sample(info.cbSize.max(4096), info.cbAlignment)?)
    } else {
        None
    };
    let mut out = [MFT_OUTPUT_DATA_BUFFER {
        dwStreamID: 0,
        pSample: ManuallyDrop::new(given),
        dwStatus: 0,
        pEvents: ManuallyDrop::new(None),
    }];
    let mut status = 0u32;
    // SAFETY: one output buffer descriptor with an empty sample or none (the transform provides
    // its own, as checked above) and a live status out-pointer.
    let r = unsafe { transform.ProcessOutput(0, &mut out, &mut status) };
    // SAFETY: the descriptor's fields were initialised above and are taken once; the transform may
    // have filled them in even on failure, and dropping them releases what it handed over.
    let (sample, _events) = unsafe {
        (
            ManuallyDrop::take(&mut out[0].pSample),
            ManuallyDrop::take(&mut out[0].pEvents),
        )
    };
    match r {
        Ok(()) => sample
            .map(Output::Sample)
            .ok_or_else(|| "the transform produced no sample".to_string()),
        Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Output::NeedInput),
        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => Ok(Output::FormatChanged),
        Err(e) => Err(format!("ProcessOutput failed: {e}")),
    }
}

/// Offers `sample` to `transform`: `Ok(false)` when it holds enough input already, so its output
/// must be taken first.
pub(crate) fn offer(transform: &IMFTransform, sample: &IMFSample) -> Result<bool, String> {
    // SAFETY: plain COM call on live interfaces.
    match unsafe { transform.ProcessInput(0, sample, 0) } {
        Ok(()) => Ok(true),
        Err(e) if e.code() == MF_E_NOTACCEPTING => Ok(false),
        Err(e) => Err(format!("ProcessInput failed: {e}")),
    }
}

/// The bytes of a sample's buffers, joined.
pub(crate) fn sample_bytes(sample: &IMFSample) -> Result<Vec<u8>, String> {
    // SAFETY: plain COM call on a live interface.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }
        .map_err(|e| format!("a sample has no buffer: {e}"))?;
    let (mut ptr, mut max, mut len) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
    // SAFETY: the out-pointers refer to live locals.
    unsafe { buffer.Lock(&mut ptr, Some(&mut max), Some(&mut len)) }
        .map_err(|e| format!("cannot lock an output buffer: {e}"))?;
    let bytes = if ptr.is_null() {
        Vec::new()
    } else {
        // SAFETY: `Lock` mapped `max >= len` bytes at `ptr`, valid until `Unlock` below, and the
        // copy is made before it.
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) }.to_vec()
    };
    // SAFETY: the buffer was locked above and nothing borrowed from it is left.
    let _ = unsafe { buffer.Unlock() };
    Ok(bytes)
}

/// A binary attribute of a media type.
pub(crate) fn blob(media_type: &IMFMediaType, key: &GUID) -> Option<Vec<u8>> {
    // SAFETY: plain COM calls on a live interface; the buffer has the size `GetBlobSize` gave.
    unsafe {
        let size = media_type.GetBlobSize(key).ok()?;
        let mut data = vec![0u8; size as usize];
        let mut len = 0u32;
        media_type.GetBlob(key, &mut data, Some(&mut len)).ok()?;
        data.truncate(len as usize);
        Some(data)
    }
}

/// Registers the system's codecs with FilmCraft, once per process. Returns whether Media
/// Foundation loaded.
pub fn register() -> bool {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // Registered even when Media Foundation is missing: each factory then says so, which is
        // what the editor shows instead of a silent failure.
        filmcraft_codecs::audio::register_aac_decoder(aac_decoder_factory);
        filmcraft_export::register_audio_encoder(aac_encoder_factory);
        filmcraft_export::register_encoder(h264_encoder_factory);
        filmcraft_export::register_format_gate(filmcraft_export::Format::H264, h264_export_exists);
        log::info!(
            "Media Foundation on this machine: {}",
            crate::probe::system_codecs().describe()
        );
    });
    api().is_ok()
}

/// Whether an H.264 export can be made here: the system has both the H.264 and the AAC encoder.
fn h264_export_exists() -> bool {
    let codecs = crate::probe::system_codecs();
    codecs.h264_encoder && codecs.aac_encoder
}

/// What Media Foundation offers on this machine.
pub(crate) fn probe() -> SystemCodecs {
    let Ok(api) = api() else {
        return SystemCodecs::NONE;
    };
    let video = |subtype: GUID| Some((MFMediaType_Video, subtype));
    let audio = |subtype: GUID| Some((MFMediaType_Audio, subtype));
    SystemCodecs {
        loaded: true,
        h264_decoder: api.count(
            MFT_CATEGORY_VIDEO_DECODER,
            true,
            video(MFVideoFormat_H264),
            None,
        ) > 0,
        hevc_decoder: api.count(
            MFT_CATEGORY_VIDEO_DECODER,
            true,
            video(MFVideoFormat_HEVC),
            None,
        ) > 0,
        aac_decoder: api.count(
            MFT_CATEGORY_AUDIO_DECODER,
            false,
            audio(MFAudioFormat_AAC),
            None,
        ) > 0,
        h264_encoder: api.count(
            MFT_CATEGORY_VIDEO_ENCODER,
            false,
            None,
            video(MFVideoFormat_H264),
        ) > 0,
        aac_encoder: api.count(
            MFT_CATEGORY_AUDIO_ENCODER,
            false,
            None,
            audio(MFAudioFormat_AAC),
        ) > 0,
        ..SystemCodecs::ALL
    }
}

/// Sets the major type of a media type.
pub(crate) fn set_major(t: &IMFMediaType, video: bool) -> Result<(), String> {
    let major = if video {
        MFMediaType_Video
    } else {
        MFMediaType_Audio
    };
    // SAFETY: plain COM call on a live interface.
    unsafe { t.SetGUID(&MF_MT_MAJOR_TYPE, &major) }.map_err(|e| e.to_string())
}
