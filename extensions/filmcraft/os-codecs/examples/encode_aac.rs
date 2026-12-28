//! Writes what the Media Foundation AAC encoder makes as ADTS files, so `ffprobe` and `ffmpeg` on
//! another machine can read them (scenario S6 of #109):
//!
//!   encode_aac <folder>      writes stereo.aac (48 kHz stereo, 128 kbps) and surround.aac
//!                            (48 kHz 5.1, 384 kbps asked for) of one tone per channel
//!
//! Windows only. A hand tool: it needs Media Foundation's AAC encoder.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[cfg(windows)]
fn main() {
    use filmcraft_export::AudioEncoder as _;
    use filmcraft_os_codecs::MfAacEncoder;

    fn adts(unit: &[u8], channels: u32) -> Vec<u8> {
        // AAC-LC, 48 kHz (index 3), no CRC
        let len = unit.len() + 7;
        let mut h = [0u8; 7];
        h[0] = 0xFF;
        h[1] = 0xF1;
        h[2] = (1 << 6) | (3 << 2) | ((channels >> 2) as u8 & 1);
        h[3] = (((channels & 3) as u8) << 6) | ((len >> 11) as u8 & 3);
        h[4] = (len >> 3) as u8;
        h[5] = (((len & 7) as u8) << 5) | 0x1F;
        h[6] = 0xFC;
        let mut out = h.to_vec();
        out.extend_from_slice(unit);
        out
    }

    let folder = std::path::PathBuf::from(std::env::args().nth(1).unwrap());
    std::fs::create_dir_all(&folder).unwrap();
    let rate = 48_000u32;
    for (name, tones, bitrate) in [
        ("stereo", vec![500.0f64, 700.0], 128_000u32),
        (
            "surround",
            vec![500.0, 700.0, 900.0, 80.0, 1300.0, 1500.0],
            384_000,
        ),
    ] {
        let channels = tones.len() as u32;
        let planar: Vec<Vec<f32>> = tones
            .iter()
            .map(|hz| {
                (0..rate as usize * 2)
                    .map(|i| {
                        (0.3 * (2.0 * std::f64::consts::PI * hz * i as f64 / f64::from(rate)).sin())
                            as f32
                    })
                    .collect()
            })
            .collect();
        let mut enc = MfAacEncoder::new(rate, channels, bitrate).unwrap();
        let mut units = Vec::new();
        for start in (0..planar[0].len()).step_by(4096) {
            let end = (start + 4096).min(planar[0].len());
            let chunk: Vec<Vec<f32>> = planar.iter().map(|c| c[start..end].to_vec()).collect();
            units.extend(enc.encode(&chunk).unwrap());
        }
        units.extend(enc.flush().unwrap());
        let mut file = Vec::new();
        for u in &units {
            file.extend(adts(u, channels));
        }
        let path = folder.join(format!("{name}.aac"));
        std::fs::write(&path, file).unwrap();
        println!(
            "{}: {} units, config {:02x?}, priming {}",
            path.display(),
            units.len(),
            enc.audio_specific_config(),
            enc.priming_samples()
        );
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("encode_aac runs on Windows only");
}
