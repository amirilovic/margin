//! GStreamer's raw video buffers as FilmCraft's planar frames: which planes a format has, where the
//! planes are (from the buffer's video meta, or GStreamer's default layout when it has none), and
//! the copy into the tightly packed planes FilmCraft's frames hold. Nothing here calls GStreamer,
//! so it is tested on every OS.
//!
//! The formats are the ones the decoder pipelines ask the appsink for, so a decoder's own output
//! reaches FilmCraft without a conversion: `I420` and `NV12` (8-bit 4:2:0), `P010_10LE` and
//! `I420_10LE` (10-bit 4:2:0). `videoconvert` turns anything else (4:2:2, 4:4:4, 12-bit) into one
//! of them.

use std::sync::Arc;

use filmcraft_color::ColorInfo;
use filmcraft_frame::{Chroma, PixelData, VideoFrame, pool};

/// The raw video formats the decoder pipelines accept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raw {
    /// Three planes, 8-bit.
    I420,
    /// Luma, then interleaved chroma, 8-bit.
    Nv12,
    /// Luma, then interleaved chroma, 10 bits in the high bits of 16-bit little-endian words.
    P010,
    /// Three planes, 10 bits in 16-bit little-endian words.
    I42010,
}

/// The caps field the appsink of a decoder pipeline is given.
pub const RAW_CAPS: &str = "video/x-raw,format=(string){ I420, NV12, P010_10LE, I420_10LE }";

impl Raw {
    /// The format named by a caps `format` field.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "I420" => Self::I420,
            "NV12" => Self::Nv12,
            "P010_10LE" => Self::P010,
            "I420_10LE" => Self::I42010,
            _ => return None,
        })
    }

    fn bytes_per_sample(self) -> usize {
        match self {
            Self::I420 | Self::Nv12 => 1,
            Self::P010 | Self::I42010 => 2,
        }
    }

    fn planes(self) -> usize {
        match self {
            Self::I420 | Self::I42010 => 3,
            Self::Nv12 | Self::P010 => 2,
        }
    }

    fn bits(self) -> u32 {
        match self {
            Self::I420 | Self::Nv12 => 8,
            Self::P010 | Self::I42010 => 10,
        }
    }
}

/// Where the planes of one buffer are: byte offsets from the start of the mapped buffer, and bytes
/// per row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub offsets: [usize; 3],
    pub strides: [usize; 3],
}

fn round4(x: usize) -> usize {
    (x + 3) & !3
}

fn round2(x: usize) -> usize {
    (x + 1) & !1
}

/// The layout GStreamer gives a buffer of `raw` at `width` by `height` that has no video meta
/// (`gst_video_info_set_format`: rows padded to four bytes, and an odd height rounded up to even).
pub fn default_layout(raw: Raw, width: usize, height: usize) -> Layout {
    let rows = round2(height);
    match raw {
        Raw::I420 => {
            let s0 = round4(width);
            let s1 = round4(round2(width) / 2);
            let o1 = s0 * rows;
            Layout {
                offsets: [0, o1, o1 + s1 * (rows / 2)],
                strides: [s0, s1, s1],
            }
        }
        Raw::Nv12 => {
            let s0 = round4(width);
            Layout {
                offsets: [0, s0 * rows, 0],
                strides: [s0, s0, 0],
            }
        }
        Raw::P010 => {
            let s0 = round4(width * 2);
            Layout {
                offsets: [0, s0 * rows, 0],
                strides: [s0, s0, 0],
            }
        }
        Raw::I42010 => {
            let s0 = round4(width * 2);
            let s1 = round4(round2(width) / 2 * 2);
            let o1 = s0 * rows;
            Layout {
                offsets: [0, o1, o1 + s1 * (rows / 2)],
                strides: [s0, s1, s1],
            }
        }
    }
}

