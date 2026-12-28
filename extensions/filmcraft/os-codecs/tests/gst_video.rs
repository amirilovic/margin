//! H.264 and HEVC through GStreamer's decoders, against what ffmpeg decodes (Linux only).
//!
//! `tests/data/*.crc` hold ffmpeg's Adler-32 of every decoded picture (`-f framecrc`) in
//! presentation order. The decoders are bit exact, so the planes FilmCraft reads must match, for 8
//! and 10 bits, with B-frames, in order and after seeks (which reset the decoder). Where the machine
//! has no decoder for a codec the test checks the error instead, and `FILMCRAFT_EXPECT_GST=1` makes
//! that a failure. Nothing is skipped.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use filmcraft_frame::PixelData;
use filmcraft_media::{FrameRequest, MediaSource};
use filmcraft_os_codecs::{Expect, system_codecs};

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

fn adler32(parts: &[&[u8]]) -> u32 {
    // ffmpeg's `framecrc` starts the sum at 0, not 1
    let (mut a, mut b) = (0u32, 0u32);
    for part in parts {
        for byte in *part {
            a = (a + u32::from(*byte)) % 65_521;
            b = (b + a) % 65_521;
        }
    }
    (b << 16) | a
}

/// ffmpeg's checksums of the clip, in presentation order.
fn expected(name: &str) -> Vec<u32> {
    String::from_utf8(data(&format!("{name}.crc")))
        .unwrap()
        .lines()
        .map(|line| {
            let crc = line.split_whitespace().nth(1).unwrap();
            u32::from_str_radix(crc.trim_start_matches("0x"), 16).unwrap()
        })
        .collect()
}

fn open(name: &str) -> Arc<dyn MediaSource> {
    // the order the editor registers in: system codecs first, hardware decoders in front of them
    filmcraft_os_codecs::register();
    filmcraft_platform::register();
    filmcraft_codecs::open_bytes("clip.mp4", Arc::from(data(name))).unwrap()
}

/// The Adler-32 of the planes of the picture at `index`, as ffmpeg's raw planar format lays them out.
fn checksum(source: &dyn MediaSource, index: i64) -> Result<u32, String> {
    let rate = source.info().video.as_ref().unwrap().frame_rate;
    let frame = source
        .video_frame(FrameRequest::full(rate.frame_duration() * index))
        .map_err(|e| e.to_string())?;
    Ok(match &frame.data {
        PixelData::Yuv8 { planes, .. } => adler32(&[&planes[0], &planes[1], &planes[2]]),
        PixelData::Yuv16 { planes, .. } => {
            let bytes: Vec<Vec<u8>> = planes
                .iter()
                .map(|p| p.iter().flat_map(|s| s.to_le_bytes()).collect())
                .collect();
            adler32(&[&bytes[0], &bytes[1], &bytes[2]])
        }
        _ => return Err("the picture is not planar YUV".into()),
    })
}

/// Whether the machine has the decoder for `codec` (`H.264` or `HEVC`), checked against
/// `FILMCRAFT_EXPECT_GST`.
fn has_decoder(codec: &str) -> bool {
    let codecs = system_codecs();
    println!("GStreamer on this machine: {}", codecs.describe());
    let found = if codec == "H.264" {
        codecs.h264_decoder
    } else {
        codecs.hevc_decoder
    };
    Expect::from_env()
        .check(found, &format!("{codec} decoder"))
        .unwrap();
    found
}

/// The luma plane of the picture at `index`, as 16-bit samples.
fn luma(source: &dyn MediaSource, index: i64) -> Vec<u16> {
    let rate = source.info().video.as_ref().unwrap().frame_rate;
    let frame = source
        .video_frame(FrameRequest::full(rate.frame_duration() * index))
        .unwrap();
    match &frame.data {
        PixelData::Yuv8 { planes, .. } => planes[0].iter().map(|v| u16::from(*v)).collect(),
        PixelData::Yuv16 { planes, .. } => planes[0].to_vec(),
        _ => panic!("the picture is not planar YUV"),
    }
}

