//! Media Foundation AAC against known signals and against files other software made (Windows only).
//! The macOS twin is `aac.rs`; the files are the same ones in `tests/data`.
//!
//! Where the machine has Microsoft's AAC decoder and encoder the tests decode and encode. Where it
//! lacks them (a Windows without Media Foundation), each test checks the sentence the editor
//! would show instead, and `FILMCRAFT_EXPECT_MF=1` turns that into a failure. Nothing is skipped.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::*;
use filmcraft_codecs::audio::HostAacDecoder as _;
use filmcraft_export::AudioEncoder as _;
use filmcraft_media::MediaSource;
use filmcraft_os_codecs::{MfAacDecoder, MfAacEncoder, system_codecs};

/// Whether this machine has the AAC codecs. When it has not, the constructors must say so, and
/// with `FILMCRAFT_EXPECT_MF` set that is a failure.
fn have_aac() -> bool {
    let codecs = system_codecs();
    println!("Media Foundation on this machine: {}", codecs.describe());
    if codecs.aac_decoder && codecs.aac_encoder {
        return true;
    }
    assert!(
        std::env::var_os("FILMCRAFT_EXPECT_MF").is_none(),
        "FILMCRAFT_EXPECT_MF is set and this machine lacks an AAC codec: {}",
        codecs.describe()
    );
    if !codecs.aac_encoder {
        let why = MfAacEncoder::new(48_000, 2, 128_000).err().unwrap();
        assert!(!why.is_empty());
    }
    if !codecs.aac_decoder {
        let why = MfAacDecoder::new(&[0x11, 0x90], 48_000).err().unwrap();
        assert!(!why.is_empty());
    }
    false
}

