//! The pure parts of H.264 export through Media Foundation: which export settings Microsoft's
//! encoder takes, NV12 pictures from planar ones, and the Annex B stream it writes as MP4
//! samples and parameter sets. Nothing here calls Windows, so it is tested on every OS.

use filmcraft_export::{BitrateMode, ExportSettings, FieldOrder, Format, H264Pass, H264Profile};
use filmcraft_time::FrameRate;

/// What the encoder is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct H264Settings {
    pub width: u32,
    pub height: u32,
    /// Frame rate as numerator and denominator.
    pub fps: (u32, u32),
    pub bitrate_bps: u32,
    /// `eAVEncH264VProfile`: 66 Baseline, 77 Main, 100 High.
    pub profile: u32,
    /// Frames between key frames.
    pub keyframe_interval: u32,
}

/// Why the encoder does not take this export, or what it is asked for. The reasons are the ones the
/// other system encoders give, so the report reads the same on every system.
pub fn h264_settings(
    format: Format,
    w: u32,
    h: u32,
    rate: FrameRate,
    s: &ExportSettings,
) -> Result<H264Settings, String> {
    if format != Format::H264 {
        return Err("only H.264".into());
    }
    if s.format.is_mxf() {
        return Err("MXF carries an Annex B stream".into());
    }
    if s.bitrate_mode == BitrateMode::Vbr2Pass || !matches!(s.h264_pass, H264Pass::Single) {
        return Err("two-pass encoding".into());
    }
    if s.bitrate_mode == BitrateMode::Crf {
        return Err("CRF (constant quality)".into());
    }
    if s.h264_intra_only {
        return Err("all-intra H.264".into());
    }
    if s.signal.is_hdr() {
        return Err("HDR".into());
    }
    if s.field_order != FieldOrder::Progressive {
        return Err("interlaced output".into());
    }
    if w == 0 || h == 0 || !w.is_multiple_of(2) || !h.is_multiple_of(2) {
        return Err("odd picture size".into());
    }
    if w > u32::from(u16::MAX) || h > u32::from(u16::MAX) {
        return Err(format!("{w}x{h} does not fit an MP4 sample entry"));
    }
    if s.pixel_aspect.is_some_and(|(n, d)| n != d) {
        return Err("non-square pixels".into());
    }
    let (Ok(num), Ok(den)) = (u32::try_from(rate.num), u32::try_from(rate.den)) else {
        return Err("invalid frame rate".into());
    };
    if num == 0 || den == 0 {
        return Err("invalid frame rate".into());
    }
    let profile = match s.h264_profile {
        H264Profile::Baseline => 66,
        H264Profile::Main => 77,
        H264Profile::High => 100,
        H264Profile::High10 => return Err("High 10".into()),
    };
    let fps = f64::from(num) / f64::from(den);
    Ok(H264Settings {
        width: w,
        height: h,
        fps: (num, den),
        bitrate_bps: s.bitrate_kbps.max(100).saturating_mul(1000),
        profile,
        keyframe_interval: s
            .keyframe_distance
            .filter(|k| *k > 0)
            .unwrap_or_else(|| (fps * 2.0).round().max(1.0) as u32),
    })
}

/// NV12 from planar 4:2:0: the luma plane, then the chroma planes interleaved (U V U V ...). The
/// planes are `width` bytes per row and `width / 2` for chroma, as `rgba_to_yuv420_8` writes them.
pub fn pack_nv12(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let luma = width.checked_mul(height).ok_or("picture size overflows")?;
    let chroma = width.div_ceil(2) * height.div_ceil(2);
    if width == 0 || height == 0 || y.len() != luma || u.len() != chroma || v.len() != chroma {
        return Err(format!(
            "planes of {}, {} and {} bytes for a {width}x{height} picture",
            y.len(),
            u.len(),
            v.len()
        ));
    }
    let mut out = Vec::with_capacity(luma + 2 * chroma);
    out.extend_from_slice(y);
    for (a, b) in u.iter().zip(v) {
        out.push(*a);
        out.push(*b);
    }
    Ok(out)
}

/// The NAL units of an Annex B stream, without their start codes (`00 00 01` or `00 00 00 01`).
pub fn annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut nals = Vec::with_capacity(starts.len());
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
        // a zero before a start code belongs to its four-byte form, and trailing zeros are padding
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            nals.push(&data[start..end]);
        }
    }
    nals
}

