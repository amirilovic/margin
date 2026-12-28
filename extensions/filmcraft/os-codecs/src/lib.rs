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
//! - Elsewhere there is no codec yet, and [`register`] does nothing and returns `false`.
//!
//! The parts that decide things without calling the system (`AudioSpecificConfig` to Media
//! Foundation's types, the encoders' settings, planes, Annex B) are plain code that is tested on
//! every OS.

#[cfg(target_os = "macos")]
mod aac;
mod asc;
#[cfg(windows)]
mod mf;
#[cfg_attr(not(windows), allow(dead_code))]
mod mf_audio;
#[cfg_attr(not(windows), allow(dead_code))]
mod mf_video;
mod probe;
#[cfg(target_os = "macos")]
mod sys;

#[cfg(target_os = "macos")]
pub use aac::{ToolboxAacDecoder, ToolboxAacEncoder, decoder_factory, encoder_factory};
#[cfg(windows)]
pub use mf::{
    MfAacDecoder, MfAacEncoder, MfAvcEncoder, aac_decoder_factory, aac_encoder_factory,
    h264_encoder_factory,
};
pub use mf_audio::{
    DecoderInput, EncoderSettings, channel_mask, declined_sentence, decoder_input,
    encoder_settings, wave_order,
};
pub use mf_video::{H264Settings, h264_settings};
pub use probe::{SystemCodecs, system_codecs};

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
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}