/// The bytes a buffer in `layout` needs for a `width` by `height` picture of `raw`.
pub fn needed(raw: Raw, layout: &Layout, height: usize) -> usize {
    let chroma_rows = height.div_ceil(2);
    let mut end = layout.offsets[0] + layout.strides[0] * height;
    for plane in 1..raw.planes() {
        end = end.max(layout.offsets[plane] + layout.strides[plane] * chroma_rows);
    }
    end
}

/// A row of `len` bytes at `y`, or why the buffer is too small.
fn row(data: &[u8], offset: usize, stride: usize, y: usize, len: usize) -> Result<&[u8], String> {
    let start = y
        .checked_mul(stride)
        .and_then(|s| s.checked_add(offset))
        .ok_or("plane offset overflows")?;
    data.get(start..start.checked_add(len).ok_or("plane offset overflows")?)
        .ok_or_else(|| "the decoded buffer is smaller than its picture".to_string())
}

/// Planar 4:2:0 as an `I420` buffer in GStreamer's default layout (rows padded to four bytes), for
/// an encoder's input. `width` and `height` are even, and the planes are tightly packed.
pub fn pack_i420(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    width: usize,
    height: usize,
) -> Result<Vec<u8>, String> {
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    if width == 0
        || height == 0
        || y.len() != width * height
        || u.len() != cw * ch
        || v.len() != cw * ch
    {
        return Err(format!(
            "planes of {}, {} and {} bytes for a {width}x{height} picture",
            y.len(),
            u.len(),
            v.len()
        ));
    }
    let layout = default_layout(Raw::I420, width, height);
    let mut out = vec![0u8; needed(Raw::I420, &layout, round2(height))];
    for (plane, (data, cols, rows)) in [(y, width, height), (u, cw, ch), (v, cw, ch)]
        .into_iter()
        .enumerate()
    {
        for r in 0..rows {
            let at = layout.offsets[plane] + r * layout.strides[plane];
            out[at..at + cols].copy_from_slice(&data[r * cols..(r + 1) * cols]);
        }
    }
    Ok(out)
}

