//! Checks that other software decodes what this crate's AAC encoder writes. It needs `ffmpeg` on
//! the path and runs on a Mac by hand, through `extensions/filmcraft/scripts/cross-check-ffmpeg.sh`,
//! which saves the output. CI does not run it: the tests in `tests/` need no external tool.
//!
//! Each check panics with what it saw, so the exit code says whether all passed.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(target_os = "macos")]
#[path = "../tests/common/mod.rs"]
mod common;

#[cfg(target_os = "macos")]
mod mac {

    use std::path::Path;
    use std::process::Command;

    use super::common::{db, rms, sine, tone_amplitude};
    use filmcraft_export::AudioEncoder as _;
    use filmcraft_os_codecs::{ToolboxAacDecoder, ToolboxAacEncoder};

    const SURROUND_HZ: [f64; 6] = [500.0, 700.0, 900.0, 80.0, 1300.0, 1500.0];

    fn encode_all(enc: &mut ToolboxAacEncoder, planar: &[Vec<f32>]) -> Vec<Vec<u8>> {
        let mut units = Vec::new();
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

    /// What ffmpeg decodes from `file`'s first audio stream: planar f32, `channels` channels at `rate`.
    fn ffmpeg_decode(file: &Path, channels: usize, rate: u32) -> Vec<Vec<f32>> {
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(file)
            .args(["-map", "0:a:0", "-f", "f32le", "-ac"])
            .arg(channels.to_string())
            .arg("-ar")
            .arg(rate.to_string())
            .arg("-")
            .output()
            .expect("ffmpeg must be on the path");
        assert!(
            out.status.success(),
            "ffmpeg: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let samples: Vec<f32> = out
            .stdout
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let mut planar = vec![Vec::new(); channels];
        for frame in samples.chunks_exact(channels) {
            for (c, s) in frame.iter().enumerate() {
                planar[c].push(*s);
            }
        }
        planar
    }

    /// An ADTS stream of `units`: AAC-LC at 48 kHz with the given channel configuration.
    fn adts(units: &[Vec<u8>], configuration: u8) -> Vec<u8> {
        let mut out = Vec::new();
        for u in units {
            let len = u.len() + 7;
            out.extend([
                0xFF,
                0xF1,
                (1 << 6) | (3 << 2) | (configuration >> 2),
                ((configuration & 3) << 6) | ((len >> 11) as u8 & 3),
                (len >> 3) as u8,
                ((len & 7) << 5) as u8 | 0x1F,
                0xFC,
            ]);
            out.extend(u);
        }
        out
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "filmcraft-cross-check-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Surround written here decodes in WAV order in ffmpeg.
    fn surround_decodes_in_order_elsewhere() {
        let rate = 48_000;
        let input: Vec<Vec<f32>> = SURROUND_HZ
            .iter()
            .map(|h| sine(rate, *h, 0.3, rate as usize * 2))
            .collect();
        let mut enc = ToolboxAacEncoder::new(rate, 6, 384_000).unwrap();
        let units = encode_all(&mut enc, &input);
        let dir = scratch("surround");
        std::fs::write(dir.join("s.aac"), adts(&units, 6)).unwrap();
        let out = ffmpeg_decode(&dir.join("s.aac"), 6, rate);
        for (c, own) in SURROUND_HZ.iter().enumerate() {
            let body = &out[c][20_000..44_000];
            let mine = tone_amplitude(body, rate, *own);
            assert!(
                mine > 0.2,
                "ffmpeg: channel {c} lost its {own} Hz tone ({mine:.3})"
            );
            for other in SURROUND_HZ.iter().filter(|h| *h != own) {
                let leak = tone_amplitude(body, rate, *other);
                assert!(
                    leak < mine / 10.0,
                    "ffmpeg: channel {c} carries {other} Hz at {leak:.3} (own {mine:.3})"
                );
            }
        }
        println!("ok: 5.1 written here decodes in WAV order in ffmpeg");
    }

    /// Stereo and mono written here keep their level and tone in ffmpeg, and our decoder and ffmpeg
    /// agree on the samples they decode from the same file.
    fn level_and_samples_agree_with_ffmpeg() {
        for (rate, channels, bitrate) in [(48_000u32, 2usize, 128_000u32), (44_100, 1, 96_000)] {
            let input = sine(rate, 1000.0, 0.5, rate as usize * 2);
            let mut enc = ToolboxAacEncoder::new(rate, channels as u32, bitrate).unwrap();
            let units = encode_all(&mut enc, &vec![input.clone(); channels]);
            let dir = scratch("level");
            let configuration = if channels == 1 { 1 } else { 2 };
            let index = if rate == 44_100 { 4 } else { 3 };
            // the ADTS header carries the sampling frequency index of this rate
            let mut stream = adts(&units, configuration);
            let mut at = 0;
            while at < stream.len() {
                let len = ((usize::from(stream[at + 3]) & 3) << 11)
                    | (usize::from(stream[at + 4]) << 3)
                    | (usize::from(stream[at + 5]) >> 5);
                stream[at + 2] = (1 << 6) | (index << 2) | (configuration >> 2);
                at += len;
            }
            std::fs::write(dir.join("t.aac"), stream).unwrap();
            let theirs = ffmpeg_decode(&dir.join("t.aac"), channels, rate);
            let mut dec = ToolboxAacDecoder::new(enc.audio_specific_config(), rate).unwrap();
            let mut ours: Vec<f32> = Vec::new();
            for u in &units {
                ours.extend(dec.decode_unit(u).unwrap().remove(0));
            }
            let skip = enc.priming_samples() as usize;
            let body = &theirs[0][skip + 4800..skip + 4800 + rate as usize / 2];
            let level = db(rms(body) / rms(&input[4800..4800 + rate as usize / 2]));
            assert!(
                level.abs() < 1.0,
                "{rate} Hz, {channels} channels: ffmpeg level off by {level:.2} dB"
            );
            let n = ours.len().min(theirs[0].len());
            let a = &ours[skip + 4800..skip + 4800 + rate as usize / 2];
            let b = &theirs[0][skip + 4800..skip + 4800 + rate as usize / 2];
            let worst = a
                .iter()
                .zip(b)
                .map(|(p, q)| (p - q).abs())
                .fold(0.0f32, f32::max);
            assert!(
                n > 0 && worst < 0.01,
                "{rate} Hz, {channels} channels: samples differ by {worst}"
            );
        }
        println!("ok: level and samples agree with ffmpeg");
    }

    pub fn run() {
        surround_decodes_in_order_elsewhere();
        level_and_samples_agree_with_ffmpeg();
    }
}

#[cfg(target_os = "macos")]
fn main() {
    mac::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("cross_check runs on macOS only");
}
