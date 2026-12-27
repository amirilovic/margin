//! Clean-room pure-Rust H.264 / AVC decoder, implemented from ITU-T Rec. H.264 (ISO/IEC 14496-10).
//!
//! Supported: progressive (frame) coding, 8-bit 4:2:0, Baseline / Main / High profiles — CAVLC and CABAC,
//! I/P/B slices, 8x8 transform, custom scaling matrices, weighted prediction, spatial/temporal direct,
//! multiple slices, long-term references and all MMCOs, deblocking.
//!
//! ```no_run
//! let mut dec = craft_video::h264::decode::Decoder::new();
//! let stream = std::fs::read("video.h264").unwrap();
//! for pic in dec.decode(&stream, 0).unwrap() {
//!     println!("{}x{} poc {}", pic.width, pic.height, pic.poc);
//! }
//! for pic in dec.flush() {
//!     let _ = pic;
//! }
//! ```

#![allow(clippy::needless_range_loop, clippy::type_complexity)]
// With `h264-parse` alone the tables the pixel decoder uses are not read.
#![cfg_attr(not(feature = "h264-decode"), allow(dead_code))]

#[cfg(feature = "h264-decode")]
mod cabac;
#[cfg(feature = "h264-decode")]
mod cabac_mb;
#[rustfmt::skip]
#[cfg(feature = "h264-decode")]
mod cabac_tables;
#[cfg(feature = "h264-decode")]
mod cavlc;
#[rustfmt::skip]
#[cfg(feature = "h264-decode")]
mod cavlc_tables;
#[cfg(feature = "h264-decode")]
mod deblock;
#[cfg(feature = "h264-decode")]
mod decoder;
pub mod dpb;
mod error;
#[cfg(feature = "h264-decode")]
mod inter;
#[cfg(feature = "h264-decode")]
mod intra;
#[cfg(feature = "h264-decode")]
mod mbtypes;
pub mod params;
#[cfg(feature = "h264-decode")]
mod picture;
#[cfg(feature = "h264-decode")]
pub use picture::set_plane_allocator;
pub mod slice;
#[cfg(feature = "h264-decode")]
mod slicedec;
#[cfg(test)]
#[cfg(feature = "h264-decode")]
mod synth_tests;
mod tables;
#[cfg(feature = "h264-decode")]
mod transform;

#[cfg(feature = "h264-decode")]
pub use decoder::{DecodeStats, Decoder, default_threads};
pub use error::{Error, Result};

/// Colour description from the VUI (ITU-T H.273 code points).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorInfo {
    /// `video_full_range_flag`.
    pub full_range: bool,
    pub primaries: u8,
    pub transfer: u8,
    pub matrix: u8,
}

/// A decoded, cropped picture in 8-bit planar 4:2:0.
#[cfg(feature = "h264-decode")]
#[derive(Clone, Debug)]
pub struct Picture {
    /// Cropped luma width.
    pub width: u32,
    /// Cropped luma height.
    pub height: u32,
    pub chroma_width: u32,
    pub chroma_height: u32,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
    /// Presentation timestamp passed to [`Decoder::decode`] with the access unit of this picture.
    pub pts: i64,
    /// Picture order count.
    pub poc: i32,
    /// IDR picture.
    pub key: bool,
    pub color: ColorInfo,
    /// Sample aspect ratio (0, 0 when unspecified).
    pub sar: (u16, u16),
    /// Decoded in draft mode ([`Decoder::set_draft`]): a non-reference picture whose deblocking
    /// filter was skipped. Its samples are approximate (not the conforming output); no other
    /// picture is affected.
    pub draft: bool,
}
