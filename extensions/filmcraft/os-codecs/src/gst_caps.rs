//! The decisions behind the GStreamer pipelines that need no GStreamer: which element is used for
//! each codec from the elements a machine has, the caps that describe an `avcC`, an `hvcC` or an
//! `AudioSpecificConfig` to a decoder, the pipeline text, the Annex B form of a sample for the
//! decoders that want it, and the timestamps that carry FilmCraft's presentation times through a
//! pipeline. Nothing here calls GStreamer, so it is tested on every OS.

use std::fmt::Write as _;

/// H.264 decoders in the order they are tried: libav's, then Cisco's OpenH264.
pub const H264_DECODERS: &[&str] = &["avdec_h264", "openh264dec"];
/// HEVC decoders: libav's, then libde265.
pub const HEVC_DECODERS: &[&str] = &["avdec_h265", "libde265dec"];
/// AAC decoders: libav's, then fdk-aac's, then faad.
pub const AAC_DECODERS: &[&str] = &["avdec_aac", "fdkaacdec", "faad"];
/// H.264 encoders: x264, then OpenH264.
pub const H264_ENCODERS: &[&str] = &["x264enc", "openh264enc"];
/// AAC encoders: fdk-aac's, then libav's, then VisualOn's.
pub const AAC_ENCODERS: &[&str] = &["fdkaacenc", "avenc_aac", "voaacenc"];

/// The first of `candidates` that `has` says exists.
pub fn first_found(
    candidates: &[&'static str],
    has: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    candidates.iter().copied().find(|name| has(name))
}

/// The two video codecs GStreamer decodes here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Hevc,
}

impl VideoCodec {
    /// The decoders to try, in order.
    pub fn decoders(self) -> &'static [&'static str] {
        match self {
            Self::H264 => H264_DECODERS,
            Self::Hevc => HEVC_DECODERS,
        }
    }
}

/// How a decoder element wants its samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Length-prefixed, as an MP4 holds them, with the configuration record as `codec_data`.
    Packetized,
    /// Annex B: start codes, with the parameter sets in the stream.
    ByteStream,
}

/// The input form of a decoder element. OpenH264's accepts Annex B only.
pub fn video_input(element: &str) -> Input {
    match element {
        "openh264dec" => Input::ByteStream,
        _ => Input::Packetized,
    }
}

/// Lower-case hexadecimal, as caps write a `(buffer)` value.
pub fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(text, "{b:02x}");
    }
    text
}

/// The `profile` caps field for an HEVC `hvcC` record: `main`, `main-10` or `main-still-picture`,
/// `None` for the others.
pub fn h265_profile(record: &[u8]) -> Option<&'static str> {
    match record.get(1)? & 0x1f {
        1 => Some("main"),
        2 => Some("main-10"),
        3 => Some("main-still-picture"),
        _ => None,
    }
}

/// The `profile` caps field for an H.264 `avcC` record: OpenH264's decoder takes only streams that
/// say it. `None` for profiles it does not decode.
pub fn h264_profile(record: &[u8]) -> Option<&'static str> {
    let (profile, compat) = (*record.get(1)?, *record.get(2)?);
    match profile {
        66 if compat & 0x40 != 0 => Some("constrained-baseline"),
        66 => Some("baseline"),
        77 => Some("main"),
        100 => Some("high"),
        _ => None,
    }
}

/// The caps of the samples fed to a video decoder: `record` is the `avcC` or `hvcC` payload.
pub fn video_caps(codec: VideoCodec, input: Input, record: &[u8]) -> String {
    let (media, packetized) = match codec {
        VideoCodec::H264 => ("video/x-h264", "avc"),
        VideoCodec::Hevc => ("video/x-h265", "hvc1"),
    };
    match input {
        Input::Packetized => {
            let profile = match codec {
                VideoCodec::Hevc => h265_profile(record)
                    .map(|p| format!(",profile=(string){p}"))
                    .unwrap_or_default(),
                VideoCodec::H264 => String::new(),
            };
            format!(
                "{media},stream-format=(string){packetized},alignment=(string)au{profile},codec_data=(buffer){}",
                hex(record)
            )
        }
        Input::ByteStream => {
            let profile = match codec {
                VideoCodec::H264 => h264_profile(record)
                    .map(|p| format!(",profile=(string){p}"))
                    .unwrap_or_default(),
                VideoCodec::Hevc => String::new(),
            };
            format!("{media},stream-format=(string)byte-stream,alignment=(string)au{profile}")
        }
    }
}

