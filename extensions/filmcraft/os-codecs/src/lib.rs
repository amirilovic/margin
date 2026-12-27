//! FilmCraft's AAC through the operating system.
//!
//! FilmCraft's own AAC decoder and encoder are not in this build (see `vendor/PATCHES.md`). On
//! macOS, [`register`] puts AudioToolbox's AAC decoder behind [`filmcraft_codecs::audio::register_aac_decoder`]
//! and its encoder behind [`filmcraft_export::register_audio_encoder`]. On other systems there is no
//! AAC codec yet, and [`register`] does nothing and returns `false`.
//!
//! H.264 and HEVC need no code here: `filmcraft_platform::register` already hands them to
//! VideoToolbox.

#[cfg(target_os = "macos")]
mod aac;
#[cfg(target_os = "macos")]
mod sys;

#[cfg(target_os = "macos")]
pub use aac::{ToolboxAacDecoder, ToolboxAacEncoder, decoder_factory, encoder_factory};

/// Registers the system's AAC decoder and encoder with FilmCraft, once per process. Returns whether
/// this system has them.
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
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}
