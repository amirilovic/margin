#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! On Linux a VA-API or NVDEC decoder that fails in the middle of a stream continues in GStreamer's
//! decoder, and one that never fails never starts it. No machine the tests run on has a driver that
//! can be made to fail, so the hardware decoder here is a fake that fails on a chosen sample. The
//! software side is the real thing: `gst_video_fallback`, decoding the committed H.264 clip with
//! B-frames. Without a GStreamer H.264 decoder (`FILMCRAFT_EXPECT_GST=0`) the tests only check the
//! error that says so.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use filmcraft_codecs::hw::{NalStreamInfo, StreamInfo};
use filmcraft_codecs::{CodecError, DecodedFrame, Result, VideoDecoder};
use filmcraft_isobmff::{Mp4File, SampleEntry, TrackKind};
use filmcraft_os_codecs::{Expect, gst_video_fallback, system_codecs};
use filmcraft_platform::HybridDecoder;
use filmcraft_platform::biplanar::{Biplanar, Geometry, to_frame};

fn data(name: &str) -> Vec<u8> {
    let dir =
        std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").into());
    std::fs::read(std::path::Path::new(&dir).join("tests/data").join(name)).unwrap()
}

/// The clip's sample entry, the stream info, and its samples as `(bytes, pts)` in decode order.
fn clip() -> (SampleEntry, StreamInfo, Vec<(Vec<u8>, i64)>) {
    let bytes = data("h264-bframes.mp4");
    let file: Mp4File = filmcraft_isobmff::open(bytes.clone()).unwrap();
    let at = file
        .tracks
        .iter()
        .position(|t| t.kind == TrackKind::Video)
        .unwrap();
    let entry = file.tracks[at].entries[0].clone();
    let info = NalStreamInfo::from_entry(&entry).unwrap().unwrap();
    let samples = (0..file.tracks[at].samples.len())
        .map(|i| {
            (
                file.read_sample(&bytes, at, i).unwrap(),
                file.tracks[at].samples[i].pts,
            )
        })
        .collect();
    (entry, info.into(), samples)
}

fn picture(pts: i64) -> DecodedFrame {
    let block = vec![0x80u8; 16 * 16 + 16 * 8];
    let src = Biplanar::contiguous(&block, 16, 16).unwrap();
    let geometry = Geometry {
        crop: (0, 0, 16, 16),
        bits: 8,
        color: filmcraft_color::ColorInfo::default(),
        par: (1, 1),
    };
    DecodedFrame {
        pts,
        frame: to_frame(&src, &geometry).unwrap(),
        draft: false,
    }
}

/// Stands in for VA-API or NVDEC: gives a picture per sample until the `fail_at`th, then fails.
struct Hardware {
    seen: usize,
    fail_at: usize,
}

impl VideoDecoder for Hardware {
    fn decode(&mut self, _: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        self.seen += 1;
        if self.seen == self.fail_at {
            return Err(CodecError::Decode("the GPU device was removed".into()));
        }
        Ok(vec![picture(pts)])
    }
    fn flush(&mut self) -> Vec<DecodedFrame> {
        Vec::new()
    }
    fn reset(&mut self) {}
    fn name(&self) -> &str {
        "fake VA-API"
    }
}

static STARTED: AtomicUsize = AtomicUsize::new(0);

/// `gst_video_fallback`, counting how often the hybrid decoder starts it.
fn counted(entry: &SampleEntry, info: &StreamInfo) -> Result<Box<dyn VideoDecoder>> {
    STARTED.fetch_add(1, Ordering::SeqCst);
    gst_video_fallback(entry, info)
}

fn has_h264() -> bool {
    let codecs = system_codecs();
    println!("GStreamer on this machine: {}", codecs.describe());
    Expect::from_env()
        .check(codecs.h264_decoder, "H.264 decoder")
        .unwrap();
    codecs.h264_decoder
}

#[test]
fn a_hardware_decoder_that_fails_mid_stream_continues_in_gstreamer() {
    let (entry, info, samples) = clip();
    assert_eq!(samples.len(), 60);
    if !has_h264() {
        let why = gst_video_fallback(&entry, &info).err().unwrap().to_string();
        assert!(why.contains("GStreamer"), "{why}");
        return;
    }
    let before = STARTED.load(Ordering::SeqCst);
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: 25,
        }),
        entry,
        info,
    )
    .with_fallback(counted);
    let mut seen = Vec::new();
    for (bytes, pts) in &samples {
        for frame in decoder.decode(bytes, *pts).unwrap() {
            seen.push(frame.pts);
        }
    }
    for frame in decoder.flush() {
        seen.push(frame.pts);
    }
    assert!(!decoder.is_hardware(), "the hybrid still reports hardware");
    assert_eq!(STARTED.load(Ordering::SeqCst), before + 1);
    let wanted: BTreeSet<i64> = samples.iter().map(|s| s.1).collect();
    let got: BTreeSet<i64> = seen.iter().copied().collect();
    assert_eq!(got, wanted, "every picture comes out");
    assert_eq!(seen.len(), 60, "and none twice: {seen:?}");
}

#[test]
fn a_hardware_decoder_that_never_fails_never_starts_gstreamer() {
    let (entry, info, samples) = clip();
    let before = STARTED.load(Ordering::SeqCst);
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: usize::MAX,
        }),
        entry,
        info,
    )
    .with_fallback(counted);
    for (bytes, pts) in &samples {
        assert_eq!(decoder.decode(bytes, *pts).unwrap().len(), 1);
    }
    assert!(decoder.is_hardware());
    assert_eq!(STARTED.load(Ordering::SeqCst), before);
}

#[test]
fn the_setting_hardware_decoding_off_still_decodes_through_gstreamer() {
    let bytes = data("h264-bframes.mp4");
    filmcraft_os_codecs::register();
    filmcraft_codecs::hw::set_hardware_decoding(false);
    let source = filmcraft_codecs::open_bytes("clip.mp4", std::sync::Arc::from(bytes));
    filmcraft_codecs::hw::set_hardware_decoding(true);
    let source = match source {
        Ok(source) => source,
        Err(why) if !has_h264() => {
            assert!(why.to_string().contains("GStreamer"), "{why}");
            return;
        }
        Err(why) => panic!("{why}"),
    };
    if !has_h264() {
        return;
    }
    filmcraft_codecs::hw::set_hardware_decoding(false);
    let rate = source.info().video.as_ref().unwrap().frame_rate;
    let frame = source.video_frame(filmcraft_media::FrameRequest::full(
        rate.frame_duration() * 7,
    ));
    filmcraft_codecs::hw::set_hardware_decoding(true);
    assert!(frame.is_ok(), "{:?}", frame.err());
}
