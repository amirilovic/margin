//! GStreamer AAC against known signals and against files other software made (Linux only). The
//! macOS and Windows twins are `aac.rs` and `mf_aac.rs`; the files are the same ones in `tests/data`.
//!
//! Where the machine has an AAC decoder and encoder element the tests decode and encode. Where it
//! lacks them, each test checks the error the factories give instead. `FILMCRAFT_EXPECT_GST=1`
//! makes a missing codec a failure and `0` makes a found one a failure. Nothing is skipped.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::*;
use filmcraft_codecs::audio::HostAacDecoder;
use filmcraft_export::{AudioEncoder, ExportSettings, Format};
use filmcraft_media::MediaSource;
use filmcraft_os_codecs::{
    Expect, gst_aac_decoder_element, gst_aac_decoder_factory, gst_aac_encoder_factory, lc_asc,
    system_codecs,
};

/// Whether this machine has the AAC codecs, checked against `FILMCRAFT_EXPECT_GST`. When it has
/// not, the factories must say so.
fn have_aac() -> bool {
    let codecs = system_codecs();
    println!("GStreamer on this machine: {}", codecs.describe());
    let expect = Expect::from_env();
    expect.check(codecs.aac_decoder, "AAC decoder").unwrap();
    expect.check(codecs.aac_encoder, "AAC encoder").unwrap();
    if codecs.aac_decoder && codecs.aac_encoder {
        return true;
    }
    if !codecs.aac_decoder {
        let why = gst_aac_decoder_factory(&[0x11, 0x90], 48_000)
            .err()
            .unwrap();
        assert!(why.to_string().contains("GStreamer"), "{why}");
    }
    if !codecs.aac_encoder {
        let why = encoder(48_000, 2, 128).err().unwrap();
        assert!(why.to_string().contains("AAC export"), "{why}");
    }
    false
}

/// libav's decoder is sample exact; the others (fdk-aac's, faad) start about 15 ms late and are
/// only trusted with one and two channels.
fn libav() -> bool {
    let element = gst_aac_decoder_element();
    println!("AAC decoder element: {element:?}");
    element == Some("avdec_aac")
}

fn encoder(rate: u32, channels: u32, kbps: u32) -> filmcraft_export::Result<Box<dyn AudioEncoder>> {
    let mut settings = ExportSettings::default();
    settings.audio.bitrate_kbps = kbps;
    gst_aac_encoder_factory(Format::H264, rate, channels, &settings).unwrap()
}

fn encode_all(enc: &mut dyn AudioEncoder, planar: &[Vec<f32>]) -> Vec<Vec<u8>> {
    let mut units = Vec::new();
    // uneven chunks, as the export hands them over
    let n = planar[0].len();
    let mut at = 0;
    for step in [777usize, 1500, 4096, 333].iter().cycle() {
        if at >= n {
            break;
        }
        let end = (at + step).min(n);
        let chunk: Vec<Vec<f32>> = planar.iter().map(|c| c[at..end].to_vec()).collect();
        units.extend(enc.encode(&chunk).unwrap());
        at = end;
    }
    units.extend(enc.flush().unwrap());
    units
}

fn decode_all(dec: &mut dyn HostAacDecoder, units: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let mut out: Vec<Vec<f32>> = Vec::new();
    for (i, u) in units.iter().enumerate() {
        let planar = dec.decode(u).unwrap();
        if i < 4 {
            println!(
                "unit {i}: {} samples out",
                planar.first().map_or(0, Vec::len)
            );
        }
        if out.is_empty() {
            out = vec![Vec::new(); planar.len()];
        }
        for (o, p) in out.iter_mut().zip(planar) {
            o.extend(p);
        }
    }
    out
}

#[test]
fn tone_survives_encode_and_decode() {
    if !have_aac() {
        return;
    }
    let rate = 48_000;
    let input = sine(rate, 1000.0, 0.5, rate as usize * 2);
    let mut enc = encoder(rate, 2, 128).unwrap();
    let units = encode_all(&mut *enc, &[input.clone(), input.clone()]);
    let mut dec = gst_aac_decoder_factory(&lc_asc(rate, 2).unwrap(), rate).unwrap();
    println!("decoder lag {}", dec.lag());
    let out = decode_all(&mut *dec, &units);
    assert_eq!(out.len(), 2);
    let started = onset(&out[0], 0.2).unwrap();
    let skip = enc.priming() as usize;
    println!("tone onset {started}, priming {skip}");
    let slack = if libav() { 1024 } else { 1024 + 800 };
    assert!(
        started.abs_diff(skip) <= slack,
        "the tone starts at {started}, the encoder says its priming is {skip}"
    );
    let from = skip + 4800;
    let body = &out[0][from..from + 48_000];
    let level = db(rms(body) / rms(&input[4800..4800 + 48_000]));
    assert!(level.abs() < 1.5, "level off by {level:.2} dB");
    let at_1k = tone_amplitude(body, rate, 1000.0);
    let at_2k = tone_amplitude(body, rate, 2000.0);
    assert!(
        at_1k > 0.4 && at_2k < 0.02,
        "1 kHz {at_1k:.3}, 2 kHz {at_2k:.4}"
    );
}