/// The PSNR of two luma planes, for `bits` per sample.
fn psnr(a: &[u16], b: &[u16], bits: u32) -> f64 {
    assert_eq!(a.len(), b.len(), "the pictures have different sizes");
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(p, q)| (f64::from(*p) - f64::from(*q)).powi(2))
        .sum();
    if sum == 0.0 {
        return f64::INFINITY;
    }
    let peak = f64::from((1u32 << bits) - 1);
    10.0 * (peak * peak * a.len() as f64 / sum).log10()
}

/// Decodes `name` in order and after jumps. The decoder is ffmpeg's libav where it is installed, and
/// then every picture must equal ffmpeg's. Another decoder (OpenH264's does not decode every stream
/// to the same bits) must stay within 35 dB of ffmpeg's pictures 0, 30 and 59. Either way a jump
/// must give the picture the in-order pass gave: that is what a reset must keep.
fn decodes_like_ffmpeg(name: &str, codec: &str, libav_element: &str, bits: u32) {
    let crcs = expected(name);
    assert_eq!(crcs.len(), 60);
    let source = open(&format!("{name}.mp4"));
    if !has_decoder(codec) {
        let why = checksum(&*source, 0).unwrap_err();
        assert!(why.contains("GStreamer"), "{why}");
        return;
    }
    if bits == 10 && !filmcraft_os_codecs::gst_has_element(libav_element) {
        // libde265 decodes Main only
        let why = checksum(&*source, 0).unwrap_err();
        assert!(why.contains("Main"), "{why}");
        return;
    }
    let exact = filmcraft_os_codecs::gst_has_element(libav_element);
    println!("{name}: exact comparison {exact}");
    let mut seen = Vec::new();
    for (i, crc) in crcs.iter().enumerate() {
        let got = checksum(&*source, i as i64).unwrap();
        if exact {
            let same_as = crcs.iter().position(|c| *c == got);
            assert_eq!(
                got, *crc,
                "{name}: picture {i} in order (the picture given is ffmpeg's picture {same_as:?})"
            );
        }
        seen.push(got);
    }
    if !exact {
        let reference = data(&format!("{name}.ref"));
        let per = reference.len() / 3;
        for (n, at) in [0i64, 30, 59].into_iter().enumerate() {
            let bytes = &reference[n * per..(n + 1) * per];
            let luma_len = luma(&*source, at).len();
            let want: Vec<u16> = if bits == 8 {
                bytes[..luma_len].iter().map(|v| u16::from(*v)).collect()
            } else {
                bytes[..luma_len * 2]
                    .chunks(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect()
            };
            let db = psnr(&luma(&*source, at), &want, bits);
            println!("{name}: picture {at} is {db:.1} dB from ffmpeg's");
            assert!(
                db >= 35.0,
                "{name}: picture {at} is only {db:.1} dB from ffmpeg's"
            );
        }
    }
    // jumps, as scrubbing does: backwards, far forwards, and onto a key frame
    for i in [45i64, 3, 59, 0, 30, 31, 12, 12, 40, 41, 2] {
        assert_eq!(
            checksum(&*source, i),
            Ok(seen[i as usize]),
            "{name}: picture {i} after a jump differs from the one in order"
        );
    }
}

#[test]
fn h264_with_b_frames_matches_ffmpeg() {
    decodes_like_ffmpeg("h264-bframes", "H.264", "avdec_h264", 8);
}

#[test]
fn hevc_main_matches_ffmpeg() {
    decodes_like_ffmpeg("hevc-main", "HEVC", "avdec_h265", 8);
}

#[test]
fn hevc_main_10_matches_ffmpeg() {
    decodes_like_ffmpeg("hevc-main10", "HEVC", "avdec_h265", 10);
}

#[test]
fn the_committed_clip_decodes_every_picture() {
    let source = {
        filmcraft_os_codecs::register();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/small.mp4");
        filmcraft_codecs::open_bytes("small.mp4", Arc::from(std::fs::read(path).unwrap())).unwrap()
    };
    if !has_decoder("H.264") {
        assert!(checksum(&*source, 0).is_err());
        return;
    }
    let count = 60;
    let mut seen = std::collections::HashSet::new();
    for i in 0..count {
        seen.insert(checksum(&*source, i).unwrap());
    }
    assert!(
        seen.len() > 50,
        "the pictures differ: {} distinct of {count}",
        seen.len()
    );
}
