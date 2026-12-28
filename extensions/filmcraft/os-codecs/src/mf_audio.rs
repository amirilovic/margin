//! The pure parts of AAC through Media Foundation: what an `AudioSpecificConfig` becomes in
//! Microsoft's decoder's input type, which settings Microsoft's encoder accepts, channel order, and
//! the 16-bit PCM it takes and gives. Nothing here calls Windows, so it is tested on every OS.

use crate::asc::{Asc, parse_asc};

/// Samples per AAC access unit.
pub const FRAME: usize = 1024;

/// `eAACProfileLevel`: AAC Profile Level 2 (stereo AAC-LC), the value Media Foundation writes by default.
const LEVEL_AAC_L2: u16 = 0x29;
/// AAC Profile Level 4 (up to 5.1 AAC-LC).
const LEVEL_AAC_L4: u16 = 0x2A;
/// HE-AAC Profile Level 2.
const LEVEL_HE_AAC_L2: u16 = 0x2C;

/// What the AAC decoder's input media type holds for one stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecoderInput {
    pub channels: u32,
    /// `MF_MT_AUDIO_SAMPLES_PER_SECOND` of the input type: the rate of the core codec.
    pub core_rate: u32,
    /// The rate the pictures of sound are wanted at: twice the core rate for HE-AAC with SBR.
    pub output_rate: u32,
    /// `MF_MT_AAC_PAYLOAD_TYPE`: 0 is raw access units, which is what an MP4 holds.
    pub payload_type: u32,
    /// `MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION`.
    pub profile_level: u32,
    /// `MF_MT_USER_DATA`: the 12 bytes of `HEAACWAVEINFO` after the `WAVEFORMATEX`, then the
    /// `AudioSpecificConfig`.
    pub user_data: Vec<u8>,
}

/// The decoder input for the stream `asc` describes, played at `output_rate` (twice the core rate
/// for HE-AAC with SBR, `0` for what the config signals). Refuses what the decoder is not
/// checked on: parametric stereo and more than six channels.
pub fn decoder_input(asc: &[u8], output_rate: u32) -> Result<DecoderInput, String> {
    let c: Asc = parse_asc(asc)?;
    if c.parametric_stereo {
        return Err("parametric stereo is not supported".into());
    }
    let sbr = c.extension_rate.is_some();
    let output = if output_rate == c.core_rate * 2 {
        output_rate
    } else {
        c.extension_rate
            .filter(|_| output_rate == 0 || output_rate == c.core_rate * 2)
            .unwrap_or(c.core_rate)
    };
    let level = if sbr {
        LEVEL_HE_AAC_L2
    } else if c.channels > 2 {
        LEVEL_AAC_L4
    } else {
        LEVEL_AAC_L2
    };
    let mut user_data = Vec::with_capacity(12 + asc.len());
    // wPayloadType, wAudioProfileLevelIndication, wStructType, wReserved1, dwReserved2
    user_data.extend_from_slice(&0u16.to_le_bytes());
    user_data.extend_from_slice(&level.to_le_bytes());
    user_data.extend_from_slice(&0u16.to_le_bytes());
    user_data.extend_from_slice(&0u16.to_le_bytes());
    user_data.extend_from_slice(&0u32.to_le_bytes());
    user_data.extend_from_slice(asc);
    Ok(DecoderInput {
        channels: c.channels,
        core_rate: c.core_rate,
        output_rate: output,
        payload_type: 0,
        profile_level: u32::from(level),
        user_data,
    })
}

/// What Microsoft's AAC encoder is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderSettings {
    pub sample_rate: u32,
    pub channels: u32,
    /// `MF_MT_AUDIO_AVG_BYTES_PER_SECOND` of the output type: one of [`ENCODER_BYTE_RATES`].
    pub bytes_per_second: u32,
}

/// The bit rates Microsoft's AAC encoder accepts, in bytes per second.
pub const ENCODER_BYTE_RATES: [u32; 4] = [12_000, 16_000, 20_000, 24_000];