/// One Annex B access unit as an MP4 sample.
#[derive(Debug, PartialEq, Eq)]
pub struct Sample {
    /// Four-byte length prefixes, no parameter sets or access unit delimiters.
    pub data: Vec<u8>,
    /// An IDR picture.
    pub key: bool,
    /// Sequence and picture parameter sets this unit carried.
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

/// The access unit in `annex_b` as an MP4 sample. Parameter sets (types 7 and 8) and delimiters
/// (type 9) leave the sample and are handed back, because the `avcC` box holds them.
pub fn to_sample(annex_b: &[u8]) -> Result<Sample, String> {
    let mut sample = Sample {
        data: Vec::with_capacity(annex_b.len()),
        key: false,
        sps: Vec::new(),
        pps: Vec::new(),
    };
    for nal in annex_b_nals(annex_b) {
        match nal[0] & 0x1F {
            7 => sample.sps.push(nal.to_vec()),
            8 => sample.pps.push(nal.to_vec()),
            9 => {}
            kind => {
                sample.key |= kind == 5;
                let len = u32::try_from(nal.len()).map_err(|_| "a NAL unit over 4 GiB")?;
                sample.data.extend_from_slice(&len.to_be_bytes());
                sample.data.extend_from_slice(nal);
            }
        }
    }
    if sample.data.is_empty() && sample.sps.is_empty() {
        return Err("the encoder wrote no picture".into());
    }
    Ok(sample)
}

/// The parameter sets in a sequence header the encoder's output type holds (`MF_MT_MPEG_SEQUENCE_HEADER`
/// is an Annex B stream of an SPS and a PPS).
pub fn parameter_sets(header: &[u8]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let (mut sps, mut pps) = (Vec::new(), Vec::new());
    for nal in annex_b_nals(header) {
        match nal[0] & 0x1F {
            7 => sps.push(nal.to_vec()),
            8 => pps.push(nal.to_vec()),
            _ => {}
        }
    }
    (sps, pps)
}

/// A presentation time in 100 ns units for picture `index` at `fps`.
pub fn sample_time(index: u64, fps: (u32, u32)) -> i64 {
    let ticks = u128::from(index) * u128::from(fps.1) * 10_000_000 / u128::from(fps.0.max(1));
    i64::try_from(ticks).unwrap_or(i64::MAX)
}

/// The duration of one picture at `fps` in 100 ns units.
pub fn frame_duration(fps: (u32, u32)) -> i64 {
    sample_time(1, fps)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn auto() -> ExportSettings {
        ExportSettings {
            format: Format::H264,
            ..Default::default()
        }
    }

    #[test]
    fn a_plain_h264_export_is_taken() {
        let s = h264_settings(Format::H264, 1280, 720, FrameRate::FPS_24, &auto()).unwrap();
        assert_eq!((s.width, s.height, s.fps), (1280, 720, (24, 1)));
        assert_eq!(s.keyframe_interval, 48, "two seconds");
        assert_eq!(s.profile, 100, "High, FilmCraft's default");
        assert!(s.bitrate_bps >= 100_000);
        let ntsc = FrameRate {
            num: 30000,
            den: 1001,
        };
        let s = h264_settings(Format::H264, 640, 360, ntsc, &auto()).unwrap();
        assert_eq!((s.fps, s.keyframe_interval), ((30000, 1001), 60));
    }

    #[test]
    fn the_setting_the_encoder_does_not_take_is_named() {
        let declines = |s: ExportSettings, w, h| {
            h264_settings(Format::H264, w, h, FrameRate::FPS_24, &s).unwrap_err()
        };
        let base = auto();
        let mut s = base.clone();
        s.bitrate_mode = BitrateMode::Crf;
        assert!(declines(s, 64, 64).contains("CRF"));
        let mut s = base.clone();
        s.bitrate_mode = BitrateMode::Vbr2Pass;
        assert!(declines(s, 64, 64).contains("two-pass"));
        let mut s = base.clone();
        s.h264_intra_only = true;
        assert!(declines(s, 64, 64).contains("all-intra"));
        let mut s = base.clone();
        s.h264_profile = H264Profile::High10;
        assert!(declines(s, 64, 64).contains("High 10"));
        let mut s = base.clone();
        s.pixel_aspect = Some((4, 3));
        assert!(declines(s, 64, 64).contains("non-square"));
        assert!(declines(base.clone(), 65, 64).contains("odd"));
        assert!(declines(base.clone(), 64, 0).contains("odd"));
        assert!(declines(base.clone(), 70_000, 64).contains("sample entry"));
        assert!(
            h264_settings(Format::Hevc, 64, 64, FrameRate::FPS_24, &base)
                .unwrap_err()
                .contains("only H.264")
        );
    }

    #[test]
    fn profiles_map_to_the_codes_of_the_encoder() {
        for (profile, code) in [
            (H264Profile::Baseline, 66),
            (H264Profile::Main, 77),
            (H264Profile::High, 100),
        ] {
            let mut s = auto();
            s.h264_profile = profile;
            assert_eq!(
                h264_settings(Format::H264, 64, 64, FrameRate::FPS_24, &s)
                    .unwrap()
                    .profile,
                code
            );
        }
    }

    #[test]
    fn nv12_interleaves_the_chroma_planes() {
        // 4x2: eight luma samples, two chroma samples per plane
        let y: Vec<u8> = (0..8).collect();
        let nv12 = pack_nv12(&y, &[100, 102], &[101, 103], 4, 2).unwrap();
        assert_eq!(nv12, [0, 1, 2, 3, 4, 5, 6, 7, 100, 101, 102, 103]);
        // 3x3 rounds the chroma up: 2x2 samples per plane
        let nv12 = pack_nv12(&[0; 9], &[1; 4], &[2; 4], 3, 3).unwrap();
        assert_eq!(nv12.len(), 9 + 8);
        // planes that do not match the size are refused
        assert!(pack_nv12(&y, &[100], &[101, 103], 4, 2).is_err());
        assert!(pack_nv12(&y[..7], &[100, 102], &[101, 103], 4, 2).is_err());
        assert!(pack_nv12(&[], &[], &[], 0, 0).is_err());
    }

    #[test]
    fn annex_b_splits_on_both_start_code_forms() {
        let s = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 0,
        ];
        let nals = annex_b_nals(&s);
        assert_eq!(nals, vec![&[0x67u8, 1, 2][..], &[0x68, 3], &[0x65, 9, 9]]);
        assert!(annex_b_nals(&[]).is_empty());
        assert!(annex_b_nals(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn an_idr_unit_becomes_a_key_sample_with_its_parameter_sets_taken_out() {
        let unit = [
            0, 0, 0, 1, 0x09, 0xF0, // delimiter
            0, 0, 0, 1, 0x67, 0x64, 0x1F, // SPS
            0, 0, 0, 1, 0x68, 0xEE, // PPS
            0, 0, 1, 0x65, 0xAA, 0xBB, // IDR slice
        ];
        let s = to_sample(&unit).unwrap();
        assert!(s.key);
        assert_eq!(s.data, [0, 0, 0, 3, 0x65, 0xAA, 0xBB]);
        assert_eq!(s.sps, vec![vec![0x67, 0x64, 0x1F]]);
        assert_eq!(s.pps, vec![vec![0x68, 0xEE]]);
    }

    #[test]
    fn a_p_slice_is_a_plain_sample_and_an_empty_unit_is_an_error() {
        let s = to_sample(&[0, 0, 0, 1, 0x41, 1, 2, 3]).unwrap();
        assert!(!s.key);
        assert_eq!(s.data, [0, 0, 0, 4, 0x41, 1, 2, 3]);
        assert!(s.sps.is_empty() && s.pps.is_empty());
        assert!(to_sample(&[0, 0, 0, 1, 0x09, 0xF0]).is_err());
        assert!(to_sample(&[]).is_err());
    }

    #[test]
    fn a_sequence_header_gives_the_parameter_sets() {
        let header = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3];
        assert_eq!(
            parameter_sets(&header),
            (vec![vec![0x67, 1, 2]], vec![vec![0x68, 3]])
        );
    }

    #[test]
    fn times_are_in_hundred_nanosecond_units() {
        assert_eq!(sample_time(0, (24, 1)), 0);
        assert_eq!(sample_time(24, (24, 1)), 10_000_000);
        assert_eq!(frame_duration((30000, 1001)), 333_666);
        assert_eq!(
            sample_time(1, (0, 1)),
            10_000_000,
            "a zero rate does not divide by zero"
        );
    }
}