/// The caps of the access units fed to an AAC decoder. `channels` and `core_rate` are the config's
/// own (the core codec's rate for HE-AAC), and the units are raw, not ADTS.
pub fn aac_caps(asc: &[u8], channels: u32, core_rate: u32) -> String {
    format!(
        "audio/mpeg,mpegversion=(int)4,stream-format=(string)raw,framed=(boolean)true,rate=(int){core_rate},channels=(int){channels},codec_data=(buffer){}",
        hex(asc)
    )
}

/// The caps of the PCM fed to an AAC encoder: 32-bit float, interleaved, with the channel mask
/// GStreamer wants for more than two channels (front left and right, centre, low frequency, and the
/// rear pair, which is WAV order).
pub fn pcm_caps(rate: u32, channels: u32) -> String {
    let mask = match channels {
        6 => ",channel-mask=(bitmask)0x3f".to_string(),
        _ => String::new(),
    };
    format!(
        "audio/x-raw,format=(string)F32LE,layout=(string)interleaved,rate=(int){rate},channels=(int){channels}{mask}"
    )
}

/// The caps the appsink of an AAC decoder pipeline asks for: float PCM, interleaved, at whatever
/// rate and channel count the decoder has.
pub const PCM_OUT_CAPS: &str = "audio/x-raw,format=(string)F32LE,layout=(string)interleaved";

/// The bytes of the `codec_data=(buffer)<hex>` field in a caps string (`gst_caps_to_string`), which
/// is how an encoder hands over its `AudioSpecificConfig` or `avcC`.
pub fn codec_data_from_caps(caps: &str) -> Option<Vec<u8>> {
    let at = caps.find("codec_data=")?;
    let rest = &caps[at + "codec_data=".len()..];
    let rest = rest.strip_prefix("(buffer)").unwrap_or(rest);
    let digits: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
    if digits.is_empty() || !digits.len().is_multiple_of(2) {
        return None;
    }
    (0..digits.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok())
        .collect()
}

/// A length-prefixed sample as Annex B, with `prefix` (the parameter sets) in front when it is not
/// empty. `length_size` is the size of the length fields (1 to 4).
pub fn to_annex_b(
    sample: &[u8],
    length_size: usize,
    prefix: &[Vec<u8>],
) -> Result<Vec<u8>, String> {
    if !(1..=4).contains(&length_size) {
        return Err(format!("a NAL length size of {length_size}"));
    }
    let mut out = Vec::with_capacity(sample.len() + 64);
    for set in prefix {
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(set);
    }
    let mut at = 0;
    while at < sample.len() {
        let end = at + length_size;
        let head = sample
            .get(at..end)
            .ok_or("the sample ends inside a NAL unit length")?;
        let len = head.iter().fold(0usize, |n, b| (n << 8) | usize::from(*b));
        at = end;
        let nal = sample
            .get(at..at.checked_add(len).ok_or("a NAL unit length overflows")?)
            .ok_or("the sample ends inside a NAL unit")?;
        at += len;
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(nal);
    }
    Ok(out)
}

/// The text of a video decoder pipeline: the app source, the decoder, a conversion to the formats
/// FilmCraft's frames take, and an app sink that does not wait for a clock.
pub fn video_pipeline(element: &str) -> String {
    // libav's decoders spread frames over worker threads, which holds pictures back by that many
    // frames; a few threads keep 4K decoding quick without a long delay.
    let threads = if element.starts_with("avdec_") {
        " max-threads=4"
    } else {
        ""
    };
    format!(
        "appsrc name=src format=time is-live=false ! {element}{threads} ! videoconvert ! appsink name=sink sync=false max-buffers=8 drop=false"
    )
}

/// The text of an AAC decoder pipeline.
pub fn aac_decoder_pipeline(element: &str) -> String {
    format!(
        "appsrc name=src format=time is-live=false ! {element} ! audioconvert ! appsink name=sink sync=false max-buffers=16 drop=false"
    )
}

/// The text of an AAC encoder pipeline with `properties` (`bitrate=128000`) on the element.
pub fn aac_encoder_pipeline(element: &str, properties: &str) -> String {
    format!(
        "appsrc name=src format=time is-live=false ! audioconvert ! {element} {properties} ! appsink name=sink sync=false max-buffers=64 drop=false"
    )
}

/// The text of an H.264 encoder pipeline with `properties` on the element. The output is Annex B,
/// which FilmCraft's export turns into MP4 samples.
pub fn h264_encoder_pipeline(element: &str, properties: &str) -> String {
    format!(
        "appsrc name=src format=time is-live=false ! videoconvert ! {element} {properties} ! appsink name=sink sync=false max-buffers=64 drop=false"
    )
}

/// What a buffer's presentation time is when FilmCraft's `pts` rides through a pipeline. GStreamer
/// times are unsigned, so the value is moved up by a fixed bias, and the pipeline never sees what
/// the number means.
const BIAS: i128 = 1 << 40;