/// The settings the encoder takes for `rate` Hz, `channels` channels and about `bits_per_second`:
/// 44.1 or 48 kHz, 1, 2 or 6 channels, and the nearest accepted bit rate (the lower one on a tie).
/// Anything else is declined with the reason.
pub fn encoder_settings(
    rate: u32,
    channels: u32,
    bits_per_second: u32,
) -> Result<EncoderSettings, String> {
    if !matches!(channels, 1 | 2 | 6) {
        return Err(format!("{channels} channels"));
    }
    if !matches!(rate, 44_100 | 48_000) {
        return Err(format!("{rate} Hz, which is not 44100 or 48000"));
    }
    let wanted = bits_per_second / 8;
    let bytes_per_second = ENCODER_BYTE_RATES
        .iter()
        .copied()
        .min_by_key(|r| (r.abs_diff(wanted), *r))
        .ok_or_else(|| "no bit rate".to_string())?;
    Ok(EncoderSettings {
        sample_rate: rate,
        channels,
        bytes_per_second,
    })
}

/// The `AudioSpecificConfig` of an AAC-LC stream at `rate` Hz (44.1 or 48 kHz) with 1, 2 or 6
/// channels: what the encoder's output type should hold, for a transform that does not write it.
pub fn lc_asc(rate: u32, channels: u32) -> Option<Vec<u8>> {
    let rate_index: u16 = match rate {
        48_000 => 3,
        44_100 => 4,
        _ => return None,
    };
    let config: u16 = match channels {
        1 | 2 | 6 => channels as u16,
        _ => return None,
    };
    // object type 2 (5 bits), rate index (4), channel configuration (4), then three zero bits
    let bits: u16 = (2 << 11) | (rate_index << 7) | (config << 3);
    Some(bits.to_be_bytes().to_vec())
}

/// The sentence for an AAC export the system's encoder declines, the same as on macOS.
pub fn declined_sentence(channels: u32, rate: u32, kbps: u32, why: &str) -> String {
    format!(
        "AAC export: the system AAC encoder declined {channels} channels at {rate} Hz and {kbps} kbps ({why}); change the audio settings"
    )
}

/// `MF_MT_AUDIO_CHANNEL_MASK` for a channel count: front left and right, centre, low frequency and
/// the back (or side) pair, in `WAVEFORMATEXTENSIBLE` bit order.
pub fn channel_mask(channels: u32) -> Option<u32> {
    match channels {
        1 => Some(0x4),
        2 => Some(0x3),
        6 => Some(0x3F),
        _ => None,
    }
}

/// Media Foundation writes and reads the channels in the order of the bits of the channel mask,
/// which is the WAV order the rest of FilmCraft uses (L R C LFE Ls Rs for 5.1). This is the source
/// channel to take for each channel on the other side, which for both directions is the same list.
pub fn wave_order(channels: u32) -> Option<&'static [usize]> {
    Some(match channels {
        1 => &[0],
        2 => &[0, 1],
        6 => &[0, 1, 2, 3, 4, 5],
        _ => return None,
    })
}

/// Little-endian 16-bit PCM, interleaved, as planar `f32` in `-1.0..1.0`.
pub fn pcm16_to_planar(bytes: &[u8], channels: usize) -> Vec<Vec<f32>> {
    let channels = channels.max(1);
    let frames = bytes.len() / (2 * channels);
    let mut planar = vec![Vec::with_capacity(frames); channels];
    for frame in bytes.chunks_exact(2 * channels) {
        for (c, s) in frame.as_chunks::<2>().0.iter().enumerate() {
            planar[c].push(f32::from(i16::from_le_bytes(*s)) / 32768.0);
        }
    }
    planar
}

/// Little-endian 32-bit float PCM, interleaved, as planar `f32`.
pub fn float_to_planar(bytes: &[u8], channels: usize) -> Vec<Vec<f32>> {
    let channels = channels.max(1);
    let frames = bytes.len() / (4 * channels);
    let mut planar = vec![Vec::with_capacity(frames); channels];
    for frame in bytes.chunks_exact(4 * channels) {
        for (c, s) in frame.as_chunks::<4>().0.iter().enumerate() {
            planar[c].push(f32::from_le_bytes(*s));
        }
    }
    planar
}

