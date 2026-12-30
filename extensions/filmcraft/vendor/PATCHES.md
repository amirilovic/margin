# Patches to FilmCraft and craft-libs

`vendor/filmcraft` holds six crates of FilmCraft v0.21.1 (`filmcraft-codecs`, `-export`, `-platform`, `-media`, `-interchange`, `-ui-egui`, rev `b2853f13f27f3bafdaf96666f9c5f121bf98f7df`). `vendor/craft-libs` holds two crates of craft-libs (`craft-video`, `craft-audio`, rev `a4db799563c9ccd7217e1731ec34c58f6ba57248`). The extension workspace swaps them in with `[patch."https://github.com/storytold/filmcraft.git"]` and `[patch."https://github.com/storytold/craft-libs"]`. Every other FilmCraft and craft-libs crate comes from the same revs unchanged.

Each vendor root (`vendor/filmcraft/Cargo.toml`, `vendor/craft-libs/Cargo.toml`) is the upstream workspace root cut to the vendored crates, with the other members as git dependencies at the same rev, so the crates inherit upstream's versions and lints. Left out of the vendored crates: `tests/`, `examples/`, `benches/` and the dev-dependencies, because nothing here runs them. The first vendoring commit holds the sources unchanged. Each patch below is one commit that touches only `vendor/` (patch 6 also updates `Cargo.lock`, which lives outside it), and `vendor/gen-patches.sh` regenerates the diff blocks from those commits.

Why the patches exist: FilmCraft's own H.264, HEVC and AAC decoders and encoders are not in Margin's build. Those formats go through the operating system's codecs: VideoToolbox for video and AudioToolbox for AAC on macOS, Media Foundation on Windows. FilmCraft's H.264 and HEVC parsers, and the AAC header parsers, stay because the container code and the hardware decoders use them. ProRes, DNxHD and DNxHR (decode and encode), E-AC-3 decode and the MPEG-2 encoder are also left out. The other codecs are FilmCraft's own: VP8, VP9, AV1, APV, Motion JPEG, MPEG-1 and MPEG-2 decode, MP1, MP2, MP3, AC-3, Opus, FLAC, ALAC, Vorbis and PCM.

Patches 1 to 5 are written so they could go upstream as they are: each adds Cargo features and leaves the default build unchanged. Patch 6 is Margin's choice of what to turn off. Patch 7 is the one patch to FilmCraft's own interface: a host switch. Patch 8 makes a cancelled export remove its file. Patch 9 refuses an export that would write over one of the project's own media files. Patch 10 removes the demo project button from an empty timeline in embedded mode. Patch 11 reports a failed job in the status line in embedded mode. Patches 12 to 17 are written so they could go upstream as they are: they add Cargo features or a check, and leave the default build unchanged, except patch 17, which adds to the host's blocked list. Patch 18 is Margin's choice of what to turn off, as patch 6 is for the H.264, HEVC and AAC codecs. Patches 19 to 22 and 25 are written so they could go upstream as they are: each adds a method, a feature or a hook and leaves the default build unchanged. Patch 26 is written the same way: it adds a trait method with a default that returns no samples. Patches 27 and 28 are Margin's choice of what an embedded app shows, as patches 7, 10 and 11 are. Patch 23 is Margin's choice, as patches 6 and 18 are.

## 1. craft-video: h264-parse and hevc-parse