/// FilmCraft's frame from a mapped buffer of `raw` pictures of `width` by `height` in `layout`.
pub fn to_frame(
    raw: Raw,
    data: &[u8],
    layout: &Layout,
    width: u32,
    height: u32,
    color: ColorInfo,
    par: (u32, u32),
) -> Result<VideoFrame, String> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 {
        return Err("the decoded picture has no size".into());
    }
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let bps = raw.bytes_per_sample();
    if layout.strides.iter().take(raw.planes()).any(|s| *s == 0) {
        return Err("the decoded buffer has a plane with no stride".into());
    }
    let luma = |y: usize| row(data, layout.offsets[0], layout.strides[0], y, w * bps);
    let pixels = match raw {
        Raw::I420 => {
            let mut yp = pool::take_u8(w * h);
            for y in 0..h {
                yp.extend_from_slice(luma(y)?);
            }
            let (mut u, mut v) = (pool::take_u8(cw * ch), pool::take_u8(cw * ch));
            for y in 0..ch {
                u.extend_from_slice(row(data, layout.offsets[1], layout.strides[1], y, cw)?);
                v.extend_from_slice(row(data, layout.offsets[2], layout.strides[2], y, cw)?);
            }
            PixelData::Yuv8 {
                planes: [Arc::new(yp), Arc::new(u), Arc::new(v)],
                chroma: Chroma::C420,
                alpha: None,
            }
        }
        Raw::Nv12 => {
            let mut yp = pool::take_u8(w * h);
            for y in 0..h {
                yp.extend_from_slice(luma(y)?);
            }
            let (mut u, mut v) = (pool::take_u8(cw * ch), pool::take_u8(cw * ch));
            for y in 0..ch {
                let pairs = row(data, layout.offsets[1], layout.strides[1], y, cw * 2)?
                    .as_chunks::<2>()
                    .0;
                u.extend(pairs.iter().map(|p| p[0]));
                v.extend(pairs.iter().map(|p| p[1]));
            }
            PixelData::Yuv8 {
                planes: [Arc::new(yp), Arc::new(u), Arc::new(v)],
                chroma: Chroma::C420,
                alpha: None,
            }
        }
        Raw::P010 | Raw::I42010 => {
            let shift = if raw == Raw::P010 { 16 - raw.bits() } else { 0 };
            let word = |b: &[u8; 2]| u16::from_le_bytes(*b) >> shift;
            let mut yp = pool::take_u16(w * h);
            for y in 0..h {
                yp.extend(luma(y)?.as_chunks::<2>().0.iter().map(word));
            }
            let (mut u, mut v) = (pool::take_u16(cw * ch), pool::take_u16(cw * ch));
            for y in 0..ch {
                if raw == Raw::P010 {
                    let quads = row(data, layout.offsets[1], layout.strides[1], y, cw * 4)?
                        .as_chunks::<4>()
                        .0;
                    u.extend(
                        quads
                            .iter()
                            .map(|q| u16::from_le_bytes([q[0], q[1]]) >> shift),
                    );
                    v.extend(
                        quads
                            .iter()
                            .map(|q| u16::from_le_bytes([q[2], q[3]]) >> shift),
                    );
                } else {
                    let us = row(data, layout.offsets[1], layout.strides[1], y, cw * 2)?;
                    let vs = row(data, layout.offsets[2], layout.strides[2], y, cw * 2)?;
                    u.extend(us.as_chunks::<2>().0.iter().map(word));
                    v.extend(vs.as_chunks::<2>().0.iter().map(word));
                }
            }
            PixelData::Yuv16 {
                planes: [Arc::new(yp), Arc::new(u), Arc::new(v)],
                chroma: Chroma::C420,
                bits: raw.bits(),
                alpha: None,
            }
        }
    };
    Ok(VideoFrame {
        width,
        height,
        data: pixels,
        color,
        par,
        pts: filmcraft_time::Tick::ZERO,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn planes8(frame: &VideoFrame) -> [&[u8]; 3] {
        match &frame.data {
            PixelData::Yuv8 { planes, .. } => [&planes[0], &planes[1], &planes[2]],
            _ => panic!("not 8-bit"),
        }
    }

    fn planes16(frame: &VideoFrame) -> [&[u16]; 3] {
        match &frame.data {
            PixelData::Yuv16 { planes, bits, .. } => {
                assert_eq!(*bits, 10);
                [&planes[0], &planes[1], &planes[2]]
            }
            _ => panic!("not 16-bit"),
        }
    }

    #[test]
    fn planes_are_packed_into_an_i420_buffer_with_padded_rows() {
        // 6x4: luma rows of 8, chroma rows of 4
        let y: Vec<u8> = (0..24).collect();
        let u = vec![100u8; 6];
        let v = vec![200u8; 6];
        let buffer = pack_i420(&y, &u, &v, 6, 4).unwrap();
        assert_eq!(buffer.len(), 48);
        assert_eq!(&buffer[..8], &[0, 1, 2, 3, 4, 5, 0, 0]);
        assert_eq!(&buffer[8..10], &[6, 7]);
        assert_eq!(&buffer[32..36], &[100, 100, 100, 0]);
        assert_eq!(&buffer[40..44], &[200, 200, 200, 0]);
        // and the reader gives the planes back
        let l = default_layout(Raw::I420, 6, 4);
        let f = to_frame(Raw::I420, &buffer, &l, 6, 4, ColorInfo::REC709, (1, 1)).unwrap();
        assert_eq!(planes8(&f)[0], &y[..]);
        assert!(pack_i420(&y[1..], &u, &v, 6, 4).is_err());
    }

    #[test]
    fn the_formats_are_named_as_gstreamer_names_them() {
        assert_eq!(Raw::from_name("I420"), Some(Raw::I420));
        assert_eq!(Raw::from_name("NV12"), Some(Raw::Nv12));
        assert_eq!(Raw::from_name("P010_10LE"), Some(Raw::P010));
        assert_eq!(Raw::from_name("I420_10LE"), Some(Raw::I42010));
        assert_eq!(Raw::from_name("Y42B"), None);
        for name in ["I420", "NV12", "P010_10LE", "I420_10LE"] {
            assert!(RAW_CAPS.contains(name), "{name}");
        }
    }

    #[test]
    fn the_default_layout_pads_rows_to_four_bytes_and_odd_heights_to_even() {
        // 6x4 I420: luma rows of 8, chroma rows of 4
        let l = default_layout(Raw::I420, 6, 4);
        assert_eq!(l.strides, [8, 4, 4]);
        assert_eq!(l.offsets, [0, 32, 40]);
        assert_eq!(needed(Raw::I420, &l, 4), 48);
        // 5x5 I420: luma rows of 8, chroma rows of round4(3) = 4, six rows of luma space
        let l = default_layout(Raw::I420, 5, 5);
        assert_eq!(l.strides, [8, 4, 4]);
        assert_eq!(l.offsets[1], 8 * 6);
        assert_eq!(l.offsets[2], 8 * 6 + 4 * 3);
        // NV12 chroma rows are as wide as luma rows
        let l = default_layout(Raw::Nv12, 6, 4);
        assert_eq!((l.strides[0], l.strides[1], l.offsets[1]), (8, 8, 32));
        // 10-bit: two bytes a sample
        let l = default_layout(Raw::P010, 6, 4);
        assert_eq!((l.strides[0], l.strides[1], l.offsets[1]), (12, 12, 48));
        let l = default_layout(Raw::I42010, 6, 4);
        assert_eq!(l.strides, [12, 8, 8]);
        assert_eq!(l.offsets, [0, 48, 64]);
    }

    #[test]
    fn an_i420_buffer_with_padded_rows_becomes_packed_planes() {
        // 6x4: stride 8, so two padding bytes of 0xEE end each row
        let (w, h) = (6usize, 4usize);
        let l = default_layout(Raw::I420, w, h);
        let mut data = vec![0xEEu8; needed(Raw::I420, &l, h)];
        for y in 0..h {
            for x in 0..w {
                data[y * l.strides[0] + x] = (10 * y + x) as u8;
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                data[l.offsets[1] + y * l.strides[1] + x] = 100 + (y * 3 + x) as u8;
                data[l.offsets[2] + y * l.strides[2] + x] = 200 + (y * 3 + x) as u8;
            }
        }
        let f = to_frame(Raw::I420, &data, &l, 6, 4, ColorInfo::REC709, (1, 1)).unwrap();
        assert_eq!((f.width, f.height), (6, 4));
        let [y, u, v] = planes8(&f);
        assert_eq!(y.len(), 24);
        assert_eq!(&y[..7], &[0, 1, 2, 3, 4, 5, 10]);
        assert!(!y.contains(&0xEE));
        assert_eq!(u, &[100, 101, 102, 103, 104, 105]);
        assert_eq!(v, &[200, 201, 202, 203, 204, 205]);
    }

    #[test]
    fn an_nv12_buffer_is_deinterleaved() {
        let (w, h) = (4usize, 2usize);
        let l = default_layout(Raw::Nv12, w, h);
        let mut data = vec![0u8; needed(Raw::Nv12, &l, h)];
        for (i, b) in data[..8].iter_mut().enumerate() {
            *b = i as u8;
        }
        data[l.offsets[1]..l.offsets[1] + 4].copy_from_slice(&[50, 60, 51, 61]);
        let f = to_frame(Raw::Nv12, &data, &l, 4, 2, ColorInfo::REC709, (1, 1)).unwrap();
        let [y, u, v] = planes8(&f);
        assert_eq!(y, &[0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(u, &[50, 51]);
        assert_eq!(v, &[60, 61]);
    }

    #[test]
    fn a_p010_buffer_shifts_its_samples_down_and_i420_10le_keeps_them() {
        let (w, h) = (2usize, 2usize);
        // P010 holds 10 bits in the high bits: 1023 is 0xFFC0
        let l = default_layout(Raw::P010, w, h);
        let mut data = vec![0u8; needed(Raw::P010, &l, h)];
        for (i, v) in [1023u16, 512, 64, 0].iter().enumerate() {
            let at = (i / 2) * l.strides[0] + (i % 2) * 2;
            data[at..at + 2].copy_from_slice(&(v << 6).to_le_bytes());
        }
        data[l.offsets[1]..l.offsets[1] + 2].copy_from_slice(&(300u16 << 6).to_le_bytes());
        data[l.offsets[1] + 2..l.offsets[1] + 4].copy_from_slice(&(700u16 << 6).to_le_bytes());
        let f = to_frame(Raw::P010, &data, &l, 2, 2, ColorInfo::REC709, (1, 1)).unwrap();
        let [y, u, v] = planes16(&f);
        assert_eq!(y, &[1023, 512, 64, 0]);
        assert_eq!((u, v), (&[300u16][..], &[700u16][..]));

        let l = default_layout(Raw::I42010, w, h);
        let mut data = vec![0u8; needed(Raw::I42010, &l, h)];
        for (i, v) in [1023u16, 512, 64, 1].iter().enumerate() {
            let at = (i / 2) * l.strides[0] + (i % 2) * 2;
            data[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
        data[l.offsets[1]..l.offsets[1] + 2].copy_from_slice(&300u16.to_le_bytes());
        data[l.offsets[2]..l.offsets[2] + 2].copy_from_slice(&700u16.to_le_bytes());
        let f = to_frame(Raw::I42010, &data, &l, 2, 2, ColorInfo::REC709, (1, 1)).unwrap();
        let [y, u, v] = planes16(&f);
        assert_eq!(y, &[1023, 512, 64, 1]);
        assert_eq!((u, v), (&[300u16][..], &[700u16][..]));
    }

    #[test]
    fn a_buffer_that_is_too_small_or_a_plane_without_a_stride_is_an_error() {
        let l = default_layout(Raw::I420, 6, 4);
        let data = vec![0u8; 20];
        assert!(to_frame(Raw::I420, &data, &l, 6, 4, ColorInfo::REC709, (1, 1)).is_err());
        let bad = Layout {
            strides: [8, 0, 4],
            ..l
        };
        let data = vec![0u8; 100];
        assert!(to_frame(Raw::I420, &data, &bad, 6, 4, ColorInfo::REC709, (1, 1)).is_err());
        assert!(to_frame(Raw::I420, &data, &l, 0, 4, ColorInfo::REC709, (1, 1)).is_err());
    }

    #[test]
    fn a_video_meta_layout_with_padding_is_read_as_given() {
        // a decoder that aligns rows to 16 bytes and puts the chroma planes after a padded luma plane
        let l = Layout {
            offsets: [0, 64, 80],
            strides: [16, 8, 8],
        };
        let mut data = vec![0u8; 96];
        for y in 0..4 {
            for x in 0..6 {
                data[y * 16 + x] = (y * 6 + x) as u8;
            }
        }
        data[64..67].copy_from_slice(&[1, 2, 3]);
        data[72..75].copy_from_slice(&[4, 5, 6]);
        data[80..83].copy_from_slice(&[7, 8, 9]);
        data[88..91].copy_from_slice(&[10, 11, 12]);
        let f = to_frame(Raw::I420, &data, &l, 6, 4, ColorInfo::REC709, (1, 1)).unwrap();
        let [y, u, v] = planes8(&f);
        assert_eq!(y[..8], [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(u, &[1, 2, 3, 4, 5, 6]);
        assert_eq!(v, &[7, 8, 9, 10, 11, 12]);
    }
}