#[test]
fn mono_and_other_rates_keep_level_and_frequency() {
    if !have_aac() {
        return;
    }
    for (rate, channels, kbps) in [
        (44_100u32, 1usize, 96u32),
        (44_100, 2, 128),
        (48_000, 1, 96),
    ] {
        let input = sine(rate, 1000.0, 0.5, rate as usize * 2);
        let mut enc = encoder(rate, channels as u32, kbps).unwrap();
        let units = encode_all(&mut *enc, &vec![input.clone(); channels]);
        let dec = gst_aac_decoder_factory(&lc_asc(rate, channels as u32).unwrap(), rate);
        if channels == 1 && gst_aac_decoder_element() == Some("faad") {
            // faad writes mono as stereo, so it is not used for it
            assert!(dec.err().unwrap().to_string().contains("mono"));
            continue;
        }
        let mut dec = dec.unwrap();
        let out = decode_all(&mut *dec, &units);
        assert_eq!(out.len(), channels, "{rate} Hz, {channels} channels");
        let skip = enc.priming() as usize;
        let body = &out[0][skip + 4800..skip + 4800 + rate as usize / 2];
        let level = db(rms(body) / rms(&input[4800..4800 + rate as usize / 2]));
        assert!(
            level.abs() < 1.5,
            "{rate} Hz, {channels} channels: level off by {level:.2} dB"
        );
        assert!(
            tone_amplitude(body, rate, 1000.0) > 0.4,
            "{rate} Hz, {channels} channels"
        );
    }
}

#[test]
fn priming_is_the_encoder_delay_and_the_last_unit_ends_with_the_input() {
    if !have_aac() {
        return;
    }
    let rate = 48_000;
    let mut enc = encoder(rate, 2, 128).unwrap();
    assert_eq!(enc.frame_size(), 1024);
    let n = 10_000usize;
    let x = sine(rate, 440.0, 0.3, n);
    let mut total = 0u64;
    for chunk in [&x[..3000], &x[3000..]] {
        total += enc.encode(&[chunk.to_vec(), chunk.to_vec()]).unwrap().len() as u64 * 1024;
    }
    let tail = enc.flush_timed().unwrap();
    total += tail.iter().map(|(_, d)| u64::from(*d)).sum::<u64>();
    assert_eq!(
        total,
        u64::from(enc.priming()) + n as u64,
        "media duration is priming plus input"
    );
}

#[test]
fn reset_forgets_the_signal() {
    if !have_aac() {
        return;
    }
    let rate = 44_100;
    let x = sine(rate, 1000.0, 0.5, rate as usize * 2);
    let mut enc = encoder(rate, 1, 64).unwrap();
    let units = encode_all(&mut *enc, &[x]);
    let dec = gst_aac_decoder_factory(&lc_asc(rate, 1).unwrap(), rate);
    if gst_aac_decoder_element() == Some("faad") {
        assert!(dec.err().unwrap().to_string().contains("mono"));
        return;
    }
    let mut dec = dec.unwrap();
    let straight = decode_all(&mut *dec, &units);
    dec.reset();
    let from = 20;
    let again = decode_all(&mut *dec, &units[from..]);
    let a = &straight[0][(from + 2) * 1024..];
    let b = &again[0][2 * 1024..];
    let n = a.len().min(b.len());
    let worst = a[..n]
        .iter()
        .zip(&b[..n])
        .map(|(p, q)| (p - q).abs())
        .fold(0.0f32, f32::max);
    assert!(worst < 1e-2, "samples differ by {worst} after a reset");
}

fn data(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name),
    )
    .unwrap()
}

fn open(bytes: Vec<u8>) -> Arc<dyn MediaSource> {
    filmcraft_os_codecs::register();
    filmcraft_codecs::open_bytes("x.mp4", Arc::from(bytes)).unwrap()
}

#[test]
fn he_aac_plays_at_the_sbr_rate() {
    if !have_aac() {
        return;
    }
    let rate = 48_000;
    let source = open(data("he-aac.mp4"));
    if !libav() {
        let why = source.audio(0, 96_000, 48_000).err().unwrap();
        assert!(why.to_string().contains("HE-AAC"), "{why}");
        return;
    }
    let audio = source.info().audio_streams.first().cloned().unwrap();
    assert_eq!(
        audio.sample_rate, 48_000,
        "the file plays at the SBR rate, not the 24 kHz core rate"
    );
    let buf = source.audio(0, 96_000, 48_000).unwrap();
    assert_eq!(buf.sample_rate, 48_000);
    let body = &buf.channels[0][24_000..72_000];
    let level = db(rms(body) / rms(&sine(rate, 1000.0, 0.5, 48_000)));
    assert!(level.abs() < 1.5, "HE-AAC level off by {level:.2} dB");
    assert!(tone_amplitude(body, rate, 1000.0) > 0.4);
}

