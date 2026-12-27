//! With FilmCraft's software H.264, HEVC and AAC decoders left out of the build, a stream nothing
//! registered can decode is `Unsupported` (the media pool then shows its offline slate), and a
//! hardware decoder that fails mid-stream is an error, never a panic and never a software decode.
//! Nothing is registered in this test binary.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use filmcraft_codecs::audio::{PacketDecoder, aac_decoder_registered};
use filmcraft_codecs::hw::{NalStreamInfo, StreamInfo};
use filmcraft_codecs::video::{DecodedFrame, VideoDecoder};
use filmcraft_codecs::{CodecError, make_video_decoder, software_video_decoder};
use filmcraft_isobmff::{AvcConfig, HevcConfig, SampleEntry};
use filmcraft_platform::HybridDecoder;

/// A 64x64 Baseline SPS and a PPS, as x264 writes them.
fn avc_config() -> AvcConfig {
    let sps = vec![
        0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x04, 0x26, 0xc0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00,
        0x00, 0x03, 0x00, 0x50, 0x3c, 0x48, 0x99, 0x20,
    ];
    let pps = vec![0x68, 0xcb, 0x83, 0xcb, 0x20];
    AvcConfig::new(vec![sps], vec![pps], 4)
}

fn avc_entry() -> SampleEntry {
    SampleEntry::avc(avc_config(), 64, 64)
}

#[test]
fn h264_has_no_software_decoder() {
    for result in [
        make_video_decoder(&avc_entry()),
        software_video_decoder(&avc_entry()),
    ] {
        match result {
            Err(CodecError::Unsupported(why)) => assert!(why.contains("no decoder for"), "{why}"),
            Err(other) => panic!("expected Unsupported, got {other}"),
            Ok(d) => panic!("a decoder named {:?} was built", d.name()),
        }
    }
}

/// A Main profile `hvcC` with no parameter sets: enough to name the codec.
fn hevc_entry() -> SampleEntry {
    let mut hvcc = vec![1u8, 1];
    hvcc.extend(0x6000_0000u32.to_be_bytes());
    hvcc.extend([0x90, 0, 0, 0, 0, 0]);
    hvcc.push(0x5D);
    hvcc.extend([0xF0, 0x00, 0xFC, 0xFD, 0xF8, 0xF8, 0x00, 0x00, 0x0F, 0x00]);
    SampleEntry::hevc(HevcConfig::parse(&hvcc).unwrap(), 64, 64)
}

#[test]
fn hevc_has_no_software_decoder() {
    for result in [
        make_video_decoder(&hevc_entry()),
        software_video_decoder(&hevc_entry()),
    ] {
        match result {
            Err(CodecError::Unsupported(why)) => assert!(why.contains("no decoder for"), "{why}"),
            Err(other) => panic!("expected Unsupported, got {other}"),
            Ok(d) => panic!("a decoder named {:?} was built", d.name()),
        }
    }
}

#[test]
fn aac_without_a_decoder_is_unsupported() {
    assert!(!aac_decoder_registered());
    match PacketDecoder::aac(&[0x11, 0x90], 48_000) {
        Err(CodecError::Unsupported(why)) => assert!(why.contains("AAC"), "{why}"),
        Err(other) => panic!("expected Unsupported, got {other}"),
        Ok(_) => panic!("an AAC decoder was built with none registered"),
    }
}

/// A hardware decoder whose session is lost on the first sample.
struct Failing;

impl VideoDecoder for Failing {
    fn decode(&mut self, _sample: &[u8], _pts: i64) -> filmcraft_codecs::Result<Vec<DecodedFrame>> {
        Err(CodecError::Decode("device lost".into()))
    }
    fn flush(&mut self) -> Vec<DecodedFrame> {
        Vec::new()
    }
    fn reset(&mut self) {}
    fn name(&self) -> &str {
        "failing test decoder"
    }
}

#[test]
fn a_failing_hardware_decoder_is_an_error_not_a_software_decode() {
    let info = StreamInfo::from(NalStreamInfo::from_avcc(&avc_config().to_bytes()).unwrap());
    let mut hybrid = HybridDecoder::new(Box::new(Failing), avc_entry(), info);
    // a length-prefixed IDR slice
    let sample = [0, 0, 0, 3, 0x65, 0x88, 0x80];
    let first = hybrid
        .decode(&sample, 0)
        .err()
        .expect("the first sample must fail");
    assert!(
        first.to_string().contains("device lost")
            && first.to_string().contains("no software decoder"),
        "{first}"
    );
    assert!(
        !hybrid.is_hardware(),
        "the failed hardware decoder is dropped"
    );
    // later samples keep failing, with an error
    assert!(hybrid.decode(&sample, 1).is_err());
    assert!(hybrid.flush().is_empty());
    hybrid.reset();
    assert!(hybrid.decode(&sample, 2).is_err());
}

#[test]
#[cfg(target_os = "macos")]
fn settings_the_system_encoder_declines_are_refused_with_a_reason() {
    use filmcraft_export::{BitrateMode, ExportSettings, Format, HardwareEncoding};
    use filmcraft_platform::hardware_encode::{config_for, videotoolbox_encoder_factory};
    use filmcraft_time::FrameRate;
    let base = ExportSettings {
        format: Format::H264,
        hardware_encoding: HardwareEncoding::Auto,
        ..Default::default()
    };
    assert!(
        config_for(1920, 1080, FrameRate::FPS_30, &base).is_ok(),
        "the default settings are taken"
    );
    let cases = [
        (
            ExportSettings {
                bitrate_mode: BitrateMode::Crf,
                ..base.clone()
            },
            (1920, 1080),
            "CRF",
        ),
        (
            ExportSettings {
                bitrate_mode: BitrateMode::Vbr2Pass,
                ..base.clone()
            },
            (1920, 1080),
            "two-pass",
        ),
        (
            ExportSettings {
                pixel_aspect: Some((4, 3)),
                ..base.clone()
            },
            (1920, 1080),
            "non-square pixels",
        ),
        (base.clone(), (1921, 1080), "odd picture size"),
    ];
    for (settings, (w, h), reason) in cases {
        let Err(why) = config_for(w, h, FrameRate::FPS_30, &settings) else {
            panic!("{reason} must be declined");
        };
        assert!(why.contains(reason), "{why} should name {reason}");
        // and the factory then offers no encoder, so the export has none to run
        assert!(
            videotoolbox_encoder_factory(Format::H264, w, h, FrameRate::FPS_30, &settings)
                .is_none()
        );
    }
}
