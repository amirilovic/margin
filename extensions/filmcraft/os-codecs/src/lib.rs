//! FilmCraft's AAC and H.264 export through the operating system.
//!
//! FilmCraft's own H.264, HEVC and AAC codecs are not in this build (see `vendor/PATCHES.md`).
//!
//! - macOS: [`register`] puts AudioToolbox's AAC decoder behind [`filmcraft_codecs::audio::register_aac_decoder`]
//!   and its encoder behind [`filmcraft_export::register_audio_encoder`]. H.264 and HEVC need no code
//!   here: `filmcraft_platform::register` hands them to VideoToolbox.
//! - Windows: [`register`] does the same through Media Foundation, which is loaded at run time, and
//!   adds Microsoft's H.264 encoder behind [`filmcraft_export::register_encoder`]. Call it before
//!   `filmcraft_platform::register`: encoders registered later are tried first, and NVENC, which
//!   that call registers, must stay in front of this one.
//! - Linux: [`register`] loads GStreamer at run time (`dlopen`, no library is linked) and puts its
//!   decoders behind FilmCraft's video decoder and AAC hooks, its AAC encoder behind the audio
//!   encoder hook, and its H.264 encoder behind the video encoder hook, behind NVENC. VA-API and
//!   NVDEC stay in front for decoding and fall back to GStreamer mid-stream.
//! - Elsewhere there is no codec, and [`register`] does nothing and returns `false`.
//!
//! The parts that decide things without calling the system (`AudioSpecificConfig` to Media
//! Foundation's types, the encoders' settings, planes, Annex B) are plain code that is tested on
//! every OS.

#[cfg(target_os = "macos")]
mod aac;
mod asc;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod distro;
mod expect;
#[cfg(target_os = "linux")]
mod gst;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gst_aac;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gst_caps;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod gst_frame;
#[cfg(windows)]
mod mf;
#[cfg_attr(not(windows), allow(dead_code))]
mod mf_audio;
#[cfg_attr(not(windows), allow(dead_code))]
mod mf_video;
mod packages;
mod probe;
#[cfg(target_os = "macos")]
mod sys;

#[cfg(target_os = "macos")]
pub use aac::{ToolboxAacDecoder, ToolboxAacEncoder, decoder_factory, encoder_factory};
pub use distro::Family;
pub use expect::Expect;
#[cfg(target_os = "linux")]
pub use gst::{
    aac::{decoder_factory as gst_aac_decoder_factory, encoder_factory as gst_aac_encoder_factory},
    aac_decoder_element as gst_aac_decoder_element,
    h264::encoder_factory as gst_h264_encoder_factory,
    has_element as gst_has_element,
    video::{factory as gst_video_decoder_factory, fallback as gst_video_fallback},
};
#[cfg(windows)]
pub use mf::{
    MfAacDecoder, MfAacEncoder, MfAvcEncoder, aac_decoder_factory, aac_encoder_factory,
    h264_encoder_factory,
};
pub use mf_audio::{
    DecoderInput, EncoderSettings, channel_mask, declined_sentence, decoder_input,
    encoder_settings, lc_asc, wave_order,
};
pub use mf_video::{H264Settings, h264_settings};
pub use packages::{Need, Remedy, remedy};
pub use probe::{Framework, SystemCodecs, system_codecs};

/// Registers the system's AAC decoder and encoder, and on Windows its H.264 encoder, with FilmCraft,
/// once per process. Returns whether this system has them: on Windows, whether Media Foundation
/// loaded.
pub fn register() -> bool {
    #[cfg(target_os = "macos")]
    {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            filmcraft_codecs::audio::register_aac_decoder(aac::decoder_factory);
            filmcraft_export::register_audio_encoder(aac::encoder_factory);
        });
        true
    }
    #[cfg(windows)]
    {
        mf::register()
    }
    #[cfg(target_os = "linux")]
    {
        gst::register()
    }
    #[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
    {
        false
    }
}