#[test]
fn the_tone_starts_where_ffmpeg_heard_it() {
    if !have_aac() {
        return;
    }
    let expected: usize = String::from_utf8(data("onset.expected"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let source = open(data("onset.mp4"));
    let ours = source.audio(0, 72_000, 48_000).unwrap();
    let a = onset(&ours.channels[0], 0.2).unwrap();
    let diff_ms = (a as f64 - expected as f64).abs() / 48.0;
    let allowed = if libav() { 1.0 } else { 25.0 };
    assert!(
        diff_ms <= allowed,
        "onset at {a} (ours) and {expected} (ffmpeg), {diff_ms:.2} ms apart"
    );
}

/// The tone of each channel of 5.1 in WAV order: L, R, C, LFE, Ls, Rs.
const SURROUND_HZ: [f64; 6] = [500.0, 700.0, 900.0, 80.0, 1300.0, 1500.0];

fn assert_surround_order(out: &[Vec<f32>], from: usize, rate: u32, who: &str) {
    assert_eq!(out.len(), 6, "{who}: channel count");
    // the level of every tone in every channel, for the message when the order is wrong
    let matrix: Vec<Vec<String>> = out
        .iter()
        .map(|c| {
            let body = &c[from..from + 24_000];
            SURROUND_HZ
                .iter()
                .map(|h| format!("{:.2}", tone_amplitude(body, rate, *h)))
                .collect()
        })
        .collect();
    for (c, own) in SURROUND_HZ.iter().enumerate() {
        let body = &out[c][from..from + 24_000];
        let mine = tone_amplitude(body, rate, *own);
        assert!(
            mine > 0.15,
            "{who}: channel {c} lost its {own} Hz tone ({mine:.3}); levels of {SURROUND_HZ:?} per channel: {matrix:?}"
        );
        for other in SURROUND_HZ.iter().filter(|h| *h != own) {
            let leak = tone_amplitude(body, rate, *other);
            assert!(
                leak < mine / 8.0,
                "{who}: channel {c} carries {other} Hz at {leak:.3} (own {mine:.3}); levels: {matrix:?}"
            );
        }
    }
}

#[test]
fn surround_channels_keep_their_order() {
    if !have_aac() {
        return;
    }
    let rate = 48_000;
    let input: Vec<Vec<f32>> = SURROUND_HZ
        .iter()
        .map(|h| sine(rate, *h, 0.3, rate as usize * 2))
        .collect();
    let mut enc = match encoder(rate, 6, 384) {
        Ok(enc) => enc,
        Err(why) => {
            // the system's encoder may be VisualOn's, which takes one and two channels
            assert!(why.to_string().contains("6 channels"), "{why}");
            return;
        }
    };
    let units = encode_all(&mut *enc, &input);
    let dec = gst_aac_decoder_factory(&lc_asc(rate, 6).unwrap(), rate);
    if !libav() {
        // only libav's decoder is trusted with the order of six channels
        assert!(dec.err().unwrap().to_string().contains("5.1"));
        return;
    }
    let mut dec = dec.unwrap();
    let out = decode_all(&mut *dec, &units);
    assert_surround_order(&out, enc.priming() as usize + 9600, rate, "our decoder");
}

#[test]
fn surround_encoded_elsewhere_decodes_in_order_here() {
    if !have_aac() {
        return;
    }
    let source = open(data("surround-5.1.mp4"));
    if !libav() {
        let why = source.audio(0, 96_000, 48_000).err().unwrap();
        assert!(why.to_string().contains("5.1"), "{why}");
        return;
    }
    let buf = source.audio(0, 96_000, 48_000).unwrap();
    assert_surround_order(&buf.channels, 20_000, 48_000, "decoded here");
}

#[test]
fn six_one_and_seven_one_streams_are_refused_not_decoded_in_a_guessed_order() {
    // refused before GStreamer is asked, so this needs no codec
    for asc in [[0x11u8, 0xD8], [0x11, 0xE0], [0x11, 0xB8], [0x11, 0x80]] {
        let why = gst_aac_decoder_factory(&asc, 48_000).err().unwrap();
        assert!(
            why.to_string().contains("not supported"),
            "{asc:02x?}: {why}"
        );
    }
}

#[test]
fn the_encoder_takes_one_two_or_six_channels_only() {
    for channels in [3, 4, 5, 7, 8] {
        let why = encoder(48_000, channels, 256).err().unwrap();
        assert!(why.to_string().contains("channels"), "{channels}: {why}");
    }
}
