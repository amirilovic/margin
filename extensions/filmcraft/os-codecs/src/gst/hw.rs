//! Whether a hardware decoder (VA-API or NVDEC) takes typical H.264 and HEVC streams here.
//!
//! The editor says a video cannot be played only when GStreamer has no decoder for it and no
//! hardware decoder takes it. FilmCraft asks the hardware about one stream at a time
//! ([`filmcraft_platform::hardware_decoder_for`]), and the project holds no sample entry, so the
//! answer is taken for two small streams that stand for what cameras and phones write: 8-bit
//! H.264 High and 8-bit HEVC Main, both 1280x720. A GPU that decodes only some profiles is
//! asked again when the stream itself opens, and a decoder that then declines falls back to
//! GStreamer, which may have none: the clip then fails with FilmCraft's own error.

use filmcraft_isobmff::{SampleEntry, TrackKind};

const H264: &[u8] = include_bytes!("probe/h264.mp4");
const HEVC: &[u8] = include_bytes!("probe/hevc.mp4");

/// The sample entry of the video track of a probe clip.
fn entry(clip: &[u8]) -> Option<SampleEntry> {
    let file = filmcraft_isobmff::open(clip.to_vec()).ok()?;
    file.tracks
        .iter()
        .find(|t| t.kind == TrackKind::Video)
        .and_then(|t| t.entries.first().cloned())
}

/// Whether a hardware decoder takes the H.264 and the HEVC probe stream.
pub(crate) fn hardware() -> (bool, bool) {
    let takes =
        |clip: &[u8]| entry(clip).is_some_and(|e| filmcraft_platform::hardware_decoder_for(&e));
    (takes(H264), takes(HEVC))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_clips_are_an_h264_and_an_hevc_stream() {
        for (clip, hevc) in [(H264, false), (HEVC, true)] {
            let e = entry(clip).unwrap();
            let info = filmcraft_codecs::hw::NalStreamInfo::from_entry(&e)
                .unwrap()
                .unwrap();
            assert_eq!(info.codec == filmcraft_codecs::hw::NalCodec::Hevc, hevc);
        }
    }
}