fn encode_all(enc: &mut MfAacEncoder, planar: &[Vec<f32>]) -> Vec<Vec<u8>> {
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

fn decode_all(dec: &mut MfAacDecoder, units: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let mut out: Vec<Vec<f32>> = Vec::new();
    for (i, u) in units.iter().enumerate() {
        let planar = dec.decode_unit(u).unwrap();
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

/// Where the tone starts in `out`: the encoder's priming is what the edit list skips, and the
/// decoder returns it as samples, so the onset is found, not assumed.
fn tone_onset(out: &[f32]) -> usize {
    onset(out, 0.2).unwrap()
}

#[test]
fn tone_survives_encode_and_decode() {
    if !have_aac() {
        return;
    }
    let rate = 48_000;
    let input = sine(rate, 1000.0, 0.5, rate as usize * 2);
    let mut enc = MfAacEncoder::new(rate, 2, 128_000).unwrap();
    assert_eq!(
        enc.audio_specific_config(),
        &[0x11, 0x90],
        "AAC-LC, 48 kHz, stereo"
    );
    let units = encode_all(&mut enc, &[input.clone(), input.clone()]);
    let mut dec = MfAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
    let out = decode_all(&mut dec, &units);
    assert_eq!(out.len(), 2);
    // the tone starts `priming` samples in, to within one coded frame
    let started = tone_onset(&out[0]);
    let skip = enc.priming_samples() as usize;
    println!("tone onset {started}, priming {skip}");
    assert!(
        started.abs_diff(skip) <= 1024,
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
    for (rate, channels, bitrate) in [
        (44_100u32, 1usize, 96_000u32),
        (44_100, 2, 128_000),
        (48_000, 1, 96_000),
    ] {
        let input = sine(rate, 1000.0, 0.5, rate as usize * 2);
        let mut enc = MfAacEncoder::new(rate, channels as u32, bitrate).unwrap();
        let units = encode_all(&mut enc, &vec![input.clone(); channels]);
        let mut dec = MfAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
        let out = decode_all(&mut dec, &units);
        assert_eq!(out.len(), channels, "{rate} Hz, {channels} channels");
        let skip = enc.priming_samples() as usize;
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
    let mut enc = MfAacEncoder::new(rate, 2, 128_000).unwrap();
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
    let mut enc = MfAacEncoder::new(rate, 1, 64_000).unwrap();
    let units = encode_all(&mut enc, &[x]);
    let mut dec = MfAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
    let straight = decode_all(&mut dec, &units);
    dec.reset();
    let from = 20;
    let again = decode_all(&mut dec, &units[from..]);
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
        std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR")
                .unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").into()),
        )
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
    assert!(
        diff_ms <= 1.0,
        "onset at {a} (ours) and {expected} (ffmpeg), {diff_ms:.2} ms apart"
    );
}

/// The tone of each channel of 5.1 in WAV order: L, R, C, LFE, Ls, Rs.
const SURROUND_HZ: [f64; 6] = [500.0, 700.0, 900.0, 80.0, 1300.0, 1500.0];

fn assert_surround_order(out: &[Vec<f32>], from: usize, rate: u32, who: &str) {
    assert_eq!(out.len(), 6, "{who}: channel count");
    for (c, own) in SURROUND_HZ.iter().enumerate() {
        let body = &out[c][from..from + 24_000];
        let mine = tone_amplitude(body, rate, *own);
        assert!(
            mine > 0.15,
            "{who}: channel {c} lost its {own} Hz tone ({mine:.3})"
        );
        for other in SURROUND_HZ.iter().filter(|h| *h != own) {
            let leak = tone_amplitude(body, rate, *other);
            assert!(
                leak < mine / 8.0,
                "{who}: channel {c} carries {other} Hz at {leak:.3} (own {mine:.3})"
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
    let mut enc = MfAacEncoder::new(rate, 6, 384_000).unwrap();
    let units = encode_all(&mut enc, &input);
    let mut dec = MfAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
    let out = decode_all(&mut dec, &units);
    assert_surround_order(
        &out,
        enc.priming_samples() as usize + 9600,
        rate,
        "our decoder",
    );
}

#[test]
fn surround_encoded_elsewhere_decodes_in_order_here() {
    if !have_aac() {
        return;
    }
    let source = open(data("surround-5.1.mp4"));
    let buf = source.audio(0, 96_000, 48_000).unwrap();
    assert_surround_order(&buf.channels, 20_000, 48_000, "decoded here");
}

#[test]
fn six_one_and_seven_one_streams_are_refused_not_decoded_in_a_guessed_order() {
    // refused before Media Foundation is asked, so this needs no codec
    for asc in [[0x11u8, 0xD8], [0x11, 0xE0], [0x11, 0xB8], [0x11, 0x80]] {
        let why = MfAacDecoder::new(&asc, 48_000).err().unwrap();
        assert!(why.contains("not supported"), "{asc:02x?}: {why}");
    }
}

#[test]
fn the_encoder_takes_one_two_or_six_channels_only() {
    for channels in [3, 4, 5, 7, 8] {
        let why = MfAacEncoder::new(48_000, channels, 256_000).err().unwrap();
        assert!(why.contains("channels"), "{channels}: {why}");
    }
}

/// The audio track's `AudioSpecificConfig`, sample rate and access units.
fn aac_units(name: &str) -> (Vec<u8>, u32, Vec<Vec<u8>>) {
    let bytes = data(name);
    let file = filmcraft_isobmff::open(bytes.clone()).unwrap();
    let at = file
        .tracks
        .iter()
        .position(|t| t.kind == filmcraft_isobmff::TrackKind::Audio)
        .unwrap();
    let asc = match &file.tracks[at].entries[0].codec {
        filmcraft_isobmff::CodecConfig::Aac(a) => (a.asc.clone(), a.sample_rate),
        other => panic!("{name}: not AAC ({})", other.name()),
    };
    let units = (0..file.tracks[at].samples.len())
        .map(|i| file.read_sample(&bytes, at, i).unwrap())
        .collect();
    (asc.0, asc.1, units)
}

#[test]
fn flush_gives_the_last_unit_so_every_unit_has_its_samples() {
    if !have_aac() {
        return;
    }
    // (file, samples per unit: 1024, or 2048 once SBR doubles the rate)
    for (name, per_unit) in [
        ("onset.mp4", 1024usize),
        ("he-aac.mp4", 2048),
        ("surround-5.1.mp4", 1024),
        ("tail.mp4", 1024),
    ] {
        let (asc, _, units) = aac_units(name);
        let mut dec = MfAacDecoder::new(&asc, 48_000).unwrap();
        let mut out = decode_all(&mut dec, &units);
        let held = dec.flush_unit().unwrap();
        for (o, h) in out.iter_mut().zip(held) {
            o.extend(h);
        }
        assert_eq!(
            out[0].len(),
            units.len() * per_unit,
            "{name}: {} units",
            units.len()
        );
        if name == "tail.mp4" {
            // the last unit is the samples ffmpeg decodes from it
            let raw = data("tail.last.f32");
            let want: Vec<f32> = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect();
            assert_eq!(want.len(), 1024);
            let got = &out[0][out[0].len() - 1024..];
            let worst = got
                .iter()
                .zip(&want)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(
                worst < 1e-4,
                "the last unit differs from ffmpeg's by {worst}"
            );
        }
    }
}

#[test]
fn flush_with_no_unit_given_returns_no_samples() {
    if !have_aac() {
        return;
    }
    let (asc, _, _) = aac_units("tail.mp4");
    let mut dec = MfAacDecoder::new(&asc, 48_000).unwrap();
    let held = dec.flush_unit().unwrap();
    assert!(held.iter().all(Vec::is_empty));
}

/// Where the sound of `buf` ends: the index of the last sample above 1e-3 in magnitude, plus one.
fn sound_end(buf: &[f32]) -> usize {
    buf.iter()
        .rposition(|v| v.abs() > 1e-3)
        .map_or(0, |i| i + 1)
}

#[test]
fn the_sound_of_a_file_runs_to_its_last_sample() {
    if !have_aac() {
        return;
    }
    let expected: usize = String::from_utf8(data("tail.expected"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // read from the start, the way playback and export do
    let whole = open(data("tail.mp4"))
        .audio(0, expected + 4096, 48_000)
        .unwrap();
    let ends = sound_end(&whole.channels[0]);
    println!("read from the start: sound ends at {ends}, ffmpeg's decode at {expected}");
    assert!(
        ends.abs_diff(expected) <= 1,
        "read from the start the sound ends at {ends}, ffmpeg's decode at {expected}"
    );
    // read by its last window after a seek
    let from = expected - 4096;
    let window = open(data("tail.mp4"))
        .audio(from as i64, 8192, 48_000)
        .unwrap();
    let ends = from + sound_end(&window.channels[0]);
    println!("read after a seek: sound ends at {ends}, ffmpeg's decode at {expected}");
    assert!(
        ends.abs_diff(expected) <= 1,
        "after a seek the sound ends at {ends}, ffmpeg's decode at {expected}"
    );
}

/// The settings the delay is measured at: rate, channels, bit rate.
const DELAY_SETTINGS: [(u32, usize, u32); 5] = [
    (44_100, 1, 64_000),
    (44_100, 2, 128_000),
    (48_000, 2, 128_000),
    (48_000, 2, 192_000),
    (48_000, 6, 384_000),
];

/// Whether channel `c` of a `channels`-channel stream is the LFE of 5.1 (channel 3 of 6).
fn is_lfe(channels: usize, c: usize) -> bool {
    channels == 6 && c == 3
}

/// Encodes 2 s of noise (a different seed per channel), decodes it and releases the last unit.
fn noise_round_trip(
    rate: u32,
    channels: usize,
    bitrate: u32,
) -> (MfAacEncoder, Vec<Vec<f32>>, Vec<Vec<f32>>) {
    let input: Vec<Vec<f32>> = (0..channels)
        .map(|c| noise(1 + c as u64, 0.3, rate as usize * 2))
        .collect();
    let mut enc = MfAacEncoder::new(rate, channels as u32, bitrate).unwrap();
    let units = encode_all(&mut enc, &input);
    let mut dec = MfAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
    let mut out = decode_all(&mut dec, &units);
    for (o, h) in out.iter_mut().zip(dec.flush_unit().unwrap()) {
        o.extend(h);
    }
    (enc, input, out)
}

#[test]
fn the_declared_priming_is_the_delay_of_noise_through_the_decoder() {
    if !have_aac() {
        return;
    }
    let mut wrong = Vec::new();
    for (rate, channels, bitrate) in DELAY_SETTINGS {
        let (enc, input, out) = noise_round_trip(rate, channels, bitrate);
        let priming = i64::from(enc.priming());
        for c in 0..channels {
            let peak = xcorr_peak(&input[c], &out[c], -1024, 3072);
            println!(
                "{rate} Hz, {channels} ch, {bitrate} b/s, channel {c}: lag {} (priming {priming}), \
                 peak {:.3}, next {:.3}",
                peak.lag, peak.value, peak.runner_up
            );
            if (peak.lag - priming).abs() > 2 {
                wrong.push(format!(
                    "{rate} Hz, {channels} ch, channel {c}: the real delay is {}, the encoder declares {priming}",
                    peak.lag
                ));
            }
            // the encoder band-limits the 5.1 LFE channel, so noise there has no sharp peak
            if !is_lfe(channels, c) && peak.value < 2.0 * peak.runner_up {
                wrong.push(format!(
                    "{rate} Hz, {channels} ch, channel {c}: no clear peak ({:.3} against {:.3})",
                    peak.value, peak.runner_up
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The correlation of `size` frames of the input from `from` with the output (read from
/// `priming` on), and the output's RMS over the same frames.
fn window_score(
    input: &[f32],
    out: &[f32],
    priming: usize,
    from: usize,
    size: usize,
) -> (f64, f64) {
    (
        norm_corr(
            &input[from..from + size],
            &out[priming + from..priming + from + size],
        ),
        rms(&out[priming + from..priming + from + size]),
    )
}

/// What the first and the last window are compared with: the lowest correlation and the median
/// level of the windows between them. A window's correlation moves by up to 0.1 by itself (the
/// encoder's quality follows the signal, most at 5.1), so one middle window, or the median, would
/// make the check depend on that. A start or end that is faded, misplaced or missing falls well
/// below the lowest ordinary window. The windows tile the input from frame 1 window on and stop
/// before the one that overlaps the last window.
fn middle_scores(input: &[f32], out: &[f32], priming: usize, size: usize) -> (f64, f64) {
    let last = input.len() - size;
    let inner: Vec<(f64, f64)> = (1..)
        .map(|w| w * size)
        .take_while(|from| from + size <= last)
        .map(|from| window_score(input, out, priming, from, size))
        .collect();
    let mut levels: Vec<f64> = inner.iter().map(|s| s.1).collect();
    levels.sort_by(f64::total_cmp);
    (
        inner.iter().map(|s| s.0).fold(f64::MAX, f64::min),
        levels[levels.len() / 2],
    )
}

/// Checks the first (`start`) or last window of every channel against the middle ones: not lower in
/// correlation than the lowest of them by more than 0.05, not lower in level by more than 1 dB.
/// The LFE channel of 5.1 is band-limited by the encoder and is skipped.
fn check_edge(start: bool, size: usize) {
    let mut wrong = Vec::new();
    for (rate, channels, bitrate) in DELAY_SETTINGS {
        let (enc, input, out) = noise_round_trip(rate, channels, bitrate);
        let priming = enc.priming() as usize;
        for c in 0..channels {
            if is_lfe(channels, c) {
                continue;
            }
            assert!(
                out[c].len() >= priming + input[c].len(),
                "{rate} Hz, {channels} ch: {} frames out, {} needed",
                out[c].len(),
                priming + input[c].len()
            );
            let (corr_mid, rms_mid) = middle_scores(&input[c], &out[c], priming, size);
            // the first window, or the input's last `size` frames
            let from = if start { 0 } else { input[c].len() - size };
            let (corr, level) = window_score(&input[c], &out[c], priming, from, size);
            let level = db(level / rms_mid);
            let what = if start { "start" } else { "end" };
            println!(
                "{rate} Hz, {channels} ch, channel {c}: {what} correlation {corr:.3} (lowest in the middle {corr_mid:.3}), \
                 {what} level {level:+.2} dB against the middle"
            );
            if corr < corr_mid - 0.05 || level < -1.0 {
                wrong.push(format!(
                    "{rate} Hz, {channels} ch, channel {c}: {what} correlation {corr:.3} against {corr_mid:.3}, level {level:+.2} dB"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_last_samples_of_the_input_come_out_after_the_priming() {
    if !have_aac() {
        return;
    }
    check_edge(false, 2048);
}

#[test]
fn the_start_of_the_input_comes_out_at_full_level() {
    if !have_aac() {
        return;
    }
    check_edge(true, 1024);
}
