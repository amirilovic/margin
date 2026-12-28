//! The pure parts of AAC through GStreamer: which settings each AAC encoder element takes, and the
//! encoder delay of each. Nothing here calls GStreamer, so it is tested on every OS.

/// The sampling rates an AAC stream can have.
const RATES: [u32; 12] = [
    8_000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 64_000, 88_200, 96_000,
];

/// What an AAC encoder element is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncoderPlan {
    pub element: &'static str,
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_second: u32,
    /// The properties on the element, as pipeline text.
    pub properties: String,
    /// Samples the decoder skips at the start of the stream: the element's encoder delay, which
    /// FilmCraft's MP4 writer stores as the edit list's start. Measured per element.
    pub priming: u32,
}

/// The encoder delay of each element in samples, measured by the tests in `tests/gst_aac.rs`
/// (a tone encoded and decoded by ffmpeg starts this far in).
pub fn priming(element: &str) -> Option<u32> {
    match element {
        "avenc_aac" => Some(1024),
        "fdkaacenc" => Some(2048),
        "voaacenc" => Some(1024),
        _ => None,
    }
}

/// The settings `element` takes for `rate` Hz, `channels` channels and about `bits_per_second`:
/// an AAC sampling rate, one, two or six channels (one or two for VisualOn's), and a bit rate
/// within what the element writes. Anything else is declined with the reason.
pub fn encoder_plan(
    element: &'static str,
    rate: u32,
    channels: u32,
    bits_per_second: u32,
) -> Result<EncoderPlan, String> {
    let priming =
        priming(element).ok_or_else(|| format!("{element} is not an AAC encoder here"))?;
    if !matches!(channels, 1 | 2 | 6) {
        return Err(format!("{channels} channels"));
    }
    if element == "voaacenc" && channels > 2 {
        return Err(format!(
            "{channels} channels, which {element} does not encode"
        ));
    }
    if !RATES.contains(&rate) {
        return Err(format!("{rate} Hz, which AAC has no sampling rate for"));
    }
    let bits = bits_per_second.clamp(16_000, 96_000 * channels);
    Ok(EncoderPlan {
        element,
        sample_rate: rate,
        channels,
        bits_per_second: bits,
        properties: format!("bitrate={bits}"),
        priming,
    })
}

/// Whether `element` decodes `channels` channels in WAV order, as far as the tests have seen.
/// libav's decoder does for 1, 2 and 6. fdk-aac's decoder in GStreamer 1.24 writes 5.1 in an order
/// of its own (right, centre, left, right surround, LFE, left surround) with the WAV mask on it,
/// and faad is not checked, so both decode one and two channels only. faad writes a mono stream
/// as two channels, so it takes stereo only.
pub fn decoder_channels(element: &str, channels: u32) -> Result<(), String> {
    match (element, channels) {
        // faad writes a mono stream as two channels
        ("faad", 1) => Err("faad decodes mono as stereo".to_string()),
        (_, 1 | 2) | ("avdec_aac", 6) => Ok(()),
        (_, 6) => Err(format!(
            "{element} is not checked on 5.1 channel order, so only libav's AAC decoder takes 6 channels"
        )),
        _ => Err(format!("{channels} channels")),
    }
}

/// Whether `element` decodes HE-AAC (SBR, the core at half the output rate). libav's does. fdk-aac's
/// gave silence in the tests, and faad is not checked.
pub fn decoder_sbr(element: &str) -> Result<(), String> {
    if element == "avdec_aac" {
        Ok(())
    } else {
        Err(format!(
            "{element} is not checked on HE-AAC, so only libav's AAC decoder takes it"
        ))
    }
}

/// Planar `f32` as little-endian 32-bit float PCM, interleaved. Channels shorter than the first are
/// padded with silence.
pub fn interleave_f32(planar: &[Vec<f32>]) -> Vec<u8> {
    let frames = planar.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(frames * planar.len() * 4);
    for i in 0..frames {
        for channel in planar {
            out.extend_from_slice(&channel.get(i).copied().unwrap_or(0.0).to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn planar_floats_are_interleaved_and_read_back_by_the_decoder_side() {
        let planar = vec![vec![0.5f32, -0.25, 1.0], vec![0.0, 0.125, -1.0]];
        let bytes = interleave_f32(&planar);
        assert_eq!(bytes.len(), 3 * 2 * 4);
        assert_eq!(&bytes[..8], &[0, 0, 0, 0x3f, 0, 0, 0, 0]);
        assert_eq!(crate::mf_audio::float_to_planar(&bytes, 2), planar);
        assert!(interleave_f32(&[]).is_empty());
    }

    #[test]
    fn only_libav_is_trusted_with_surround_order() {
        for element in ["avdec_aac", "fdkaacdec", "faad"] {
            assert_eq!(decoder_channels(element, 1).is_ok(), element != "faad");
            assert!(decoder_channels(element, 2).is_ok());
            assert!(decoder_channels(element, 3).is_err());
        }
        assert!(decoder_channels("avdec_aac", 6).is_ok());
        assert!(
            decoder_channels("fdkaacdec", 6)
                .unwrap_err()
                .contains("5.1")
        );
        assert!(decoder_channels("faad", 6).is_err());
        assert!(decoder_sbr("avdec_aac").is_ok());
        assert!(decoder_sbr("fdkaacdec").unwrap_err().contains("HE-AAC"));
    }

    #[test]
    fn each_element_has_its_own_priming() {
        assert_eq!(priming("avenc_aac"), Some(1024));
        assert_eq!(priming("fdkaacenc"), Some(2048));
        assert_eq!(priming("voaacenc"), Some(1024));
        assert_eq!(priming("x264enc"), None);
    }

    #[test]
    fn a_stereo_export_gets_the_asked_bit_rate() {
        let plan = encoder_plan("avenc_aac", 48_000, 2, 128_000).unwrap();
        assert_eq!(plan.bits_per_second, 128_000);
        assert_eq!(plan.properties, "bitrate=128000");
        assert_eq!(
            (plan.sample_rate, plan.channels, plan.priming),
            (48_000, 2, 1024)
        );
    }

    #[test]
    fn the_bit_rate_is_kept_within_what_the_channel_count_allows() {
        assert_eq!(
            encoder_plan("avenc_aac", 48_000, 1, 512_000)
                .unwrap()
                .bits_per_second,
            96_000
        );
        assert_eq!(
            encoder_plan("avenc_aac", 48_000, 6, 8_000)
                .unwrap()
                .bits_per_second,
            16_000
        );
        assert_eq!(
            encoder_plan("fdkaacenc", 44_100, 6, 384_000)
                .unwrap()
                .bits_per_second,
            384_000
        );
    }

    #[test]
    fn what_an_element_does_not_encode_is_declined_with_the_reason() {
        for channels in [3, 4, 5, 7, 8] {
            let why = encoder_plan("avenc_aac", 48_000, channels, 128_000).unwrap_err();
            assert!(why.contains("channels"), "{why}");
        }
        assert!(
            encoder_plan("voaacenc", 48_000, 6, 384_000)
                .unwrap_err()
                .contains("voaacenc")
        );
        assert!(
            encoder_plan("avenc_aac", 50_000, 2, 128_000)
                .unwrap_err()
                .contains("50000 Hz")
        );
        assert!(encoder_plan("lamemp3enc", 48_000, 2, 128_000).is_err());
    }
}