New features `h264-parse` and `hevc-parse` hold the bitstream parsers (parameter sets, slice headers, the decoded picture buffer's reference logic, tables). `h264-decode` and `hevc-decode` now imply them and add the pixel decoder: CABAC, CAVLC, inter and intra prediction, transforms, deblocking and the `Decoder` types. Without the decode features, `craft_video::h264::decode` and `craft_video::hevc::decode` still exist with the parsers, which `filmcraft-codecs` and the platform decoders use. Upstream's default features compile exactly as before.

<!-- patch 1 -->
Changed: 7 files, +49 -6 lines.

```diff
diff --git a/craft-libs/crates/video/Cargo.toml b/craft-libs/crates/video/Cargo.toml
index 75a07773..ee4a2efb 100644
--- a/craft-libs/crates/video/Cargo.toml
+++ b/craft-libs/crates/video/Cargo.toml
@@ -47,11 +47,17 @@ mjpeg = ["dep:craft-jpeg"]
 prores = ["craft-media/bitstream"]
 # H.264 / AVC: decoder and encoder; `h264-decode` or `h264-encode` for one of them.
 h264 = ["h264-decode", "h264-encode"]
-h264-decode = ["craft-media/bitstream"]
+# The H.264 parameter set, slice header and decoded picture buffer parsers (`h264::decode::{params, slice, dpb}`)
+# for hardware decoders, probing and colour detection, without the pixel decoder.
+h264-parse = ["craft-media/bitstream"]
+h264-decode = ["h264-parse", "craft-media/bitstream"]
 h264-encode = ["craft-media/isobmff"]
 # H.265 / HEVC: decoder and encoder; `hevc-decode` or `hevc-encode` for one of them.
 hevc = ["hevc-decode", "hevc-encode"]
-hevc-decode = ["craft-media/bitstream"]
+# The HEVC parameter set, slice header and decoded picture buffer parsers (`hevc::decode::{params, slice, dpb}`),
+# without the pixel decoder.
+hevc-parse = ["craft-media/bitstream"]
+hevc-decode = ["hevc-parse", "craft-media/bitstream"]
 hevc-encode = ["craft-media/isobmff"]
 # VP9: decoder and encoder; `vp9-decode` or `vp9-encode` for one of them.
 vp9 = ["vp9-decode", "vp9-encode"]
diff --git a/craft-libs/crates/video/src/error.rs b/craft-libs/crates/video/src/error.rs
index 387f4f38..c4b1ae5d 100644
--- a/craft-libs/crates/video/src/error.rs
+++ b/craft-libs/crates/video/src/error.rs
@@ -23,6 +23,7 @@ pub enum VideoError {
 }
 
 #[cfg(feature = "h264-decode")]
+#[cfg(feature = "h264-parse")]
 impl From<crate::h264::decode::Error> for VideoError {
     fn from(e: crate::h264::decode::Error) -> Self {
         match e {
@@ -33,6 +34,7 @@ impl From<crate::h264::decode::Error> for VideoError {
 }
 
 #[cfg(feature = "hevc-decode")]
+#[cfg(feature = "hevc-parse")]
 impl From<crate::hevc::decode::Error> for VideoError {
     fn from(e: crate::hevc::decode::Error) -> Self {
         match e {
diff --git a/craft-libs/crates/video/src/h264/decode/mod.rs b/craft-libs/crates/video/src/h264/decode/mod.rs
index 6552cb34..a3e17f15 100644
--- a/craft-libs/crates/video/src/h264/decode/mod.rs
+++ b/craft-libs/crates/video/src/h264/decode/mod.rs
@@ -16,31 +16,49 @@
 //! ```
 
 #![allow(clippy::needless_range_loop, clippy::type_complexity)]
+// With `h264-parse` alone the tables the pixel decoder uses are not read.
+#![cfg_attr(not(feature = "h264-decode"), allow(dead_code))]
 
+#[cfg(feature = "h264-decode")]
 mod cabac;
+#[cfg(feature = "h264-decode")]
 mod cabac_mb;
 #[rustfmt::skip]
+#[cfg(feature = "h264-decode")]
 mod cabac_tables;
+#[cfg(feature = "h264-decode")]
 mod cavlc;
 #[rustfmt::skip]
+#[cfg(feature = "h264-decode")]
 mod cavlc_tables;
+#[cfg(feature = "h264-decode")]
 mod deblock;
+#[cfg(feature = "h264-decode")]
 mod decoder;
 pub mod dpb;
 mod error;
+#[cfg(feature = "h264-decode")]
 mod inter;
+#[cfg(feature = "h264-decode")]
 mod intra;
+#[cfg(feature = "h264-decode")]
 mod mbtypes;
 pub mod params;
+#[cfg(feature = "h264-decode")]
 mod picture;
+#[cfg(feature = "h264-decode")]
 pub use picture::set_plane_allocator;
 pub mod slice;
+#[cfg(feature = "h264-decode")]
 mod slicedec;
 #[cfg(test)]
+#[cfg(feature = "h264-decode")]
 mod synth_tests;
 mod tables;
+#[cfg(feature = "h264-decode")]
 mod transform;
 
+#[cfg(feature = "h264-decode")]
 pub use decoder::{DecodeStats, Decoder, default_threads};
 pub use error::{Error, Result};
 
@@ -55,6 +73,7 @@ pub struct ColorInfo {
 }
 
 /// A decoded, cropped picture in 8-bit planar 4:2:0.
+#[cfg(feature = "h264-decode")]
 #[derive(Clone, Debug)]
 pub struct Picture {
     /// Cropped luma width.
diff --git a/craft-libs/crates/video/src/h264/mod.rs b/craft-libs/crates/video/src/h264/mod.rs
index f70fbc86..3548f730 100644
--- a/craft-libs/crates/video/src/h264/mod.rs
+++ b/craft-libs/crates/video/src/h264/mod.rs
@@ -7,7 +7,7 @@
 //!
 //! Feature `h264` turns on both.
 
-#[cfg(feature = "h264-decode")]
+#[cfg(feature = "h264-parse")]
 pub mod decode;
 
 #[cfg(feature = "h264-encode")]
diff --git a/craft-libs/crates/video/src/hevc/decode/mod.rs b/craft-libs/crates/video/src/hevc/decode/mod.rs
index 9a731d3b..92bdadbe 100644
--- a/craft-libs/crates/video/src/hevc/decode/mod.rs
+++ b/craft-libs/crates/video/src/hevc/decode/mod.rs
@@ -18,27 +18,40 @@
 //! ```
 
 #![allow(clippy::needless_range_loop, clippy::type_complexity)]
+// With `hevc-parse` alone the tables the pixel decoder uses are not read.
+#![cfg_attr(not(feature = "hevc-decode"), allow(dead_code))]
 
+#[cfg(feature = "hevc-decode")]
 mod cabac;
+#[cfg(feature = "hevc-decode")]
 mod decoder;
 pub mod dpb;
 mod error;
+#[cfg(feature = "hevc-decode")]
 mod filter;
+#[cfg(feature = "hevc-decode")]
 mod inter;
+#[cfg(feature = "hevc-decode")]
 mod intra;
+#[cfg(feature = "hevc-decode")]
 mod mvpred;
 pub mod params;
+#[cfg(feature = "hevc-decode")]
 mod picture;
 pub mod slice;
+#[cfg(feature = "hevc-decode")]
 mod slicedec;
 #[rustfmt::skip]
 #[allow(dead_code)]
 mod spec_tables;
 #[cfg(test)]
+#[cfg(feature = "hevc-decode")]
 mod synth_tests;
 mod tables;
+#[cfg(feature = "hevc-decode")]
 mod transform;
 
+#[cfg(feature = "hevc-decode")]
 pub use decoder::{DecodeStats, Decoder};
 pub use error::{Error, Result};
 
@@ -91,6 +104,7 @@ impl ChromaFormat {
     }
 }
 
+#[cfg(feature = "hevc-decode")]
 /// Samples of one plane: 8-bit streams produce `U8`, higher bit depths `U16` (value range
 /// `0..(1 << bit_depth)`).
 #[derive(Clone, Debug, PartialEq, Eq)]
@@ -99,6 +113,7 @@ pub enum Plane {
     U16(Vec<u16>),
 }
 
+#[cfg(feature = "hevc-decode")]
 impl Plane {
     pub fn len(&self) -> usize {
         match self {
@@ -138,6 +153,7 @@ impl Plane {
 }
 
 /// A decoded, cropped picture in planar 4:2:0 or 4:2:2 ([`Picture::chroma`]).
+#[cfg(feature = "hevc-decode")]
 #[derive(Clone, Debug)]
 pub struct Picture {
     /// Cropped luma width.
diff --git a/craft-libs/crates/video/src/hevc/mod.rs b/craft-libs/crates/video/src/hevc/mod.rs
index 260d854f..9d63a785 100644
--- a/craft-libs/crates/video/src/hevc/mod.rs
+++ b/craft-libs/crates/video/src/hevc/mod.rs
@@ -7,7 +7,7 @@
 //!
 //! Feature `hevc` turns on both.
 
-#[cfg(feature = "hevc-decode")]
+#[cfg(feature = "hevc-parse")]
 pub mod decode;
 
 #[cfg(feature = "hevc-encode")]
diff --git a/craft-libs/crates/video/src/lib.rs b/craft-libs/crates/video/src/lib.rs
index c1cd894e..468720e6 100644
--- a/craft-libs/crates/video/src/lib.rs
+++ b/craft-libs/crates/video/src/lib.rs
@@ -97,10 +97,10 @@ pub mod mjpeg;
 #[cfg(feature = "prores")]
 pub mod prores;
 
-#[cfg(any(feature = "h264-decode", feature = "h264-encode"))]
+#[cfg(any(feature = "h264-parse", feature = "h264-encode"))]
 pub mod h264;
 
-#[cfg(any(feature = "hevc-decode", feature = "hevc-encode"))]
+#[cfg(any(feature = "hevc-parse", feature = "hevc-encode"))]
 pub mod hevc;
 
 #[cfg(any(feature = "vp9-decode", feature = "vp9-encode"))]
```
<!-- end patch 1 -->

## 2. craft-audio: aac-header

A new feature `aac-header` holds the AAC `AudioSpecificConfig` parser, ADTS and LATM framing and the speaker-layout helpers that the MP4, MPEG-TS and ADTS readers need. `aac-decode` and `aac-encode` imply it. `decode-native` and `symphonia` get `-base` variants without the AAC decoder, and the symphonia AAC codec moves from the dependency's feature list to the `symphonia` feature. Without `aac-decode`, `craft_audio::aac::output_rate` reads only the explicit SBR signalling of the config, so an HE-AAC stream that signals SBR implicitly reads at the core rate.

<!-- patch 2 -->
Changed: 13 files, +95 -69 lines.

```diff
diff --git a/craft-libs/crates/audio/Cargo.toml b/craft-libs/crates/audio/Cargo.toml
index 55f85b4b..aee0cc1d 100644
--- a/craft-libs/crates/audio/Cargo.toml
+++ b/craft-libs/crates/audio/Cargo.toml
@@ -20,9 +20,14 @@ workspace = true
 # µ-law and free-format MP3 through symphonia.
 decode = ["decode-native", "symphonia"]
 # `decode` without symphonia: only the formats with a native decoder (others are Unsupported).
-decode-native = ["aac-decode", "alac-decode", "opus-decode", "ac3-decode", "mpa-decode", "mp3-decode", "craft-media/isobmff", "craft-media/matroska", "craft-media/ogg", "dep:log", "dep:craft-xml"]
+decode-native = ["decode-native-base", "aac-decode"]
+# `decode-native` without the AAC decoder: the container readers and the other native decoders, and
+# the AAC header parsers (`aac-header`), so MP4, ADTS and LATM files still probe.
+decode-native-base = ["aac-header", "alac-decode", "opus-decode", "ac3-decode", "mpa-decode", "mp3-decode", "craft-media/isobmff", "craft-media/matroska", "craft-media/ogg", "dep:log", "dep:craft-xml"]
 # The symphonia fallback for the formats with no native decoder yet.
-symphonia = ["decode-native", "dep:symphonia"]
+symphonia = ["symphonia-base", "decode-native", "symphonia/aac"]
+# `symphonia` without symphonia's own AAC decoder.
+symphonia-base = ["decode-native-base", "dep:symphonia"]
 # Every encoder: the lossless file writers and the AAC, ALAC, AC-3/E-AC-3, MP3 and Opus encoders.
 # All but Opus are also file formats of `encode` and `FileEncoder`.
 encode = ["lossless-encode", "aac-encode", "alac-encode", "ac3-encode", "eac3-encode", "mp3-encode", "opus-encode", "vorbis-encode"]
@@ -39,10 +44,13 @@ flac-encode = ["craft-media/bitstream"]
 vorbis-encode = ["craft-media/ogg"]
 # The pure-Rust Vorbis decoder (`vorbis::decoder`), packets and whole Ogg Vorbis files.
 vorbis-decode = ["craft-media/ogg"]
+# The AAC header parsers on their own (`aac`: AudioSpecificConfig, ADTS and LATM headers, channel
+# layouts and the output rate), without the decoder and the encoder.
+aac-header = ["craft-media/bitstream"]
 # Codec modules on their own, for packet-level use.
-aac-decode = ["craft-media/bitstream"]
+aac-decode = ["aac-header", "craft-media/bitstream"]
 # The AAC encoder (`aac::Encoder`), and AAC in M4A through `encode` and `FileEncoder`.
-aac-encode = ["craft-media/bitstream", "craft-media/isobmff"]
+aac-encode = ["aac-header", "craft-media/bitstream", "craft-media/isobmff"]
 opus-decode = []
 # ADPCM (`adpcm`): IMA WAV, Microsoft, Yamaha and Flash (SWF) decoders and encoders.
 adpcm = ["craft-media/bitstream"]
@@ -95,5 +103,5 @@ thiserror = { workspace = true }
 serde = { workspace = true, optional = true }
 log = { version = "0.4", optional = true }
 rayon = { workspace = true, optional = true }
-# symphonia keeps its AAC decoder for AAC in CAF, a container craft-media does not read.
-symphonia = { version = "0.6.1", optional = true, default-features = false, features = ["mp3", "flac", "vorbis", "ogg", "wav", "pcm", "aiff", "isomp4", "aac", "alac", "adpcm", "caf", "mkv"] }
+# symphonia keeps its AAC decoder (feature `symphonia`) for AAC in CAF, a container craft-media does not read.
+symphonia = { version = "0.6.1", optional = true, default-features = false, features = ["mp3", "flac", "vorbis", "ogg", "wav", "pcm", "aiff", "isomp4", "alac", "adpcm", "caf", "mkv"] }
diff --git a/craft-libs/crates/audio/src/aac/mod.rs b/craft-libs/crates/audio/src/aac/mod.rs
index fb79ae74..243de746 100644
--- a/craft-libs/crates/audio/src/aac/mod.rs
+++ b/craft-libs/crates/audio/src/aac/mod.rs
@@ -47,18 +47,23 @@ mod config;
 mod decoder;
 #[cfg(feature = "aac-encode")]
 mod encoder;
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 mod huffman;
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 mod huffman_tables;
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 mod ics;
-#[cfg(feature = "aac-decode")]
 mod latm;
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 mod mdct;
 #[cfg(feature = "aac-decode")]
 mod sbr;
 mod tables;
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 mod tns;
 
-#[cfg(feature = "aac-decode")]
+// Read by the packet decoders (`track`), not by the header parsers alone.
+#[allow(unused_imports)]
 pub(crate) use config::split_adts_upto;
 pub use config::{AdtsConfig, AdtsConfigError, AdtsHeader, AudioSpecificConfig, ElementType, ProgramConfig, config_layout, split_adts};
 #[cfg(feature = "aac-decode")]
@@ -67,8 +72,8 @@ pub use decoder::Decoder;
 pub(crate) use encoder::cbr_range;
 #[cfg(feature = "aac-encode")]
 pub use encoder::{BitrateMode, Encoder, EncoderConfig, EncoderStats};
-#[cfg(feature = "aac-decode")]
 pub use latm::{LatmConfig, latm_config, latm_split};
+#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
 pub use mdct::WindowShape;
 pub use tables::{SAMPLE_RATES, sample_rate_index};
 
@@ -135,7 +140,6 @@ pub fn wav_order(channel_config: u8) -> Option<&'static [usize]> {
 /// pair and goes on with exactly the elements of a configuration has that configuration's speakers
 /// (and [`wav_order`]). Any other list has no speaker order that can be told, and gives 0: ffmpeg's
 /// 5.1(side), for one, lists the pair first and already decodes in WAV order.
-#[cfg(feature = "aac-decode")]
 pub fn speaker_config(asc: &AudioSpecificConfig) -> u8 {
     if asc.channel_config != 0 {
         return asc.channel_config;
@@ -194,6 +198,15 @@ pub fn output_rate<'a>(asc: &[u8], first_units: impl IntoIterator<Item = &'a [u8
     Some(core)
 }
 
+/// [`output_rate`] without the decoder (feature `aac-header` alone): only the rate the
+/// `AudioSpecificConfig` names. HE-AAC signalled implicitly, in fill elements of the access units,
+/// reads as its core rate. `None` if `asc` does not parse.
+#[cfg(not(feature = "aac-decode"))]
+pub fn output_rate<'a>(asc: &[u8], _first_units: impl IntoIterator<Item = &'a [u8]>) -> Option<u32> {
+    let config = AudioSpecificConfig::parse(asc).ok()?;
+    Some(config.extension_sample_rate.unwrap_or(config.sample_rate))
+}
+
 /// Taps on each side of the interpolation point in [`Upsample2x`].
 #[cfg(feature = "aac-decode")]
 const UPSAMPLE_HALF: usize = 12;
diff --git a/craft-libs/crates/audio/src/alac/mod.rs b/craft-libs/crates/audio/src/alac/mod.rs
index 14bbbf6c..bd6676d0 100644
--- a/craft-libs/crates/audio/src/alac/mod.rs
+++ b/craft-libs/crates/audio/src/alac/mod.rs
@@ -40,7 +40,7 @@ mod matrix;
 
 #[cfg(feature = "alac-decode")]
 pub use decoder::Decoder;
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) use decoder::header_frames;
 #[cfg(feature = "alac-encode")]
 pub use encoder::{Encoder, EncoderConfig};
diff --git a/craft-libs/crates/audio/src/flac_layout.rs b/craft-libs/crates/audio/src/flac_layout.rs
index f1f53e5b..21a3a86e 100644
--- a/craft-libs/crates/audio/src/flac_layout.rs
+++ b/craft-libs/crates/audio/src/flac_layout.rs
@@ -5,7 +5,7 @@ use crate::pcm::{be_u32, le_u32};
 
 /// The layout of the FLAC stream at `at`, from its STREAMINFO channel count and its channel mask
 /// comment, or `None` when it does not start with a STREAMINFO block.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 pub(crate) fn layout(b: &[u8], at: usize) -> Option<ChannelLayout> {
     let head = be_u32(b, at.checked_add(4)?)?;
     if (head >> 24) & 0x7f != 0 {
diff --git a/craft-libs/crates/audio/src/layout.rs b/craft-libs/crates/audio/src/layout.rs
index 08abe542..8b4ffd0e 100644
--- a/craft-libs/crates/audio/src/layout.rs
+++ b/craft-libs/crates/audio/src/layout.rs
@@ -274,7 +274,7 @@ impl std::fmt::Display for ChannelLayout {
 /// The layout decoders assume for 1–8 FLAC channels with no channel mask comment, as a WAV mask.
 /// RFC 9639 §9.1.3 leaves "back/surround" open for 5 and 6 channels; libFLAC and ffmpeg read side
 /// surrounds. 7 channels are 6.1 with sides (FL FR FC LFE BC SL SR).
-#[cfg(any(feature = "symphonia", feature = "flac-encode", feature = "flac-decode"))]
+#[cfg(any(feature = "symphonia-base", feature = "flac-encode", feature = "flac-decode"))]
 pub(crate) fn flac_assumed_mask(channels: usize) -> u32 {
     match channels {
         5 => 0x607,
diff --git a/craft-libs/crates/audio/src/lib.rs b/craft-libs/crates/audio/src/lib.rs
index 29054288..7754a698 100644
--- a/craft-libs/crates/audio/src/lib.rs
+++ b/craft-libs/crates/audio/src/lib.rs
@@ -38,7 +38,7 @@
 //!
 //! The shared types below build with no features.
 
-#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
+#[cfg(feature = "aac-header")]
 pub mod aac;
 #[cfg(any(feature = "ac3-decode", feature = "ac3-encode", feature = "eac3-encode"))]
 pub mod ac3;
@@ -49,7 +49,7 @@ pub mod alac;
 mod buffer;
 #[cfg(feature = "dsd")]
 pub mod dsd;
-#[cfg(any(feature = "flac-decode", feature = "symphonia"))]
+#[cfg(any(feature = "flac-decode", feature = "symphonia-base"))]
 mod flac_layout;
 #[cfg(feature = "g722")]
 pub mod g722;
@@ -77,7 +77,7 @@ mod pcm;
 pub mod peaks;
 #[cfg(any(feature = "qoa-decode", feature = "qoa-encode"))]
 pub mod qoa;
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 mod read;
 #[cfg(feature = "sbc")]
 pub mod sbc;
@@ -94,7 +94,7 @@ mod track;
 pub mod vmd;
 #[cfg(any(feature = "vorbis-decode", feature = "vorbis-encode"))]
 pub mod vorbis;
-#[cfg(any(feature = "decode-native", feature = "pcm-encode"))]
+#[cfg(any(feature = "decode-native-base", feature = "pcm-encode"))]
 mod wav;
 /// Bounded WAV/RF64 cue, adtl and XMP marker metadata, without audio decoding.
 pub mod wav_markers;
@@ -157,14 +157,14 @@ pub use buffer::AudioBuffer;
 pub use craft_media;
 pub use craft_media::{ByteSource, CodecId, CodecParams, Container, PcmFormat, ReadSeekSource};
 pub use layout::{ChannelLayout, Speaker};
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub use read::SharedSource;
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub use read::{
     DECODE_EXTENSIONS, DEFAULT_MAX_SAMPLES, DecodeOptions, Decoder, TrackInfo, decode, decode_with, detect_container, probe, probe_with, tracks,
     tracks_of,
 };
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub use read::{RawPcm, aiff_pcm, wav_pcm};
 #[cfg(any(
     feature = "aac-decode",
@@ -230,7 +230,7 @@ pub type Result<T> = std::result::Result<T, AudioError>;
 // use `?` throughout: a codec's "unsupported" stays `Unsupported`, anything else in the input is
 // `Malformed`, and an encoder's refusal is `Encode`.
 
-#[cfg(any(feature = "aac-decode", feature = "aac-encode"))]
+#[cfg(feature = "aac-header")]
 impl From<aac::Error> for AudioError {
     fn from(e: aac::Error) -> Self {
         match e {
@@ -667,7 +667,7 @@ pub struct AudioInfo {
 
 impl AudioInfo {
     /// Info for a stream with `layout`'s channels and no BWF metadata.
-    #[cfg(feature = "decode-native")]
+    #[cfg(feature = "decode-native-base")]
     pub(crate) fn new(
         container: Container,
         codec: CodecId,
diff --git a/craft-libs/crates/audio/src/pcm.rs b/craft-libs/crates/audio/src/pcm.rs
index 6cef7527..d2f09293 100644
--- a/craft-libs/crates/audio/src/pcm.rs
+++ b/craft-libs/crates/audio/src/pcm.rs
@@ -7,50 +7,50 @@ use crate::{AudioError, Result};
 pub(crate) const MAX_DECODE_SAMPLES: u64 = (4u64 << 30) / 4;
 
 /// Little-endian `u16` at `pos`.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn le_u16(b: &[u8], pos: usize) -> Option<u16> {
     let s = b.get(pos..pos.checked_add(2)?)?;
     Some(u16::from_le_bytes([*s.first()?, *s.get(1)?]))
 }
 
 /// Little-endian `u32` at `pos`.
-#[cfg(any(feature = "decode-native", feature = "flac-decode"))]
+#[cfg(any(feature = "decode-native-base", feature = "flac-decode"))]
 pub(crate) fn le_u32(b: &[u8], pos: usize) -> Option<u32> {
     let s: [u8; 4] = b.get(pos..pos.checked_add(4)?)?.try_into().ok()?;
     Some(u32::from_le_bytes(s))
 }
 
 /// Little-endian `u64` at `pos`.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn le_u64(b: &[u8], pos: usize) -> Option<u64> {
     let s: [u8; 8] = b.get(pos..pos.checked_add(8)?)?.try_into().ok()?;
     Some(u64::from_le_bytes(s))
 }
 
 /// Big-endian `u16` at `pos`.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn be_u16(b: &[u8], pos: usize) -> Option<u16> {
     let s: [u8; 2] = b.get(pos..pos.checked_add(2)?)?.try_into().ok()?;
     Some(u16::from_be_bytes(s))
 }
 
 /// Big-endian `u32` at `pos`.
-#[cfg(any(feature = "decode-native", feature = "flac-decode"))]
+#[cfg(any(feature = "decode-native-base", feature = "flac-decode"))]
 pub(crate) fn be_u32(b: &[u8], pos: usize) -> Option<u32> {
     let s: [u8; 4] = b.get(pos..pos.checked_add(4)?)?.try_into().ok()?;
     Some(u32::from_be_bytes(s))
 }
 
 /// Big-endian `u64` at `pos`.
-#[cfg(feature = "symphonia")]
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "symphonia-base")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn be_u64(b: &[u8], pos: usize) -> Option<u64> {
     let s: [u8; 8] = b.get(pos..pos.checked_add(8)?)?.try_into().ok()?;
     Some(u64::from_be_bytes(s))
 }
 
 /// Four-byte tag at `pos`.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn tag(b: &[u8], pos: usize) -> Option<[u8; 4]> {
     b.get(pos..pos.checked_add(4)?)?.try_into().ok()
 }
diff --git a/craft-libs/crates/audio/src/read/mod.rs b/craft-libs/crates/audio/src/read/mod.rs
index fad1841e..a0c7f1cd 100644
--- a/craft-libs/crates/audio/src/read/mod.rs
+++ b/craft-libs/crates/audio/src/read/mod.rs
@@ -7,16 +7,16 @@
 //! `symphonia-bundle-flac` profile override.
 
 mod aiff;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 mod caf;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 mod flac;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 mod mp4;
 mod native;
 mod raw;
 mod source;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 mod symph;
 mod wav;
 
@@ -26,7 +26,7 @@ pub use raw::{RawPcm, aiff_pcm, wav_pcm};
 pub use source::SharedSource;
 use source::Src;
 use std::sync::Arc;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 use symph::Symph;
 
 /// The decode limit [`decode`] applies unless [`DecodeOptions::max_samples`] says otherwise:
@@ -96,7 +96,7 @@ fn detect_by_magic(b: &[u8], depth: u32) -> Option<Container> {
 /// file picker or a browser filters by. Each is a hint [`detect_container`] knows; a file's
 /// contents still decide what it is. Without the `symphonia` feature the formats only symphonia
 /// decodes (FLAC, CAF) are left out.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 pub const DECODE_EXTENSIONS: &[&str] = &[
     "wav", "wave", "bwf", "rf64", "aif", "aiff", "aifc", "flac", "mp3", "mp2", "mp1", "mpa", "ogg", "oga", "opus", "m4a", "m4b", "mp4", "mov", "aac",
     "adts", "ac3", "eac3", "ec3", "caf", "mkv", "mka", "webm",
@@ -105,7 +105,7 @@ pub const DECODE_EXTENSIONS: &[&str] = &[
 /// file picker or a browser filters by. Each is a hint [`detect_container`] knows; a file's
 /// contents still decide what it is. Without the `symphonia` feature the formats only symphonia
 /// decodes (FLAC, CAF) are left out.
-#[cfg(not(feature = "symphonia"))]
+#[cfg(not(feature = "symphonia-base"))]
 pub const DECODE_EXTENSIONS: &[&str] = &[
     "wav", "wave", "bwf", "rf64", "aif", "aiff", "aifc", "mp3", "mp2", "mp1", "mpa", "ogg", "oga", "opus", "m4a", "m4b", "mp4", "mov", "aac", "adts",
     "ac3", "eac3", "ec3", "mkv", "mka", "webm",
@@ -202,7 +202,7 @@ pub struct TrackInfo {
 /// The decoder behind a [`Decoder`].
 enum Inner<'a> {
     Native(Box<Native<'a>>),
-    #[cfg(feature = "symphonia")]
+    #[cfg(feature = "symphonia-base")]
     Symph(Box<Symph>),
 }
 
@@ -266,7 +266,7 @@ impl<'a> Decoder<'a> {
     }
 
     /// A file the native path does not read: symphonia's.
-    #[cfg(feature = "symphonia")]
+    #[cfg(feature = "symphonia-base")]
     fn fallback(src: Src<'a>, container: Option<Container>, opts: &DecodeOptions) -> Result<Decoder<'a>> {
         let mut s = Symph::open(src.whole()?, container, opts.track).map_err(|e| damaged_or(&src, container, e))?;
         // A WAV with a codec symphonia reads (ADPCM, A-law, ...) keeps its BWF metadata.
@@ -279,7 +279,7 @@ impl<'a> Decoder<'a> {
     }
 
     /// A file the native path does not read, without symphonia.
-    #[cfg(not(feature = "symphonia"))]
+    #[cfg(not(feature = "symphonia-base"))]
     fn fallback(src: Src<'a>, _container: Option<Container>, _opts: &DecodeOptions) -> Result<Decoder<'a>> {
         Err(not_built(&src))
     }
@@ -289,7 +289,7 @@ impl<'a> Decoder<'a> {
     pub fn info(&self) -> &AudioInfo {
         match &self.inner {
             Inner::Native(n) => n.info(),
-            #[cfg(feature = "symphonia")]
+            #[cfg(feature = "symphonia-base")]
             Inner::Symph(s) => s.info(),
         }
     }
@@ -299,7 +299,7 @@ impl<'a> Decoder<'a> {
     pub fn length_known(&self) -> bool {
         match &self.inner {
             Inner::Native(n) => n.frames_known(),
-            #[cfg(feature = "symphonia")]
+            #[cfg(feature = "symphonia-base")]
             Inner::Symph(s) => s.frames_known(),
         }
     }
@@ -337,7 +337,7 @@ impl<'a> Decoder<'a> {
     pub fn next_block(&mut self) -> Result<Option<AudioBuffer>> {
         match &mut self.inner {
             Inner::Native(n) => n.next_block(),
-            #[cfg(feature = "symphonia")]
+            #[cfg(feature = "symphonia-base")]
             Inner::Symph(s) => s.next_block(),
         }
     }
@@ -347,7 +347,7 @@ impl<'a> Decoder<'a> {
     pub fn seek(&mut self, frame: u64) -> Result<u64> {
         match &mut self.inner {
             Inner::Native(n) => n.seek(frame),
-            #[cfg(feature = "symphonia")]
+            #[cfg(feature = "symphonia-base")]
             Inner::Symph(s) => s.seek(frame),
         }
     }
@@ -393,7 +393,7 @@ pub fn probe_with(bytes: &[u8], ext_hint: Option<&str>, opts: &DecodeOptions) ->
 /// file instead, and [`decode_with`] for another track or size limit.
 ///
 /// ```
-/// # #[cfg(all(feature = "flac-encode", feature = "symphonia"))] {
+/// # #[cfg(all(feature = "flac-encode", feature = "symphonia-base"))] {
 /// use craft_audio::{AudioBuffer, EncodeFormat, EncodeOptions, decode, encode};
 ///
 /// let tone: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
@@ -519,7 +519,7 @@ fn tracks_in(src: &Src<'_>, ext_hint: Option<&str>) -> Result<Vec<TrackInfo>> {
             let i = n.info();
             Ok(list(vec![(i.codec, (i.sample_rate > 0).then_some(i.sample_rate), (i.channels > 0).then_some(i.channels))]))
         }
-        #[cfg(feature = "symphonia")]
+        #[cfg(feature = "symphonia-base")]
         None => Ok(list(
             symph::tracks(src.whole()?, container)
                 .map_err(|e| damaged_or(src, container, e))?
@@ -527,7 +527,7 @@ fn tracks_in(src: &Src<'_>, ext_hint: Option<&str>) -> Result<Vec<TrackInfo>> {
                 .map(|(c, r, n)| (c, (r > 0).then_some(r), (n > 0).then_some(n)))
                 .collect(),
         )),
-        #[cfg(not(feature = "symphonia"))]
+        #[cfg(not(feature = "symphonia-base"))]
         None => Err(not_built(src)),
     }
 }
@@ -535,7 +535,7 @@ fn tracks_in(src: &Src<'_>, ext_hint: Option<&str>) -> Result<Vec<TrackInfo>> {
 /// symphonia's error for a file it cannot read, or the native demuxer's finding when symphonia
 /// calls unsupported a file the native path found damaged: a damaged file is malformed whichever
 /// path last tried it.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 fn damaged_or(src: &Src<'_>, container: Option<Container>, e: AudioError) -> AudioError {
     if matches!(e, AudioError::Unsupported(_))
         && let Some(m) = native::damage(src, container)
@@ -547,7 +547,7 @@ fn damaged_or(src: &Src<'_>, container: Option<Container>, e: AudioError) -> Aud
 
 /// The error for a file the native path does not read, in a build without symphonia: the build
 /// is blamed only when the bytes name a format.
-#[cfg(not(feature = "symphonia"))]
+#[cfg(not(feature = "symphonia-base"))]
 fn not_built(src: &Src<'_>) -> AudioError {
     let head = match src.head_checked() {
         Ok(head) => head,
diff --git a/craft-libs/crates/audio/src/read/native.rs b/craft-libs/crates/audio/src/read/native.rs
index a42aec6d..e20e38ac 100644
--- a/craft-libs/crates/audio/src/read/native.rs
+++ b/craft-libs/crates/audio/src/read/native.rs
@@ -1081,7 +1081,7 @@ pub(crate) fn tracks(src: &Src<'_>, detected: Option<Container>) -> Option<Resul
 /// truncated or structurally invalid: the error to return when symphonia cannot read it either.
 /// Ogg is left out: `ogg::open` skips damaged pages and calls a file with none it can read not
 /// Ogg, and symphonia reports a damaged Ogg stream as malformed itself.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 pub(crate) fn damage(src: &Src<'_>, detected: Option<Container>) -> Option<String> {
     let head = src.head_checked().ok()?;
     let failure = match super::detect_container(&head, None).or(detected) {
@@ -1118,8 +1118,8 @@ fn demuxed<T, E>(r: std::result::Result<T, E>, why: fn(E) -> Failure) -> Option<
     };
     match e {
         Failure::Io(e) if e.kind() != std::io::ErrorKind::UnexpectedEof => Some(Err(AudioError::Io(e))),
-        Failure::Io(e) if cfg!(not(feature = "symphonia")) => Some(Err(AudioError::Malformed(e.to_string()))),
-        Failure::Damaged(m) if cfg!(not(feature = "symphonia")) => Some(Err(AudioError::Malformed(m))),
+        Failure::Io(e) if cfg!(not(feature = "symphonia-base")) => Some(Err(AudioError::Malformed(e.to_string()))),
+        Failure::Damaged(m) if cfg!(not(feature = "symphonia-base")) => Some(Err(AudioError::Malformed(m))),
         _ => None,
     }
 }
diff --git a/craft-libs/crates/audio/src/read/source.rs b/craft-libs/crates/audio/src/read/source.rs
index a7a4ccca..4effa9f3 100644
--- a/craft-libs/crates/audio/src/read/source.rs
+++ b/craft-libs/crates/audio/src/read/source.rs
@@ -2,7 +2,7 @@
 
 use crate::{AudioError, Result};
 use craft_media::ByteSource;
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 use std::borrow::Cow;
 use std::io;
 use std::sync::Arc;
@@ -112,7 +112,7 @@ impl Src<'_> {
     }
 
     /// The whole source in memory: borrowed for a buffer, read once for a shared source.
-    #[cfg(feature = "symphonia")]
+    #[cfg(feature = "symphonia-base")]
     pub(crate) fn whole(&self) -> Result<Cow<'_, [u8]>> {
         match self {
             Src::Slice(b) => Ok(Cow::Borrowed(b)),
diff --git a/craft-libs/crates/audio/src/read/symph/precheck.rs b/craft-libs/crates/audio/src/read/symph/precheck.rs
index 6697f802..72d18eb4 100644
--- a/craft-libs/crates/audio/src/read/symph/precheck.rs
+++ b/craft-libs/crates/audio/src/read/symph/precheck.rs
@@ -175,7 +175,11 @@ fn scores_supported<R: Scoreable>(stream: &mut MediaSourceStream<'_>, at: usize,
 /// scan before a later FLAC/CAF/MP4 candidate.
 pub(super) fn audio_sync_at<'a>(b: &'a [u8], at: usize, stream: &mut Option<MediaSourceStream<'a>>, budget: &mut ScoreBudget) -> Result<bool> {
     let rest = b.get(at..).unwrap_or_default();
+    // symphonia's ADTS reader comes with its AAC decoder (`symphonia/aac`, feature `symphonia`).
+    #[cfg(feature = "symphonia")]
     let adts = has_probe_marker::<symphonia::default::formats::AdtsReader<'static>>(rest);
+    #[cfg(not(feature = "symphonia"))]
+    let adts = false;
     let mpa = has_probe_marker::<symphonia::default::formats::MpaReader<'static>>(rest);
     if !adts && !mpa {
         return Ok(false);
@@ -185,6 +189,7 @@ pub(super) fn audio_sync_at<'a>(b: &'a [u8], at: usize, stream: &mut Option<Medi
     }
     let Some(mss) = stream.as_mut() else { return Ok(false) };
     let depth = ProbeOptions::default().max_score_depth;
+    #[cfg(feature = "symphonia")]
     if adts && budget.take() && scores_supported::<symphonia::default::formats::AdtsReader<'static>>(mss, at, depth)? {
         return Ok(true);
     }
diff --git a/craft-libs/crates/audio/src/read/wav.rs b/craft-libs/crates/audio/src/read/wav.rs
index 2cc52027..ecbb1887 100644
--- a/craft-libs/crates/audio/src/read/wav.rs
+++ b/craft-libs/crates/audio/src/read/wav.rs
@@ -22,7 +22,7 @@ pub(crate) enum WavParse {
     /// A PCM / float layout we decode natively.
     Native(WavLayout),
     /// A valid WAV whose codec we hand to symphonia (ADPCM, A-law, ...).
-    #[cfg_attr(not(feature = "symphonia"), allow(dead_code))]
+    #[cfg_attr(not(feature = "symphonia-base"), allow(dead_code))]
     Foreign { bwf: Option<BwfInfo> },
 }
 
@@ -162,7 +162,7 @@ fn ixml_time_reference(bytes: &[u8]) -> Option<u64> {
 /// Refuse the WAVE file at `at`, which symphonia reads (A-law, ADPCM, ...), if an INFO entry
 /// claims more bytes than the file holds: symphonia allocates each entry's length. Chunks are
 /// walked where symphonia reads them: after the bytes a chunk's parser used, not its length.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 pub(crate) fn check_info(b: &[u8], at: usize) -> Result<()> {
     if tag(b, at + 8) != Some(*b"WAVE") {
         return Ok(());
@@ -188,7 +188,7 @@ pub(crate) fn check_info(b: &[u8], at: usize) -> Result<()> {
 }
 
 /// The bytes symphonia reads of a `fmt ` chunk: some formats' parsers go by their own extra size.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 fn fmt_used(b: &[u8], body: usize, len: usize) -> usize {
     match le_u16(b, body) {
         Some(2 | 6 | 7 | 0x11) => le_u16(b, body + 16).map_or(len, |extra| 18 + usize::from(extra)),
@@ -199,7 +199,7 @@ fn fmt_used(b: &[u8], body: usize, len: usize) -> usize {
 
 /// Check the INFO entries in the `len` bytes from `start`; returns the bytes symphonia reads of
 /// them, with the pad it reads after an odd entry.
-#[cfg(feature = "symphonia")]
+#[cfg(feature = "symphonia-base")]
 fn info_entries(b: &[u8], start: usize, len: usize) -> Result<usize> {
     let mut used = 0;
     while used + 8 <= len {
diff --git a/craft-libs/crates/audio/src/track.rs b/craft-libs/crates/audio/src/track.rs
index cc1d9d70..812db000 100644
--- a/craft-libs/crates/audio/src/track.rs
+++ b/craft-libs/crates/audio/src/track.rs
@@ -2,7 +2,7 @@
 //! codec. The file-level [`crate::decode`] and [`crate::Decoder`] use it for their native routes;
 //! an app with its own demuxer (MXF, MPEG-TS, a network stream) uses it directly.
 
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 use crate::aac;
 #[cfg(feature = "ac3-decode")]
 use crate::ac3;
@@ -73,7 +73,7 @@ enum Inner {
 }
 
 /// Reads the frames a packet holds from its data, given the frames of a full packet.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) type PacketFrames = fn(&[u8], u64) -> Option<u64>;
 
 /// Decodes the packets of one audio track to planar `f32`, in WAV channel order when
@@ -553,7 +553,7 @@ impl TrackDecoder {
     /// The frames of a full packet, for codecs whose packets all have that length except ones
     /// at the end of the stream: ALAC's frame length (only the last packet is shorter). Where
     /// [`Self::frames_per_packet`] is `Some`, the same value.
-    #[cfg(feature = "decode-native")]
+    #[cfg(feature = "decode-native-base")]
     pub(crate) fn full_packet_frames(&self) -> Option<usize> {
         match &self.inner {
             #[cfg(feature = "alac-decode")]
@@ -564,7 +564,7 @@ impl TrackDecoder {
 
     /// How many frames a packet holds, read from the packet alone, for codecs whose packets
     /// say: ALAC's headers (given the frame length).
-    #[cfg(feature = "decode-native")]
+    #[cfg(feature = "decode-native-base")]
     pub(crate) fn packet_frames_reader(&self) -> Option<PacketFrames> {
         match &self.inner {
             #[cfg(feature = "alac-decode")]
@@ -642,7 +642,7 @@ fn unsupported(codec: CodecId) -> AudioError {
     match feature {
         // A codec this crate decodes, in a build without its feature.
         Some(f) => AudioError::Unsupported(format!("decoding {} needs the `{f}` feature", codec.name())),
-        None if cfg!(feature = "symphonia") && codec == CodecId::Vorbis => {
+        None if cfg!(feature = "symphonia-base") && codec == CodecId::Vorbis => {
             AudioError::Unsupported(format!("no native {} packet decoder yet (craft_audio::decode reads it through symphonia)", codec.name()))
         }
         None => AudioError::Unsupported(format!("no native {} packet decoder yet", codec.name())),
@@ -725,12 +725,12 @@ fn append(out: &mut Vec<Vec<f32>>, more: Vec<Vec<f32>>) -> Result<()> {
 
 /// The most ADTS frames a packet may hold: its audio is decoded and held in memory before any
 /// decode limit applies. 1024 frames is the 2^20 frames the demuxers allow a packet.
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 const MAX_ADTS_FRAMES_PER_PACKET: usize = 1024;
 
 /// The header of the format most of `headers` share, the earliest on a tie, so one damaged header
 /// does not decide a stream's format.
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 pub(crate) fn adts_stream_header(headers: &[aac::AdtsHeader]) -> Option<aac::AdtsHeader> {
     headers.iter().rev().max_by_key(|h| headers.iter().filter(|o| adts_format_of(o) == adts_format_of(h)).count()).copied()
 }
@@ -781,7 +781,7 @@ fn ac3_packet_frames(packet: &[u8]) -> usize {
 }
 
 /// The ADTS frames `packet` holds, 0 when it is not ADTS-framed.
-#[cfg(feature = "decode-native")]
+#[cfg(feature = "decode-native-base")]
 pub(crate) fn adts_frame_count(packet: &[u8]) -> usize {
     adts_frames(packet).map_or(0, |f| f.len())
 }
@@ -806,7 +806,7 @@ fn adts_config(header: &aac::AdtsHeader, first_units: &[&[u8]]) -> Result<Vec<u8
 /// The whole frames at the start of an ADTS-framed packet, without a damaged or truncated end, or
 /// `None` when the packet does not start with one. A raw access unit never looks like one: its first
 /// three bits would be 7, ID_END, leaving nothing to decode.
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 fn adts_frames(packet: &[u8]) -> Option<Vec<(aac::AdtsHeader, &[u8])>> {
     if packet.len() < 7 || packet[0] != 0xFF || packet[1] & 0xF6 != 0xF0 {
         return None;
@@ -817,10 +817,10 @@ fn adts_frames(packet: &[u8]) -> Option<Vec<(aac::AdtsHeader, &[u8])>> {
 
 /// What an ADTS frame says the stream's format is: profile, sampling frequency index and channel
 /// configuration.
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 pub(crate) type AdtsFormat = (u8, u8, u8);
 
-#[cfg(feature = "aac-decode")]
+#[cfg(feature = "aac-header")]
 pub(crate) fn adts_format_of(h: &aac::AdtsHeader) -> AdtsFormat {
     (h.object_type, h.sf_index, h.channel_config)
 }
```
<!-- end patch 2 -->

## 3. filmcraft-codecs: software features and a host AAC decoder hook

Features `software-h264`, `software-hevc` and `software-aac` (on by default) put FilmCraft's own H.264, HEVC and AAC decoders, and symphonia 0.5's AAC codec, behind switches. With them off, the Annex B paths (MPEG-TS, AVI, MXF) answer `Unsupported` instead of building a software decoder, and `make_video_decoder` and `software_video_decoder` have no H.264 or HEVC entry.

For AAC there is a new hook, `audio::register_aac_decoder`, taking a factory from an `AudioSpecificConfig` and output rate to a `HostAacDecoder` (one access unit in, planar `f32` in WAV channel order out, and `reset`). `PacketDecoder::aac` and `ensure_aac` ask it first. With no host decoder and `software-aac` off, they return `Unsupported`.

<!-- patch 3 -->
Changed: 7 files, +173 -40 lines.

```diff
diff --git a/filmcraft/crates/codecs/Cargo.toml b/filmcraft/crates/codecs/Cargo.toml
index fc4a9f95..d2c320f4 100644
--- a/filmcraft/crates/codecs/Cargo.toml
+++ b/filmcraft/crates/codecs/Cargo.toml
@@ -9,6 +9,14 @@ rust-version.workspace = true
 [lints]
 workspace = true
 
+[features]
+# FilmCraft's own software decoders. All on by default, so the crate builds as it always did; a host
+# that decodes H.264, HEVC and AAC through the operating system turns them off.
+default = ["software-h264", "software-hevc", "software-aac"]
+software-h264 = ["craft-video/h264-decode"]
+software-hevc = ["craft-video/hevc-decode"]
+software-aac = ["craft-audio/aac-decode", "symphonia/aac"]
+
 [dependencies]
 craft-y4m = { workspace = true }
 craft-audio = { workspace = true }
@@ -28,4 +36,4 @@ log = { workspace = true }
 # Decode timing counters (`gop_stats`); std's Instant panics on wasm32.
 web-time = "1"
 # Bootstrap audio decoding (MPL-2.0, used unmodified); replaced by own decoders over time.
-symphonia = { version = "0.5.5", default-features = false, features = ["aac", "mp1", "mp2", "mp3", "flac", "alac", "pcm", "wav", "aiff", "ogg", "vorbis", "isomp4"] }
+symphonia = { version = "0.5.5", default-features = false, features = ["mp1", "mp2", "mp3", "flac", "alac", "pcm", "wav", "aiff", "ogg", "vorbis", "isomp4"] }
diff --git a/filmcraft/crates/codecs/src/audio.rs b/filmcraft/crates/codecs/src/audio.rs
index c9b15ed9..acc3505b 100644
--- a/filmcraft/crates/codecs/src/audio.rs
+++ b/filmcraft/crates/codecs/src/audio.rs
@@ -7,7 +7,9 @@ use filmcraft_frame::{AudioBuffer, VideoFrame};
 use filmcraft_media::{AudioStreamInfo, FrameRequest, MediaError, MediaInfo, MediaKind, MediaSource, SharedSource};
 use filmcraft_time::Tick;
 use symphonia::core::audio::SampleBuffer;
-use symphonia::core::codecs::{CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CodecParameters, CodecType, Decoder, DecoderOptions};
+#[cfg(feature = "software-aac")]
+use symphonia::core::codecs::CODEC_TYPE_AAC;
+use symphonia::core::codecs::{CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CodecParameters, CodecType, Decoder, DecoderOptions};
 use symphonia::core::formats::{FormatOptions, Packet};
 use symphonia::core::io::MediaSourceStream;
 use symphonia::core::meta::MetadataOptions;
@@ -78,11 +80,56 @@ impl SymphoniaDecoder {
     }
 }
 
+/// An AAC decoder the host supplies, normally the operating system's codec. One access unit in,
+/// planar `f32` out, channels in WAV order (5.1 is L, R, C, LFE, Ls, Rs), the order the rest of
+/// FilmCraft mixes in. The container's edit list, not the decoder, removes the encoder's priming
+/// samples.
+pub trait HostAacDecoder: Send {
+    /// Decode one raw access unit (no ADTS header).
+    fn decode(&mut self, access_unit: &[u8]) -> Result<Vec<Vec<f32>>>;
+    /// Forget the signal state, after a seek. The stream's configuration stays.
+    fn reset(&mut self);
+}
+
+/// Builds a [`HostAacDecoder`] for an `AudioSpecificConfig` whose stream plays at `output_rate`
+/// (twice the core rate for HE-AAC, see [`aac_output_rate`]).
+pub type HostAacFactory = fn(asc: &[u8], output_rate: u32) -> Result<Box<dyn HostAacDecoder>>;
+
+fn host_aac() -> &'static std::sync::RwLock<Option<HostAacFactory>> {
+    static F: std::sync::OnceLock<std::sync::RwLock<Option<HostAacFactory>>> = std::sync::OnceLock::new();
+    F.get_or_init(|| std::sync::RwLock::new(None))
+}
+
+/// Register the host's AAC decoder. It is asked before FilmCraft's own (when that is built), and
+/// a second registration replaces the first.
+pub fn register_aac_decoder(f: HostAacFactory) {
+    *host_aac().write().unwrap_or_else(|e| e.into_inner()) = Some(f);
+}
+
+/// Forget the registered host AAC decoder (tests).
+pub fn unregister_aac_decoder() {
+    *host_aac().write().unwrap_or_else(|e| e.into_inner()) = None;
+}
+
+/// Whether a host AAC decoder is registered (startup diagnostics, tests).
+pub fn aac_decoder_registered() -> bool {
+    host_aac().read().unwrap_or_else(|e| e.into_inner()).is_some()
+}
+
+/// A host decoder for `asc` and its output rate, `None` when none is registered.
+fn make_host_aac(asc: &[u8], output_rate: u32) -> Option<Result<Box<dyn HostAacDecoder>>> {
+    let factory = (*host_aac().read().unwrap_or_else(|e| e.into_inner()))?;
+    Some(factory(asc, output_rate))
+}
+
 enum Inner {
     /// Our own AAC decoder (craft-audio): AAC-LC, and HE-AAC with its SBR high band when the
     /// stream plays at twice the core rate (see [`craft_audio::aac::Decoder::set_sbr`]).
     /// Surround output is reordered to WAV/SMPTE order (see [`aac_to_wav_order`]).
+    #[cfg(feature = "software-aac")]
     Aac { dec: Box<craft_audio::aac::Decoder>, asc: Vec<u8> },
+    /// The host's AAC decoder ([`register_aac_decoder`]).
+    HostAac { dec: Box<dyn HostAacDecoder>, asc: Vec<u8> },
     /// AAC whose configuration arrives with the first frame (ADTS / LATM).
     AacPending,
     /// MPEG audio at this rate whose layer arrives with the first frame (MP4 / QuickTime name the
@@ -123,6 +170,7 @@ fn vorbis_to_wav_order(channels: usize) -> Option<&'static [usize]> {
     })
 }
 
+#[cfg(feature = "software-aac")]
 /// Channel order for AAC surround (ISO/IEC 14496-3 Table 1.19, our decoder's element order: C, L R,
 /// surrounds, LFE): output channel → decoded channel, giving the WAV/SMPTE order (L R C LFE Ls Rs)
 /// used elsewhere, as the AC-3 decoder does and the AAC encoder's caller undoes on export. Only the
@@ -140,6 +188,7 @@ fn aac_to_wav_order(channel_config: u8) -> Option<&'static [usize]> {
     })
 }
 
+#[cfg(feature = "software-aac")]
 /// [`aac_to_wav_order`] for a stream's configuration. Configuration 0 takes the speakers its
 /// program config element spells out (`craft_audio::aac::speaker_config`), so a PCE carried in an
 /// MP4 `esds` or in LATM's `StreamMuxConfig` in the shape of 5.1 is reordered like configuration 6;
@@ -191,12 +240,23 @@ impl PacketDecoder {
     /// object types. `sample_rate` is the stream's output rate: when it is twice the core rate
     /// (HE-AAC, see [`aac_output_rate`]) the SBR high band is decoded at that rate.
     pub fn aac(asc: &[u8], sample_rate: u32) -> Result<Self> {
-        if let Ok(mut dec) = craft_audio::aac::Decoder::new(asc) {
-            let sbr = decodes_sbr(dec.sample_rate(), sample_rate);
-            dec.set_sbr(sbr);
-            return Ok(Self { inner: Inner::Aac { dec: Box::new(dec), asc: asc.to_vec() }, channels: 0 });
+        if let Some(host) = make_host_aac(asc, sample_rate) {
+            return Ok(Self { inner: Self::host_aac_inner(host?, asc), channels: 0 });
+        }
+        #[cfg(feature = "software-aac")]
+        {
+            if let Ok(mut dec) = craft_audio::aac::Decoder::new(asc) {
+                let sbr = decodes_sbr(dec.sample_rate(), sample_rate);
+                dec.set_sbr(sbr);
+                return Ok(Self { inner: Inner::Aac { dec: Box::new(dec), asc: asc.to_vec() }, channels: 0 });
+            }
+            Self::new(CODEC_TYPE_AAC, sample_rate, Some(asc.to_vec()))
         }
-        Self::new(CODEC_TYPE_AAC, sample_rate, Some(asc.to_vec()))
+        #[cfg(not(feature = "software-aac"))]
+        Err(CodecError::Unsupported("AAC: no decoder is registered".into()))
+    }
+    fn host_aac_inner(dec: Box<dyn HostAacDecoder>, asc: &[u8]) -> Inner {
+        Inner::HostAac { dec, asc: asc.to_vec() }
     }
     /// Opus from an `OpusHead` (Matroska `CodecPrivate`, Ogg) or a `dOps` box payload. Output is
     /// 48 kHz; pre-skip is *not* trimmed here (Matroska `CodecDelay` / MP4 edit lists do that).
@@ -228,14 +288,25 @@ impl PacketDecoder {
     }
     /// (Re)configure for the AudioSpecificConfig `asc` unless it is the current one.
     pub fn ensure_aac(&mut self, asc: &[u8]) -> Result<()> {
-        if let Inner::Aac { asc: cur, .. } = &self.inner
-            && cur == asc
-        {
+        match &self.inner {
+            #[cfg(feature = "software-aac")]
+            Inner::Aac { asc: cur, .. } if cur == asc => return Ok(()),
+            Inner::HostAac { asc: cur, .. } if cur == asc => return Ok(()),
+            _ => {}
+        }
+        let rate = aac_output_rate(asc, []).unwrap_or(0);
+        if let Some(host) = make_host_aac(asc, rate) {
+            self.inner = Self::host_aac_inner(host.map_err(|e| CodecError::Unsupported(format!("AAC: {e}")))?, asc);
             return Ok(());
         }
-        let dec = craft_audio::aac::Decoder::new(asc).map_err(|e| CodecError::Unsupported(format!("AAC: {e}")))?;
-        self.inner = Inner::Aac { dec: Box::new(dec), asc: asc.to_vec() };
-        Ok(())
+        #[cfg(feature = "software-aac")]
+        {
+            let dec = craft_audio::aac::Decoder::new(asc).map_err(|e| CodecError::Unsupported(format!("AAC: {e}")))?;
+            self.inner = Inner::Aac { dec: Box::new(dec), asc: asc.to_vec() };
+            Ok(())
+        }
+        #[cfg(not(feature = "software-aac"))]
+        Err(CodecError::Unsupported("AAC: no decoder is registered".into()))
     }
     /// AC-3 and E-AC-3 (ATSC A/52, Annex E).
     pub fn ac3() -> Result<Self> {
@@ -265,12 +336,18 @@ impl PacketDecoder {
             self.inner = Self::mpeg_audio(layer, rate)?.inner;
         }
         let dec = match &mut self.inner {
+            #[cfg(feature = "software-aac")]
             Inner::Aac { dec, .. } => {
                 let out = dec.decode(data).map_err(|e| CodecError::Decode(e.to_string()))?;
                 let out = reorder(out, aac_wav_order(dec.config()));
                 self.channels = out.len();
                 return Ok(out);
             }
+            Inner::HostAac { dec, .. } => {
+                let out = dec.decode(data)?;
+                self.channels = out.len();
+                return Ok(out);
+            }
             Inner::Opus { dec, order } => {
                 // A corrupt packet is concealed like a lost one (keeps timing and decoder state).
                 let out = match dec.decode(Some(data)) {
@@ -342,7 +419,9 @@ impl PacketDecoder {
             // craft-audio's reset clears the overlap, noise and SBR signal state but keeps the
             // SBR header the stream last sent, so packets after a seek that carry no header still
             // get their high band. Rebuilding the decoder would drop it until the next header.
+            #[cfg(feature = "software-aac")]
             Inner::Aac { dec, .. } => dec.reset(),
+            Inner::HostAac { dec, .. } => dec.reset(),
             Inner::Mpa(d) => d.reset(),
             Inner::Opus { dec, .. } => dec.reset(),
             Inner::Symphonia(d) => {
@@ -406,7 +485,10 @@ pub enum FixedFrames<'a> {
 pub fn fixed_packet_samples(codec: FixedFrames, first: &[u8], rate: u32) -> Option<i64> {
     let mpegts = match codec {
         FixedFrames::Aac(asc) => {
+            #[cfg(feature = "software-aac")]
             let core = craft_audio::aac::Decoder::new(asc).ok()?.sample_rate();
+            #[cfg(not(feature = "software-aac"))]
+            let core = craft_audio::aac::AudioSpecificConfig::parse(asc).ok()?.sample_rate;
             return Some(if decodes_sbr(core, rate) { 2048 } else { 1024 });
         }
         FixedFrames::Eac3 => {
diff --git a/filmcraft/crates/codecs/src/avi.rs b/filmcraft/crates/codecs/src/avi.rs
index cc18b236..09c4f12d 100644
--- a/filmcraft/crates/codecs/src/avi.rs
+++ b/filmcraft/crates/codecs/src/avi.rs
@@ -513,8 +513,8 @@ impl VideoSamples for AviVideo<'_> {
         let (w, h) = (v.width.min(u32::from(u16::MAX)) as u16, v.height.min(u32::from(u16::MAX)) as u16);
         match &self.src.vcodec {
             VCodec::Jpeg => make_video_decoder(&SampleEntry::jpeg(w, h)),
-            VCodec::H264 => Ok(Box::new(crate::video::H264Decoder::annexb())),
-            VCodec::Hevc => Ok(Box::new(crate::video::HevcDecoder::annexb())),
+            VCodec::H264 => crate::video::h264_annexb(),
+            VCodec::Hevc => crate::video::hevc_annexb(),
             VCodec::Raw(f) => Ok(Box::new(RawVideoDecoder::new(*f, v.width, v.height, self.src.bottom_up)?)),
             VCodec::Unsupported(name) => Err(CodecError::Unsupported(format!("no decoder for {name} video"))),
         }
diff --git a/filmcraft/crates/codecs/src/lib.rs b/filmcraft/crates/codecs/src/lib.rs
index 0647879f..a706a390 100644
--- a/filmcraft/crates/codecs/src/lib.rs
+++ b/filmcraft/crates/codecs/src/lib.rs
@@ -76,24 +76,31 @@ impl From<CodecError> for filmcraft_media::MediaError {
     }
 }
 
-/// Our own (pure-Rust) decoders, in the order they are tried.
-const BUILTIN_FACTORIES: [VideoDecoderFactory; 11] = [
-    video::h264_factory,
-    video::hevc_factory,
-    video::vp8_factory,
-    video::vp9_factory,
-    video::av1_factory,
-    video::apv_factory,
-    video::prores_factory,
-    video::dnx_factory,
-    video::mjpeg_factory,
-    video::mpeg2_factory,
-    video::raw_factory,
-];
+/// Our own (pure-Rust) decoders, in the order they are tried. FilmCraft's H.264 and HEVC decoders
+/// are left out when the features `software-h264` and `software-hevc` are off.
+fn builtin_factories() -> Vec<VideoDecoderFactory> {
+    let mut f: Vec<VideoDecoderFactory> = Vec::new();
+    #[cfg(feature = "software-h264")]
+    f.push(video::h264_factory);
+    #[cfg(feature = "software-hevc")]
+    f.push(video::hevc_factory);
+    f.extend([
+        video::vp8_factory as VideoDecoderFactory,
+        video::vp9_factory,
+        video::av1_factory,
+        video::apv_factory,
+        video::prores_factory,
+        video::dnx_factory,
+        video::mjpeg_factory,
+        video::mpeg2_factory,
+        video::raw_factory,
+    ]);
+    f
+}
 
 fn factories() -> &'static RwLock<Vec<VideoDecoderFactory>> {
     static F: std::sync::OnceLock<RwLock<Vec<VideoDecoderFactory>>> = std::sync::OnceLock::new();
-    F.get_or_init(|| RwLock::new(BUILTIN_FACTORIES.to_vec()))
+    F.get_or_init(|| RwLock::new(builtin_factories()))
 }
 
 /// Register a video decoder factory (tried before previously registered ones).
@@ -123,7 +130,7 @@ pub fn make_video_decoder(entry: &filmcraft_isobmff::SampleEntry) -> Result<Box<
 /// Create one of our own (software) decoders for a sample entry, skipping registered factories:
 /// what a hardware decoder falls back to when it fails mid-stream.
 pub fn software_video_decoder(entry: &filmcraft_isobmff::SampleEntry) -> Result<Box<dyn VideoDecoder>> {
-    for f in BUILTIN_FACTORIES {
+    for f in builtin_factories() {
         if let Some(r) = f(entry) {
             return r;
         }
diff --git a/filmcraft/crates/codecs/src/mpeg.rs b/filmcraft/crates/codecs/src/mpeg.rs
index f9c2715c..e7dd3822 100644
--- a/filmcraft/crates/codecs/src/mpeg.rs
+++ b/filmcraft/crates/codecs/src/mpeg.rs
@@ -21,7 +21,7 @@ use filmcraft_time::{FrameRate, Tick};
 
 use crate::CodecError;
 use crate::gop::{GopCache, VideoSamples};
-use crate::video::{H264Decoder, HevcDecoder, Mpeg2Decoder, VideoDecoder};
+use crate::video::{Mpeg2Decoder, VideoDecoder};
 
 /// An MPEG-1/2 video elementary stream starts with a sequence header.
 fn is_video_es(head: &[u8]) -> bool {
@@ -410,7 +410,7 @@ impl MpegSource {
             }
             VKind::H264 | VKind::Hevc => {
                 // decode up to the first frame for size, aspect and colour
-                let mut dec: Box<dyn VideoDecoder> = if v.kind == VKind::H264 { Box::new(H264Decoder::annexb()) } else { Box::new(HevcDecoder::annexb()) };
+                let mut dec: Box<dyn VideoDecoder> = if v.kind == VKind::H264 { crate::video::h264_annexb()? } else { crate::video::hevc_annexb()? };
                 let mut frame = None;
                 for i in 0..v.units.len().min(32) {
                     if let Some(f) = dec.decode(&self.read_unit(v, i)?, i as i64)?.into_iter().next() {
@@ -783,11 +783,11 @@ impl VideoSamples for MpegVideo<'_> {
         if let Some(why) = &self.src.unsupported_video {
             return Err(CodecError::Unsupported(why.clone()));
         }
-        Ok(match self.v.kind {
-            VKind::Mpeg2 => Box::new(Mpeg2Decoder::new(self.v.header.clone())),
-            VKind::H264 => Box::new(H264Decoder::annexb()),
-            VKind::Hevc => Box::new(HevcDecoder::annexb()),
-        })
+        match self.v.kind {
+            VKind::Mpeg2 => Ok(Box::new(Mpeg2Decoder::new(self.v.header.clone()))),
+            VKind::H264 => crate::video::h264_annexb(),
+            VKind::Hevc => crate::video::hevc_annexb(),
+        }
     }
 }
 
diff --git a/filmcraft/crates/codecs/src/mxf.rs b/filmcraft/crates/codecs/src/mxf.rs
index b2d62b22..a9675f7c 100644
--- a/filmcraft/crates/codecs/src/mxf.rs
+++ b/filmcraft/crates/codecs/src/mxf.rs
@@ -458,7 +458,7 @@ impl VideoSamples for MxfVideo<'_> {
         let v = self.src.info.video.as_ref().ok_or_else(|| CodecError::Unsupported("no video track".into()))?;
         let (w, h) = (v.width.min(u16::MAX as u32) as u16, v.height.min(u16::MAX as u32) as u16);
         match t.codec {
-            Codec::Avc { .. } => Ok(Box::new(crate::video::H264Decoder::annexb())),
+            Codec::Avc { .. } => crate::video::h264_annexb(),
             Codec::Mpeg2 => Ok(Box::new(crate::video::Mpeg2Decoder::new(self.src.mpeg2_header.clone()))),
             Codec::Vc3 => make_video_decoder(&SampleEntry::dnx(FourCc(*b"AVdh"), w, h)),
             Codec::ProRes { profile } => make_video_decoder(&SampleEntry::prores(prores_fourcc(profile), w, h)),
diff --git a/filmcraft/crates/codecs/src/video.rs b/filmcraft/crates/codecs/src/video.rs
index f70e9ab5..29450c7a 100644
--- a/filmcraft/crates/codecs/src/video.rs
+++ b/filmcraft/crates/codecs/src/video.rs
@@ -56,6 +56,7 @@ pub trait VideoDecoder: Send {
 /// Worker threads of the H.264 decoders made for background work (thumbnails): a frame-threaded
 /// 4K decoder holds `threads + 2` pictures in flight (~0.5 GB with 16 threads), and the frame
 /// workers already decode different files in parallel.
+#[cfg(feature = "software-h264")]
 const BACKGROUND_H264_THREADS: usize = 2;
 
 /// NAL unit headers of a length-prefixed (avcC / hvcC) sample: the first two bytes of each unit.
@@ -232,6 +233,7 @@ pub fn mjpeg_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     matches!(e.codec, CodecConfig::Jpeg { .. }).then(|| Ok(Box::new(MjpegDecoder) as Box<dyn VideoDecoder>))
 }
 
+#[cfg(feature = "software-h264")]
 /// Our pure-Rust H.264 decoder (frame-threaded).
 pub struct H264Decoder {
     avcc: Vec<u8>,
@@ -242,6 +244,7 @@ pub struct H264Decoder {
     threads: usize,
 }
 
+#[cfg(feature = "software-h264")]
 impl H264Decoder {
     /// The worker threads for a decoder made now.
     fn threads_now() -> usize {
@@ -291,6 +294,7 @@ impl H264Decoder {
     }
 }
 
+#[cfg(feature = "software-h264")]
 /// An H.264 decoder error as a [`CodecError`]: a feature the decoder does not implement (High
 /// 4:2:2, field pictures...) is [`CodecError::Unsupported`], so the media pool shows the
 /// unreadable slate instead of a black picture (#626); anything else is a decode error.
@@ -301,6 +305,7 @@ fn h264_error(e: craft_video::h264::decode::Error) -> CodecError {
     }
 }
 
+#[cfg(feature = "software-h264")]
 impl VideoDecoder for H264Decoder {
     fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
         let pics = self.dec.decode(sample, pts).map_err(h264_error)?;
@@ -345,17 +350,20 @@ impl VideoDecoder for H264Decoder {
     }
 }
 
+#[cfg(feature = "software-h264")]
 /// The H.264 decoder's output planes come from the frames the caches evicted
 /// (`filmcraft_frame::pool`) instead of the allocator.
 fn recycle_h264_planes() {
     craft_video::h264::decode::set_plane_allocator(filmcraft_frame::pool::take_u8);
 }
 
+#[cfg(feature = "software-h264")]
 /// Worker threads each H.264 decoder uses (frame threading; 1 on wasm).
 pub fn h264_threads() -> usize {
     craft_video::h264::decode::default_threads()
 }
 
+#[cfg(feature = "software-h264")]
 pub fn h264_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     match &e.codec {
         CodecConfig::Avc(a) => Some(H264Decoder::new(a.to_bytes()).map(|d| Box::new(d) as Box<dyn VideoDecoder>)),
@@ -363,6 +371,7 @@ pub fn h264_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     }
 }
 
+#[cfg(feature = "software-hevc")]
 /// Our pure-Rust HEVC decoder (Main / Main 10 and 4:2:2, frame-threaded).
 pub struct HevcDecoder {
     hvcc: Vec<u8>,
@@ -371,6 +380,7 @@ pub struct HevcDecoder {
     highest_tid: Option<u8>,
 }
 
+#[cfg(feature = "software-hevc")]
 impl HevcDecoder {
     pub fn new(hvcc: Vec<u8>) -> Result<Self> {
         let dec = craft_video::hevc::decode::Decoder::from_hvcc(&hvcc).map_err(hevc_error)?;
@@ -417,6 +427,7 @@ impl HevcDecoder {
     }
 }
 
+#[cfg(feature = "software-hevc")]
 /// An HEVC decoder error as a [`CodecError`] (see [`h264_error`]).
 fn hevc_error(e: craft_video::hevc::decode::Error) -> CodecError {
     match e {
@@ -425,6 +436,7 @@ fn hevc_error(e: craft_video::hevc::decode::Error) -> CodecError {
     }
 }
 
+#[cfg(feature = "software-hevc")]
 impl VideoDecoder for HevcDecoder {
     fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
         let pics = self.dec.decode(sample, pts).map_err(hevc_error)?;
@@ -457,6 +469,7 @@ impl VideoDecoder for HevcDecoder {
     }
 }
 
+#[cfg(feature = "software-hevc")]
 pub fn hevc_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     match &e.codec {
         CodecConfig::Hevc(c) => Some(HevcDecoder::new(c.to_bytes()).map(|d| Box::new(d) as Box<dyn VideoDecoder>)),
@@ -464,6 +477,29 @@ pub fn hevc_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     }
 }
 
+/// Worker threads each H.264 decoder uses: 1 when FilmCraft's own H.264 decoder is not built.
+#[cfg(not(feature = "software-h264"))]
+pub fn h264_threads() -> usize {
+    1
+}
+
+/// A decoder for Annex B H.264 samples (MPEG-TS, AVI, MXF): FilmCraft's own, or `Unsupported` when
+/// it is not built.
+pub fn h264_annexb() -> Result<Box<dyn VideoDecoder>> {
+    #[cfg(feature = "software-h264")]
+    return Ok(Box::new(H264Decoder::annexb()));
+    #[cfg(not(feature = "software-h264"))]
+    Err(CodecError::Unsupported("H.264 in this container needs a software decoder, which this build does not have".into()))
+}
+
+/// [`h264_annexb`] for HEVC.
+pub fn hevc_annexb() -> Result<Box<dyn VideoDecoder>> {
+    #[cfg(feature = "software-hevc")]
+    return Ok(Box::new(HevcDecoder::annexb()));
+    #[cfg(not(feature = "software-hevc"))]
+    Err(CodecError::Unsupported("HEVC in this container needs a software decoder, which this build does not have".into()))
+}
+
 /// Our pure-Rust VP9 decoder (profiles 0-3, 8/10/12-bit; tile columns and loop filter decode in
 /// parallel).
 pub struct Vp9Decoder {
@@ -1100,7 +1136,7 @@ mod disposable_tests {
     }
 }
 
-#[cfg(test)]
+#[cfg(all(test, feature = "software-hevc"))]
 mod hevc_convert_tests {
     use super::HevcDecoder;
     use craft_video::hevc::decode::{ChromaFormat, ColorInfo, Picture, Plane};
```
<!-- end patch 3 -->

## 4. filmcraft-export: software-h264 and software-aac

Features `software-h264` and `software-aac` (on by default) put FilmCraft's H.264 encoder (including two-pass) and its AAC encoder behind switches. With `software-h264` off, `HardwareEncoding` defaults to `Auto`, the two-pass statistics type is a placeholder, and an H.264 export the system encoder declines (CRF, two-pass, HDR, odd sizes, non-square pixels, High 10) fails with a sentence that names the reason and the encoder. Nothing falls back to software. With `software-aac` off, an AAC export uses the encoder a host registered with `register_audio_encoder`, and says so when there is none.

<!-- patch 4 -->
Changed: 8 files, +84 -13 lines.

```diff
diff --git a/filmcraft/crates/export/Cargo.toml b/filmcraft/crates/export/Cargo.toml
index f1efe699..07b66bc8 100644
--- a/filmcraft/crates/export/Cargo.toml
+++ b/filmcraft/crates/export/Cargo.toml
@@ -9,6 +9,14 @@ rust-version.workspace = true
 [lints]
 workspace = true
 
+[features]
+# FilmCraft's own H.264 and AAC encoders. On by default, so the crate builds as it always did; a host
+# that encodes through the operating system turns them off. Off, hardware encoding is the default
+# and a setting the system encoder declines is an error.
+default = ["software-h264", "software-aac"]
+software-h264 = ["craft-video/h264-encode"]
+software-aac = ["craft-audio/aac-encode"]
+
 [dependencies]
 craft-audio = { workspace = true }
 craft-jpeg = { git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
diff --git a/filmcraft/crates/export/src/aac_out.rs b/filmcraft/crates/export/src/aac_out.rs
index 5407a0bf..7b019160 100644
--- a/filmcraft/crates/export/src/aac_out.rs
+++ b/filmcraft/crates/export/src/aac_out.rs
@@ -89,7 +89,7 @@ pub(crate) fn export(
         .unwrap_or_else(|e| e.into_inner())
         .iter()
         .find_map(|f| f(Format::Aac, a.sr, a.channels as u32, settings))
-        .ok_or_else(|| ExportError::Unsupported("AAC encoder not available".into()))??;
+        .ok_or_else(|| ExportError::Unsupported("AAC export needs an AAC encoder, and this system has none".into()))??;
     let entry = enc.sample_entry();
     let frames = a.remaining();
     // one second per chunk: memory stays flat however long the range is
diff --git a/filmcraft/crates/export/src/encoders.rs b/filmcraft/crates/export/src/encoders.rs
index 48a13081..cfce4a25 100644
--- a/filmcraft/crates/export/src/encoders.rs
+++ b/filmcraft/crates/export/src/encoders.rs
@@ -1,10 +1,16 @@
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use super::convert::{
     Matrix, Planes444, covers, rgba_to_yuv420_8, rgba_to_yuv420_10, rgba_to_yuv422_10, rgbf_to_yuv420_8, rgbf_to_yuv420_10, rgbf_to_yuv422_10, to_yuv444_10,
 };
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use super::format::{ColorSignal, DEFAULT_CRF, ExportSettings, Format, H264Pass};
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use super::registry::{AudioEncoder, EncodedPacket, EncoderFrame, PrepareAhead, VideoEncoder};
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use super::stats::{Stage, timed};
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use super::{BitrateMode, ExportError, FrameRate, H264Profile, Result, SampleEntry, SampleFormat};
+#[cfg_attr(not(feature = "software-h264"), allow(unused_imports))]
 use std::sync::{Arc, Mutex, PoisonError};
 
 #[path = "mjpeg.rs"]
@@ -37,6 +43,7 @@ pub(crate) fn mjpeg_factory(format: Format, w: u32, h: u32, rate: FrameRate, s:
     (format == Format::Mjpeg).then(|| Ok(Box::new(MjpegEncoder { w: w as u16, h: h as u16, quality: s.quality.clamp(1, 100), rate }) as Box<dyn VideoEncoder>))
 }
 
+#[cfg(feature = "software-aac")]
 /// AAC-LC (our encoder), 320 kbps stereo by default.
 struct AacEncoder {
     enc: craft_audio::aac::Encoder,
@@ -44,6 +51,7 @@ struct AacEncoder {
     channels: u32,
 }
 
+#[cfg(feature = "software-aac")]
 impl AudioEncoder for AacEncoder {
     fn sample_entry(&self) -> SampleEntry {
         SampleEntry::aac(self.enc.audio_specific_config(), self.channels, self.rate)
@@ -115,6 +123,7 @@ impl AudioEncoder for FlacAudio {
     }
 }
 
+#[cfg(feature = "software-aac")]
 pub(crate) fn aac_factory(_format: Format, sample_rate: u32, channels: u32, s: &ExportSettings) -> Option<Result<Box<dyn AudioEncoder>>> {
     // AAC caps a frame at 6144 bits per channel (ISO/IEC 14496-3 §4.5.3.2): 6 bits per sample, so
     // 264.6 kbps for stereo at 22.05 kHz; a higher setting is capped instead of refused
@@ -355,6 +364,7 @@ pub(crate) fn apv_factory(format: Format, w: u32, h: u32, rate: FrameRate, s: &E
     })
 }
 
+#[cfg(feature = "software-h264")]
 /// H.264 (shared encoder): sRGB/709 RGBA8 → limited-range BT.709 4:2:0, 8-bit, or 10-bit for High 10
 /// (HDR frames from their float pixels), length-prefixed samples with the `avcC` in the sample entry.
 struct H264Encoder {
@@ -375,8 +385,10 @@ struct H264Encoder {
     ready: Arc<Mutex<std::collections::HashMap<u64, Yuv420>>>,
 }
 
+#[cfg(feature = "software-h264")]
 type Yuv420 = (Vec<u8>, Vec<u8>, Vec<u8>);
 
+#[cfg(feature = "software-h264")]
 /// The encoder input of `f`: 8-bit limited-range 4:2:0 in the export's colour signal.
 fn h264_input(f: &EncoderFrame, signal: ColorSignal, y: &mut Vec<u8>, u: &mut Vec<u8>, v: &mut Vec<u8>) {
     match f.hdr {
@@ -388,6 +400,7 @@ fn h264_input(f: &EncoderFrame, signal: ColorSignal, y: &mut Vec<u8>, u: &mut Ve
     }
 }
 
+#[cfg(feature = "software-h264")]
 /// The High 10 encoder input of `f`: 10-bit limited-range 4:2:0 in the export's colour signal
 /// (HDR frames from their float pixels).
 fn h264_input10(f: &EncoderFrame, signal: ColorSignal, y: &mut Vec<u16>, u: &mut Vec<u16>, v: &mut Vec<u16>) -> Result<()> {
@@ -401,6 +414,7 @@ fn h264_input10(f: &EncoderFrame, signal: ColorSignal, y: &mut Vec<u16>, u: &mut
     }
 }
 
+#[cfg(feature = "software-h264")]
 impl H264Encoder {
     fn deep(&self) -> bool {
         self.enc.config().bit_depth > 8
@@ -422,6 +436,7 @@ impl H264Encoder {
     }
 }
 
+#[cfg(feature = "software-h264")]
 impl VideoEncoder for H264Encoder {
     fn sample_entry(&self) -> SampleEntry {
         let cfg = filmcraft_isobmff::AvcConfig::parse(&self.enc.avcc()).unwrap_or_else(|_| {
@@ -487,6 +502,7 @@ impl VideoEncoder for H264Encoder {
     }
 }
 
+#[cfg(feature = "software-h264")]
 /// Slices per H.264 picture: one per four macroblock rows. The encoder's default follows the core
 /// count, which would make the stream (and every decoded picture) depend on the machine; this is
 /// what it picks on a machine with enough cores.
@@ -494,6 +510,7 @@ pub(crate) fn h264_slices(height: u32) -> usize {
     (height.div_ceil(16) as usize).div_ceil(4).max(1)
 }
 
+#[cfg(feature = "software-h264")]
 pub(crate) fn h264_factory(format: Format, w: u32, h: u32, rate: FrameRate, s: &ExportSettings) -> Option<Result<Box<dyn VideoEncoder>>> {
     if format != Format::H264 {
         return None;
diff --git a/filmcraft/crates/export/src/format.rs b/filmcraft/crates/export/src/format.rs
index 855bbc4d..3d912bba 100644
--- a/filmcraft/crates/export/src/format.rs
+++ b/filmcraft/crates/export/src/format.rs
@@ -254,9 +254,19 @@ pub enum H264Pass {
     #[default]
     Single,
     First,
-    Second(craft_video::h264::PassStats),
+    Second(PassStats),
 }
 
+/// First-pass statistics of a two-pass H.264 encode.
+#[cfg(feature = "software-h264")]
+pub use craft_video::h264::PassStats;
+
+/// Stands in for the statistics of FilmCraft's own two-pass encoder, which this build leaves out:
+/// no encoder produces any.
+#[cfg(not(feature = "software-h264"))]
+#[derive(Clone, Debug, Default, PartialEq)]
+pub struct PassStats;
+
 /// Every Export-mode setting. Serialized in camelCase; every field is optional on input.
 #[derive(Clone, Debug, Serialize, Deserialize)]
 #[serde(default, rename_all = "camelCase")]
diff --git a/filmcraft/crates/export/src/job.rs b/filmcraft/crates/export/src/job.rs
index 9cd2382d..b018a07f 100644
--- a/filmcraft/crates/export/src/job.rs
+++ b/filmcraft/crates/export/src/job.rs
@@ -261,7 +261,18 @@ fn pick_encoder(
             None => {}
         }
     }
-    Err(first_failure.unwrap_or_else(|| ExportError::Unsupported(format!("{} encoder not available yet", format.label()))))
+    if let Some(e) = first_failure {
+        return Err(e);
+    }
+    let declined = take_hw_encode_decline();
+    Err(ExportError::Unsupported(match (declined, format) {
+        (Some(why), _) => format!("{} export is not possible with these settings: the system video encoder declined them ({why}), and this build has no software encoder", format.label()),
+        (None, Format::H264) if !cfg!(feature = "software-h264") && settings.hardware_encoding != HardwareEncoding::Auto => {
+            "H.264 export needs the system video encoder: turn Hardware encoding on".into()
+        }
+        (None, Format::H264) if !cfg!(feature = "software-h264") => "H.264 export needs the system video encoder, which is not available here".into(),
+        _ => format!("{} encoder not available yet", format.label()),
+    }))
 }
 
 impl Exporter {
@@ -314,7 +325,7 @@ impl Exporter {
             (Some(a), AudioCodec::Aac) => {
                 let found =
                     audio_factories().read().unwrap_or_else(|e| e.into_inner()).iter().find_map(|f| f(settings.format, a.sr, a.channels as u32, &settings));
-                Some(found.ok_or_else(|| ExportError::Unsupported("AAC encoder not available".into()))??)
+                Some(found.ok_or_else(|| ExportError::Unsupported("AAC export needs an AAC encoder, and this system has none".into()))??)
             }
             (Some(a), AudioCodec::Flac) => Some(Box::new(crate::FlacAudio::new(a.sr, a.channels as u32, &settings)?)),
             _ => None,
diff --git a/filmcraft/crates/export/src/lib.rs b/filmcraft/crates/export/src/lib.rs
index 166ea596..9a6a133b 100644
--- a/filmcraft/crates/export/src/lib.rs
+++ b/filmcraft/crates/export/src/lib.rs
@@ -58,10 +58,12 @@ pub use convert::{
     Matrix, Planes444, rgba_to_yuv420_8, rgba_to_yuv420_10, rgba_to_yuv422_10, rgbf_to_yuv420_8, rgbf_to_yuv420_10, rgbf_to_yuv422_10, to_yuv444_10,
 };
 pub(crate) use encoders::FlacAudio;
-#[cfg(test)]
-use encoders::{aac_factory, h264_factory};
+#[cfg(all(test, feature = "software-aac"))]
+use encoders::aac_factory;
+#[cfg(all(test, feature = "software-h264"))]
+use encoders::h264_factory;
 pub use encoders::{apv_profile, dnx_profile, prores_profile};
-pub use format::{ColorSignal, DEFAULT_CRF, ExportSettings, Format, H264Pass};
+pub use format::{ColorSignal, DEFAULT_CRF, ExportSettings, Format, H264Pass, PassStats};
 use output::Out;
 pub use output::{OutputSink, path_is_file};
 #[cfg(test)]
diff --git a/filmcraft/crates/export/src/registry.rs b/filmcraft/crates/export/src/registry.rs
index 2e829915..8ecfb435 100644
--- a/filmcraft/crates/export/src/registry.rs
+++ b/filmcraft/crates/export/src/registry.rs
@@ -1,6 +1,10 @@
 #[cfg(test)]
 use super::Ordering;
-use super::encoders::{aac_factory, apv_factory, dnx_factory, h264_factory, mjpeg_factory, prores_factory};
+#[cfg(feature = "software-aac")]
+use super::encoders::aac_factory;
+#[cfg(feature = "software-h264")]
+use super::encoders::h264_factory;
+use super::encoders::{apv_factory, dnx_factory, mjpeg_factory, prores_factory};
 use super::format::{ExportSettings, Format};
 #[cfg(test)]
 use super::stats::{GPU_FALLBACKS, GPU_FRAMES};
@@ -41,7 +45,7 @@ pub trait VideoEncoder: Send {
         None
     }
     /// First-pass statistics of a two-pass encode (H.264).
-    fn pass_stats(&self) -> Option<craft_video::h264::PassStats> {
+    fn pass_stats(&self) -> Option<crate::PassStats> {
         None
     }
     /// Work on a rendered picture that needs nothing of the encoder's state (H.264: the colour
@@ -86,12 +90,24 @@ pub type AudioEncoderFactory = fn(format: Format, sample_rate: u32, channels: u3
 
 pub(crate) fn video_factories() -> &'static RwLock<Vec<EncoderFactory>> {
     static F: OnceLock<RwLock<Vec<EncoderFactory>>> = OnceLock::new();
-    F.get_or_init(|| RwLock::new(vec![h264_factory, prores_factory, dnx_factory, apv_factory, mjpeg_factory]))
+    F.get_or_init(|| {
+        let mut f: Vec<EncoderFactory> = Vec::new();
+        #[cfg(feature = "software-h264")]
+        f.push(h264_factory);
+        f.extend([prores_factory as EncoderFactory, dnx_factory, apv_factory, mjpeg_factory]);
+        RwLock::new(f)
+    })
 }
 
 pub(crate) fn audio_factories() -> &'static RwLock<Vec<AudioEncoderFactory>> {
     static F: OnceLock<RwLock<Vec<AudioEncoderFactory>>> = OnceLock::new();
-    F.get_or_init(|| RwLock::new(vec![aac_factory]))
+    F.get_or_init(|| {
+        #[cfg_attr(not(feature = "software-aac"), allow(unused_mut))]
+        let mut f: Vec<AudioEncoderFactory> = Vec::new();
+        #[cfg(feature = "software-aac")]
+        f.push(aac_factory);
+        RwLock::new(f)
+    })
 }
 
 /// Register a video encoder factory (tried before the built-in ones and those registered earlier).
diff --git a/filmcraft/crates/export/src/settings.rs b/filmcraft/crates/export/src/settings.rs
index e44669f8..dc8c33e1 100644
--- a/filmcraft/crates/export/src/settings.rs
+++ b/filmcraft/crates/export/src/settings.rs
@@ -75,16 +75,23 @@ impl H264Profile {
 /// (VideoToolbox on macOS, NVENC on NVIDIA GPUs on Windows) instead of FilmCraft's own encoder. Off
 /// by default: hardware encoders make different streams, and exports are otherwise byte-identical
 /// from run to run and machine to machine.
-#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
+#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
 #[serde(rename_all = "camelCase")]
 pub enum HardwareEncoding {
-    #[default]
     Off,
     /// Use the hardware encoder when the system has one and it takes the settings; otherwise the
     /// software encoder.
     Auto,
 }
 
+/// Off, unless this build has no software H.264 encoder: then hardware encoding is the only way to
+/// get H.264, so it is on.
+impl Default for HardwareEncoding {
+    fn default() -> Self {
+        if cfg!(feature = "software-h264") { Self::Off } else { Self::Auto }
+    }
+}
+
 /// Whether the picture of an export may be composited on the GPU (`filmcraft-gpu`'s off-screen
 /// compositor) instead of the CPU reference renderer. Auto = use the GPU when the app registered
 /// a GPU frame renderer and the machine has an adapter; the CPU result is the fallback either
```
<!-- end patch 4 -->

## 5. filmcraft-platform: vt-require-hardware

A feature `vt-require-hardware` (on by default) keeps the VideoToolbox decoder asking for a hardware decoder and failing the stream when there is none. Off, it only enables one, so VideoToolbox may use its own software decoder for what the hardware does not take (for example 4:2:2 on a Mac without that hardware). That decoder is part of the operating system.

<!-- patch 5 -->
Changed: 2 files, +13 -2 lines.

```diff
diff --git a/filmcraft/crates/platform/Cargo.toml b/filmcraft/crates/platform/Cargo.toml
index 77b0959d..171b815a 100644
--- a/filmcraft/crates/platform/Cargo.toml
+++ b/filmcraft/crates/platform/Cargo.toml
@@ -22,6 +22,12 @@ needless_range_loop = "allow"
 type_complexity = "allow"
 undocumented_unsafe_blocks = "deny"
 
+[features]
+# Ask VideoToolbox for a hardware decoder and fail the stream when it has none, so that FilmCraft's
+# own decoder takes over. Off, VideoToolbox may use its own software decoder instead.
+default = ["vt-require-hardware"]
+vt-require-hardware = []
+
 [dependencies]
 filmcraft-bitstream = { workspace = true }
 craft-video = { workspace = true }
diff --git a/filmcraft/crates/platform/src/videotoolbox.rs b/filmcraft/crates/platform/src/videotoolbox.rs
index b1c04740..bfcdda70 100644
--- a/filmcraft/crates/platform/src/videotoolbox.rs
+++ b/filmcraft/crates/platform/src/videotoolbox.rs
@@ -35,8 +35,11 @@ use objc2_core_video::{
 };
 use objc2_video_toolbox::{
     VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord, VTDecompressionSession,
-    kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder,
 };
+#[cfg(feature = "vt-require-hardware")]
+use objc2_video_toolbox::kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder as HARDWARE_DECODER_KEY;
+#[cfg(not(feature = "vt-require-hardware"))]
+use objc2_video_toolbox::kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder as HARDWARE_DECODER_KEY;
 
 /// `CVPixelBuffer` formats we ask VideoToolbox for: biplanar Y + interleaved CbCr, 8-bit or
 /// 10-bit in the high bits of 16-bit words.
@@ -289,7 +292,9 @@ impl Session {
     fn new(info: &NalStreamInfo, layout: Layout) -> std::result::Result<Session, String> {
         let format = format_description(info)?;
         // SAFETY: reading an immutable framework constant.
-        let key: &CFString = unsafe { kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder };
+        // Require hardware (a stream the hardware cannot take then fails and FilmCraft's own decoder
+        // runs), or only enable it, so that VideoToolbox's own software decoder can take the rest.
+        let key: &CFString = unsafe { HARDWARE_DECODER_KEY };
         let spec = CFDictionary::<CFString, CFType>::from_slices(&[key], &[CFBoolean::new(true).as_ref()]);
         let pf = CFNumber::new_i32(layout.pixel_format as i32);
         // SAFETY: reading an immutable framework constant.
```
<!-- end patch 5 -->

## 6. Margin's defaults

Turns the software codecs off: the `craft-audio` and `craft-video` feature lists in `vendor/filmcraft/Cargo.toml` drop `aac-decode`, `aac-encode`, `rayon`, `h264-decode`, `h264-encode` and `hevc-decode` for the `-header`, `-parse` and `-base` forms; `filmcraft-codecs`, `filmcraft-export` and `filmcraft-platform` get empty default features (a git crate such as `filmcraft-engine` depends on them with default features, so a host cannot switch them off from outside); and `craft-audio`'s `decode-native` no longer includes `aac-decode`, because `craft-aaf` asks for `decode-native`. Not upstreamable: it is the choice this patch set exists to make.

<!-- patch 6 -->
Changed: 5 files, +10 -8 lines.

```diff
diff --git a/craft-libs/crates/audio/Cargo.toml b/craft-libs/crates/audio/Cargo.toml
index aee0cc1d..fb01bb74 100644
--- a/craft-libs/crates/audio/Cargo.toml
+++ b/craft-libs/crates/audio/Cargo.toml
@@ -20,9 +20,11 @@ workspace = true
 # µ-law and free-format MP3 through symphonia.
 decode = ["decode-native", "symphonia"]
 # `decode` without symphonia: only the formats with a native decoder (others are Unsupported).
-decode-native = ["decode-native-base", "aac-decode"]
-# `decode-native` without the AAC decoder: the container readers and the other native decoders, and
-# the AAC header parsers (`aac-header`), so MP4, ADTS and LATM files still probe.
+# Margin: no `aac-decode` here, because craft-aaf asks for this feature and FilmCraft's build must not
+# get the software AAC decoder through it. Upstream's list is `["decode-native-base", "aac-decode"]`.
+decode-native = ["decode-native-base"]
+# The container readers and the native decoders other than AAC, and the AAC header parsers
+# (`aac-header`), so MP4, ADTS and LATM files still probe.
 decode-native-base = ["aac-header", "alac-decode", "opus-decode", "ac3-decode", "mpa-decode", "mp3-decode", "craft-media/isobmff", "craft-media/matroska", "craft-media/ogg", "dep:log", "dep:craft-xml"]
 # The symphonia fallback for the formats with no native decoder yet.
 symphonia = ["symphonia-base", "decode-native", "symphonia/aac"]
diff --git a/filmcraft/Cargo.toml b/filmcraft/Cargo.toml
index c39a1004..ed52c0e0 100644
--- a/filmcraft/Cargo.toml
+++ b/filmcraft/Cargo.toml
@@ -84,9 +84,9 @@ craft-docpath = { version = "0.1.0", git = "https://github.com/storytold/craft-l
 # are on one commit, so the types they share (CodecParams, ByteSource) are the same.
 craft-media = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", default-features = false }
 craft-media-source = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
-craft-audio = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", default-features = false, features = ["aac-decode", "aac-encode", "rayon", "ac3-decode", "mpa-decode", "mp3-decode", "decode-native", "symphonia", "opus-decode", "flac-encode", "mp3-encode"] }
+craft-audio = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", default-features = false, features = ["aac-header", "ac3-decode", "mpa-decode", "mp3-decode", "decode-native-base", "symphonia-base", "opus-decode", "flac-encode", "mp3-encode"] }
 # The video codecs (including H.264 encode, APV encode, ProRes, DNxHD / DNxHR and decoders), on the same commit as craft-media.
-craft-video = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", features = ["h264-decode", "h264-encode", "hevc-decode", "vp9-decode", "av1-decode", "vp8-decode", "mpeg2", "apv", "prores", "dnx", "threads"] }
+craft-video = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", features = ["h264-parse", "hevc-parse", "vp9-decode", "av1-decode", "vp8-decode", "mpeg2", "apv", "prores", "dnx", "threads"] }
 # Exact time, EDL / ALE and the interchange report; serde for the project file's time fields.
 craft-timeline = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
 craft-time = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
diff --git a/filmcraft/crates/codecs/Cargo.toml b/filmcraft/crates/codecs/Cargo.toml
index d2c320f4..99870585 100644
--- a/filmcraft/crates/codecs/Cargo.toml
+++ b/filmcraft/crates/codecs/Cargo.toml
@@ -12,7 +12,7 @@ workspace = true
 [features]
 # FilmCraft's own software decoders. All on by default, so the crate builds as it always did; a host
 # that decodes H.264, HEVC and AAC through the operating system turns them off.
-default = ["software-h264", "software-hevc", "software-aac"]
+default = []
 software-h264 = ["craft-video/h264-decode"]
 software-hevc = ["craft-video/hevc-decode"]
 software-aac = ["craft-audio/aac-decode", "symphonia/aac"]
diff --git a/filmcraft/crates/export/Cargo.toml b/filmcraft/crates/export/Cargo.toml
index 07b66bc8..016b73d6 100644
--- a/filmcraft/crates/export/Cargo.toml
+++ b/filmcraft/crates/export/Cargo.toml
@@ -13,7 +13,7 @@ workspace = true
 # FilmCraft's own H.264 and AAC encoders. On by default, so the crate builds as it always did; a host
 # that encodes through the operating system turns them off. Off, hardware encoding is the default
 # and a setting the system encoder declines is an error.
-default = ["software-h264", "software-aac"]
+default = []
 software-h264 = ["craft-video/h264-encode"]
 software-aac = ["craft-audio/aac-encode"]
 
diff --git a/filmcraft/crates/platform/Cargo.toml b/filmcraft/crates/platform/Cargo.toml
index 171b815a..727aa4ad 100644
--- a/filmcraft/crates/platform/Cargo.toml
+++ b/filmcraft/crates/platform/Cargo.toml
@@ -25,7 +25,7 @@ undocumented_unsafe_blocks = "deny"
 [features]
 # Ask VideoToolbox for a hardware decoder and fail the stream when it has none, so that FilmCraft's
 # own decoder takes over. Off, VideoToolbox may use its own software decoder instead.
-default = ["vt-require-hardware"]
+default = []
 vt-require-hardware = []
 
 [dependencies]
```
<!-- end patch 6 -->

## 7. filmcraft-ui-egui: embedded mode

A field `FilmcraftApp::embedded`, off by default. A host that owns the file and the window turns it on. The app then draws no header, menu bar or Home screen, shows no About, Recovery or update dialog, keeps the panels that browse the disk or hold other things (Project, Media Browser, Libraries, Project Notes, Events, Script, Text to Speech and Progress) out of the layout, and refuses commands and control methods that open, save, close or switch projects, show the host's settings, help or updates, or close, resize or capture the window. With the header hidden, the Export screen gets a strip with "Back to editing", and the status bar gets an "Export…" button.

The command gate is `embedded::blocked`, called from `menus::invoke_command`, which every menu item, key binding, panel button and control request ends in. It is two lists, `BLOCKED` and `ALLOWED`, and a command in neither is refused. The host's registry test walks `command_specs()` and `external_commands()` and fails on a command in neither list, so a command a later FilmCraft release adds is decided on purpose. `embedded::blocked_call` also refuses any call that names a file (`path`, `paths`, `file`, `files`, `folder`, `directory`), for agents and scripts. The patch changes nothing when `embedded` is off.

<!-- patch 7 -->
Changed: 3 files, +23 -1 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/app.rs b/filmcraft/crates/ui-egui/src/app.rs
index da3a68df..bee8be3c 100644
--- a/filmcraft/crates/ui-egui/src/app.rs
+++ b/filmcraft/crates/ui-egui/src/app.rs
@@ -31,6 +31,7 @@ impl FilmcraftApp {
         Self {
             session,
             embedded: false,
+            embedded_jobs_seen: 0,
             ui: UiState { language, ..UiState::default() },
             tokens: Tokens::for_kind(ThemeKind::Dark),
             frames,
diff --git a/filmcraft/crates/ui-egui/src/embedded.rs b/filmcraft/crates/ui-egui/src/embedded.rs
index 3fda8427..fdd3625d 100644
--- a/filmcraft/crates/ui-egui/src/embedded.rs
+++ b/filmcraft/crates/ui-egui/src/embedded.rs
@@ -211,7 +211,7 @@ const EXPORT_BAR: f32 = 30.0;
 impl FilmcraftApp {
     /// Runs before each pass of an embedded app: no header, menu bar or Home screen, no About,
     /// Recovery or update dialog, and none of the hidden panels in the layout.
-    pub(crate) fn embedded_prepare(&mut self) {
+    pub fn embedded_prepare(&mut self) {
         self.ui.show_header = false;
         self.ui.show_menu_bar = false;
         if matches!(self.dialog, Some(crate::Dialog::About | crate::Dialog::Recovery)) {
@@ -222,6 +222,7 @@ impl FilmcraftApp {
         }
         #[cfg(not(target_arch = "wasm32"))]
         self.disable_updates();
+        self.report_failed_jobs();
         for panel in PanelKind::ALL {
             if hidden_panel(panel) && self.ui.dock.contains(&panel) {
                 let _ = self.apply_dock(craft_behavior::dock::Action::close(panel));
@@ -230,6 +231,24 @@ impl FilmcraftApp {
     }
 }
 
+impl FilmcraftApp {
+    /// Puts the reason an export or render job failed in the status line. The Progress panel that
+    /// shows it in the full app is hidden here, so without this a refused or failed export would
+    /// end silently. A cancelled job is the person's own doing and says nothing.
+    fn report_failed_jobs(&mut self) {
+        while let Some(job) = self.session.jobs.get(self.embedded_jobs_seen) {
+            let result = job.result.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
+            let Some(result) = result else { break };
+            if let Err(why) = result
+                && why != "cancelled"
+            {
+                self.ui.status = format!("{} failed: {why}", job.label);
+            }
+            self.embedded_jobs_seen += 1;
+        }
+    }
+}
+
 /// A small button in a bar: its rect, and whether it was clicked.
 fn bar_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, id: &str, label: &str) -> bool {
     let t = app.tokens;
diff --git a/filmcraft/crates/ui-egui/src/lib.rs b/filmcraft/crates/ui-egui/src/lib.rs
index d28a77e0..af0b48b4 100644
--- a/filmcraft/crates/ui-egui/src/lib.rs
+++ b/filmcraft/crates/ui-egui/src/lib.rs
@@ -214,6 +214,8 @@ pub struct FilmcraftApp {
     pub session: Session,
     /// Margin's patch: the app is one project in a host's tab. See [`embedded`].
     pub embedded: bool,
+    /// How many of `session.jobs` embedded mode has looked at for a failure to report.
+    pub(crate) embedded_jobs_seen: usize,
     pub ui: UiState,
     pub tokens: Tokens,
     pub frames: Arc<FrameServer>,
```
<!-- end patch 7 -->

## 8. filmcraft-export: a cancelled export removes its file

`export()` wrote the target as it went, so Cancel left a half-written MP4 where the person had chosen to save, outside Margin's own files. Now `export()` removes the target when the export ends cancelled and this export wrote it: the file did not exist before, or its modification time changed. A file the export never touched stays, and a failed export keeps what it wrote. Image sequences write numbered stills and are left alone. The MP4 writer moves its index to the front in place, so there is no temporary file. Upstreamable as it is.

<!-- patch 8 -->
Changed: 1 files, +17 -1 lines.

```diff
diff --git a/filmcraft/crates/export/src/run.rs b/filmcraft/crates/export/src/run.rs
index 1387987d..0a36fcdc 100644
--- a/filmcraft/crates/export/src/run.rs
+++ b/filmcraft/crates/export/src/run.rs
@@ -112,10 +112,26 @@ fn background_pool(threads: usize) -> Option<rayon::ThreadPool> {
 /// Run an export (blocking; call from a worker thread). With `settings.max_threads` set it runs on
 /// a pool of that many threads, so its rendering and software encoding use at most that many cores.
 pub fn export(project: &Arc<Project>, seq: ItemId, settings: &ExportSettings, sources: &dyn SourceProvider, progress: &Progress) -> Result<Report> {
-    match capped_pool(settings.max_threads) {
+    // Margin's patch: a cancelled export leaves no file. The target is removed when this export
+    // wrote it: it did not exist before, or its modification time changed.
+    let before = target_stamp(settings);
+    let result = match capped_pool(settings.max_threads) {
         Some(pool) => pool.install(|| export_here(project, seq, settings, sources, progress)),
         None => export_here(project, seq, settings, sources, progress),
+    };
+    if matches!(result, Err(ExportError::Cancelled)) && settings.sink.is_none() && target_stamp(settings) != before {
+        let _ = std::fs::remove_file(&settings.path);
+    }
+    result
+}
+
+/// The modification time of the single file an export writes (`None`: it does not exist, or the
+/// export writes something else, such as an image sequence).
+fn target_stamp(settings: &ExportSettings) -> Option<std::time::SystemTime> {
+    if settings.is_image_sequence() {
+        return None;
     }
+    std::fs::metadata(&settings.path).and_then(|m| m.modified()).ok()
 }
 
 /// [`export`] on the threads it is called from.
```
<!-- end patch 8 -->

## 9. filmcraft-export: an export never writes over a file the project reads

The Export screen starts with the clip's own folder and name, so choosing Export there wrote the new MP4 over the source video, which truncated it and left the project with offline media. `export()` now returns `unsupported: the export would write over <file>, a file this project uses; choose another name or folder` before it opens the target, when the target is a media file of the project. The two paths are compared as files (`canonicalize`), so a symbolic link or `..` does not get past it. Image sequences write numbered stills and exports to a sink write no file, so neither is compared. Upstreamable as it is.

<!-- patch 9 -->
Changed: 1 files, +25 -0 lines.

```diff
diff --git a/filmcraft/crates/export/src/run.rs b/filmcraft/crates/export/src/run.rs
index 0a36fcdc..22a68e85 100644
--- a/filmcraft/crates/export/src/run.rs
+++ b/filmcraft/crates/export/src/run.rs
@@ -112,6 +112,14 @@ fn background_pool(threads: usize) -> Option<rayon::ThreadPool> {
 /// Run an export (blocking; call from a worker thread). With `settings.max_threads` set it runs on
 /// a pool of that many threads, so its rendering and software encoding use at most that many cores.
 pub fn export(project: &Arc<Project>, seq: ItemId, settings: &ExportSettings, sources: &dyn SourceProvider, progress: &Progress) -> Result<Report> {
+    // Margin's patch: an export never writes over a file the project reads.
+    if settings.sink.is_none()
+        && let Some(input) = input_that_is_the_output(project, settings)
+    {
+        return Err(ExportError::Unsupported(format!(
+            "the export would write over {input}, a file this project uses; choose another name or folder"
+        )));
+    }
     // Margin's patch: a cancelled export leaves no file. The target is removed when this export
     // wrote it: it did not exist before, or its modification time changed.
     let before = target_stamp(settings);
@@ -125,6 +133,23 @@ pub fn export(project: &Arc<Project>, seq: ItemId, settings: &ExportSettings, so
     result
 }
 
+/// The media file of `project` that is the file the export would write, if there is one. Compares
+/// the files themselves (symbolic links and `..` resolved), so another spelling of the path does
+/// not get past it. An image sequence writes numbered stills, so it has no single output to compare.
+fn input_that_is_the_output(project: &Project, settings: &ExportSettings) -> Option<String> {
+    if settings.is_image_sequence() {
+        return None;
+    }
+    let target = std::fs::canonicalize(&settings.path).ok()?;
+    project.items.values().find_map(|item| match &item.kind {
+        filmcraft_project::ItemKind::Media(clip) => match &clip.media {
+            filmcraft_project::MediaRef::File { path } if std::fs::canonicalize(path).is_ok_and(|p| p == target) => Some(path.clone()),
+            _ => None,
+        },
+        _ => None,
+    })
+}
+
 /// The modification time of the single file an export writes (`None`: it does not exist, or the
 /// export writes something else, such as an image sequence).
 fn target_stamp(settings: &ExportSettings) -> Option<std::time::SystemTime> {
```
<!-- end patch 9 -->

## 10. filmcraft-ui-egui: no demo project button in embedded mode

An empty timeline drew "Drop media here to create sequence." and an "Open Demo Project" button. The button calls `file.openDemoProject` on the session, which the command gate in `menus::invoke_command` does not see, so it would replace the one file's project with the demo. When `embedded` is set, `empty_state` now draws "This project has no sequence." and returns: a host tab takes no drops, and has no demo.

<!-- patch 10 -->
Changed: 1 files, +5 -0 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/panels/timeline.rs b/filmcraft/crates/ui-egui/src/panels/timeline.rs
index 13b90a6d..05cb0efb 100644
--- a/filmcraft/crates/ui-egui/src/panels/timeline.rs
+++ b/filmcraft/crates/ui-egui/src/panels/timeline.rs
@@ -833,6 +833,11 @@ fn mix_volume(app: &mut FilmcraftApp, ui: &mut egui::Ui, seq: &Sequence, r: Rect
 /// Shown when no sequence is open: offers the demo project and accepts project or OS-file drops to create a sequence.
 fn empty_state(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
     let t = app.tokens;
+    // Margin's patch: a host tab holds one file. It takes no drops and has no demo project.
+    if app.embedded {
+        ui.painter().text(rect.center(), Align2::CENTER_CENTER, tl!("This project has no sequence."), Tokens::ui(13.0), t.text_dim);
+        return;
+    }
     ui.painter().text(rect.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, tl!("Drop media here to create sequence."), Tokens::ui(13.0), t.text_dim);
     if app.session.project.items.values().any(|i| matches!(i.kind, filmcraft_project::ItemKind::Sequence(_))) {
         let hint = tl!("Double-click a sequence in the Project panel to open it here.");
```
<!-- end patch 10 -->

## 11. filmcraft-ui-egui: embedded mode reports a failed job in the status line

An export that fails after it started (the encoder declines a setting, the disk is full, patch 9 refuses the path) ends in the job's result, which the full app shows in the Progress panel. That panel is hidden in embedded mode, so the person saw "Exporting ..." and then nothing. `embedded_prepare` now walks the jobs it has not looked at (`embedded_jobs_seen`, a new field of `FilmcraftApp`), and for each failed one sets the status line to `<job label> failed: <reason>`. A cancelled job says nothing. `embedded_prepare` is now `pub`, so the host's tests can run it: the vendored crate's own tests do not build here because their dev-dependencies are left out.

<!-- patch 11 -->
Changed: 3 files, +23 -1 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/app.rs b/filmcraft/crates/ui-egui/src/app.rs
index da3a68df..bee8be3c 100644
--- a/filmcraft/crates/ui-egui/src/app.rs
+++ b/filmcraft/crates/ui-egui/src/app.rs
@@ -31,6 +31,7 @@ impl FilmcraftApp {
         Self {
             session,
             embedded: false,
+            embedded_jobs_seen: 0,
             ui: UiState { language, ..UiState::default() },
             tokens: Tokens::for_kind(ThemeKind::Dark),
             frames,
diff --git a/filmcraft/crates/ui-egui/src/embedded.rs b/filmcraft/crates/ui-egui/src/embedded.rs
index 3fda8427..fdd3625d 100644
--- a/filmcraft/crates/ui-egui/src/embedded.rs
+++ b/filmcraft/crates/ui-egui/src/embedded.rs
@@ -211,7 +211,7 @@ const EXPORT_BAR: f32 = 30.0;
 impl FilmcraftApp {
     /// Runs before each pass of an embedded app: no header, menu bar or Home screen, no About,
     /// Recovery or update dialog, and none of the hidden panels in the layout.
-    pub(crate) fn embedded_prepare(&mut self) {
+    pub fn embedded_prepare(&mut self) {
         self.ui.show_header = false;
         self.ui.show_menu_bar = false;
         if matches!(self.dialog, Some(crate::Dialog::About | crate::Dialog::Recovery)) {
@@ -222,6 +222,7 @@ impl FilmcraftApp {
         }
         #[cfg(not(target_arch = "wasm32"))]
         self.disable_updates();
+        self.report_failed_jobs();
         for panel in PanelKind::ALL {
             if hidden_panel(panel) && self.ui.dock.contains(&panel) {
                 let _ = self.apply_dock(craft_behavior::dock::Action::close(panel));
@@ -230,6 +231,24 @@ impl FilmcraftApp {
     }
 }
 
+impl FilmcraftApp {
+    /// Puts the reason an export or render job failed in the status line. The Progress panel that
+    /// shows it in the full app is hidden here, so without this a refused or failed export would
+    /// end silently. A cancelled job is the person's own doing and says nothing.
+    fn report_failed_jobs(&mut self) {
+        while let Some(job) = self.session.jobs.get(self.embedded_jobs_seen) {
+            let result = job.result.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
+            let Some(result) = result else { break };
+            if let Err(why) = result
+                && why != "cancelled"
+            {
+                self.ui.status = format!("{} failed: {why}", job.label);
+            }
+            self.embedded_jobs_seen += 1;
+        }
+    }
+}
+
 /// A small button in a bar: its rect, and whether it was clicked.
 fn bar_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, id: &str, label: &str) -> bool {
     let t = app.tokens;
diff --git a/filmcraft/crates/ui-egui/src/lib.rs b/filmcraft/crates/ui-egui/src/lib.rs
index d28a77e0..af0b48b4 100644
--- a/filmcraft/crates/ui-egui/src/lib.rs
+++ b/filmcraft/crates/ui-egui/src/lib.rs
@@ -214,6 +214,8 @@ pub struct FilmcraftApp {
     pub session: Session,
     /// Margin's patch: the app is one project in a host's tab. See [`embedded`].
     pub embedded: bool,
+    /// How many of `session.jobs` embedded mode has looked at for a failure to report.
+    pub(crate) embedded_jobs_seen: usize,
     pub ui: UiState,
     pub tokens: Tokens,
     pub frames: Arc<FrameServer>,
```
<!-- end patch 11 -->

## 12. craft-video: prores and dnx features

New features `prores-decode`, `prores-encode`, `dnx-decode` and `dnx-encode` split the ProRes and DNxHD/DNxHR codecs into a decoder and an encoder each. `prores-base` and `dnx-base` hold what both share: the module, the header parsers, the profile and chroma types, and `probe`, which the MP4 and MXF readers use to name a stream. The old `prores` and `dnx` features now name `prores-decode` plus `prores-encode`, and `dnx-decode` plus `dnx-encode`, so the default build is unchanged. `probe` moved from `decode.rs` into `mod.rs` so it does not depend on the decoder.

<!-- patch 12 -->
Changed: 9 files, +68 -44 lines.

```diff
diff --git a/craft-libs/crates/video/Cargo.toml b/craft-libs/crates/video/Cargo.toml
index ee4a2efb..b193c256 100644
--- a/craft-libs/crates/video/Cargo.toml
+++ b/craft-libs/crates/video/Cargo.toml
@@ -18,8 +18,12 @@ workspace = true
 # FLV codec 3 / SWF Screen Video key frames.
 screen-video = ["dep:miniz_oxide"]
 # Every codec feature turns on one codec module; none is on by default.
-# DNxHD / DNxHR (SMPTE ST 2019-1): decoder and encoder.
-dnx = ["dep:craft-media"]
+# DNxHD / DNxHR (SMPTE ST 2019-1): decoder and encoder; `dnx-decode` or `dnx-encode` for one of them.
+dnx = ["dnx-decode", "dnx-encode"]
+dnx-decode = ["dnx-base"]
+dnx-encode = ["dnx-base"]
+# The frame header parser, the types and `probe`, without the decoder or the encoder.
+dnx-base = ["dep:craft-media"]
 # APV (Advanced Professional Video, RFC 9924): decoder and encoder; `apv-decode` or `apv-encode` for one of them.
 apv = ["apv-decode", "apv-encode"]
 apv-decode = ["craft-media/bitstream"]
@@ -43,8 +47,12 @@ ffv1 = ["dep:craft-media"]
 hap = []
 # Motion JPEG: a frame-level decoder and encoder over `craft-jpeg`.
 mjpeg = ["dep:craft-jpeg"]
-# Apple ProRes (SMPTE RDD 36): decoder and encoder.
-prores = ["craft-media/bitstream"]
+# Apple ProRes (SMPTE RDD 36): decoder and encoder; `prores-decode` or `prores-encode` for one of them.
+prores = ["prores-decode", "prores-encode"]
+prores-decode = ["prores-base"]
+prores-encode = ["prores-base"]
+# The frame header parser, the types and `probe`, without the decoder or the encoder.
+prores-base = ["craft-media/bitstream"]
 # H.264 / AVC: decoder and encoder; `h264-decode` or `h264-encode` for one of them.
 h264 = ["h264-decode", "h264-encode"]
 # The H.264 parameter set, slice header and decoded picture buffer parsers (`h264::decode::{params, slice, dpb}`)
diff --git a/craft-libs/crates/video/src/dnx/decode.rs b/craft-libs/crates/video/src/dnx/decode.rs
index 16de737e..41a0cac9 100644
--- a/craft-libs/crates/video/src/dnx/decode.rs
+++ b/craft-libs/crates/video/src/dnx/decode.rs
@@ -41,11 +41,6 @@ impl Default for DecodeOptions {
     }
 }
 
-/// Parse the header of the first coding unit of a frame.
-pub fn probe(data: &[u8]) -> Result<FrameHeader> {
-    header::parse(data)
-}
-
 /// Decode one compressed frame (one or two coding units).
 pub fn decode_frame(data: &[u8]) -> Result<Frame> {
     decode_frame_with(data, &DecodeOptions::default())
diff --git a/craft-libs/crates/video/src/dnx/mod.rs b/craft-libs/crates/video/src/dnx/mod.rs
index 40c45fd5..faaee270 100644
--- a/craft-libs/crates/video/src/dnx/mod.rs
+++ b/craft-libs/crates/video/src/dnx/mod.rs
@@ -13,19 +13,33 @@
 
 #![allow(clippy::needless_range_loop, clippy::type_complexity)]
 
+// With one of the two features off, what only that side uses is unused.
+#[cfg_attr(not(all(feature = "dnx-decode", feature = "dnx-encode")), allow(dead_code))]
 mod bits;
+#[cfg_attr(not(all(feature = "dnx-decode", feature = "dnx-encode")), allow(dead_code))]
 mod dct;
+#[cfg(feature = "dnx-decode")]
 mod decode;
+#[cfg(feature = "dnx-encode")]
 mod encode;
 pub mod header;
+#[cfg_attr(not(all(feature = "dnx-decode", feature = "dnx-encode")), allow(dead_code))]
 mod spec_tables;
+#[cfg_attr(not(all(feature = "dnx-decode", feature = "dnx-encode")), allow(dead_code))]
 mod tables;
 
-pub use decode::{DecodeOptions, decode_frame, decode_frame_with, probe};
+#[cfg(feature = "dnx-decode")]
+pub use decode::{DecodeOptions, decode_frame, decode_frame_with};
+#[cfg(feature = "dnx-encode")]
 pub use encode::{Encoder, EncoderConfig};
 pub use header::{FieldCode, FrameHeader};
 pub use tables::ri_frame_size;
 
+/// Parse the header of the first coding unit of a frame.
+pub fn probe(data: &[u8]) -> Result<FrameHeader> {
+    header::parse(data)
+}
+
 /// Interpretation of the `CLF` color flag for 4:4:4 streams.
 #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
 pub enum ColorInterpretation {
@@ -230,6 +244,7 @@ impl Frame {
         }
     }
 
+    #[cfg(feature = "dnx-decode")]
     pub(crate) fn new_like(h: &FrameHeader, width: u32, height: u32) -> Frame {
         let mut f = Frame::new(width, height, h.chroma, h.bit_depth, h.alpha);
         f.rgb = h.rgb_planes();
diff --git a/craft-libs/crates/video/src/error.rs b/craft-libs/crates/video/src/error.rs
index c4b1ae5d..f4cf26b8 100644
--- a/craft-libs/crates/video/src/error.rs
+++ b/craft-libs/crates/video/src/error.rs
@@ -74,7 +74,7 @@ impl From<crate::mpeg2::Error> for VideoError {
     }
 }
 
-#[cfg(feature = "prores")]
+#[cfg(feature = "prores-base")]
 impl From<crate::prores::Error> for VideoError {
     fn from(e: crate::prores::Error) -> Self {
         match e {
@@ -84,7 +84,7 @@ impl From<crate::prores::Error> for VideoError {
     }
 }
 
-#[cfg(feature = "dnx")]
+#[cfg(feature = "dnx-base")]
 impl From<crate::dnx::Error> for VideoError {
     fn from(e: crate::dnx::Error) -> Self {
         match e {
diff --git a/craft-libs/crates/video/src/frame/convert.rs b/craft-libs/crates/video/src/frame/convert.rs
index 65eebc0e..69448dcc 100644
--- a/craft-libs/crates/video/src/frame/convert.rs
+++ b/craft-libs/crates/video/src/frame/convert.rs
@@ -12,14 +12,14 @@ fn depth(bits: u32) -> Result<u8, FrameError> {
 }
 
 /// A sample aspect ratio with 0 meaning not signalled.
-#[cfg(any(feature = "h264-decode", feature = "hevc-decode", feature = "mpeg2-decode", feature = "dnx"))]
+#[cfg(any(feature = "h264-decode", feature = "hevc-decode", feature = "mpeg2-decode", feature = "dnx-decode"))]
 fn sar(num: u32, den: u32) -> Option<(u32, u32)> {
     (num != 0 && den != 0).then_some((num, den))
 }
 
 /// The sample aspect ratio of a ProRes `aspect_ratio_information` code: 1 is square pixels, 2 and
 /// 3 give the picture's shape (4:3 and 16:9), 0 and the reserved codes say nothing.
-#[cfg(feature = "prores")]
+#[cfg(feature = "prores-decode")]
 pub(super) fn prores_sar(code: u8, width: u32, height: u32) -> Option<(u32, u32)> {
     let (dar_w, dar_h): (u64, u64) = match code {
         1 => return Some((1, 1)),
@@ -45,7 +45,7 @@ pub(super) fn prores_sar(code: u8, width: u32, height: u32) -> Option<(u32, u32)
 }
 
 /// ProRes stores `0` for "unspecified" where H.273 uses `2`.
-#[cfg(feature = "prores")]
+#[cfg(feature = "prores-decode")]
 fn h273(code: u8) -> u8 {
     if code == 0 { 2 } else { code }
 }
@@ -276,7 +276,7 @@ impl TryFrom<crate::vp8::Picture> for VideoFrame {
     }
 }
 
-#[cfg(feature = "prores")]
+#[cfg(feature = "prores-decode")]
 impl TryFrom<crate::prores::Frame> for VideoFrame {
     type Error = FrameError;
 
@@ -307,7 +307,7 @@ impl TryFrom<crate::prores::Frame> for VideoFrame {
     }
 }
 
-#[cfg(feature = "dnx")]
+#[cfg(feature = "dnx-decode")]
 impl TryFrom<crate::dnx::Frame> for VideoFrame {
     type Error = FrameError;
 
diff --git a/craft-libs/crates/video/src/lib.rs b/craft-libs/crates/video/src/lib.rs
index 468720e6..8143c2d8 100644
--- a/craft-libs/crates/video/src/lib.rs
+++ b/craft-libs/crates/video/src/lib.rs
@@ -47,8 +47,8 @@ pub use error::VideoError;
     feature = "vp9-decode",
     feature = "av1-decode",
     feature = "mpeg2-decode",
-    feature = "prores",
-    feature = "dnx",
+    feature = "prores-decode",
+    feature = "dnx-decode",
     feature = "apv-decode",
     feature = "ffv1",
     feature = "vp8-decode",
@@ -61,8 +61,8 @@ mod track;
     feature = "vp9-decode",
     feature = "av1-decode",
     feature = "mpeg2-decode",
-    feature = "prores",
-    feature = "dnx",
+    feature = "prores-decode",
+    feature = "dnx-decode",
     feature = "apv-decode",
     feature = "ffv1",
     feature = "vp8-decode",
@@ -73,7 +73,7 @@ pub use track::{TrackDecoder, TrackDecoderOptions};
 #[cfg(any(feature = "apv-decode", feature = "apv-encode"))]
 pub mod apv;
 
-#[cfg(feature = "dnx")]
+#[cfg(feature = "dnx-base")]
 pub mod dnx;
 
 #[cfg(any(feature = "vp8-decode", feature = "vp8-encode"))]
@@ -94,7 +94,7 @@ pub mod hap;
 #[cfg(feature = "mjpeg")]
 pub mod mjpeg;
 
-#[cfg(feature = "prores")]
+#[cfg(feature = "prores-base")]
 pub mod prores;
 
 #[cfg(any(feature = "h264-parse", feature = "h264-encode"))]
diff --git a/craft-libs/crates/video/src/prores/decode.rs b/craft-libs/crates/video/src/prores/decode.rs
index f2998122..4a844327 100644
--- a/craft-libs/crates/video/src/prores/decode.rs
+++ b/craft-libs/crates/video/src/prores/decode.rs
@@ -42,11 +42,6 @@ impl Default for DecodeOptions {
     }
 }
 
-/// Parse only the frame header (cheap; for probing geometry and format).
-pub fn probe(data: &[u8]) -> Result<FrameHeader> {
-    FrameHeader::parse(data).map(|(h, _, _)| h)
-}
-
 /// Decode one ProRes frame (the contents of one QuickTime sample) with default options.
 pub fn decode_frame(data: &[u8]) -> Result<Frame> {
     decode_frame_with(data, &DecodeOptions::default())
diff --git a/craft-libs/crates/video/src/prores/mod.rs b/craft-libs/crates/video/src/prores/mod.rs
index 4baa84ff..d796c60e 100644
--- a/craft-libs/crates/video/src/prores/mod.rs
+++ b/craft-libs/crates/video/src/prores/mod.rs
@@ -11,19 +11,30 @@
 
 #![allow(clippy::needless_range_loop)]
 
+// With one of the two features off, what only that side uses is unused.
+#[cfg_attr(not(all(feature = "prores-decode", feature = "prores-encode")), allow(dead_code))]
 mod bits;
+#[cfg_attr(not(all(feature = "prores-decode", feature = "prores-encode")), allow(dead_code))]
 mod dct;
+#[cfg(feature = "prores-decode")]
 mod decode;
+#[cfg(feature = "prores-encode")]
 mod encode;
 pub mod header;
+#[cfg_attr(not(all(feature = "prores-decode", feature = "prores-encode")), allow(dead_code))]
 mod tables;
 
-pub use decode::{
-    DecodeLimits, DecodeOptions, decode_frame, decode_frame_into, decode_frame_into_with_limits, decode_frame_with, decode_frame_with_limits, probe,
-};
+#[cfg(feature = "prores-decode")]
+pub use decode::{DecodeLimits, DecodeOptions, decode_frame, decode_frame_into, decode_frame_into_with_limits, decode_frame_with, decode_frame_with_limits};
+#[cfg(feature = "prores-encode")]
 pub use encode::{Encoder, EncoderConfig};
 pub use header::{FrameHeader, PictureHeader};
 
+/// Parse only the frame header (cheap; for probing geometry and format).
+pub fn probe(data: &[u8]) -> Result<FrameHeader> {
+    FrameHeader::parse(data).map(|(h, _, _)| h)
+}
+
 /// Codec errors.
 #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
 pub enum Error {
diff --git a/craft-libs/crates/video/src/track.rs b/craft-libs/crates/video/src/track.rs
index 6f20477f..cc94679b 100644
--- a/craft-libs/crates/video/src/track.rs
+++ b/craft-libs/crates/video/src/track.rs
@@ -31,9 +31,9 @@ enum Inner {
     Av1 { dec: Box<av1::decode::Decoder>, config_obus: Vec<u8> },
     #[cfg(feature = "mpeg2-decode")]
     Mpeg2(Box<mpeg2::Decoder>),
-    #[cfg(feature = "prores")]
+    #[cfg(feature = "prores-decode")]
     ProRes,
-    #[cfg(feature = "dnx")]
+    #[cfg(feature = "dnx-decode")]
     Dnx,
     #[cfg(feature = "apv-decode")]
     Apv,
@@ -213,9 +213,9 @@ impl TrackDecoder {
             Inner::Av1 { dec, .. } => dec.set_draft(on),
             #[cfg(feature = "mpeg2-decode")]
             Inner::Mpeg2(_) => {}
-            #[cfg(feature = "prores")]
+            #[cfg(feature = "prores-decode")]
             Inner::ProRes => {}
-            #[cfg(feature = "dnx")]
+            #[cfg(feature = "dnx-decode")]
             Inner::Dnx => {}
             #[cfg(feature = "apv-decode")]
             Inner::Apv => {}
@@ -269,9 +269,9 @@ impl TrackDecoder {
                 let pics = dec.decode(packet, pts)?;
                 self.output(pics, None)
             }
-            #[cfg(feature = "prores")]
+            #[cfg(feature = "prores-decode")]
             Inner::ProRes => self.single(crate::prores::decode_frame(packet)?, pts),
-            #[cfg(feature = "dnx")]
+            #[cfg(feature = "dnx-decode")]
             Inner::Dnx => self.single(crate::dnx::decode_frame(packet)?, pts),
             #[cfg(feature = "apv-decode")]
             Inner::Apv => self.single(crate::apv::decode_frame(packet)?, pts),
@@ -326,9 +326,9 @@ impl TrackDecoder {
                 let pics = dec.flush();
                 self.output(pics, None)
             }
-            #[cfg(feature = "prores")]
+            #[cfg(feature = "prores-decode")]
             Inner::ProRes => Ok(std::mem::take(&mut self.held)),
-            #[cfg(feature = "dnx")]
+            #[cfg(feature = "dnx-decode")]
             Inner::Dnx => Ok(std::mem::take(&mut self.held)),
             #[cfg(feature = "apv-decode")]
             Inner::Apv => Ok(std::mem::take(&mut self.held)),
@@ -385,9 +385,9 @@ impl TrackDecoder {
                 dec.reset();
                 Ok(())
             }
-            #[cfg(feature = "prores")]
+            #[cfg(feature = "prores-decode")]
             Inner::ProRes => Ok(()),
-            #[cfg(feature = "dnx")]
+            #[cfg(feature = "dnx-decode")]
             Inner::Dnx => Ok(()),
             #[cfg(feature = "apv-decode")]
             Inner::Apv => Ok(()),
@@ -404,7 +404,7 @@ impl TrackDecoder {
     }
 
     /// Frame-only decoders do not take timestamps; attach the packet timestamp after conversion.
-    #[cfg(any(feature = "prores", feature = "dnx", feature = "apv-decode", feature = "ffv1", feature = "mjpeg"))]
+    #[cfg(any(feature = "prores-decode", feature = "dnx-decode", feature = "apv-decode", feature = "ffv1", feature = "mjpeg"))]
     fn single<P>(&mut self, pic: P, pts: i64) -> Result<Vec<VideoFrame>, VideoError>
     where
         VideoFrame: TryFrom<P, Error = FrameError>,
@@ -497,9 +497,9 @@ impl Inner {
                 }
                 Ok(Inner::Mpeg2(dec))
             }
-            #[cfg(feature = "prores")]
+            #[cfg(feature = "prores-decode")]
             CodecId::ProRes => Ok(Inner::ProRes),
-            #[cfg(feature = "dnx")]
+            #[cfg(feature = "dnx-decode")]
             CodecId::Dnxhd => Ok(Inner::Dnx),
             #[cfg(feature = "apv-decode")]
             CodecId::Apv => Ok(Inner::Apv),
```
<!-- end patch 12 -->

## 13. filmcraft-codecs: prores and dnx features

New features `prores` and `dnx`, on by default, gate the ProRes and DNx decoders, their factories and their tests. Without them the registry has no decoder for those sample entries, so a stream in one of them has no decoder. The MP4 and MXF readers keep using the header probes, which stay.

<!-- patch 13 -->
Changed: 3 files, +20 -1 lines.

```diff
diff --git a/filmcraft/crates/codecs/Cargo.toml b/filmcraft/crates/codecs/Cargo.toml
index 99870585..b1e4901d 100644
--- a/filmcraft/crates/codecs/Cargo.toml
+++ b/filmcraft/crates/codecs/Cargo.toml
@@ -12,7 +12,10 @@ workspace = true
 [features]
 # FilmCraft's own software decoders. All on by default, so the crate builds as it always did; a host
 # that decodes H.264, HEVC and AAC through the operating system turns them off.
-default = []
+default = ["prores", "dnx"]
+# ProRes and DNxHD / DNxHR decoders. A file in either format has no decoder without them.
+prores = ["craft-video/prores-decode"]
+dnx = ["craft-video/dnx-decode"]
 software-h264 = ["craft-video/h264-decode"]
 software-hevc = ["craft-video/hevc-decode"]
 software-aac = ["craft-audio/aac-decode", "symphonia/aac"]
diff --git a/filmcraft/crates/codecs/src/lib.rs b/filmcraft/crates/codecs/src/lib.rs
index a706a390..e9454294 100644
--- a/filmcraft/crates/codecs/src/lib.rs
+++ b/filmcraft/crates/codecs/src/lib.rs
@@ -89,7 +89,9 @@ fn builtin_factories() -> Vec<VideoDecoderFactory> {
         video::vp9_factory,
         video::av1_factory,
         video::apv_factory,
+        #[cfg(feature = "prores")]
         video::prores_factory,
+        #[cfg(feature = "dnx")]
         video::dnx_factory,
         video::mjpeg_factory,
         video::mpeg2_factory,
diff --git a/filmcraft/crates/codecs/src/video.rs b/filmcraft/crates/codecs/src/video.rs
index 29450c7a..d93b41b8 100644
--- a/filmcraft/crates/codecs/src/video.rs
+++ b/filmcraft/crates/codecs/src/video.rs
@@ -771,8 +771,10 @@ pub fn av1_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
 }
 
 /// Our ProRes decoder (every frame is intra; slices decode in parallel).
+#[cfg(feature = "prores")]
 pub struct ProResDecoder;
 
+#[cfg(feature = "prores")]
 impl VideoDecoder for ProResDecoder {
     fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
         use std::sync::Arc;
@@ -815,6 +817,7 @@ impl VideoDecoder for ProResDecoder {
     }
 }
 
+#[cfg(feature = "prores")]
 pub fn prores_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     matches!(e.codec, CodecConfig::ProRes { .. }).then(|| Ok(Box::new(ProResDecoder) as Box<dyn VideoDecoder>))
 }
@@ -888,10 +891,12 @@ pub fn apv_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
 }
 
 /// Our DNxHD / DNxHR (VC-3) decoder (every frame is intra; macroblock rows decode in parallel).
+#[cfg(feature = "dnx")]
 pub struct DnxDecoder;
 
 /// Convert a decoded VC-3 frame to a [`VideoFrame`]. RGB (4:4:4) frames are converted to
 /// BT.709 video-range Y'CbCr 4:4:4 at the coded depth.
+#[cfg(feature = "dnx")]
 pub fn dnx_to_video_frame(f: craft_video::dnx::Frame) -> VideoFrame {
     use std::sync::Arc;
     let chroma = match f.chroma {
@@ -938,6 +943,7 @@ pub fn dnx_to_video_frame(f: craft_video::dnx::Frame) -> VideoFrame {
     VideoFrame { width: f.width, height: f.height, data, color, par, pts: filmcraft_time::Tick::ZERO }
 }
 
+#[cfg(feature = "dnx")]
 impl VideoDecoder for DnxDecoder {
     fn decode(&mut self, sample: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
         let f = decode_dnx_frame(sample).map_err(|e| CodecError::Decode(e.to_string()))?;
@@ -955,6 +961,7 @@ impl VideoDecoder for DnxDecoder {
     }
 }
 
+#[cfg(feature = "dnx")]
 pub fn dnx_factory(e: &SampleEntry) -> Option<Result<Box<dyn VideoDecoder>>> {
     matches!(e.codec, CodecConfig::Dnx { .. }).then(|| Ok(Box::new(DnxDecoder) as Box<dyn VideoDecoder>))
 }
@@ -1280,12 +1287,14 @@ mod raw_video_tests {
 }
 
 /// Decode with FilmCraft's historical 1 GiB ProRes output-plane ceiling.
+#[cfg(feature = "prores")]
 fn decode_prores_frame(sample: &[u8]) -> std::result::Result<craft_video::prores::Frame, craft_video::prores::Error> {
     let limits = craft_video::prores::DecodeLimits { max_pixels: u64::MAX, max_frame_bytes: 1 << 30 };
     craft_video::prores::decode_frame_with_limits(sample, &craft_video::prores::DecodeOptions::default(), &limits)
 }
 
 #[cfg(test)]
+#[cfg(feature = "prores")]
 mod prores_resource_tests {
     use super::*;
     use craft_video::prores::{AlphaType, ChromaFormat, ColorInfo, FrameHeader, Interlace};
@@ -1338,9 +1347,11 @@ mod prores_resource_tests {
 /// every coding unit plus the output picture) stays within 1 GiB. That covers 8K DNxHR 444 with
 /// alpha (about 570 MB of 16-bit samples), which craft-video's default 256 MiB per-unit plane
 /// budget would refuse.
+#[cfg(feature = "dnx")]
 const DNX_MAX_FRAME_BYTES: usize = 1 << 30;
 
 /// Decode one DNx frame with craft-video, keeping FilmCraft's 1 GiB whole-frame limit.
+#[cfg(feature = "dnx")]
 fn decode_dnx_frame(sample: &[u8]) -> craft_video::dnx::Result<craft_video::dnx::Frame> {
     let h = craft_video::dnx::probe(sample)?;
     check_dnx_frame_budget(&h)?;
@@ -1349,12 +1360,14 @@ fn decode_dnx_frame(sample: &[u8]) -> craft_video::dnx::Result<craft_video::dnx:
 
 /// craft-video decode options with the per-unit plane budget raised to FilmCraft's frame ceiling
 /// (the whole-frame check above is the binding limit).
+#[cfg(feature = "dnx")]
 fn dnx_decode_options() -> craft_video::dnx::DecodeOptions {
     craft_video::dnx::DecodeOptions { max_decoded_plane_bytes: DNX_MAX_FRAME_BYTES, ..Default::default() }
 }
 
 /// Reject a frame whose decoded storage would exceed [`DNX_MAX_FRAME_BYTES`] before anything is
 /// allocated (the check the FilmCraft-local decoder ran on the first coding-unit header).
+#[cfg(feature = "dnx")]
 fn check_dnx_frame_budget(h: &craft_video::dnx::FrameHeader) -> craft_video::dnx::Result<()> {
     use craft_video::dnx::{ChromaFormat, Error};
     const TOO_BIG: Error = Error::Invalid("frame dimensions exceed the decoder memory limit");
@@ -1387,6 +1400,7 @@ fn check_dnx_frame_budget(h: &craft_video::dnx::FrameHeader) -> craft_video::dnx
 }
 
 #[cfg(test)]
+#[cfg(feature = "dnx")]
 mod dnx_resource_tests {
     use super::*;
     use craft_video::dnx::{ChromaFormat, Encoder, Frame, FrameHeader, Profile, header};
```
<!-- end patch 13 -->

## 14. filmcraft-export: prores and dnx features

New features `prores` and `dnx`, on by default, gate the ProRes and DNx encoders and their factories. `prores_profile`, `dnx_profile`, the `Format` variants and the settings fields stay, because the git crates `filmcraft-engine` and `filmcraft-render` name them. Without the features no factory accepts those formats.

<!-- patch 14 -->
Changed: 3 files, +21 -3 lines.

```diff
diff --git a/filmcraft/crates/export/Cargo.toml b/filmcraft/crates/export/Cargo.toml
index 016b73d6..6d91bde1 100644
--- a/filmcraft/crates/export/Cargo.toml
+++ b/filmcraft/crates/export/Cargo.toml
@@ -13,7 +13,11 @@ workspace = true
 # FilmCraft's own H.264 and AAC encoders. On by default, so the crate builds as it always did; a host
 # that encodes through the operating system turns them off. Off, hardware encoding is the default
 # and a setting the system encoder declines is an error.
-default = []
+default = ["prores", "dnx"]
+# ProRes and DNxHD / DNxHR encoders. Without them those formats stay in the settings but have no
+# encoder, so an export in one of them is refused.
+prores = ["craft-video/prores-encode"]
+dnx = ["craft-video/dnx-encode"]
 software-h264 = ["craft-video/h264-encode"]
 software-aac = ["craft-audio/aac-encode"]
 
diff --git a/filmcraft/crates/export/src/encoders.rs b/filmcraft/crates/export/src/encoders.rs
index cfce4a25..0741b2d8 100644
--- a/filmcraft/crates/export/src/encoders.rs
+++ b/filmcraft/crates/export/src/encoders.rs
@@ -137,6 +137,7 @@ pub(crate) fn aac_factory(_format: Format, sample_rate: u32, channels: u32, s: &
 }
 
 /// ProRes 422 encoder (HQ unless the settings pick another flavour): sRGB/709 RGBA8 → 10-bit limited-range BT.709 4:2:2.
+#[cfg(feature = "prores")]
 struct ProResEncoder {
     enc: craft_video::prores::Encoder,
     profile: craft_video::prores::Profile,
@@ -148,6 +149,7 @@ struct ProResEncoder {
     signal: ColorSignal,
 }
 
+#[cfg(feature = "prores")]
 impl VideoEncoder for ProResEncoder {
     fn sample_entry(&self) -> SampleEntry {
         let mut e = SampleEntry::prores(filmcraft_isobmff::FourCc(self.profile.fourcc()), self.w as u16, self.h as u16);
@@ -193,6 +195,7 @@ pub fn prores_profile(name: &str) -> craft_video::prores::Profile {
     }
 }
 
+#[cfg(feature = "prores")]
 pub(crate) fn prores_factory(format: Format, w: u32, h: u32, rate: FrameRate, s: &ExportSettings) -> Option<Result<Box<dyn VideoEncoder>>> {
     (format == Format::ProRes).then(|| {
         let profile = prores_profile(&s.prores_profile);
@@ -220,6 +223,7 @@ pub fn dnx_profile(name: &str) -> craft_video::dnx::Profile {
 
 /// DNxHR encoder (RGBA8 or HDR floats → BT.709 / BT.2020 limited-range 4:2:2; 8-bit for
 /// LB/SQ/HQ, 10-bit for HQX).
+#[cfg(feature = "dnx")]
 struct DnxEncoder {
     enc: craft_video::dnx::Encoder,
     w: u32,
@@ -228,6 +232,7 @@ struct DnxEncoder {
     signal: ColorSignal,
 }
 
+#[cfg(feature = "dnx")]
 impl VideoEncoder for DnxEncoder {
     fn sample_entry(&self) -> SampleEntry {
         let mut e = SampleEntry::dnx(filmcraft_isobmff::FourCc(*b"AVdh"), self.w as u16, self.h as u16);
@@ -255,6 +260,7 @@ impl VideoEncoder for DnxEncoder {
     }
 }
 
+#[cfg(feature = "dnx")]
 pub(crate) fn dnx_factory(format: Format, w: u32, h: u32, rate: FrameRate, s: &ExportSettings) -> Option<Result<Box<dyn VideoEncoder>>> {
     (format == Format::DnxHr).then(|| {
         let mut cfg = craft_video::dnx::EncoderConfig::new(dnx_profile(&s.dnx_profile), w, h);
diff --git a/filmcraft/crates/export/src/registry.rs b/filmcraft/crates/export/src/registry.rs
index 8ecfb435..12252e6f 100644
--- a/filmcraft/crates/export/src/registry.rs
+++ b/filmcraft/crates/export/src/registry.rs
@@ -4,7 +4,11 @@ use super::Ordering;
 use super::encoders::aac_factory;
 #[cfg(feature = "software-h264")]
 use super::encoders::h264_factory;
-use super::encoders::{apv_factory, dnx_factory, mjpeg_factory, prores_factory};
+#[cfg(feature = "dnx")]
+use super::encoders::dnx_factory;
+#[cfg(feature = "prores")]
+use super::encoders::prores_factory;
+use super::encoders::{apv_factory, mjpeg_factory};
 use super::format::{ExportSettings, Format};
 #[cfg(test)]
 use super::stats::{GPU_FALLBACKS, GPU_FRAMES};
@@ -94,7 +98,11 @@ pub(crate) fn video_factories() -> &'static RwLock<Vec<EncoderFactory>> {
         let mut f: Vec<EncoderFactory> = Vec::new();
         #[cfg(feature = "software-h264")]
         f.push(h264_factory);
-        f.extend([prores_factory as EncoderFactory, dnx_factory, apv_factory, mjpeg_factory]);
+        #[cfg(feature = "prores")]
+        f.push(prores_factory);
+        #[cfg(feature = "dnx")]
+        f.push(dnx_factory);
+        f.extend([apv_factory as EncoderFactory, mjpeg_factory]);
         RwLock::new(f)
     })
 }
```
<!-- end patch 14 -->

## 15. craft-audio: eac3-decode

A new feature `eac3-decode`, which `ac3-decode` includes, gates the E-AC-3 part of the AC-3 decoder: the syncframe decoder for E-AC-3, the programme decoder, the E-AC-3 stream information reader and the E-AC-3 frame reader. The block decoding shared with AC-3 keeps its optional E-AC-3 argument. The header parser stays, so an E-AC-3 stream is still told apart from AC-3. Without the feature an E-AC-3 frame returns the decoder's existing unsupported error. The default build is unchanged.

<!-- patch 15 -->
Changed: 3 files, +17 -1 lines.

```diff
diff --git a/craft-libs/crates/audio/Cargo.toml b/craft-libs/crates/audio/Cargo.toml
index fb01bb74..f466abb9 100644
--- a/craft-libs/crates/audio/Cargo.toml
+++ b/craft-libs/crates/audio/Cargo.toml
@@ -69,7 +69,10 @@ opus-encode = []
 gsm = ["gsm-decode", "gsm-encode"]
 gsm-decode = []
 gsm-encode = []
-ac3-decode = ["craft-media/bitstream"]
+# AC-3 decoder, and E-AC-3 with it: `eac3-decode` is a switch inside this module, not a separate
+# decoder, so a build that lists `ac3-decode` without it decodes AC-3 only.
+ac3-decode = ["craft-media/bitstream", "eac3-decode"]
+eac3-decode = []
 mpa-decode = ["craft-media/bitstream"]
 # MPEG-1/2 Layer III (MP3) decoder (`mp3::Decoder`).
 mp3-decode = ["mpa-decode"]
diff --git a/craft-libs/crates/audio/src/ac3/eac3.rs b/craft-libs/crates/audio/src/ac3/eac3.rs
index dde51b8c..b08fd4e4 100644
--- a/craft-libs/crates/audio/src/ac3/eac3.rs
+++ b/craft-libs/crates/audio/src/ac3/eac3.rs
@@ -2,6 +2,7 @@
 //! the audio frame (§E2.2.3) and spectral extension (§E2.2.4, §E3.6). The audio blocks share the
 //! AC-3 decoder (`Decoder::audio_block`), which reads the E-AC-3 differences from [`FrameInfo`].
 
+#[cfg_attr(not(feature = "eac3-decode"), allow(unused_imports))]
 use crate::ac3::{Bits, Error, Header, NFCHANS, Result};
 
 /// Sample rates by fscod, and by fscod2 when fscod is 3 (Tables E2.2, E2.3).
@@ -124,6 +125,7 @@ pub(crate) struct Bsi {
 
 /// Read syncinfo and bsi (§E2.2.1-2), leaving `r` at the audio frame.
 #[allow(clippy::cognitive_complexity, reason = "the A/52 Annex E bit stream parse, ported as-is from FilmCraft")]
+#[cfg(feature = "eac3-decode")]
 pub(crate) fn read_bsi(r: &mut Bits) -> Result<Bsi> {
     r.skip(16); // syncword
     let strmtyp = r.read(2) as u8;
@@ -269,6 +271,7 @@ pub(crate) struct FrameInfo {
 
 impl FrameInfo {
     /// Read the audio frame. `words` is the syncframe size in 16-bit words.
+    #[cfg(feature = "eac3-decode")]
     pub(crate) fn read(r: &mut Bits, bsi: &Bsi, acmod: usize, lfeon: bool, nblocks: usize, words: usize) -> Result<FrameInfo> {
         let nf = NFCHANS[acmod & 7];
         let six = bsi.numblkscod == 3;
diff --git a/craft-libs/crates/audio/src/ac3/mod.rs b/craft-libs/crates/audio/src/ac3/mod.rs
index 6bb19df8..c9e4ea83 100644
--- a/craft-libs/crates/audio/src/ac3/mod.rs
+++ b/craft-libs/crates/audio/src/ac3/mod.rs
@@ -31,8 +31,13 @@
 // Index loops follow the specification's pseudo-code (FilmCraft allows this lint workspace-wide).
 #![allow(clippy::needless_range_loop)]
 
+// Without `eac3-decode` the E-AC-3 header parser stays, to tell E-AC-3 from AC-3 and refuse it; the
+// rest of the module is unused.
+#[cfg_attr(not(feature = "eac3-decode"), allow(dead_code))]
 mod eac3;
+#[cfg(feature = "eac3-decode")]
 mod program;
+#[cfg(feature = "eac3-decode")]
 pub use program::{ProgrammeDecoder, ProgrammeFrame};
 #[cfg(any(feature = "ac3-encode", feature = "eac3-encode"))]
 pub mod encoder;
@@ -778,7 +783,10 @@ impl Decoder {
             return Err(Error::Invalid("truncated syncframe"));
         }
         if h.is_eac3() {
+            #[cfg(feature = "eac3-decode")]
             return self.decode_eac3(&frame[..h.frame_bytes], h);
+            #[cfg(not(feature = "eac3-decode"))]
+            return Err(Error::Unsupported("E-AC-3".into()));
         }
         let fscod = (frame[4] >> 6) as usize;
         // Dither is reseeded per syncframe from its CRC words (plus the configured seed), so a
@@ -830,6 +838,7 @@ impl Decoder {
     }
 
     /// Decode one E-AC-3 syncframe (`frame` is exactly the syncframe).
+    #[cfg(feature = "eac3-decode")]
     fn decode_eac3(&mut self, frame: &[u8], h: Header) -> Result<Frame> {
         if !h.is_primary() {
             return Ok(Frame { header: h, channels: Vec::new() });
@@ -838,6 +847,7 @@ impl Decoder {
     }
 
     // The programme assembler validates the dependent topology before calling this helper.
+    #[cfg(feature = "eac3-decode")]
     fn decode_eac3_substream(&mut self, frame: &[u8], h: Header) -> Result<Frame> {
         // E-AC-3 has a single CRC, at the end (§E2.2.6): reseed the dither from the last words
         let n = frame.len();
```
<!-- end patch 15 -->

## 16. filmcraft-export: Format::compiled

`Format::compiled` says whether the build holds the encoder code for a format: false for ProRes and DNxHR without their features, and for MXF without both. `available` is false for those, so `spawn_export` refuses an export in one of them with the format's name before it makes a file. The format list, the preset list, the preset manager and the Quick Export list on the Export screen leave them out. With the features on, `compiled` is true for every format and nothing changes.

<!-- patch 16 -->
Changed: 5 files, +27 -8 lines.

```diff
diff --git a/filmcraft/crates/export/src/format.rs b/filmcraft/crates/export/src/format.rs
index 3d912bba..db0c9c9f 100644
--- a/filmcraft/crates/export/src/format.rs
+++ b/filmcraft/crates/export/src/format.rs
@@ -222,6 +222,17 @@ impl Format {
     pub fn is_mp4_with(self, mux: Multiplexer) -> bool {
         self == Format::Av1 || (self.is_h26x() && mux == Multiplexer::Mp4)
     }
+    /// Whether this build holds the encoder code the format needs: ProRes and DNxHR need the `prores`
+    /// and `dnx` features, and MXF is offered only where it can carry one of them. Every other
+    /// format is compiled in (H.265 and AV1 still need a hardware encoder, see [`available`]).
+    pub fn compiled(self) -> bool {
+        match self {
+            Format::ProRes => cfg!(feature = "prores"),
+            Format::DnxHr => cfg!(feature = "dnx"),
+            Format::MxfOp1a | Format::MxfOpAtom => cfg!(feature = "prores") || cfg!(feature = "dnx"),
+            _ => true,
+        }
+    }
     pub const ALL: [Format; 22] = [
         Format::H264,
         Format::Hevc,
diff --git a/filmcraft/crates/export/src/registry.rs b/filmcraft/crates/export/src/registry.rs
index 12252e6f..ed9ab0f7 100644
--- a/filmcraft/crates/export/src/registry.rs
+++ b/filmcraft/crates/export/src/registry.rs
@@ -323,7 +323,7 @@ pub fn hdr_available(format: Format) -> bool {
 /// Whether a format can currently be exported: it has a built-in encoder, or a registered probe
 /// says its encoder works here.
 pub fn available(format: Format) -> bool {
-    if !Format::ALL.contains(&format) {
+    if !Format::ALL.contains(&format) || !format.compiled() {
         return false;
     }
     format.has_builtin_encoder() || format_probes().read().unwrap_or_else(PoisonError::into_inner).iter().any(|(f, probe)| *f == format && probe())
diff --git a/filmcraft/crates/ui-egui/src/panels/export_mode/presets.rs b/filmcraft/crates/ui-egui/src/panels/export_mode/presets.rs
index 21b412fc..0a5350b9 100644
--- a/filmcraft/crates/ui-egui/src/panels/export_mode/presets.rs
+++ b/filmcraft/crates/ui-egui/src/panels/export_mode/presets.rs
@@ -15,7 +15,7 @@ pub(super) fn preset_manager(app: &mut FilmcraftApp, ctx: &egui::Context) {
     let mut apply: Option<String> = None;
     let mut cmd: Option<(&'static str, Value)> = None;
     let mut pick: Option<&'static str> = None;
-    let all = app.session.export_presets.all();
+    let all: Vec<_> = app.session.export_presets.all().into_iter().filter(|p| p.settings.format.compiled()).collect();
     let favorite = |n: &str| app.session.export_presets.is_favorite(n);
     let q = m.query.trim().to_string();
     egui::Window::new(tl!("Preset Manager"))
diff --git a/filmcraft/crates/ui-egui/src/panels/export_mode/quick.rs b/filmcraft/crates/ui-egui/src/panels/export_mode/quick.rs
index 59edb39b..8b432227 100644
--- a/filmcraft/crates/ui-egui/src/panels/export_mode/quick.rs
+++ b/filmcraft/crates/ui-egui/src/panels/export_mode/quick.rs
@@ -7,9 +7,15 @@ use super::{Align2, Color32, DEFAULT_PRESET, FilmcraftApp, Reg, Sense, Tokens, b
 
 /// Presets offered by Quick Export: favourites first, then the common delivery presets.
 fn quick_presets(app: &FilmcraftApp) -> Vec<String> {
-    let mut v: Vec<String> =
-        app.session.export_presets.all().iter().filter(|p| app.session.export_presets.is_favorite(&p.name)).map(|p| p.name.clone()).collect();
-    for p in builtin_presets().into_iter().filter(|p| p.category == "Match Source" || p.category == "Web & Social").map(|p| p.name) {
+    let mut v: Vec<String> = app
+        .session
+        .export_presets
+        .all()
+        .iter()
+        .filter(|p| p.settings.format.compiled() && app.session.export_presets.is_favorite(&p.name))
+        .map(|p| p.name.clone())
+        .collect();
+    for p in builtin_presets().into_iter().filter(|p| p.settings.format.compiled() && (p.category == "Match Source" || p.category == "Web & Social")).map(|p| p.name) {
         if !v.contains(&p) {
             v.push(p);
         }
diff --git a/filmcraft/crates/ui-egui/src/panels/export_mode/settings.rs b/filmcraft/crates/ui-egui/src/panels/export_mode/settings.rs
index d82a1349..5e90c259 100644
--- a/filmcraft/crates/ui-egui/src/panels/export_mode/settings.rs
+++ b/filmcraft/crates/ui-egui/src/panels/export_mode/settings.rs
@@ -253,7 +253,8 @@ pub(super) fn settings_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: R
     let has_captions = app.session.active_sequence().is_some_and(|q| !q.caption_tracks.is_empty());
     // an HDR sequence exports HDR (H.265 Main 10 where the hardware encoder has it) unless SDR is asked for
     let seq_hdr = app.session.active_sequence().is_some_and(|q| q.settings.color.working.is_hdr());
-    let all_presets = app.session.export_presets.all();
+    // a preset whose format this build does not hold is not offered
+    let all_presets: Vec<_> = app.session.export_presets.all().into_iter().filter(|p| p.settings.format.compiled()).collect();
     let favs: Vec<String> = all_presets.iter().filter(|p| app.session.export_presets.is_favorite(&p.name)).map(|p| p.name.clone()).collect();
     let mut pick_folder = false;
     let mut pick_overlay = false;
@@ -318,9 +319,10 @@ pub(super) fn settings_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: R
             });
             row(ui, &t, tl!("Format"), |ui| {
                 // a format without an encoder here says why: H.265 and AV1 have hardware encoders only
-                let labels: Vec<(String, Option<&str>)> = Format::ALL.iter().map(|f| (f.label().to_string(), unavailable_why(*f))).collect();
+                let offered: Vec<Format> = Format::ALL.into_iter().filter(|f| f.compiled()).collect();
+                let labels: Vec<(String, Option<&str>)> = offered.iter().map(|f| (f.label().to_string(), unavailable_why(*f))).collect();
                 if let Some(i) = combo_why(ui, &mut reg, "export.format", ex.settings.format.label(), &labels, ui.available_width() - 4.0) {
-                    let f = Format::ALL[i];
+                    let f = offered[i];
                     if f != ex.settings.format {
                         // a format switch starts from that format's defaults (keeping size / rate / range)
                         let keep = ex.settings.clone();
```
<!-- end patch 16 -->

## 17. filmcraft-ui-egui: render and ingest commands

Embedded mode adds four ids to `BLOCKED`: `sequence.renderEffectsInToOut`, `sequence.renderInToOut` and `sequence.renderSelection`, which write render files as ProRes, and `project.ingestSettings`, which can turn on proxies or transcodes on import (ProRes by default). They get the same refusal as every other blocked command, from the keyboard, the menus and an agent's call. `media.createProxies` was already blocked by patch 7.

<!-- patch 17 -->
Changed: 1 files, +6 -0 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/embedded.rs b/filmcraft/crates/ui-egui/src/embedded.rs
index fdd3625d..7908ddf7 100644
--- a/filmcraft/crates/ui-egui/src/embedded.rs
+++ b/filmcraft/crates/ui-egui/src/embedded.rs
@@ -87,6 +87,12 @@ pub const BLOCKED: &[Rule] = &[
     Exact("media.autoRelink"),
     Exact("media.search"),
     Exact("media.createProxies"),
+    // Commands that encode ProRes in the background: render files for the render bar, and the
+    // ingest settings that make proxies or transcodes on import.
+    Exact("sequence.renderEffectsInToOut"),
+    Exact("sequence.renderInToOut"),
+    Exact("sequence.renderSelection"),
+    Exact("project.ingestSettings"),
 ];
 
 /// Commands that edit the one project, or act on what it holds, or export it.
```
<!-- end patch 17 -->

## 18. Margin's defaults for the removed codecs

Turns the ProRes, DNxHD, DNxHR and E-AC-3 decoders and encoders and the MPEG-2 encoder off. In `vendor/filmcraft/Cargo.toml` the `craft-video` list has `prores-base`, `dnx-base` and `mpeg2-decode` where it had `prores`, `dnx` and `mpeg2`. `filmcraft-codecs` and `filmcraft-export` get empty default features again, the way patch 6 left their H.264 features. In `vendor/craft-libs/crates/audio/Cargo.toml`, `ac3-decode` no longer includes `eac3-decode`, which also covers `decode-native-base` and so `craft-aaf`. `scripts/check-codecs.sh` lists each removed part and checks the feature graph and the binary.

<!-- patch 18 -->
Changed: 4 files, +8 -5 lines.

```diff
diff --git a/craft-libs/crates/audio/Cargo.toml b/craft-libs/crates/audio/Cargo.toml
index f466abb9..9f78d16e 100644
--- a/craft-libs/crates/audio/Cargo.toml
+++ b/craft-libs/crates/audio/Cargo.toml
@@ -70,8 +70,11 @@ gsm = ["gsm-decode", "gsm-encode"]
 gsm-decode = []
 gsm-encode = []
 # AC-3 decoder, and E-AC-3 with it: `eac3-decode` is a switch inside this module, not a separate
-# decoder, so a build that lists `ac3-decode` without it decodes AC-3 only.
-ac3-decode = ["craft-media/bitstream", "eac3-decode"]
+# decoder.
+# Margin: no `eac3-decode` here, so every feature that asks for `ac3-decode` (decode-native-base,
+# which craft-aaf asks for through decode-native) decodes AC-3 only. Upstream's line is
+# `ac3-decode = ["craft-media/bitstream", "eac3-decode"]`.
+ac3-decode = ["craft-media/bitstream"]
 eac3-decode = []
 mpa-decode = ["craft-media/bitstream"]
 # MPEG-1/2 Layer III (MP3) decoder (`mp3::Decoder`).
diff --git a/filmcraft/Cargo.toml b/filmcraft/Cargo.toml
index 4dec5224..fb1013c0 100644
--- a/filmcraft/Cargo.toml
+++ b/filmcraft/Cargo.toml
@@ -86,7 +86,7 @@ craft-media = { version = "0.1.0", git = "https://github.com/storytold/craft-lib
 craft-media-source = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
 craft-audio = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", default-features = false, features = ["aac-header", "ac3-decode", "mpa-decode", "mp3-decode", "decode-native-base", "symphonia-base", "opus-decode", "flac-encode", "mp3-encode"] }
 # The video codecs (including H.264 encode, APV encode, ProRes, DNxHD / DNxHR and decoders), on the same commit as craft-media.
-craft-video = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", features = ["h264-parse", "hevc-parse", "vp9-decode", "av1-decode", "vp8-decode", "mpeg2", "apv", "prores", "dnx", "threads"] }
+craft-video = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248", features = ["h264-parse", "hevc-parse", "vp9-decode", "av1-decode", "vp8-decode", "mpeg2-decode", "apv", "prores-base", "dnx-base", "threads"] }
 # Exact time, EDL / ALE and the interchange report; serde for the project file's time fields.
 craft-timeline = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
 craft-time = { version = "0.1.0", git = "https://github.com/storytold/craft-libs", rev = "a4db799563c9ccd7217e1731ec34c58f6ba57248" }
diff --git a/filmcraft/crates/codecs/Cargo.toml b/filmcraft/crates/codecs/Cargo.toml
index b1e4901d..dc108d05 100644
--- a/filmcraft/crates/codecs/Cargo.toml
+++ b/filmcraft/crates/codecs/Cargo.toml
@@ -12,7 +12,7 @@ workspace = true
 [features]
 # FilmCraft's own software decoders. All on by default, so the crate builds as it always did; a host
 # that decodes H.264, HEVC and AAC through the operating system turns them off.
-default = ["prores", "dnx"]
+default = []
 # ProRes and DNxHD / DNxHR decoders. A file in either format has no decoder without them.
 prores = ["craft-video/prores-decode"]
 dnx = ["craft-video/dnx-decode"]
diff --git a/filmcraft/crates/export/Cargo.toml b/filmcraft/crates/export/Cargo.toml
index 6d91bde1..d5eb0fde 100644
--- a/filmcraft/crates/export/Cargo.toml
+++ b/filmcraft/crates/export/Cargo.toml
@@ -13,7 +13,7 @@ workspace = true
 # FilmCraft's own H.264 and AAC encoders. On by default, so the crate builds as it always did; a host
 # that encodes through the operating system turns them off. Off, hardware encoding is the default
 # and a setting the system encoder declines is an error.
-default = ["prores", "dnx"]
+default = []
 # ProRes and DNxHD / DNxHR encoders. Without them those formats stay in the settings but have no
 # encoder, so an export in one of them is refused.
 prores = ["craft-video/prores-encode"]
```
<!-- end patch 18 -->

## 19. filmcraft-platform: HybridDecoder::with_fallback

`HybridDecoder` turns into FilmCraft's software decoder when its hardware decoder fails mid-stream. Margin's build has no software H.264 or HEVC decoder, so on Windows that step failed with "no software decoder" and playback ended. `with_fallback` takes a function that builds a decoder for the stream when `software_video_decoder` has none, and the hybrid replays the samples since the last restart point through it, as it does for FilmCraft's own decoder. Without a fallback the behaviour is as before.

<!-- patch 19 -->
Changed: 1 files, +20 -1 lines.

```diff
diff --git a/filmcraft/crates/platform/src/hybrid.rs b/filmcraft/crates/platform/src/hybrid.rs
index 8323938b..dd82dcfe 100644
--- a/filmcraft/crates/platform/src/hybrid.rs
+++ b/filmcraft/crates/platform/src/hybrid.rs
@@ -25,8 +25,14 @@ const EMITTED_MAX: usize = 4096;
 /// samples, but an invalid stream can still make one sample produce many decoded pictures.
 const REPLAY_OUTPUT_MAX: usize = 4096;
 
+/// A decoder to continue with when the hardware decoder fails and FilmCraft has no software decoder
+/// of its own for the stream (a host that left them out): it is given the stream's sample entry
+/// and description.
+pub type Fallback = fn(&SampleEntry, &StreamInfo) -> Result<Box<dyn VideoDecoder>>;
+
 /// A hardware decoder with a transparent software fallback.
 pub struct HybridDecoder {
+    fallback: Option<Fallback>,
     hw: Option<Box<dyn VideoDecoder>>,
     sw: Option<Box<dyn VideoDecoder>>,
     entry: SampleEntry,
@@ -49,6 +55,7 @@ impl HybridDecoder {
         let info = info.into();
         filmcraft_codecs::hw::note_hw_session();
         Self {
+            fallback: None,
             hw: Some(hw),
             sw: None,
             entry,
@@ -62,6 +69,13 @@ impl HybridDecoder {
         }
     }
 
+    /// A decoder to switch to when [`filmcraft_codecs::software_video_decoder`] has none for the
+    /// stream, as in a build without FilmCraft's own H.264 and HEVC decoders.
+    pub fn with_fallback(mut self, fallback: Fallback) -> Self {
+        self.fallback = Some(fallback);
+        self
+    }
+
     /// Whether the hardware decoder is still in use (false after a fallback).
     pub fn is_hardware(&self) -> bool {
         self.hw.is_some()
@@ -156,7 +170,12 @@ impl HybridDecoder {
             }
         }
         drop(hw);
-        let mut sw = filmcraft_codecs::software_video_decoder(&self.entry).map_err(|e| CodecError::Decode(format!("{err}; no software decoder: {e}")))?;
+        let mut sw = filmcraft_codecs::software_video_decoder(&self.entry)
+            .or_else(|e| match self.fallback {
+                Some(make) => make(&self.entry, &self.info).map_err(|f| CodecError::Decode(format!("{e}; {f}"))),
+                None => Err(e),
+            })
+            .map_err(|e| CodecError::Decode(format!("{err}; no software decoder: {e}")))?;
         sw.set_draft(self.draft);
         self.sw = Some(sw);
         let Some(log) = self.log.take() else {
```
<!-- end patch 19 -->

## 20. filmcraft-platform: mf-software-decode

New feature `mf-software-decode`. The Media Foundation decoder on Windows needs DXVA, and without it (a virtual machine, a driver that fails, a remote desktop session) it failed to open. With the feature it opens Microsoft's software H.264 and HEVC decoder transforms instead. The software decoder gets no Direct3D manager, so the decoder allocates its output samples (`MFCreateAlignedMemoryBuffer`) and reads NV12 or P010 with the pitch the output type reports, through the same `biplanar` reader the hardware path uses. `biplanar` is now public, with `Biplanar::contiguous` for a surface held in one block, so Margin's tests reach it. A hardware decoder that fails mid-stream continues in the software one through patch 19. The log and the `perf.stats` backend name the real state ("Media Foundation (software)"), and the hardware counters count only DXVA sessions. The default stays `[]`, so the default build is unchanged; patch 22 turns it on for Margin.

<!-- patch 20 -->
Changed: 5 files, +363 -38 lines.

```diff
diff --git a/filmcraft/crates/platform/Cargo.toml b/filmcraft/crates/platform/Cargo.toml
index 727aa4ad..05fa840f 100644
--- a/filmcraft/crates/platform/Cargo.toml
+++ b/filmcraft/crates/platform/Cargo.toml
@@ -27,6 +27,11 @@ undocumented_unsafe_blocks = "deny"
 # own decoder takes over. Off, VideoToolbox may use its own software decoder instead.
 default = []
 vt-require-hardware = []
+# Windows: when no Direct3D-aware decoder MFT takes a stream (no GPU video decoder, a virtual
+# machine, Windows Server), decode it with Microsoft's synchronous software decoder MFT, in system
+# memory, and read NV12 / P010 into the same planar frames. The DXVA path stays first and is
+# unchanged. Off, a stream the GPU does not take is declined, as before.
+mf-software-decode = []
 
 [dependencies]
 filmcraft-bitstream = { workspace = true }
diff --git a/filmcraft/crates/platform/src/biplanar.rs b/filmcraft/crates/platform/src/biplanar.rs
index de61998e..25a2fbcd 100644
--- a/filmcraft/crates/platform/src/biplanar.rs
+++ b/filmcraft/crates/platform/src/biplanar.rs
@@ -21,6 +21,24 @@ pub struct Biplanar<'a> {
     pub rows: usize,
 }
 
+impl<'a> Biplanar<'a> {
+    /// A surface in one block of memory, as a decoder MFT writes it into a sample it was given:
+    /// `rows` luma rows of `stride` bytes, then `rows / 2` (rounded up) chroma rows of the same
+    /// pitch. Errors when the block is shorter than that.
+    #[cfg_attr(not(feature = "mf-software-decode"), allow(dead_code))]
+    pub fn contiguous(block: &'a [u8], stride: usize, rows: usize) -> Result<Self, String> {
+        let luma_len = stride.checked_mul(rows).ok_or("surface size overflows")?;
+        let chroma_len = stride.checked_mul(rows.div_ceil(2)).ok_or("surface size overflows")?;
+        let total = luma_len.checked_add(chroma_len).ok_or("surface size overflows")?;
+        if stride == 0 || rows == 0 {
+            return Err("the decoded surface has no size".into());
+        }
+        let used = block.get(..total).ok_or_else(|| format!("the decoded buffer holds {} bytes, a {stride}-byte pitch and {rows} rows need {total}", block.len()))?;
+        let (luma, chroma) = used.split_at(luma_len);
+        Ok(Self { luma, chroma, stride, chroma_stride: stride, rows })
+    }
+}
+
 /// Where the picture is in the surface and how its samples are stored.
 #[derive(Clone, Copy, Debug)]
 pub struct Geometry {
@@ -165,6 +183,43 @@ mod tests {
         assert_eq!((&planes[1][..], &planes[2][..]), (&[500, 502, 510, 512][..], &[501, 503, 511, 513][..]));
     }
 
+    #[test]
+    fn a_contiguous_block_splits_into_luma_and_chroma() {
+        // 4x4 NV12 with a pitch of 6: four luma rows, two chroma rows
+        let block: Vec<u8> = (0..36).collect();
+        let b = Biplanar::contiguous(&block, 6, 4).unwrap();
+        assert_eq!((b.stride, b.chroma_stride, b.rows), (6, 6, 4));
+        assert_eq!(b.luma, &block[..24]);
+        assert_eq!(b.chroma, &block[24..36]);
+        let f = to_frame(&b, &geometry((0, 0, 4, 4), 8)).unwrap();
+        let PixelData::Yuv8 { planes, .. } = &f.data else { panic!("8-bit") };
+        assert_eq!(&planes[0][..], &[0, 1, 2, 3, 6, 7, 8, 9, 12, 13, 14, 15, 18, 19, 20, 21]);
+        assert_eq!(&planes[1][..], &[24, 26, 30, 32]);
+        assert_eq!(&planes[2][..], &[25, 27, 31, 33]);
+        // an odd number of rows has a chroma row more than half
+        assert_eq!(Biplanar::contiguous(&[0u8; 15], 3, 3).unwrap().chroma.len(), 6);
+        // a block that is too short, or a surface with no size, is an error
+        assert!(Biplanar::contiguous(&block[..35], 6, 4).is_err());
+        assert!(Biplanar::contiguous(&block, 0, 4).is_err());
+        assert!(Biplanar::contiguous(&block, 6, 0).is_err());
+        assert!(Biplanar::contiguous(&block, usize::MAX, 4).is_err());
+    }
+
+    #[test]
+    fn a_contiguous_p010_block_reads_like_a_mapped_surface() {
+        // 2x2 P010: pitch 8 bytes (4 samples of 2 bytes), two luma rows, one chroma row
+        let mut block = vec![0u8; 8 * 3];
+        for (i, s) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
+            *s = (((i as u16) + 1) << 6).to_le_bytes();
+        }
+        let b = Biplanar::contiguous(&block, 8, 2).unwrap();
+        let f = to_frame(&b, &geometry((0, 0, 2, 2), 10)).unwrap();
+        let PixelData::Yuv16 { planes, bits, .. } = &f.data else { panic!("16-bit") };
+        assert_eq!(*bits, 10);
+        assert_eq!(&planes[0][..], &[1, 2, 5, 6]);
+        assert_eq!((&planes[1][..], &planes[2][..]), (&[9][..], &[10][..]));
+    }
+
     #[test]
     fn surfaces_smaller_than_the_picture_are_errors() {
         let luma = vec![0u8; 64];
diff --git a/filmcraft/crates/platform/src/lib.rs b/filmcraft/crates/platform/src/lib.rs
index 3386ce69..3d596841 100644
--- a/filmcraft/crates/platform/src/lib.rs
+++ b/filmcraft/crates/platform/src/lib.rs
@@ -33,7 +33,7 @@
 #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
 mod annexb;
 #[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
-mod biplanar;
+pub mod biplanar;
 pub mod cursor;
 #[cfg(target_os = "macos")]
 pub mod hardware_encode;
@@ -180,7 +180,8 @@ pub fn hardware_decoder_for(entry: &filmcraft_isobmff::SampleEntry) -> bool {
     }
     #[cfg(target_os = "windows")]
     {
-        media_foundation::stream_info(entry).is_some_and(|info| media_foundation::MfDecoder::new(info).is_ok())
+        // Microsoft's software decoder (`mf-software-decode`) is not a hardware decoder
+        media_foundation::stream_info(entry).is_some_and(|info| media_foundation::MfDecoder::new(info).is_ok_and(|d| d.is_hardware()))
     }
     #[cfg(target_os = "linux")]
     {
@@ -227,7 +228,18 @@ pub fn media_foundation_factory(entry: &filmcraft_isobmff::SampleEntry) -> Optio
     }
     let info = media_foundation::stream_info(entry)?;
     match media_foundation::MfDecoder::new(info.clone()) {
-        Ok(mf) => Some(Ok(Box::new(HybridDecoder::new(Box::new(mf), entry.clone(), info)))),
+        Ok(mf) => {
+            if !mf.is_hardware() {
+                // what `perf.stats` reports as the decoder backend: the system's software decoder
+                filmcraft_codecs::hw::set_hw_backend("Media Foundation (software)");
+            }
+            let hybrid = HybridDecoder::new(Box::new(mf), entry.clone(), info);
+            // a DXVA decoder that fails mid-stream continues on Microsoft's software decoder where
+            // FilmCraft has no decoder of its own for the stream
+            #[cfg(feature = "mf-software-decode")]
+            let hybrid = hybrid.with_fallback(media_foundation_software);
+            Some(Ok(Box::new(hybrid)))
+        }
         Err(why) => {
             log::info!("hardware decoding declined for {} video: {why}", entry.codec.name());
             filmcraft_codecs::hw::note_hw_declined();
@@ -236,6 +248,13 @@ pub fn media_foundation_factory(entry: &filmcraft_isobmff::SampleEntry) -> Optio
     }
 }
 
+/// The decoder a failed DXVA decoder continues with ([`HybridDecoder::with_fallback`]): Microsoft's
+/// software decoder MFT for the same stream.
+#[cfg(all(target_os = "windows", feature = "mf-software-decode"))]
+fn media_foundation_software(_entry: &filmcraft_isobmff::SampleEntry, info: &filmcraft_codecs::hw::StreamInfo) -> filmcraft_codecs::Result<Box<dyn filmcraft_codecs::VideoDecoder>> {
+    media_foundation::MfDecoder::software(info.clone()).map(|d| Box::new(d) as Box<dyn filmcraft_codecs::VideoDecoder>).map_err(filmcraft_codecs::CodecError::Decode)
+}
+
 /// The VA-API factory: a [`HybridDecoder`] around [`vaapi::VaDecoder`] for H.264 and HEVC
 /// streams this system's VA-API driver decodes, `None` otherwise (other codecs keep the software
 /// decoders).
diff --git a/filmcraft/crates/platform/src/media_foundation.rs b/filmcraft/crates/platform/src/media_foundation.rs
index 9a816418..5259c757 100644
--- a/filmcraft/crates/platform/src/media_foundation.rs
+++ b/filmcraft/crates/platform/src/media_foundation.rs
@@ -116,7 +116,9 @@ pub struct MfDecoder {
     format: SurfaceFormat,
     geometry: Geometry,
     api: &'static MfApi,
-    gpu: Arc<Gpu>,
+    /// The Direct3D device the decoder works on. `None` for the software decoder
+    /// (`mf-software-decode`), which decodes in system memory.
+    gpu: Option<Arc<Gpu>>,
     /// `None` only after a failed reset: made again on the next sample.
     mft: Option<Mft>,
     readback: Readback,
@@ -137,17 +139,33 @@ pub struct MfDecoder {
     /// Test hook: fail every decode once this many samples were fed.
     fail_after: Option<u64>,
     fed: u64,
-    name: &'static str,
+    name: String,
     timings: Timings,
 }
 
 impl MfDecoder {
     /// A decoder for the stream, or why Media Foundation does not take it (unsupported format, no
     /// DXVA decoder for it on the GPU, no Direct3D-aware decoder MFT).
+    ///
+    /// With the `mf-software-decode` feature, a stream the GPU's DXVA decoder does not take (or a
+    /// machine with no Direct3D 11 video device) goes to Microsoft's software decoder instead, and
+    /// the log and [`MfDecoder::name`] say so.
     pub fn new(stream: impl Into<Stream>) -> std::result::Result<Self, String> {
         let stream = stream.into();
         let plan = stream.plan()?;
         let api = mft::api()?;
+        let hardware = Self::on_gpu(api, &stream, &plan);
+        #[cfg(feature = "mf-software-decode")]
+        let hardware = hardware.or_else(|why| {
+            let software = Self::in_software(api, &stream, &plan).map_err(|soft| format!("{why}; software decoding: {soft}"))?;
+            log::info!("software decoding: {} (DXVA is not available: {why})", software.mft_name());
+            Ok(software)
+        });
+        hardware
+    }
+
+    /// The decoder on the GPU's DXVA decoder, or why it cannot be had.
+    fn on_gpu(api: &'static MfApi, stream: &Stream, plan: &stream::Plan) -> std::result::Result<Self, String> {
         let gpu = Gpu::shared(api)?;
         gpu.supports(plan.profile, plan.format, plan.size)?;
         let format = plan.format;
@@ -155,13 +173,50 @@ impl MfDecoder {
         log::info!("hardware decoding: {} on {}", mft.name(), gpu.name());
         let geometry = stream.first_geometry(format);
         Ok(Self {
-            name: stream.name(),
+            name: stream.name().to_string(),
             info: stream.info(),
             geometry,
-            stream,
+            stream: stream.clone(),
+            format,
+            api,
+            gpu: Some(gpu),
+            mft: Some(mft),
+            readback: Readback::default(),
+            in_flight: Vec::new(),
+            need_headers: true,
+            skip_rasl: false,
+            first: true,
+            size_checked: false,
+            drained: false,
+            fail_after: None,
+            fed: 0,
+            timings: Timings::default(),
+        })
+    }
+
+    /// The decoder on Microsoft's software decoder MFT only, whatever the GPU offers: what a DXVA
+    /// decoder that failed is replaced with.
+    #[cfg(feature = "mf-software-decode")]
+    pub fn software(stream: impl Into<Stream>) -> std::result::Result<Self, String> {
+        let stream = stream.into();
+        let plan = stream.plan()?;
+        let api = mft::api()?;
+        Self::in_software(api, &stream, &plan)
+    }
+
+    /// The decoder on Microsoft's software decoder MFT: no Direct3D device, pictures in system memory.
+    #[cfg(feature = "mf-software-decode")]
+    fn in_software(api: &'static MfApi, stream: &Stream, plan: &stream::Plan) -> std::result::Result<Self, String> {
+        let format = plan.format;
+        let mft = Mft::new_software(api, &stream.spec(format))?;
+        Ok(Self {
+            name: format!("{} (software)", stream.name()),
+            info: stream.info(),
+            geometry: stream.first_geometry(format),
+            stream: stream.clone(),
             format,
             api,
-            gpu,
+            gpu: None,
             mft: Some(mft),
             readback: Readback::default(),
             in_flight: Vec::new(),
@@ -176,6 +231,12 @@ impl MfDecoder {
         })
     }
 
+    /// Whether the decoder runs on the GPU's video decoder (DXVA). False for Microsoft's software
+    /// decoder (`mf-software-decode`), which is the system's decoder but not hardware.
+    pub fn is_hardware(&self) -> bool {
+        self.gpu.is_some()
+    }
+
     /// Test hook: from the `n`-th sample on, every decode fails as a lost device would.
     pub fn fail_after(&mut self, n: u64) {
         self.fail_after = Some(n);
@@ -218,7 +279,7 @@ impl MfDecoder {
     fn collect(&mut self, out: &mut Vec<DecodedFrame>) -> std::result::Result<(), String> {
         for _ in 0..MAX_OUTPUTS_PER_CALL {
             let Some(mft) = self.mft.as_ref() else { return Ok(()) };
-            match mft.poll()? {
+            match mft.poll(self.api)? {
                 Poll::NeedInput => return Ok(()),
                 Poll::FormatChanged => self.size_checked = false,
                 Poll::Frame(sample, t) => {
@@ -227,12 +288,19 @@ impl MfDecoder {
                     }
                     let geometry = self.geometry;
                     let (t0, mut convert) = (Instant::now(), Duration::ZERO);
-                    let frame = self.readback.read(&self.gpu, &sample, self.format, |b| {
+                    let mut to_planar = |b: &biplanar::Biplanar| {
                         let c0 = Instant::now();
                         let f = biplanar::to_frame(b, &geometry);
                         convert = c0.elapsed();
                         f
-                    })?;
+                    };
+                    let frame = match &self.gpu {
+                        Some(gpu) => self.readback.read(gpu, &sample, self.format, &mut to_planar)?,
+                        #[cfg(feature = "mf-software-decode")]
+                        None => self.mft.as_ref().ok_or("no decoder")?.read_software(&sample, &mut to_planar)?,
+                        #[cfg(not(feature = "mf-software-decode"))]
+                        None => return Err("no Direct3D device".into()),
+                    };
                     self.timings.frames += 1;
                     self.timings.convert += convert;
                     self.timings.readback += t0.elapsed().saturating_sub(convert);
@@ -304,14 +372,24 @@ impl VideoDecoder for MfDecoder {
         }
         let annex_b = self.stream.input(sample, self.need_headers).map_err(CodecError::Decode)?;
         if self.mft.is_none() {
-            let mft = Mft::new(self.api, &self.gpu, &self.stream.spec(self.format)).map_err(CodecError::Decode)?;
+            let spec = self.stream.spec(self.format);
+            let made = match &self.gpu {
+                Some(gpu) => Mft::new(self.api, gpu, &spec),
+                #[cfg(feature = "mf-software-decode")]
+                None => Mft::new_software(self.api, &spec),
+                #[cfg(not(feature = "mf-software-decode"))]
+                None => Err("no Direct3D device".into()),
+            };
+            let mft = made.map_err(CodecError::Decode)?;
             self.mft = Some(mft);
             self.size_checked = false;
             self.need_headers = true;
         }
         let (t0, spent) = (Instant::now(), self.timings.readback + self.timings.convert);
         let r = self.feed(&annex_b, pts).map_err(|e| {
-            self.gpu.note_failure();
+            if let Some(gpu) = &self.gpu {
+                gpu.note_failure();
+            }
             CodecError::Decode(e)
         });
         let copying = (self.timings.readback + self.timings.convert).saturating_sub(spent);
@@ -349,7 +427,7 @@ impl VideoDecoder for MfDecoder {
     }
 
     fn name(&self) -> &str {
-        self.name
+        &self.name
     }
 
     fn is_random_access(&self, sample: &[u8]) -> Option<bool> {
diff --git a/filmcraft/crates/platform/src/media_foundation/mft.rs b/filmcraft/crates/platform/src/media_foundation/mft.rs
index 5049b695..f53e2e74 100644
--- a/filmcraft/crates/platform/src/media_foundation/mft.rs
+++ b/filmcraft/crates/platform/src/media_foundation/mft.rs
@@ -27,10 +27,15 @@ use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_
 use windows::core::{GUID, HRESULT, Interface, PCSTR, w};
 
 use super::gpu::{Gpu, SurfaceFormat, ensure_com};
+#[cfg(feature = "mf-software-decode")]
+use crate::biplanar::Biplanar;
+#[cfg(feature = "mf-software-decode")]
+use windows::Win32::Media::MediaFoundation::{IMF2DBuffer, MF_MT_DEFAULT_STRIDE};
 
 type StartupFn = unsafe extern "system" fn(u32, u32) -> HRESULT;
 type CreateFn = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
 type CreateBufferFn = unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT;
+type CreateAlignedBufferFn = unsafe extern "system" fn(u32, u32, *mut *mut c_void) -> HRESULT;
 type CreateManagerFn = unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT;
 type EnumFn = unsafe extern "system" fn(GUID, u32, *const MFT_REGISTER_TYPE_INFO, *const MFT_REGISTER_TYPE_INFO, *mut *mut *mut c_void, *mut u32) -> HRESULT;
 
@@ -39,6 +44,8 @@ pub struct MfApi {
     create_media_type: CreateFn,
     create_sample: CreateFn,
     create_memory_buffer: CreateBufferFn,
+    #[cfg_attr(not(feature = "mf-software-decode"), allow(dead_code))]
+    create_aligned_buffer: CreateAlignedBufferFn,
     create_manager: CreateManagerFn,
     enum_transforms: EnumFn,
 }
@@ -72,7 +79,7 @@ fn load() -> Result<MfApi, String> {
         unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.map_err(|_| "Media Foundation is not installed".to_string())?;
     // SAFETY: each symbol is looked up with the signature Microsoft documents for it
     // (MFStartup, MFCreateMediaType, MFCreateSample, MFCreateMemoryBuffer,
-    // MFCreateDXGIDeviceManager, MFTEnumEx).
+    // MFCreateAlignedMemoryBuffer, MFCreateDXGIDeviceManager, MFTEnumEx).
     let (startup, api) = unsafe {
         (
             symbol::<StartupFn>(module, PCSTR(c"MFStartup".as_ptr().cast()))?,
@@ -80,6 +87,7 @@ fn load() -> Result<MfApi, String> {
                 create_media_type: symbol(module, PCSTR(c"MFCreateMediaType".as_ptr().cast()))?,
                 create_sample: symbol(module, PCSTR(c"MFCreateSample".as_ptr().cast()))?,
                 create_memory_buffer: symbol(module, PCSTR(c"MFCreateMemoryBuffer".as_ptr().cast()))?,
+                create_aligned_buffer: symbol(module, PCSTR(c"MFCreateAlignedMemoryBuffer".as_ptr().cast()))?,
                 create_manager: symbol(module, PCSTR(c"MFCreateDXGIDeviceManager".as_ptr().cast()))?,
                 enum_transforms: symbol(module, PCSTR(c"MFTEnumEx".as_ptr().cast()))?,
             },
@@ -150,10 +158,29 @@ impl MfApi {
         Ok(sample)
     }
 
+    /// An empty output sample with room for `size` bytes, aligned as the decoder asked.
+    #[cfg(feature = "mf-software-decode")]
+    fn empty_sample(&self, size: u32, alignment: u32) -> Result<IMFSample, String> {
+        let mut raw = std::ptr::null_mut();
+        // SAFETY: the out-pointer refers to a live local. The alignment argument is the alignment
+        // minus one (`MF_16_BYTE_ALIGNMENT` is 15), and 0 means none.
+        let hr = unsafe { (self.create_aligned_buffer)(size, alignment.saturating_sub(1), &mut raw) };
+        let buffer: IMFMediaBuffer = made(hr, raw, "MFCreateAlignedMemoryBuffer")?;
+        let mut raw = std::ptr::null_mut();
+        // SAFETY: the out-pointer refers to a live local.
+        let hr = unsafe { (self.create_sample)(&mut raw) };
+        let sample: IMFSample = made(hr, raw, "MFCreateSample")?;
+        // SAFETY: plain COM calls on live interfaces.
+        unsafe { sample.AddBuffer(&buffer) }.map_err(|e| format!("cannot add the output buffer: {e}"))?;
+        Ok(sample)
+    }
+
     /// The decoder MFTs taking input of `subtype`, hardware ones first, as activation objects.
-    fn decoders(&self, subtype: GUID) -> Result<Vec<IMFActivate>, String> {
+    /// With `software_only`, only the synchronous software ones (the decoders that need no GPU).
+    fn decoders(&self, subtype: GUID, software_only: bool) -> Result<Vec<IMFActivate>, String> {
         let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype };
-        let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_ASYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
+        let kinds = if software_only { MFT_ENUM_FLAG_SYNCMFT.0 } else { MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_ASYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0 };
+        let flags = MFT_ENUM_FLAG(kinds | MFT_ENUM_FLAG_SORTANDFILTER.0);
         let (mut list, mut count) = (std::ptr::null_mut::<*mut c_void>(), 0u32);
         // SAFETY: the type info and the out-pointers refer to live locals.
         let hr = unsafe { (self.enum_transforms)(MFT_CATEGORY_VIDEO_DECODER, flags.0 as u32, &input, std::ptr::null(), &mut list, &mut count) };
@@ -210,11 +237,16 @@ pub struct Spec {
     pub attrs: Vec<(GUID, Attr)>,
 }
 
-/// A Direct3D-aware decoder MFT, configured for one stream.
+/// A decoder MFT configured for one stream: a Direct3D-aware one (DXVA), or with the
+/// `mf-software-decode` feature a software one.
 pub struct Mft {
     transform: IMFTransform,
     format: SurfaceFormat,
     name: String,
+    /// Software decoding: the decoder does not provide its output samples, [`Mft::poll`] gives it
+    /// one to fill in system memory.
+    #[cfg_attr(not(feature = "mf-software-decode"), allow(dead_code))]
+    allocate: bool,
 }
 
 // SAFETY: the decoder MFTs are free-threaded COM objects (they are used from the frame workers'
@@ -227,7 +259,7 @@ impl Mft {
     /// synchronous decoder MFT takes the stream.
     pub fn new(api: &MfApi, gpu: &Gpu, spec: &Spec) -> Result<Mft, String> {
         ensure_com()?;
-        let candidates = api.decoders(spec.subtype)?;
+        let candidates = api.decoders(spec.subtype, false)?;
         if candidates.is_empty() {
             return Err(format!("no {} decoder MFT{}", spec.label, spec.missing));
         }
@@ -242,7 +274,7 @@ impl Mft {
     }
 
     fn configure(api: &MfApi, gpu: &Gpu, activate: &IMFActivate, spec: &Spec) -> Result<Mft, String> {
-        let (size, format) = (spec.size, spec.format);
+        let format = spec.format;
         let name = friendly_name(activate).unwrap_or_else(|| "a decoder MFT".into());
         // SAFETY: plain COM calls on live interfaces.
         let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(|e| format!("{name}: cannot be created: {e}"))?;
@@ -260,7 +292,136 @@ impl Mft {
                 .ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager_param())
                 .map_err(|e| format!("{name}: refused the Direct3D device manager: {e}"))?;
         }
-        let mft = Mft { transform, format, name };
+        let mft = Mft { transform, format, name, allocate: false };
+        mft.set_input(api, spec)?;
+        mft.select_output()?;
+        // SAFETY: plain COM calls on live interfaces.
+        unsafe {
+            let info = mft.transform.GetOutputStreamInfo(0).map_err(|e| format!("{}: no output stream info: {e}", mft.name))?;
+            if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
+                return Err(format!("{}: does not provide Direct3D output samples", mft.name));
+            }
+            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|e| e.to_string())?;
+            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|e| e.to_string())?;
+        }
+        Ok(mft)
+    }
+
+    /// Create a synchronous software decoder for `spec`: no Direct3D device manager, so the
+    /// decoder works in system memory and fills samples this module gives it (DXVA is not used).
+    /// Errors when no such decoder takes the stream.
+    #[cfg(feature = "mf-software-decode")]
+    pub fn new_software(api: &MfApi, spec: &Spec) -> Result<Mft, String> {
+        ensure_com()?;
+        let candidates = api.decoders(spec.subtype, true)?;
+        if candidates.is_empty() {
+            return Err(format!("no software {} decoder MFT{}", spec.label, spec.missing));
+        }
+        let mut reasons = Vec::new();
+        for a in candidates {
+            match Self::configure_software(api, &a, spec) {
+                Ok(m) => return Ok(m),
+                Err(e) => reasons.push(e),
+            }
+        }
+        Err(reasons.join("; "))
+    }
+
+    #[cfg(feature = "mf-software-decode")]
+    fn configure_software(api: &MfApi, activate: &IMFActivate, spec: &Spec) -> Result<Mft, String> {
+        let name = friendly_name(activate).unwrap_or_else(|| "a decoder MFT".into());
+        // SAFETY: plain COM calls on live interfaces.
+        let transform: IMFTransform = unsafe { activate.ActivateObject() }.map_err(|e| format!("{name}: cannot be created: {e}"))?;
+        // SAFETY: plain COM calls on live interfaces.
+        unsafe {
+            let attrs = transform.GetAttributes().map_err(|e| format!("{name}: no attributes: {e}"))?;
+            if attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
+                return Err(format!("{name}: asynchronous decoder MFTs are not supported"));
+            }
+        }
+        let mut mft = Mft { transform, format: spec.format, name, allocate: false };
+        mft.set_input(api, spec)?;
+        mft.select_output()?;
+        // SAFETY: plain COM calls on live interfaces.
+        unsafe {
+            let info = mft.transform.GetOutputStreamInfo(0).map_err(|e| format!("{}: no output stream info: {e}", mft.name))?;
+            mft.allocate = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0;
+            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|e| e.to_string())?;
+            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|e| e.to_string())?;
+        }
+        Ok(mft)
+    }
+
+    /// The row pitch and row count of a software decoder's output pictures, from its output type:
+    /// the stride it declares (or the frame width in bytes) and the frame height.
+    #[cfg(feature = "mf-software-decode")]
+    fn output_layout(&self) -> Result<(usize, usize), String> {
+        // SAFETY: plain COM calls on live interfaces.
+        let (packed, stride) = unsafe {
+            let t = self.transform.GetOutputCurrentType(0).map_err(|e| format!("{}: no output type: {e}", self.name))?;
+            (t.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|e| format!("{}: the output type has no frame size: {e}", self.name))?, t.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok())
+        };
+        let (width, rows) = ((packed >> 32) as usize, (packed & 0xFFFF_FFFF) as usize);
+        // the stride attribute holds a signed value; a bottom-up picture does not occur in NV12 / P010
+        let stride = match stride.map(|s| s as i32) {
+            Some(s) if s > 0 => s as usize,
+            Some(s) if s < 0 => return Err(format!("{}: bottom-up output is not supported", self.name)),
+            _ => width * if self.format == SurfaceFormat::P010 { 2 } else { 1 },
+        };
+        Ok((stride, rows))
+    }
+
+    /// The picture of a system-memory output sample, as a mapped biplanar surface for `f`. The
+    /// sample's buffer is read through `IMF2DBuffer` when it has one (the pitch comes from the
+    /// buffer), else as one block with the stride of the output type.
+    #[cfg(feature = "mf-software-decode")]
+    pub fn read_software<R>(&self, sample: &IMFSample, f: impl FnOnce(&Biplanar) -> Result<R, String>) -> Result<R, String> {
+        use windows::core::Interface as _;
+        let (type_stride, rows) = self.output_layout()?;
+        // SAFETY: plain COM call on a live interface.
+        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| format!("{}: the output sample has no buffer: {e}", self.name))?;
+        if let Ok(flat) = buffer.cast::<IMF2DBuffer>() {
+            let (mut first, mut pitch) = (std::ptr::null_mut::<u8>(), 0i32);
+            // SAFETY: both out-pointers refer to live locals.
+            unsafe { flat.Lock2D(&mut first, &mut pitch) }.map_err(|e| format!("{}: cannot lock the output buffer: {e}", self.name))?;
+            let result = (|| {
+                let pitch = usize::try_from(pitch).ok().filter(|p| *p > 0).ok_or_else(|| format!("{}: the output buffer has a pitch of {pitch}", self.name))?;
+                // SAFETY: plain COM call on a live interface.
+                let len = unsafe { flat.GetContiguousLength() }.map_err(|e| format!("{}: no buffer length: {e}", self.name))? as usize;
+                if first.is_null() {
+                    return Err(format!("{}: the output buffer is not mapped", self.name));
+                }
+                let len = len.min(pitch.saturating_mul(rows).saturating_mul(2));
+                // SAFETY: `Lock2D` mapped the buffer's contiguous memory at `first`, `len` bytes
+                // of it (`GetContiguousLength`), valid until `Unlock2D`, which runs after `f`.
+                let block = unsafe { std::slice::from_raw_parts(first as *const u8, len) };
+                f(&Biplanar::contiguous(block, pitch, rows)?)
+            })();
+            // SAFETY: the buffer was locked above and nothing borrowed from it outlives `result`.
+            let _ = unsafe { flat.Unlock2D() };
+            return result;
+        }
+        let (mut first, mut max, mut current) = (std::ptr::null_mut::<u8>(), 0u32, 0u32);
+        // SAFETY: the out-pointers refer to live locals.
+        unsafe { buffer.Lock(&mut first, Some(&mut max), Some(&mut current)) }.map_err(|e| format!("{}: cannot lock the output buffer: {e}", self.name))?;
+        let result = (|| {
+            if first.is_null() {
+                return Err(format!("{}: the output buffer is not mapped", self.name));
+            }
+            let len = if current > 0 { current } else { max } as usize;
+            // SAFETY: `Lock` mapped `max >= current` bytes at `first`, valid until `Unlock`, which
+            // runs after `f`.
+            let block = unsafe { std::slice::from_raw_parts(first as *const u8, len) };
+            f(&Biplanar::contiguous(block, type_stride, rows)?)
+        })();
+        // SAFETY: the buffer was locked above and nothing borrowed from it outlives `result`.
+        let _ = unsafe { buffer.Unlock() };
+        result
+    }
+
+    /// Give the decoder the stream's input type.
+    fn set_input(&self, api: &MfApi, spec: &Spec) -> Result<(), String> {
+        let size = spec.size;
         let input = api.media_type()?;
         // SAFETY: plain COM calls on live interfaces.
         unsafe {
@@ -275,19 +436,9 @@ impl Mft {
                 }
                 .map_err(|e| e.to_string())?;
             }
-            mft.transform.SetInputType(0, &input, 0).map_err(|e| format!("{}: does not take this stream: {e}", mft.name))?;
-        }
-        mft.select_output()?;
-        // SAFETY: plain COM calls on live interfaces.
-        unsafe {
-            let info = mft.transform.GetOutputStreamInfo(0).map_err(|e| format!("{}: no output stream info: {e}", mft.name))?;
-            if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 == 0 {
-                return Err(format!("{}: does not provide Direct3D output samples", mft.name));
-            }
-            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).map_err(|e| e.to_string())?;
-            mft.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).map_err(|e| e.to_string())?;
+            self.transform.SetInputType(0, &input, 0).map_err(|e| format!("{}: does not take this stream: {e}", self.name))?;
         }
-        Ok(mft)
+        Ok(())
     }
 
     /// Pick the decoder's NV12 / P010 output type.
@@ -352,11 +503,20 @@ impl Mft {
     }
 
     /// Ask the decoder for its next picture.
-    pub fn poll(&self) -> Result<Poll, String> {
-        let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(None), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
+    pub fn poll(&self, api: &MfApi) -> Result<Poll, String> {
+        // a Direct3D decoder provides its sample; a software one is given an empty one to fill
+        #[cfg(feature = "mf-software-decode")]
+        let given = if self.allocate { Some(self.empty_output(api)?) } else { None };
+        #[cfg(not(feature = "mf-software-decode"))]
+        let given: Option<IMFSample> = {
+            let _ = api;
+            None
+        };
+        let mut out = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(given), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
         let mut status = 0u32;
-        // SAFETY: one output buffer descriptor with no sample (the decoder provides its own, as
-        // checked at creation) and a live status out-pointer.
+        // SAFETY: one output buffer descriptor, with no sample (the decoder provides its own, as
+        // checked at creation) or an empty one of the size the decoder asked for, and a live
+        // status out-pointer.
         let r = unsafe { self.transform.ProcessOutput(0, &mut out, &mut status) };
         // SAFETY: the descriptor's fields were initialised above and are only taken once; the
         // decoder may have filled them in even on failure, and dropping them releases the
@@ -378,6 +538,14 @@ impl Mft {
         }
     }
 
+    /// An empty sample of the size and alignment the decoder asks for its next picture.
+    #[cfg(feature = "mf-software-decode")]
+    fn empty_output(&self, api: &MfApi) -> Result<IMFSample, String> {
+        // SAFETY: plain COM call on a live interface.
+        let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(|e| format!("{}: no output stream info: {e}", self.name))?;
+        api.empty_sample(info.cbSize, info.cbAlignment)
+    }
+
     /// Start draining: [`Mft::poll`] returns the pictures held back, then `NeedInput`.
     pub fn drain(&self) -> Result<(), String> {
         // SAFETY: plain COM call on a live interface.
@@ -397,7 +565,7 @@ impl Mft {
 /// One line per decoder MFT taking `subtype` (name, synchronous or not, Direct3D-aware or not):
 /// diagnostics.
 pub fn describe(api: &MfApi, subtype: GUID) -> Vec<String> {
-    let Ok(list) = api.decoders(subtype) else { return vec!["enumeration failed".into()] };
+    let Ok(list) = api.decoders(subtype, false) else { return vec!["enumeration failed".into()] };
     list.iter()
         .map(|a| {
             let name = friendly_name(a).unwrap_or_else(|| "?".into());
```
<!-- end patch 20 -->

## 21. filmcraft-export: register_format_gate

`register_format_gate(format, gate)` lets a host say a format cannot be made on this machine. `Format::compiled` is now the build's answer and every gate's answer, so the export screen and the queue leave the format out. Margin registers a gate for H.264 on Windows that is false when Windows has no H.264 or AAC encoder, so the screen does not list H.264 MP4 and a queued export is refused by name instead of failing later. With no gate registered nothing changes.

<!-- patch 21 -->
Changed: 3 files, +28 -3 lines.

```diff
diff --git a/filmcraft/crates/export/src/format.rs b/filmcraft/crates/export/src/format.rs
index db0c9c9f..b3b13456 100644
--- a/filmcraft/crates/export/src/format.rs
+++ b/filmcraft/crates/export/src/format.rs
@@ -226,12 +226,14 @@ impl Format {
     /// and `dnx` features, and MXF is offered only where it can carry one of them. Every other
     /// format is compiled in (H.265 and AV1 still need a hardware encoder, see [`available`]).
     pub fn compiled(self) -> bool {
-        match self {
+        let built = match self {
             Format::ProRes => cfg!(feature = "prores"),
             Format::DnxHr => cfg!(feature = "dnx"),
             Format::MxfOp1a | Format::MxfOpAtom => cfg!(feature = "prores") || cfg!(feature = "dnx"),
             _ => true,
-        }
+        };
+        // a host that encodes through the operating system can say the system has no encoder for it
+        built && super::registry::gates_allow(self)
     }
     pub const ALL: [Format; 22] = [
         Format::H264,
diff --git a/filmcraft/crates/export/src/lib.rs b/filmcraft/crates/export/src/lib.rs
index 9a6a133b..6d99eec9 100644
--- a/filmcraft/crates/export/src/lib.rs
+++ b/filmcraft/crates/export/src/lib.rs
@@ -71,7 +71,7 @@ pub(crate) use registry::reset_frame_renderers_for_tests;
 pub use registry::{
     AudioEncoder, AudioEncoderFactory, EncodedPacket, EncoderFactory, EncoderFrame, FrameRenderer, FrameRendererFactory, PrepareAhead, VideoEncoder, available,
     encoder_registered, frame_renderer_registered, hdr_available, idle_renderer_count, register_audio_encoder, register_background_thread_start,
-    register_encoder, register_format_probe, register_frame_renderer, register_hdr_probe, release_idle_renderers,
+    register_encoder, register_format_gate, register_format_probe, register_frame_renderer, register_hdr_probe, release_idle_renderers,
 };
 use registry::{audio_factories, video_factories};
 pub(crate) use registry::{keep_idle_renderers, take_frame_renderer};
diff --git a/filmcraft/crates/export/src/registry.rs b/filmcraft/crates/export/src/registry.rs
index ed9ab0f7..48260648 100644
--- a/filmcraft/crates/export/src/registry.rs
+++ b/filmcraft/crates/export/src/registry.rs
@@ -277,6 +277,29 @@ pub fn register_format_probe(format: Format, probe: fn() -> bool) {
     }
 }
 
+fn format_gates() -> &'static RwLock<Vec<FormatProbe>> {
+    static G: OnceLock<RwLock<Vec<FormatProbe>>> = OnceLock::new();
+    G.get_or_init(|| RwLock::new(Vec::new()))
+}
+
+/// Say that `format` can be exported only where `gate` is true: [`Format::compiled`] is false for it
+/// otherwise, so the export screen does not list it. For a host whose encoder is the operating
+/// system's and may be missing (a Windows without Media Foundation). `gate` runs on every call of
+/// `compiled`, so it should cache its answer. Registering the same gate twice is harmless.
+pub fn register_format_gate(format: Format, gate: fn() -> bool) {
+    let mut g = format_gates().write().unwrap_or_else(PoisonError::into_inner);
+    if !g.iter().any(|(f, p)| *f == format && std::ptr::fn_addr_eq(*p, gate)) {
+        g.push((format, gate));
+    }
+}
+
+/// Whether every gate registered for `format` is open (true with none).
+pub(crate) fn gates_allow(format: Format) -> bool {
+    // the gates run outside the lock
+    let gates: Vec<fn() -> bool> = format_gates().read().unwrap_or_else(PoisonError::into_inner).iter().filter(|(f, _)| *f == format).map(|(_, g)| *g).collect();
+    gates.into_iter().all(|g| g())
+}
+
 fn background_thread_hook() -> &'static RwLock<Option<fn()>> {
     static H: OnceLock<RwLock<Option<fn()>>> = OnceLock::new();
     H.get_or_init(|| RwLock::new(None))
```
<!-- end patch 21 -->

## 22. filmcraft-codecs: HostAacDecoder::lag

Microsoft's AAC decoder returns each access unit's samples with the next unit, so the first unit gives no samples and every later one gives the samples of the unit before. The MP4 reader places a packet's samples at that packet's own time, so the sound played one unit late: 1024 samples, 21 ms at 48 kHz, and an export would write that shift into the new file. `HostAacDecoder::lag` (default `0`) tells the reader how many units the decoder runs behind, and the reader feeds packet `n + lag` to get packet `n`, also after a seek, where it primes with the packets before. The last `lag` packets of a file then have no samples. Decoders that return a unit's samples at once read as before.

<!-- patch 22 -->
Changed: 2 files, +29 -4 lines.

```diff
diff --git a/filmcraft/crates/codecs/src/audio.rs b/filmcraft/crates/codecs/src/audio.rs
index acc3505b..ab52433d 100644
--- a/filmcraft/crates/codecs/src/audio.rs
+++ b/filmcraft/crates/codecs/src/audio.rs
@@ -89,6 +89,12 @@ pub trait HostAacDecoder: Send {
     fn decode(&mut self, access_unit: &[u8]) -> Result<Vec<Vec<f32>>>;
     /// Forget the signal state, after a seek. The stream's configuration stays.
     fn reset(&mut self);
+    /// How many access units the decoder runs behind: the samples of unit `n` come out of the call
+    /// that decodes unit `n + lag`. Most decoders return a unit's samples at once and keep the
+    /// default of `0`. A reader that wants unit `n`'s samples feeds the units up to `n + lag`.
+    fn lag(&self) -> usize {
+        0
+    }
 }
 
 /// Builds a [`HostAacDecoder`] for an `AudioSpecificConfig` whose stream plays at `output_rate`
@@ -414,6 +420,13 @@ impl PacketDecoder {
         self.channels = out.len();
         Ok(out)
     }
+    /// How many packets this decoder runs behind (see [`HostAacDecoder::lag`]); `0` for all others.
+    pub fn lag(&self) -> usize {
+        match &self.inner {
+            Inner::HostAac { dec, .. } => dec.lag(),
+            _ => 0,
+        }
+    }
     pub fn reset(&mut self) {
         match &mut self.inner {
             // craft-audio's reset clears the overlap, noise and SBR signal state but keeps the
diff --git a/filmcraft/crates/codecs/src/mp4.rs b/filmcraft/crates/codecs/src/mp4.rs
index d64eb8a3..77e8a24e 100644
--- a/filmcraft/crates/codecs/src/mp4.rs
+++ b/filmcraft/crates/codecs/src/mp4.rs
@@ -440,9 +440,13 @@ impl Mp4Source {
                 if st.decoder.is_none() {
                     st.decoder = Some(PacketDecoder::for_isobmff(c, ainfo.sample_rate)?);
                 }
+                // A decoder that runs `lag` packets behind returns packet `i`'s samples when it is
+                // fed packet `i + lag`, so that is the packet to feed.
+                let lag = st.decoder.as_ref().map_or(0, PacketDecoder::lag);
+                let fed = i + lag;
                 // Non-sequential access: reset and prime with the preceding packets (codec pre-roll:
                 // one packet, or `OPUS_PRE_ROLL` worth for Opus).
-                if st.last_decoded.is_none_or(|l| l + 1 != i) {
+                if st.last_decoded.is_none_or(|l| l + 1 != fed) {
                     let d = st.decoder.as_mut().ok_or_else(|| CodecError::Decode("no audio decoder".into()))?;
                     d.reset();
                     let from = if a.preroll > 0 {
@@ -450,14 +454,22 @@ impl Mp4Source {
                     } else {
                         i.saturating_sub(1)
                     };
-                    for j in from..i {
+                    for j in from..fed {
                         if let Ok(prev) = self.read(ti, j) {
                             let _ = d.decode(&prev, 0);
                         }
                     }
                 }
-                let result = st.decoder.as_mut().ok_or_else(|| CodecError::Decode("no audio decoder".into()))?.decode(&data, pk_start.max(0) as u64);
-                st.last_decoded = Some(i);
+                // (past the last packet there is nothing to feed: the last `lag` packets stay silent)
+                let result = if lag > 0 && fed >= track.samples.len() {
+                    Ok(Vec::new())
+                } else {
+                    let fed_start = a.starts.get(fed).copied().unwrap_or(pk_start);
+                    let fed_data = if lag == 0 { data } else { self.read(ti, fed)? };
+                    let r = st.decoder.as_mut().ok_or_else(|| CodecError::Decode("no audio decoder".into()))?.decode(&fed_data, fed_start.max(0) as u64);
+                    st.last_decoded = Some(fed);
+                    r
+                };
                 match result {
                     Ok(samples) => (samples, false),
                     Err(_) => (Vec::new(), true),
```
<!-- end patch 22 -->

## 23. Margin's default for the Windows software decoder

`filmcraft-platform` has `default = ["mf-software-decode"]`. This is the last patch, as the defaults patches are meant to be, and it is a separate commit so that reverting it makes `scripts/check-codecs.sh features` fail on the Windows target (the positive control for that check).

<!-- patch 23 -->
Changed: 1 files, +1 -1 lines.

```diff
diff --git a/filmcraft/crates/platform/Cargo.toml b/filmcraft/crates/platform/Cargo.toml
index 05fa840f..eccd20a1 100644
--- a/filmcraft/crates/platform/Cargo.toml
+++ b/filmcraft/crates/platform/Cargo.toml
@@ -25,7 +25,7 @@ undocumented_unsafe_blocks = "deny"
 [features]
 # Ask VideoToolbox for a hardware decoder and fail the stream when it has none, so that FilmCraft's
 # own decoder takes over. Off, VideoToolbox may use its own software decoder instead.
-default = []
+default = ["mf-software-decode"]
 vt-require-hardware = []
 # Windows: when no Direct3D-aware decoder MFT takes a stream (no GPU video decoder, a virtual
 # machine, Windows Server), decode it with Microsoft's synchronous software decoder MFT, in system
```
<!-- end patch 23 -->

## 24. filmcraft-platform: register_software_fallback

On Linux the VA-API and NVDEC decoders take a stream when the driver has a decoder for its profile. A driver can still fail in the middle of a stream, and the build has no software H.264 or HEVC decoder of its own, so the hybrid decoder of patch 19 had nothing to continue with. `register_software_fallback` takes a factory with the signature `HybridDecoder::with_fallback` uses, and `vaapi_factory` and `nvdec_factory` wrap their decoder with it. Margin registers its GStreamer decoder there. With nothing registered the behaviour is unchanged. The change is Linux only, so macOS and Windows are untouched.

<!-- patch 24 -->
Changed: 1 files, +26 -2 lines.

```diff
diff --git a/filmcraft/crates/platform/src/lib.rs b/filmcraft/crates/platform/src/lib.rs
index 3d596841..deaa1a68 100644
--- a/filmcraft/crates/platform/src/lib.rs
+++ b/filmcraft/crates/platform/src/lib.rs
@@ -255,6 +255,30 @@ fn media_foundation_software(_entry: &filmcraft_isobmff::SampleEntry, info: &fil
     media_foundation::MfDecoder::software(info.clone()).map(|d| Box::new(d) as Box<dyn filmcraft_codecs::VideoDecoder>).map_err(filmcraft_codecs::CodecError::Decode)
 }
 
+/// The decoder a Linux hardware decoder (VA-API, NVDEC) continues with when it fails mid-stream and
+/// FilmCraft has no software decoder of its own for the stream: [`HybridDecoder::with_fallback`].
+/// Unset, nothing changes: the failure is reported as before.
+#[cfg(target_os = "linux")]
+static SOFTWARE_FALLBACK: std::sync::RwLock<Option<hybrid::Fallback>> = std::sync::RwLock::new(None);
+
+/// Sets the decoder VA-API and NVDEC decoders continue with when they fail mid-stream (a host that
+/// builds without FilmCraft's own H.264 and HEVC decoders passes its system decoder here). A second
+/// call replaces the first.
+#[cfg(target_os = "linux")]
+pub fn register_software_fallback(fallback: hybrid::Fallback) {
+    *SOFTWARE_FALLBACK.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fallback);
+}
+
+/// A hardware decoder wrapped in a [`HybridDecoder`] that has the registered software fallback.
+#[cfg(target_os = "linux")]
+fn hybrid_with_fallback(hw: Box<dyn filmcraft_codecs::VideoDecoder>, entry: &filmcraft_isobmff::SampleEntry, info: filmcraft_codecs::hw::NalStreamInfo) -> HybridDecoder {
+    let hybrid = HybridDecoder::new(hw, entry.clone(), info);
+    match *SOFTWARE_FALLBACK.read().unwrap_or_else(std::sync::PoisonError::into_inner) {
+        Some(fallback) => hybrid.with_fallback(fallback),
+        None => hybrid,
+    }
+}
+
 /// The VA-API factory: a [`HybridDecoder`] around [`vaapi::VaDecoder`] for H.264 and HEVC
 /// streams this system's VA-API driver decodes, `None` otherwise (other codecs keep the software
 /// decoders).
@@ -265,7 +289,7 @@ pub fn vaapi_factory(entry: &filmcraft_isobmff::SampleEntry) -> Option<filmcraft
     }
     let info = filmcraft_codecs::hw::NalStreamInfo::from_entry(entry)?.ok()?;
     match vaapi::VaDecoder::new(info.clone()) {
-        Ok(va) => Some(Ok(Box::new(HybridDecoder::new(Box::new(va), entry.clone(), info)))),
+        Ok(va) => Some(Ok(Box::new(hybrid_with_fallback(Box::new(va), entry, info)))),
         Err(why) => {
             log::info!("hardware decoding declined for {} video: {why}", entry.codec.name());
             filmcraft_codecs::hw::note_hw_declined();
@@ -283,7 +307,7 @@ pub fn nvdec_factory(entry: &filmcraft_isobmff::SampleEntry) -> Option<filmcraft
     }
     let info = filmcraft_codecs::hw::NalStreamInfo::from_entry(entry)?.ok()?;
     match nvdec::NvDecoder::new(info.clone()) {
-        Ok(nv) => Some(Ok(Box::new(HybridDecoder::new(Box::new(nv), entry.clone(), info)))),
+        Ok(nv) => Some(Ok(Box::new(hybrid_with_fallback(Box::new(nv), entry, info)))),
         Err(why) => {
             log::info!("NVDEC declined {} video: {why}", entry.codec.name());
             // with VA-API behind this factory, that one counts the decline (or takes the stream)
```
<!-- end patch 24 -->

## 25. filmcraft-ui-egui: Properties values stay clear of the keyframe navigator

The Properties panel started every value 150 points into its row and ended it a fixed distance left of the keyframe diamond, without wrapping. In a panel about 290 points wide the area was 44 points, so "540 Y" ran on under the diamond and its arrows. The panel now measures the labels and the values, with the text `hot_number` paints and the width of its editor. The values start at 150 points when they fit and otherwise as far left as they need, never left of the label. Position and Anchor point, which still do not fit on one line, put Y on a second line below X, with the same ids. A wide panel draws as before. The patch could go upstream as it is.

<!-- patch 25 -->
Changed: 1 files, +78 -34 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/panels/effect_controls.rs b/filmcraft/crates/ui-egui/src/panels/effect_controls.rs
index 22b04887..b1858414 100644
--- a/filmcraft/crates/ui-egui/src/panels/effect_controls.rs
+++ b/filmcraft/crates/ui-egui/src/panels/effect_controls.rs
@@ -34,6 +34,11 @@ const Y_CURVE: Color32 = Color32::from_rgb(0x60, 0xc0, 0x80);
 const PROPS_NAV_X: f32 = 26.0;
 /// Properties panel: where a row's value fields end, left of the navigator.
 const PROPS_VALUE_R: f32 = PROPS_NAV_X + NAV_STEP + 12.0;
+/// Properties panel: the width a value field takes while it is typed into (`hot_number`'s editor).
+const PROPS_EDIT_W: f32 = 56.0;
+/// Properties panel: a row's height, and the extra height of a second line of values.
+const PROPS_ROW_H: f32 = 32.0;
+const PROPS_LINE_H: f32 = 24.0;
 
 /// Timeline time at which the clip shows media time `m` (where a keyframe sits in the sequence).
 fn timeline_time_of(it: &TrackItem, m: Tick) -> Tick {
@@ -588,6 +593,42 @@ fn keyframe_nav(
     resp.clicked()
 }
 
+/// Where a Properties row's values start, and whether a second line is needed. The values start
+/// 150 points into the row. When they would run on under the keyframe navigator, they start further
+/// left, never left of the label. A row of two values (X and Y) that still does not fit then puts
+/// the second below the first. `values` are the texts `hot_number` paints, which are at least as
+/// wide as the editor it turns into when clicked.
+fn props_value_column(ui: &egui::Ui, row: Rect, label: &str, values: &[String]) -> (f32, bool) {
+    let font = Tokens::ui(12.0);
+    let widths: Vec<f32> = values
+        .iter()
+        .map(|v| (ui.painter().layout_no_wrap(v.clone(), font.clone(), Color32::WHITE).size().x + 4.0).max(PROPS_EDIT_W))
+        .collect();
+    let right = row.max.x - PROPS_VALUE_R;
+    let gap = 10.0 * widths.len().saturating_sub(1) as f32;
+    let one_line = widths.iter().sum::<f32>() + gap;
+    if row.min.x + 150.0 + one_line <= right {
+        return (row.min.x + 150.0, false);
+    }
+    let label_w = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::WHITE).size().x;
+    let least = row.min.x + 18.0 + label_w + 8.0;
+    if widths.len() > 1 && right - one_line < least {
+        let widest = widths.iter().cloned().fold(0.0, f32::max);
+        return ((right - widest).min(row.min.x + 150.0).max(least), true);
+    }
+    ((right - one_line).max(least).min(row.min.x + 150.0), false)
+}
+
+/// The child `Ui` for the values of a Properties row, `line` lines below the row's first.
+fn props_value_ui(ui: &mut egui::Ui, row: Rect, left: f32, line: usize) -> egui::Ui {
+    let top = row.min.y + 4.0 + line as f32 * PROPS_LINE_H;
+    ui.new_child(
+        egui::UiBuilder::new()
+            .max_rect(Rect::from_min_max(pos2(left, top), pos2(row.max.x - PROPS_VALUE_R, top + PROPS_ROW_H - 8.0)))
+            .layout(egui::Layout::left_to_right(egui::Align::Center)),
+    )
+}
+
 /// A Properties row's keyframe navigator for `effect`.`param`, with Premiere's tooltips. The
 /// diamond is `effects.addKeyframe`: it adds a keyframe at the playhead (turning animation on) or
 /// removes the one there, so the value falls back to what the remaining keyframes give. An effect
@@ -1162,11 +1203,14 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
     let lc = app.session.prefs.labels.rgb(it.label);
     bui.painter().rect_filled(sw, 2.0, Color32::from_rgb(lc[0], lc[1], lc[2]));
     bui.painter().text(pos2(hr.min.x + 22.0, hr.center().y), Align2::LEFT_CENTER, &it.name, Tokens::semibold(12.5), t.text);
-    let row = |ui: &mut egui::Ui, label: &str| -> Rect {
-        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
-        ui.painter().text(pos2(r.min.x + 18.0, r.center().y), Align2::LEFT_CENTER, label, Tokens::ui(12.0), t.text_dim);
+    // `lines` is how many lines of values the row has; the label and the navigator sit on the first
+    let row_lines = |ui: &mut egui::Ui, label: &str, lines: usize| -> Rect {
+        let h = PROPS_ROW_H + (lines - 1) as f32 * PROPS_LINE_H;
+        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
+        ui.painter().text(pos2(r.min.x + 18.0, r.min.y + PROPS_ROW_H / 2.0), Align2::LEFT_CENTER, label, Tokens::ui(12.0), t.text_dim);
         r
     };
+    let row = |ui: &mut egui::Ui, label: &str| -> Rect { row_lines(ui, label, 1) };
     let section = |ui: &mut egui::Ui, app: &mut FilmcraftApp, name: &str, reset: Option<(usize, u64)>, actions: &mut Vec<(String, Value)>| -> bool {
         ui.add_space(4.0);
         let key = format!("props:{name}");
@@ -1211,13 +1255,17 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
                     (tl!("Scale"), "scale", " %", 0.5, (0.0, 10000.0)),
                     (tl!("Rotation"), "rotation", " °", 0.5, (-36000.0, 36000.0)),
                 ] {
-                    let r = row(bui, label);
-                    let mut vui = bui.new_child(
-                        egui::UiBuilder::new()
-                            .max_rect(Rect::from_min_max(pos2(r.min.x + 150.0, r.min.y + 4.0), pos2(r.max.x - PROPS_VALUE_R, r.max.y - 4.0)))
-                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
-                    );
-                    match val("motion", p) {
+                    let current = val("motion", p);
+                    let texts = match &current {
+                        Some(ParamValue::Vec2(v)) => vec![format!("{:.0} X", v.x), format!("{:.0} Y", v.y)],
+                        Some(ParamValue::Float(v)) => vec![format!("{:.*}{unit}", if p == "scale" { 0 } else { 1 }, v)],
+                        _ => Vec::new(),
+                    };
+                    let probe = Rect::from_min_size(bui.cursor().min, vec2(bui.available_width(), PROPS_ROW_H));
+                    let (left, stacked) = props_value_column(bui, probe, label, &texts);
+                    let r = row_lines(bui, label, if stacked { 2 } else { 1 });
+                    let mut vui = props_value_ui(bui, r, left, 0);
+                    match current {
                         Some(ParamValue::Vec2(v)) => {
                             let (_, nx) = crate::widgets::hot_number(
                                 &mut vui,
@@ -1226,9 +1274,12 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
                                 v.x,
                                 HotNumberOptions::new(speed, range, 0, " X", &t),
                             );
-                            vui.add_space(10.0);
+                            let mut yui = props_value_ui(bui, r, left, 1);
+                            if !stacked {
+                                vui.add_space(10.0);
+                            }
                             let (_, ny) = crate::widgets::hot_number(
-                                &mut vui,
+                                if stacked { &mut yui } else { &mut vui },
                                 &format!("{label} Y"),
                                 egui::Id::unique(("pp", p, "y", clip.0)),
                                 v.y,
@@ -1255,15 +1306,17 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
                         }
                         _ => {}
                     }
-                    properties_nav(app, bui, r, clip, &it, mt, "motion", p, &mut actions);
+                    properties_nav(app, bui, Rect::from_min_size(r.min, vec2(r.width(), PROPS_ROW_H)), clip, &it, mt, "motion", p, &mut actions);
                 }
+                let opacity = val("opacity", "opacity");
+                let texts: Vec<String> = match &opacity {
+                    Some(ParamValue::Float(v)) => vec![format!("{v:.0} %")],
+                    _ => Vec::new(),
+                };
                 let r = row(bui, tl!("Opacity"));
-                let mut vui = bui.new_child(
-                    egui::UiBuilder::new()
-                        .max_rect(Rect::from_min_max(pos2(r.min.x + 150.0, r.min.y + 4.0), pos2(r.max.x - PROPS_VALUE_R, r.max.y - 4.0)))
-                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
-                );
-                if let Some(ParamValue::Float(v)) = val("opacity", "opacity") {
+                let (left, _) = props_value_column(bui, r, tl!("Opacity"), &texts);
+                let mut vui = props_value_ui(bui, r, left, 0);
+                if let Some(ParamValue::Float(v)) = opacity {
                     let (_, nv) = crate::widgets::hot_number(
                         &mut vui,
                         tl!("Opacity"),
@@ -1281,12 +1334,9 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
             if section(bui, app, "Crop", crop.map(|i| (i, clip.0)), &mut actions) {
                 for (label, p) in [(tl!("Left"), "left"), (tl!("Top"), "top"), (tl!("Right"), "right"), (tl!("Bottom"), "bottom")] {
                     let r = row(bui, label);
-                    let mut vui = bui.new_child(
-                        egui::UiBuilder::new()
-                            .max_rect(Rect::from_min_max(pos2(r.min.x + 150.0, r.min.y + 4.0), pos2(r.max.x - PROPS_VALUE_R, r.max.y - 4.0)))
-                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
-                    );
                     let v = val("crop", p).and_then(|v| v.as_f64()).unwrap_or(0.0);
+                    let (left, _) = props_value_column(bui, r, label, &[format!("{v:.1} %")]);
+                    let mut vui = props_value_ui(bui, r, left, 0);
                     let (_, nv) = crate::widgets::hot_number(
                         &mut vui,
                         label,
@@ -1311,12 +1361,9 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
             let mt = it.effect_time_at(ph.clamp(it.start, (it.end() - Tick(1)).max(it.start)));
             let val = |eid: &str, p: &str| it.effect(eid).and_then(|e| e.param(p)).map(|p| p.value_at(mt));
             let r = row(bui, tl!("Level"));
-            let mut vui = bui.new_child(
-                egui::UiBuilder::new()
-                    .max_rect(Rect::from_min_max(pos2(r.min.x + 150.0, r.min.y + 4.0), pos2(r.max.x - PROPS_VALUE_R, r.max.y - 4.0)))
-                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
-            );
             let v = val("volume", "level").and_then(|v| v.as_f64()).unwrap_or(0.0);
+            let (left, _) = props_value_column(bui, r, tl!("Level"), &[format!("{v:.1} dB")]);
+            let mut vui = props_value_ui(bui, r, left, 0);
             let (_, nv) = crate::widgets::hot_number(
                 &mut vui,
                 tl!("Level"),
@@ -1329,12 +1376,9 @@ pub fn properties_panel(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
             }
             properties_nav(app, bui, r, clip, it, mt, "volume", "level", &mut actions);
             let r = row(bui, tl!("Pan"));
-            let mut vui = bui.new_child(
-                egui::UiBuilder::new()
-                    .max_rect(Rect::from_min_max(pos2(r.min.x + 150.0, r.min.y + 4.0), pos2(r.max.x - PROPS_VALUE_R, r.max.y - 4.0)))
-                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
-            );
             let v = val("panner", "balance").and_then(|v| v.as_f64()).unwrap_or(0.0);
+            let (left, _) = props_value_column(bui, r, tl!("Pan"), &[format!("{v:.0}")]);
+            let mut vui = props_value_ui(bui, r, left, 0);
             let (_, nv) = crate::widgets::hot_number(
                 &mut vui,
                 tl!("Pan"),
```
<!-- end patch 25 -->
## 26. filmcraft-codecs: HostAacDecoder::flush

A decoder with a `lag` keeps the samples of the last unit until another unit arrives, and a file has none after its last unit, so patch 22 left the last `lag` packets without samples: 1024 samples, about 21 ms at 48 kHz, in the sound a player and an export read. `HostAacDecoder::flush` (default: no samples) returns what the decoder still holds after the last unit. `PacketDecoder::flush` passes it on, and `Mp4Source::audio_packet` calls it for each of the last `lag` packets, in place of the unit it can no longer feed. After a seek to the last packet the reader primes with the two packets before it and then flushes. A decoder with a `lag` of `0` is never flushed, so the default build reads as before.

<!-- patch 26 -->
Changed: 2 files, +23 -2 lines.

```diff
diff --git a/filmcraft/crates/codecs/src/audio.rs b/filmcraft/crates/codecs/src/audio.rs
index ab52433d..0cfc4681 100644
--- a/filmcraft/crates/codecs/src/audio.rs
+++ b/filmcraft/crates/codecs/src/audio.rs
@@ -95,6 +95,12 @@ pub trait HostAacDecoder: Send {
     fn lag(&self) -> usize {
         0
     }
+    /// The samples the decoder still holds after the last unit. A reader calls it once for each of
+    /// the last `lag` packets, in place of a unit to feed that no longer exists. The default returns
+    /// no samples, which is right for a decoder with a `lag` of `0`.
+    fn flush(&mut self) -> Result<Vec<Vec<f32>>> {
+        Ok(Vec::new())
+    }
 }
 
 /// Builds a [`HostAacDecoder`] for an `AudioSpecificConfig` whose stream plays at `output_rate`
@@ -427,6 +433,18 @@ impl PacketDecoder {
             _ => 0,
         }
     }
+    /// The samples a lagging decoder still holds after the last packet (see
+    /// [`HostAacDecoder::flush`]); none for all others.
+    pub fn flush(&mut self) -> Result<Vec<Vec<f32>>> {
+        match &mut self.inner {
+            Inner::HostAac { dec, .. } => {
+                let out = dec.flush().map_err(|e| CodecError::Decode(e.to_string()))?;
+                self.channels = out.len().max(self.channels);
+                Ok(out)
+            }
+            _ => Ok(Vec::new()),
+        }
+    }
     pub fn reset(&mut self) {
         match &mut self.inner {
             // craft-audio's reset clears the overlap, noise and SBR signal state but keeps the
diff --git a/filmcraft/crates/codecs/src/mp4.rs b/filmcraft/crates/codecs/src/mp4.rs
index 77e8a24e..8e7235e7 100644
--- a/filmcraft/crates/codecs/src/mp4.rs
+++ b/filmcraft/crates/codecs/src/mp4.rs
@@ -460,9 +460,12 @@ impl Mp4Source {
                         }
                     }
                 }
-                // (past the last packet there is nothing to feed: the last `lag` packets stay silent)
+                // Past the last packet there is nothing to feed, so the decoder gives up the samples
+                // it still holds.
                 let result = if lag > 0 && fed >= track.samples.len() {
-                    Ok(Vec::new())
+                    let r = st.decoder.as_mut().ok_or_else(|| CodecError::Decode("no audio decoder".into()))?.flush();
+                    st.last_decoded = Some(fed);
+                    r
                 } else {
                     let fed_start = a.starts.get(fed).copied().unwrap_or(pk_start);
                     let fed_data = if lag == 0 { data } else { self.read(ti, fed)? };
```
<!-- end patch 26 -->

## 27. filmcraft-ui-egui: a strip shows the running exports with Cancel in embedded mode

The Progress panel lists the running export jobs in the full app, and it is hidden in embedded mode. The status bar shows only the newest running job, without its file. An export that Margin starts for the agent or the CLI (`file.exportMedia` with the temporary file Margin names) had no visible progress in its tab, and a person had no way to stop it. `embedded::export_strip` draws one row above the editor for each running job whose label starts with `Export` or `Quick Export`: the file name, a progress bar, the percentage and a Cancel button that sets the job's `cancel` flag, which patch 8 answers by removing the file. `frame` calls it in every mode, above the editor and above the strip with Back in the Export screen. `running_exports` and `cancel_export` are public, so the host's tests read the strip's rows and press Cancel without drawing. The strip uses the app's own theme tokens, as the strip with Back does. This is Margin's choice of what an embedded app shows, not an upstream change.

<!-- patch 27 -->
Changed: 2 files, +79 -0 lines.

```diff
diff --git a/filmcraft/crates/ui-egui/src/app/frame.rs b/filmcraft/crates/ui-egui/src/app/frame.rs
index 463c9e3b..a919e18b 100644
--- a/filmcraft/crates/ui-egui/src/app/frame.rs
+++ b/filmcraft/crates/ui-egui/src/app/frame.rs
@@ -69,6 +69,8 @@ impl FilmcraftApp {
         }
         let status_h = if self.ui.show_status_bar { 20.0 } else { 0.0 };
         let body = egui::Rect::from_min_max(egui::pos2(full.min.x + 1.0, header.max.y + 1.0), egui::pos2(full.max.x - 1.0, full.max.y - status_h - 2.0));
+        // Margin's patch: the exports that run show in a strip, because the Progress panel is hidden
+        let body = if self.embedded { crate::embedded::export_strip(self, ui, body) } else { body };
         match self.ui.mode {
             state::Mode::Edit => self.dock_area(ui, body),
             state::Mode::Import => panels::import_mode::show(self, ui, body),
diff --git a/filmcraft/crates/ui-egui/src/embedded.rs b/filmcraft/crates/ui-egui/src/embedded.rs
index 7908ddf7..7cc878f3 100644
--- a/filmcraft/crates/ui-egui/src/embedded.rs
+++ b/filmcraft/crates/ui-egui/src/embedded.rs
@@ -214,6 +214,46 @@ use crate::theme::Tokens;
 /// The height of the strip with Back above the Export screen.
 const EXPORT_BAR: f32 = 30.0;
 
+/// The height of one row of the strip that shows a running export.
+const EXPORT_ROW: f32 = 28.0;
+
+/// One running export, as the strip shows it.
+#[derive(Clone, Debug, PartialEq)]
+pub struct ExportRow {
+    /// The job's id in the session.
+    pub job: u64,
+    /// The file the export writes, from the job's label.
+    pub name: String,
+    /// How far it is, from 0 to 1.
+    pub fraction: f32,
+}
+
+/// The exports that are running now, oldest first: the ones the Export screen started and the
+/// ones the host started with `file.exportMedia`. The Progress panel that lists them in the full
+/// app is hidden here.
+pub fn running_exports(app: &FilmcraftApp) -> Vec<ExportRow> {
+    use std::sync::atomic::Ordering;
+    app.session
+        .jobs
+        .iter()
+        .filter(|job| job.label.starts_with("Export") || job.label.starts_with("Quick Export"))
+        .filter(|job| !job.progress.finished.load(Ordering::Relaxed) && job.result.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_none())
+        .map(|job| ExportRow {
+            job: job.id,
+            name: job.label.trim_start_matches("Quick ").trim_start_matches("Export").trim().to_string(),
+            fraction: job.progress.fraction().clamp(0.0, 1.0),
+        })
+        .collect()
+}
+
+/// Asks the export job `job` to stop. The export removes the file it was writing and the job ends
+/// with the error `cancelled`.
+pub fn cancel_export(app: &FilmcraftApp, job: u64) {
+    if let Some(job) = app.session.jobs.iter().find(|j| j.id == job) {
+        job.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
+    }
+}
+
 impl FilmcraftApp {
     /// Runs before each pass of an embedded app: no header, menu bar or Home screen, no About,
     /// Recovery or update dialog, and none of the hidden panels in the layout.
@@ -289,3 +329,40 @@ pub(crate) fn status_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, bar: egu
     }
     button.min.x - 8.0
 }
+
+/// The strip above the editor with one row for each running export: its file, a progress bar and
+/// Cancel. Returns what is left of `body`.
+pub(crate) fn export_strip(app: &mut FilmcraftApp, ui: &mut egui::Ui, body: egui::Rect) -> egui::Rect {
+    let rows = running_exports(app);
+    if rows.is_empty() {
+        return body;
+    }
+    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
+    let t = app.tokens;
+    let mut top = body.min.y;
+    for row in &rows {
+        let bar = egui::Rect::from_min_size(egui::pos2(body.min.x, top), egui::vec2(body.width(), EXPORT_ROW));
+        top = bar.max.y;
+        ui.painter().rect_filled(bar, 0.0, t.header_bg);
+        let cancel = egui::Rect::from_min_size(egui::pos2(bar.max.x - 78.0, bar.min.y + 4.0), egui::vec2(70.0, EXPORT_ROW - 8.0));
+        let percent = egui::pos2(cancel.min.x - 10.0, bar.center().y);
+        let track = egui::Rect::from_center_size(egui::pos2(percent.x - 44.0 - 70.0, bar.center().y), egui::vec2(140.0, 6.0));
+        ui.painter().rect_filled(track, 3.0, t.separator);
+        let filled = egui::Rect::from_min_size(track.min, egui::vec2(track.width() * row.fraction, track.height()));
+        ui.painter().rect_filled(filled, 3.0, t.accent);
+        ui.painter().text(percent, egui::Align2::RIGHT_CENTER, format!("{:.0}%", row.fraction * 100.0), Tokens::ui(12.0), t.text_dim);
+        let text = egui::Rect::from_min_max(egui::pos2(bar.min.x + 10.0, bar.min.y), egui::pos2((track.min.x - 10.0).max(bar.min.x + 10.0), bar.max.y));
+        ui.painter().with_clip_rect(text).text(
+            egui::pos2(text.min.x, bar.center().y),
+            egui::Align2::LEFT_CENTER,
+            format!("Exporting {}", row.name),
+            Tokens::ui(12.0),
+            t.text,
+        );
+        app.auto.add("embedded.export.progress", track, &format!("Exporting {}: {:.0}%", row.name, row.fraction * 100.0));
+        if bar_button(app, ui, cancel, &format!("export.cancel.{}", row.job), "Cancel") {
+            cancel_export(app, row.job);
+        }
+    }
+    egui::Rect::from_min_max(egui::pos2(body.min.x, top), body.max)
+}
```
<!-- end patch 27 -->

## 28. filmcraft-ui-egui: the Project panel and an Import button in embedded mode

Embedded mode hid the Project panel, so a person could not see what the project holds, and had no button to import. `embedded::hidden_panel` no longer lists `PanelKind::Project`. The default layouts already dock it, and `embedded_prepare` still closes the other hidden panels. Its menu offers Close Project, Save Project and Reveal Project in Finder: the first two were already in `BLOCKED` (`file.close*`, `file.save*`), and `projectPanel.revealProject` is added to it. Nothing else in the panel opens another project or the Media Browser: Link Media, Attach Proxies and Reconnect Full Resolution Media ask for a file through the host's Open panel, as File > Import does. `embedded::status_actions` draws an "Import…" button (`embedded.import`) left of "Export…", in Edit mode only, that runs `file.import` without paths, which asks the host for files. This is Margin's choice of what an embedded app shows, not an upstream change.

<!-- patch 28 -->
Changed: 3 files, +24 -7 lines.

```diff
diff --git a/PATCHES.md b/PATCHES.md
index aba68fe5..6250075b 100644
--- a/PATCHES.md
+++ b/PATCHES.md
@@ -6,7 +6,7 @@ Each vendor root (`vendor/filmcraft/Cargo.toml`, `vendor/craft-libs/Cargo.toml`)
 
 Why the patches exist: FilmCraft's own H.264, HEVC and AAC decoders and encoders are not in Margin's build. Those formats go through the operating system's codecs: VideoToolbox for video and AudioToolbox for AAC on macOS, Media Foundation on Windows. FilmCraft's H.264 and HEVC parsers, and the AAC header parsers, stay because the container code and the hardware decoders use them. ProRes, DNxHD and DNxHR (decode and encode), E-AC-3 decode and the MPEG-2 encoder are also left out. The other codecs are FilmCraft's own: VP8, VP9, AV1, APV, Motion JPEG, MPEG-1 and MPEG-2 decode, MP1, MP2, MP3, AC-3, Opus, FLAC, ALAC, Vorbis and PCM.
 
-Patches 1 to 5 are written so they could go upstream as they are: each adds Cargo features and leaves the default build unchanged. Patch 6 is Margin's choice of what to turn off. Patch 7 is the one patch to FilmCraft's own interface: a host switch. Patch 8 makes a cancelled export remove its file. Patch 9 refuses an export that would write over one of the project's own media files. Patch 10 removes the demo project button from an empty timeline in embedded mode. Patch 11 reports a failed job in the status line in embedded mode. Patches 12 to 17 are written so they could go upstream as they are: they add Cargo features or a check, and leave the default build unchanged, except patch 17, which adds to the host's blocked list. Patch 18 is Margin's choice of what to turn off, as patch 6 is for the H.264, HEVC and AAC codecs. Patches 19 to 22 and 25 are written so they could go upstream as they are: each adds a method, a feature or a hook and leaves the default build unchanged. Patch 26 is written the same way: it adds a trait method with a default that returns no samples. Patch 27 is Margin's choice of what an embedded app shows, as patches 7, 10 and 11 are. Patch 23 is Margin's choice, as patches 6 and 18 are.
+Patches 1 to 5 are written so they could go upstream as they are: each adds Cargo features and leaves the default build unchanged. Patch 6 is Margin's choice of what to turn off. Patch 7 is the one patch to FilmCraft's own interface: a host switch. Patch 8 makes a cancelled export remove its file. Patch 9 refuses an export that would write over one of the project's own media files. Patch 10 removes the demo project button from an empty timeline in embedded mode. Patch 11 reports a failed job in the status line in embedded mode. Patches 12 to 17 are written so they could go upstream as they are: they add Cargo features or a check, and leave the default build unchanged, except patch 17, which adds to the host's blocked list. Patch 18 is Margin's choice of what to turn off, as patch 6 is for the H.264, HEVC and AAC codecs. Patches 19 to 22 and 25 are written so they could go upstream as they are: each adds a method, a feature or a hook and leaves the default build unchanged. Patch 26 is written the same way: it adds a trait method with a default that returns no samples. Patches 27 and 28 are Margin's choice of what an embedded app shows, as patches 7, 10 and 11 are. Patch 23 is Margin's choice, as patches 6 and 18 are.
 
 ## 1. craft-video: h264-parse and hevc-parse
 
@@ -4417,3 +4417,10 @@ index 7908ddf7..7cc878f3 100644
 +}
 ```
 <!-- end patch 27 -->
+
+## 28. filmcraft-ui-egui: the Project panel and an Import button in embedded mode
+
+Embedded mode hid the Project panel, so a person could not see what the project holds, and had no button to import. `embedded::hidden_panel` no longer lists `PanelKind::Project`. The default layouts already dock it, and `embedded_prepare` still closes the other hidden panels. Its menu offers Close Project, Save Project and Reveal Project in Finder: the first two were already in `BLOCKED` (`file.close*`, `file.save*`), and `projectPanel.revealProject` is added to it. Nothing else in the panel opens another project or the Media Browser: Link Media, Attach Proxies and Reconnect Full Resolution Media ask for a file through the host's Open panel, as File > Import does. `embedded::status_actions` draws an "Import…" button (`embedded.import`) left of "Export…", in Edit mode only, that runs `file.import` without paths, which asks the host for files. This is Margin's choice of what an embedded app shows, not an upstream change.
+
+<!-- patch 28 -->
+<!-- end patch 28 -->
diff --git a/filmcraft/crates/ui-egui/src/embedded.rs b/filmcraft/crates/ui-egui/src/embedded.rs
index 7cc878f3..9a910a5a 100644
--- a/filmcraft/crates/ui-egui/src/embedded.rs
+++ b/filmcraft/crates/ui-egui/src/embedded.rs
@@ -93,6 +93,8 @@ pub const BLOCKED: &[Rule] = &[
     Exact("sequence.renderInToOut"),
     Exact("sequence.renderSelection"),
     Exact("project.ingestSettings"),
+    // Opens the project's file in the host's file manager: the host owns the file.
+    Exact("projectPanel.revealProject"),
 ];
 
 /// Commands that edit the one project, or act on what it holds, or export it.
@@ -151,13 +153,13 @@ pub const ALLOWED: &[Rule] = &[
     Prefix("color."),
 ];
 
-/// The panels an embedded app never shows: the ones that browse the disk, list the project's
-/// media bins or hold things the host does not offer.
+/// The panels an embedded app never shows: the ones that browse the disk or hold things the host
+/// does not offer. The Project panel stays: it lists the bins and items the host imports into,
+/// and its commands that open, save or close a project, or reveal a file, are in [`BLOCKED`].
 pub fn hidden_panel(panel: PanelKind) -> bool {
     matches!(
         panel,
-        PanelKind::Project
-            | PanelKind::MediaBrowser
+        PanelKind::MediaBrowser
             | PanelKind::Libraries
             | PanelKind::ProjectNotes
             | PanelKind::Events
@@ -317,7 +319,8 @@ pub(crate) fn export_bar(app: &mut FilmcraftApp, ui: &mut egui::Ui, body: egui::
     egui::Rect::from_min_max(egui::pos2(body.min.x, bar.max.y), body.max)
 }
 
-/// The Export button at the right end of the status bar, unless a job shows its progress there.
+/// The Import… and Export buttons at the right end of the status bar, unless a job shows its
+/// progress there. Import… runs `file.import` without paths, which asks the host for the files.
 /// Returns where the status text must end.
 pub(crate) fn status_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, bar: egui::Rect, right: f32) -> f32 {
     if app.ui.mode != Mode::Edit || right < bar.max.x {
@@ -327,7 +330,13 @@ pub(crate) fn status_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, bar: egu
     if bar_button(app, ui, button, "export", "Export…") {
         app.set_mode(Mode::Export);
     }
-    button.min.x - 8.0
+    let import = button.translate(egui::vec2(-84.0, 0.0));
+    if bar_button(app, ui, import, "import", "Import…")
+        && let Err(why) = crate::menus::invoke(app, &ui.ctx().clone(), "file.import", serde_json::json!({}))
+    {
+        app.ui.status = why;
+    }
+    import.min.x - 8.0
 }
 
 /// The strip above the editor with one row for each running export: its file, a progress bar and
diff --git a/gen-patches.sh b/gen-patches.sh
index 405e1280..be849d0f 100755
--- a/gen-patches.sh
+++ b/gen-patches.sh
@@ -39,6 +39,7 @@ PATCHES = [
     ("filmcraft-ui-egui: Properties values stay clear of the keyframe navigator", "25"),
     ("filmcraft-codecs: HostAacDecoder::flush", "26"),
     ("filmcraft-ui-egui: a strip shows the running exports with Cancel in embedded mode", "27"),
+    ("filmcraft-ui-egui: the Project panel and an Import button in embedded mode", "28"),
 ]
 
 def git(*a):
```
<!-- end patch 28 -->