/// The timestamp for a presentation time of FilmCraft's: its tick count plus a bias.
pub fn gst_time(pts: i64) -> u64 {
    u64::try_from((i128::from(pts) + BIAS).clamp(0, i128::from(u64::MAX - 1))).unwrap_or(0)
}

/// The presentation time a timestamp from [`gst_time`] stands for.
pub fn pts_of(time: u64) -> i64 {
    i64::try_from(i128::from(time) - BIAS).unwrap_or(i64::MAX)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_first_element_that_exists_is_chosen_in_the_decided_order() {
        let has = |names: &'static [&'static str]| move |n: &str| names.contains(&n);
        assert_eq!(
            first_found(H264_DECODERS, has(&["avdec_h264", "openh264dec"])),
            Some("avdec_h264")
        );
        assert_eq!(
            first_found(H264_DECODERS, has(&["openh264dec"])),
            Some("openh264dec")
        );
        assert_eq!(
            first_found(HEVC_DECODERS, has(&["libde265dec"])),
            Some("libde265dec")
        );
        assert_eq!(first_found(HEVC_DECODERS, has(&["openh264dec"])), None);
        assert_eq!(
            first_found(AAC_DECODERS, has(&["faad", "fdkaacdec"])),
            Some("fdkaacdec")
        );
        assert_eq!(
            first_found(AAC_ENCODERS, has(&["voaacenc", "avenc_aac", "fdkaacenc"])),
            Some("fdkaacenc")
        );
        assert_eq!(
            first_found(AAC_ENCODERS, has(&["voaacenc", "avenc_aac"])),
            Some("avenc_aac")
        );
        assert_eq!(
            first_found(H264_ENCODERS, has(&["openh264enc"])),
            Some("openh264enc")
        );
        assert_eq!(first_found(H264_ENCODERS, |_| false), None);
        assert_eq!(VideoCodec::H264.decoders(), H264_DECODERS);
        assert_eq!(VideoCodec::Hevc.decoders(), HEVC_DECODERS);
    }

    #[test]
    fn an_avcc_and_an_hvcc_become_caps_with_their_bytes() {
        let avcc = [1u8, 0x64, 0x00, 0x1f, 0xff, 0xe1];
        assert_eq!(
            video_caps(VideoCodec::H264, Input::Packetized, &avcc),
            "video/x-h264,stream-format=(string)avc,alignment=(string)au,codec_data=(buffer)0164001fffe1"
        );
        let hvcc = [1u8, 0x01, 0x60];
        assert_eq!(
            video_caps(VideoCodec::Hevc, Input::Packetized, &hvcc),
            "video/x-h265,stream-format=(string)hvc1,alignment=(string)au,profile=(string)main,codec_data=(buffer)010160"
        );
        assert_eq!(h265_profile(&[1, 0x02]), Some("main-10"));
        assert_eq!(h265_profile(&[1, 0x04]), None);
        assert_eq!(
            video_caps(VideoCodec::H264, Input::ByteStream, &avcc),
            "video/x-h264,stream-format=(string)byte-stream,alignment=(string)au,profile=(string)high"
        );
        // a profile OpenH264 does not decode adds no field, and the pipeline says why it fails
        assert_eq!(
            video_caps(VideoCodec::H264, Input::ByteStream, &[1, 110, 0, 31]),
            "video/x-h264,stream-format=(string)byte-stream,alignment=(string)au"
        );
    }

    #[test]
    fn the_profile_field_follows_the_avcc() {
        assert_eq!(
            h264_profile(&[1, 66, 0xc0, 30]),
            Some("constrained-baseline")
        );
        assert_eq!(h264_profile(&[1, 66, 0x80, 30]), Some("baseline"));
        assert_eq!(h264_profile(&[1, 77, 0x40, 30]), Some("main"));
        assert_eq!(h264_profile(&[1, 100, 0, 40]), Some("high"));
        assert_eq!(h264_profile(&[1, 122, 0, 40]), None);
        assert_eq!(h264_profile(&[1]), None);
    }

    #[test]
    fn openh264_wants_annex_b_and_the_others_take_the_record() {
        assert_eq!(video_input("openh264dec"), Input::ByteStream);
        assert_eq!(video_input("avdec_h264"), Input::Packetized);
        assert_eq!(video_input("avdec_h265"), Input::Packetized);
        assert_eq!(video_input("libde265dec"), Input::Packetized);
    }

    #[test]
    fn an_audio_specific_config_becomes_raw_aac_caps() {
        // AAC-LC, 48 kHz, stereo
        assert_eq!(
            aac_caps(&[0x11, 0x90], 2, 48_000),
            "audio/mpeg,mpegversion=(int)4,stream-format=(string)raw,framed=(boolean)true,rate=(int)48000,channels=(int)2,codec_data=(buffer)1190"
        );
        // HE-AAC: the core rate, 24 kHz, and the explicit SBR config
        let caps = aac_caps(&[0x2b, 0x11, 0x88], 2, 24_000);
        assert!(caps.contains("rate=(int)24000"), "{caps}");
        assert!(caps.ends_with("codec_data=(buffer)2b1188"), "{caps}");
        // 5.1: six channels
        assert!(aac_caps(&[0x11, 0xb0], 6, 48_000).contains("channels=(int)6"));
    }

    #[test]
    fn pcm_caps_name_the_channel_mask_for_surround_only() {
        assert_eq!(
            pcm_caps(44_100, 2),
            "audio/x-raw,format=(string)F32LE,layout=(string)interleaved,rate=(int)44100,channels=(int)2"
        );
        assert!(pcm_caps(48_000, 6).ends_with("channels=(int)6,channel-mask=(bitmask)0x3f"));
        assert!(!pcm_caps(48_000, 1).contains("channel-mask"));
    }

    #[test]
    fn codec_data_is_read_back_from_a_caps_string() {
        let caps = "audio/mpeg, mpegversion=(int)4, stream-format=(string)raw, codec_data=(buffer)1190, level=(string)2, base-profile=(string)lc";
        assert_eq!(codec_data_from_caps(caps), Some(vec![0x11, 0x90]));
        assert_eq!(
            codec_data_from_caps("video/x-h264, codec_data=(buffer)0164001F"),
            Some(vec![0x01, 0x64, 0x00, 0x1f])
        );
        assert_eq!(codec_data_from_caps("audio/mpeg, mpegversion=(int)4"), None);
        assert_eq!(codec_data_from_caps("x, codec_data=(buffer)119"), None);
        assert_eq!(codec_data_from_caps("x, codec_data=(buffer)"), None);
    }

    #[test]
    fn a_length_prefixed_sample_becomes_annex_b_with_the_parameter_sets_first() {
        let sample = [0, 0, 0, 3, 0x65, 0xaa, 0xbb, 0, 0, 0, 2, 0x06, 0x01];
        let sps = vec![0x67, 0x64];
        let pps = vec![0x68];
        assert_eq!(
            to_annex_b(&sample, 4, &[sps.clone(), pps.clone()]).unwrap(),
            [
                0, 0, 0, 1, 0x67, 0x64, 0, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 0xaa, 0xbb, 0, 0, 0, 1,
                0x06, 0x01
            ]
        );
        assert_eq!(
            to_annex_b(&[0, 2, 0x41, 0x9a], 2, &[]).unwrap(),
            [0, 0, 0, 1, 0x41, 0x9a]
        );
        assert!(
            to_annex_b(&[0, 0, 0, 9, 1, 2], 4, &[]).is_err(),
            "a NAL unit past the end"
        );
        assert!(to_annex_b(&[0, 0], 4, &[]).is_err(), "a length cut short");
        assert!(to_annex_b(&[], 5, &[]).is_err());
        assert_eq!(to_annex_b(&[], 4, &[]).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn the_pipelines_read_from_an_app_source_to_an_app_sink_that_does_not_wait() {
        let p = video_pipeline("avdec_h264");
        assert!(p.starts_with("appsrc name=src"), "{p}");
        assert!(p.contains("! avdec_h264 max-threads=4 !"), "{p}");
        assert!(p.contains("sync=false"), "{p}");
        assert!(!video_pipeline("openh264dec").contains("max-threads"));
        assert!(aac_decoder_pipeline("avdec_aac").contains("! avdec_aac ! audioconvert !"));
        assert!(
            aac_encoder_pipeline("avenc_aac", "bitrate=128000")
                .contains("! audioconvert ! avenc_aac bitrate=128000 ! appsink")
        );
        assert!(
            h264_encoder_pipeline("x264enc", "bitrate=2000")
                .contains("! videoconvert ! x264enc bitrate=2000 ! appsink")
        );
    }

    #[test]
    fn presentation_times_go_through_a_pipeline_and_come_back() {
        for pts in [0i64, 1, 1001, -2002, 90_000 * 3600, i64::from(i32::MAX)] {
            assert_eq!(pts_of(gst_time(pts)), pts, "{pts}");
        }
        assert!(gst_time(0) < gst_time(1));
        assert!(gst_time(-5) < gst_time(0));
        assert!(gst_time(i64::MIN) < u64::MAX, "never the invalid time");
    }
}
