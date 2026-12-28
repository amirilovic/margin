#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A hardware video decoder that fails hands the stream to the system's software decoder instead
//! of ending playback. On Windows the hardware decoder is Media Foundation with DXVA and the
//! software one is Microsoft's own decoder (`filmcraft-platform`'s `mf-software-decode`). No machine
//! the tests run on can make DXVA fail, so the failure is forced: the hardware decoder here is a
//! fake that fails on a chosen sample. The pictures are real `VideoFrame`s made by the same
//! NV12 reader the Windows decoders use.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use filmcraft_codecs::hw::{NalStreamInfo, StreamInfo};
use filmcraft_codecs::{CodecError, DecodedFrame, Result, VideoDecoder};
use filmcraft_isobmff::{AvcConfig, SampleEntry};
use filmcraft_platform::HybridDecoder;
use filmcraft_platform::biplanar::{Biplanar, Geometry, to_frame};

/// The `avcC` record of the committed clip: the bytes after the `avcC` tag.
fn avcc() -> Vec<u8> {
    // read the folder at run time so a test binary built elsewhere can be run from a copy
    let dir =
        std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").into());
    let file = std::fs::read(std::path::Path::new(&dir).join("../fixtures/small.mp4")).unwrap();
    let at = file.windows(4).position(|w| w == b"avcC").unwrap();
    let size = u32::from_be_bytes(file[at - 4..at].try_into().unwrap()) as usize;
    file[at + 4..at - 4 + size].to_vec()
}

fn entry_and_info() -> (SampleEntry, StreamInfo) {
    let record = avcc();
    let sps_len = usize::from(u16::from_be_bytes([record[6], record[7]]));
    let sps = record[8..8 + sps_len].to_vec();
    let rest = &record[8 + sps_len..];
    let pps_len = usize::from(u16::from_be_bytes([rest[1], rest[2]]));
    let pps = rest[3..3 + pps_len].to_vec();
    let info = NalStreamInfo::from_avcc(&record).unwrap();
    (
        SampleEntry::avc(AvcConfig::new(vec![sps], vec![pps], 4), 16, 16),
        info.into(),
    )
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

/// An IDR slice and a non-IDR slice, length-prefixed as in an MP4 sample.
const IDR: [u8; 6] = [0, 0, 0, 2, 0x65, 0x88];
const P: [u8; 6] = [0, 0, 0, 2, 0x41, 0x9A];

/// Stands in for the DXVA decoder: gives a picture per sample until the `fail_at`th, then fails.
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
        "fake DXVA"
    }
}

static SOFTWARE_MADE: AtomicUsize = AtomicUsize::new(0);
/// The tests that read the counter run one at a time: another test's fallback would change it.
static COUNTER: Mutex<()> = Mutex::new(());

/// Stands in for Microsoft's software decoder.
struct Software;

impl VideoDecoder for Software {
    fn decode(&mut self, _: &[u8], pts: i64) -> Result<Vec<DecodedFrame>> {
        Ok(vec![picture(pts)])
    }
    fn flush(&mut self) -> Vec<DecodedFrame> {
        Vec::new()
    }
    fn reset(&mut self) {}
    fn name(&self) -> &str {
        "fake software"
    }
}

fn software(_: &SampleEntry, _: &StreamInfo) -> Result<Box<dyn VideoDecoder>> {
    SOFTWARE_MADE.fetch_add(1, Ordering::SeqCst);
    Ok(Box::new(Software))
}

fn nothing(_: &SampleEntry, _: &StreamInfo) -> Result<Box<dyn VideoDecoder>> {
    Err(CodecError::Unsupported("no decoder".into()))
}

fn pts_of(frames: &[DecodedFrame]) -> Vec<i64> {
    frames.iter().map(|f| f.pts).collect()
}

#[test]
fn a_failed_hardware_decoder_continues_in_software_without_an_error() {
    let _one_at_a_time = COUNTER.lock().unwrap_or_else(|e| e.into_inner());
    let (entry, info) = entry_and_info();
    let before = SOFTWARE_MADE.load(Ordering::SeqCst);
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: 3,
        }),
        entry,
        info,
    )
    .with_fallback(software);
    assert!(decoder.is_hardware());
    // two pictures from the "hardware", then it fails: the caller still gets every picture once
    let mut got = Vec::new();
    for (i, sample) in [&IDR, &P, &P, &P].into_iter().enumerate() {
        got.extend(pts_of(&decoder.decode(sample, i as i64).unwrap()));
    }
    assert_eq!(got, [0, 1, 2, 3]);
    assert!(!decoder.is_hardware(), "the hybrid still reports hardware");
    assert_eq!(SOFTWARE_MADE.load(Ordering::SeqCst), before + 1);
}

#[test]
fn a_hardware_decoder_that_never_fails_never_starts_the_software_one() {
    let _one_at_a_time = COUNTER.lock().unwrap_or_else(|e| e.into_inner());
    let (entry, info) = entry_and_info();
    let before = SOFTWARE_MADE.load(Ordering::SeqCst);
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: usize::MAX,
        }),
        entry,
        info,
    )
    .with_fallback(software);
    for (i, sample) in [&IDR, &P].into_iter().enumerate() {
        assert_eq!(decoder.decode(sample, i as i64).unwrap().len(), 1);
    }
    assert!(decoder.is_hardware());
    assert_eq!(SOFTWARE_MADE.load(Ordering::SeqCst), before);
}

#[test]
fn without_a_software_decoder_the_failure_is_an_error_that_says_why() {
    // the build has no software H.264 decoder of its own, so a hybrid with no fallback has
    // nothing to continue with: this is the case the fallback closes on Windows
    let (entry, info) = entry_and_info();
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: 2,
        }),
        entry,
        info,
    );
    decoder.decode(&IDR, 0).unwrap();
    let why = decoder
        .decode(&P, 1)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        why.contains("the GPU device was removed") && why.contains("no software decoder"),
        "{why}"
    );
}

#[test]
fn a_fallback_that_cannot_start_reports_both_failures() {
    let (entry, info) = entry_and_info();
    let mut decoder = HybridDecoder::new(
        Box::new(Hardware {
            seen: 0,
            fail_at: 2,
        }),
        entry,
        info,
    )
    .with_fallback(nothing);
    decoder.decode(&IDR, 0).unwrap();
    let why = decoder
        .decode(&P, 1)
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(
        why.contains("the GPU device was removed") && why.contains("no decoder"),
        "{why}"
    );
}