/// Planar `f32` as little-endian 16-bit PCM, interleaved, rounded and clamped.
pub fn planar_to_pcm16(planar: &[Vec<f32>]) -> Vec<u8> {
    let frames = planar.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(frames * planar.len() * 2);
    for i in 0..frames {
        for channel in planar {
            let v = channel.get(i).copied().unwrap_or(0.0);
            let s = (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
            out.extend_from_slice(&s.to_le_bytes());
        }
    }
    out
}

/// The duration of each access unit of a finished stream: every unit is [`FRAME`] samples except
/// that the last one ends where the input does, not at a multiple of 1024 samples.
pub fn unit_durations(units: usize, priming: u32, input_frames: u64, total_units: u64) -> Vec<u32> {
    let mut durations = vec![FRAME as u32; units];
    let total = total_units * FRAME as u64;
    let wanted = u64::from(priming) + input_frames;
    if let (Some(last), true) = (
        durations.last_mut(),
        total > wanted && total - wanted < FRAME as u64,
    ) {
        *last = FRAME as u32 - (total - wanted) as u32;
    }
    durations
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// AAC-LC, 48 kHz, stereo.
    const LC_48K_STEREO: [u8; 2] = [0x11, 0x90];
    /// AAC-LC, 48 kHz, 5.1 (channel configuration 6).
    const LC_48K_51: [u8; 2] = [0x11, 0xB0];
    /// Explicit HE-AAC: SBR object type 5 over AAC-LC, core 24 kHz, extension 48 kHz, stereo.
    const HE_24K_TO_48K: [u8; 3] = [0x2B, 0x11, 0x88];

    #[test]
    fn a_stereo_lc_config_becomes_the_decoder_input() {
        let input = decoder_input(&LC_48K_STEREO, 0).unwrap();
        assert_eq!(input.channels, 2);
        assert_eq!((input.core_rate, input.output_rate), (48_000, 48_000));
        assert_eq!(input.payload_type, 0);
        assert_eq!(input.profile_level, 0x29);
        // HEAACWAVEINFO's tail: payload type 0, level 0x29, struct type 0, two reserved fields
        assert_eq!(
            input.user_data,
            [0, 0, 0x29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x90]
        );
    }

    #[test]
    fn he_aac_is_played_at_twice_the_core_rate() {
        let input = decoder_input(&HE_24K_TO_48K, 0).unwrap();
        assert_eq!(input.core_rate, 24_000);
        assert_eq!(input.output_rate, 48_000, "the config signals SBR");
        assert_eq!(input.profile_level, 0x2C);
        assert_eq!(&input.user_data[12..], &HE_24K_TO_48K);
        // the caller can ask for the doubled rate, or leave it to the config
        assert_eq!(
            decoder_input(&HE_24K_TO_48K, 48_000).unwrap().output_rate,
            48_000
        );
        // a rate that is neither is the core rate
        assert_eq!(
            decoder_input(&HE_24K_TO_48K, 44_100).unwrap().output_rate,
            24_000
        );
    }

    #[test]
    fn surround_gets_the_level_four_profile_and_six_channels() {
        let input = decoder_input(&LC_48K_51, 0).unwrap();
        assert_eq!(input.channels, 6);
        assert_eq!(input.profile_level, 0x2A);
        assert_eq!(input.user_data.len(), 12 + 2);
    }

    #[test]
    fn what_the_decoder_is_not_checked_on_is_refused() {
        // 7.1 (channel configuration 7) and an empty config
        assert!(decoder_input(&[0x11, 0xB8], 0).is_err());
        assert!(decoder_input(&[], 0).is_err());
        // parametric stereo: object type 29
        assert!(decoder_input(&[0xEB, 0x11, 0x88], 0).is_err());
    }

    #[test]
    fn the_encoder_takes_the_nearest_of_four_bit_rates() {
        let rate = |kbps: u32| {
            encoder_settings(48_000, 2, kbps * 1000)
                .unwrap()
                .bytes_per_second
        };
        assert_eq!(rate(96), 12_000);
        assert_eq!(rate(128), 16_000);
        assert_eq!(rate(160), 20_000);
        assert_eq!(rate(192), 24_000);
        // between two: the nearer, and the lower on a tie (112 kbps is 14000 bytes a second)
        assert_eq!(rate(112), 12_000);
        assert_eq!(rate(120), 16_000);
        // outside the range: the end of it
        assert_eq!(rate(32), 12_000);
        assert_eq!(rate(512), 24_000);
    }

    #[test]
    fn the_encoder_declines_what_microsoft_does_not_encode() {
        assert!(encoder_settings(48_000, 2, 128_000).is_ok());
        assert!(encoder_settings(44_100, 1, 128_000).is_ok());
        assert!(encoder_settings(48_000, 6, 192_000).is_ok());
        for channels in [0, 3, 4, 5, 7, 8] {
            let why = encoder_settings(48_000, channels, 128_000).unwrap_err();
            assert!(why.contains("channels"), "{why}");
        }
        for rate in [8_000, 22_050, 32_000, 88_200, 96_000] {
            let why = encoder_settings(rate, 2, 128_000).unwrap_err();
            assert!(why.contains("Hz"), "{why}");
        }
    }

    #[test]
    fn a_declined_setting_gets_the_sentence_of_the_mac_encoder() {
        assert_eq!(
            declined_sentence(8, 48_000, 128, "8 channels"),
            "AAC export: the system AAC encoder declined 8 channels at 48000 Hz and 128 kbps (8 channels); change the audio settings"
        );
    }

    #[test]
    fn the_config_of_an_lc_stream_is_two_bytes() {
        assert_eq!(lc_asc(48_000, 2), Some(vec![0x11, 0x90]));
        assert_eq!(lc_asc(48_000, 6), Some(vec![0x11, 0xB0]));
        assert_eq!(lc_asc(44_100, 2), Some(vec![0x12, 0x10]));
        assert_eq!(lc_asc(44_100, 1), Some(vec![0x12, 0x08]));
        assert_eq!(lc_asc(32_000, 2), None);
        assert_eq!(lc_asc(48_000, 3), None);
        // what the parser reads back is what was written
        let c = crate::asc::parse_asc(&lc_asc(44_100, 6).unwrap()).unwrap();
        assert_eq!((c.object_type, c.core_rate, c.channels), (2, 44_100, 6));
    }

    #[test]
    fn five_one_stays_in_wave_order_both_ways() {
        // FilmCraft mixes in WAV order, L R C LFE Ls Rs, and so does Media Foundation: the bits of
        // the channel mask, lowest first
        assert_eq!(channel_mask(6), Some(0x3F));
        assert_eq!(wave_order(6), Some(&[0, 1, 2, 3, 4, 5][..]));
        assert_eq!(channel_mask(2), Some(0x3));
        assert_eq!(channel_mask(1), Some(0x4));
        assert_eq!(wave_order(2), Some(&[0, 1][..]));
        assert_eq!(wave_order(1), Some(&[0][..]));
        // the mask has one bit per channel
        for n in [1, 2, 6] {
            assert_eq!(channel_mask(n).map(u32::count_ones), Some(n));
        }
        for n in [3, 4, 5, 7, 8] {
            assert_eq!((channel_mask(n), wave_order(n)), (None, None));
        }
    }

    #[test]
    fn pcm_round_trips_through_planar_floats() {
        let planar = vec![vec![0.0, 0.5, -0.5, 1.0], vec![-1.0, 0.25, 0.0, -0.25]];
        let bytes = planar_to_pcm16(&planar);
        assert_eq!(bytes.len(), 4 * 2 * 2);
        // interleaved: L0 R0 L1 R1 ...
        assert_eq!(&bytes[..4], &[0, 0, 0, 0x80]);
        let back = pcm16_to_planar(&bytes, 2);
        for (a, b) in planar.iter().zip(&back) {
            for (x, y) in a.iter().zip(b) {
                assert!((x - y).abs() < 1.0 / 16384.0, "{x} {y}");
            }
        }
        // full scale clamps instead of wrapping
        let loud = planar_to_pcm16(&[vec![2.0, -2.0]]);
        assert_eq!(
            [
                i16::from_le_bytes([loud[0], loud[1]]),
                i16::from_le_bytes([loud[2], loud[3]])
            ],
            [32767, -32768]
        );
        // a partial frame at the end is dropped, not read past
        assert_eq!(pcm16_to_planar(&bytes[..bytes.len() - 1], 2)[0].len(), 3);
    }

    #[test]
    fn float_pcm_is_split_into_channels() {
        let mut bytes = Vec::new();
        for v in [0.1f32, -0.1, 0.2, -0.2] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        assert_eq!(
            float_to_planar(&bytes, 2),
            vec![vec![0.1, 0.2], vec![-0.1, -0.2]]
        );
    }

    #[test]
    fn the_last_unit_ends_where_the_input_does() {
        // 1500 input samples and 1024 priming: 2524 samples of sound, three units hold 3072
        assert_eq!(unit_durations(3, 1024, 1500, 3), vec![1024, 1024, 476]);
        // an input that fills the units leaves every one whole
        assert_eq!(unit_durations(2, 0, 2048, 2), vec![1024, 1024]);
        // a count that does not match is left alone
        assert_eq!(unit_durations(0, 0, 10, 0), Vec::<u32>::new());
    }
}
