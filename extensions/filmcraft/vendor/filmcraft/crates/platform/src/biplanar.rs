//! Biplanar 4:2:0 pictures (NV12, and P010 with its 10-bit samples in the high bits of 16-bit
//! words) as read back from a decoder surface, into the planar [`PixelData::Yuv8`] /
//! [`PixelData::Yuv16`] frames the rest of FilmCraft uses. Safe code, tested on every target.
//!
//! This is the one place the Windows backend copies pixels (surface to staging texture to these
//! planes). A zero-copy path would replace it, not the decoder around it.

use std::sync::Arc;

use filmcraft_frame::{Chroma, PixelData, VideoFrame, pool};

/// A mapped biplanar surface: a luma plane (`stride` bytes per row) and interleaved chroma
/// (`chroma_stride` bytes per row; the same as `stride` for most surfaces, but a derived VA-API
/// image may pitch its planes differently).
pub struct Biplanar<'a> {
    pub luma: &'a [u8],
    pub chroma: &'a [u8],
    pub stride: usize,
    pub chroma_stride: usize,
    /// Rows in the luma plane (the surface height, which may exceed the picture's).
    pub rows: usize,
}

impl<'a> Biplanar<'a> {
    /// A surface in one block of memory, as a decoder MFT writes it into a sample it was given:
    /// `rows` luma rows of `stride` bytes, then `rows / 2` (rounded up) chroma rows of the same
    /// pitch. Errors when the block is shorter than that.
    #[cfg_attr(not(feature = "mf-software-decode"), allow(dead_code))]
    pub fn contiguous(block: &'a [u8], stride: usize, rows: usize) -> Result<Self, String> {
        let luma_len = stride.checked_mul(rows).ok_or("surface size overflows")?;
        let chroma_len = stride.checked_mul(rows.div_ceil(2)).ok_or("surface size overflows")?;
        let total = luma_len.checked_add(chroma_len).ok_or("surface size overflows")?;
        if stride == 0 || rows == 0 {
            return Err("the decoded surface has no size".into());
        }
        let used = block.get(..total).ok_or_else(|| format!("the decoded buffer holds {} bytes, a {stride}-byte pitch and {rows} rows need {total}", block.len()))?;
        let (luma, chroma) = used.split_at(luma_len);
        Ok(Self { luma, chroma, stride, chroma_stride: stride, rows })
    }
}

/// Where the picture is in the surface and how its samples are stored.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    /// Output rectangle in luma samples: x, y, width, height.
    pub crop: (u32, u32, u32, u32),
    /// Significant bits per sample: 8 (NV12) or 10 (P010).
    pub bits: u32,
    pub color: filmcraft_color::ColorInfo,
    pub par: (u32, u32),
}

fn row(plane: &[u8], stride: usize, y: usize, x: usize, len: usize) -> Result<&[u8], String> {
    let start = y.checked_mul(stride).and_then(|s| s.checked_add(x)).ok_or("plane offset overflows")?;
    plane.get(start..start.checked_add(len).ok_or("plane offset overflows")?).ok_or_else(|| "plane row out of range".to_string())
}

/// Copy the picture at `g.crop` out of `src` into a planar 4:2:0 frame (deinterleaving chroma,
/// shifting 10-bit samples down from the high bits). Errors when the surface is smaller than the
/// rectangle needs.
pub fn to_frame(src: &Biplanar, g: &Geometry) -> Result<VideoFrame, String> {
    let (cx, cy, w, h) = g.crop;
    let (ox, oy, w, h) = (cx as usize, cy as usize, w as usize, h as usize);
    if w == 0 || h == 0 || !matches!(g.bits, 8 | 10) {
        return Err(format!("cannot read a {w}x{h} picture of {} bits", g.bits));
    }
    let bps = if g.bits > 8 { 2 } else { 1 };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let (cox, coy) = (ox / 2, oy / 2);
    let needs_rows = oy.checked_add(h).ok_or("picture size overflows")?;
    let needs_cols = ox.checked_add(w).and_then(|c| c.checked_mul(bps)).ok_or("picture size overflows")?;
    let needs_chroma_cols = cox.checked_add(cw).and_then(|c| c.checked_mul(2 * bps)).ok_or("picture size overflows")?;
    if src.rows < needs_rows || src.stride < needs_cols || src.chroma_stride < needs_chroma_cols {
        return Err(format!(
            "decoded surface ({} rows, {} / {} byte rows) is smaller than the {w}x{h} picture at {ox},{oy}",
            src.rows, src.stride, src.chroma_stride
        ));
    }
    let data = if bps == 1 {
        let mut yp = pool::take_u8(w * h);
        for y in 0..h {
            yp.extend_from_slice(row(src.luma, src.stride, oy + y, ox, w)?);
        }
        let (mut u, mut v) = (pool::take_u8(cw * ch), pool::take_u8(cw * ch));
        for y in 0..ch {
            // two passes over the row: each is a simple strided copy the compiler vectorises
            let pairs = row(src.chroma, src.chroma_stride, coy + y, cox * 2, cw * 2)?.as_chunks::<2>().0;
            u.extend(pairs.iter().map(|p| p[0]));
            v.extend(pairs.iter().map(|p| p[1]));
        }
        PixelData::Yuv8 { planes: [Arc::new(yp), Arc::new(u), Arc::new(v)], chroma: Chroma::C420, alpha: None }
    } else {
        let shift = 16 - g.bits;
        let mut yp = pool::take_u16(w * h);
        for y in 0..h {
            yp.extend(row(src.luma, src.stride, oy + y, ox * 2, w * 2)?.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]]) >> shift));
        }
        let (mut u, mut v) = (pool::take_u16(cw * ch), pool::take_u16(cw * ch));
        for y in 0..ch {
            let quads = row(src.chroma, src.chroma_stride, coy + y, cox * 4, cw * 4)?.as_chunks::<4>().0;
            u.extend(quads.iter().map(|q| u16::from_le_bytes([q[0], q[1]]) >> shift));
            v.extend(quads.iter().map(|q| u16::from_le_bytes([q[2], q[3]]) >> shift));
        }
        PixelData::Yuv16 { planes: [Arc::new(yp), Arc::new(u), Arc::new(v)], chroma: Chroma::C420, bits: g.bits, alpha: None }
    };
    Ok(VideoFrame { width: w as u32, height: h as u32, data, color: g.color, par: g.par, pts: filmcraft_time::Tick::ZERO })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry(crop: (u32, u32, u32, u32), bits: u32) -> Geometry {
        Geometry { crop, bits, color: filmcraft_color::ColorInfo::REC709, par: (1, 1) }
    }

    #[test]
    fn nv12_is_deinterleaved_and_cropped() {
        // 8x6 surface, stride 10; the picture is the 4x4 at (2, 2)
        let (stride, rows) = (10usize, 6usize);
        let luma: Vec<u8> = (0..stride * rows).map(|i| i as u8).collect();
        let chroma: Vec<u8> = (0..stride * rows / 2).map(|i| 100 + i as u8).collect();
        let f = to_frame(&Biplanar { luma: &luma, chroma: &chroma, stride, chroma_stride: stride, rows }, &geometry((2, 2, 4, 4), 8)).unwrap();
        let PixelData::Yuv8 { planes, chroma: c, .. } = &f.data else { panic!("8-bit") };
        assert_eq!(*c, Chroma::C420);
        assert_eq!(&planes[0][..], &[22, 23, 24, 25, 32, 33, 34, 35, 42, 43, 44, 45, 52, 53, 54, 55]);
        // chroma rows 1..3, pairs from byte 2: row 1 starts at 10, row 2 at 20
        assert_eq!(&planes[1][..], &[112, 114, 122, 124]);
        assert_eq!(&planes[2][..], &[113, 115, 123, 125]);
    }

    #[test]
    fn chroma_rows_use_their_own_pitch() {
        // a 4x4 picture: luma 4 bytes per row, chroma padded to 6 (a derived VA-API image can
        // pitch its planes differently)
        let luma: Vec<u8> = (0..16).collect();
        let chroma: Vec<u8> = vec![100, 101, 102, 103, 0, 0, 110, 111, 112, 113, 0, 0];
        let f = to_frame(&Biplanar { luma: &luma, chroma: &chroma, stride: 4, chroma_stride: 6, rows: 4 }, &geometry((0, 0, 4, 4), 8)).unwrap();
        let PixelData::Yuv8 { planes, .. } = &f.data else { panic!("8-bit") };
        assert_eq!(&planes[0][..], &luma[..]);
        assert_eq!(&planes[1][..], &[100, 102, 110, 112]);
        assert_eq!(&planes[2][..], &[101, 103, 111, 113]);
        // a chroma pitch too short for the picture is an error, not a short read
        assert!(to_frame(&Biplanar { luma: &luma, chroma: &chroma, stride: 4, chroma_stride: 3, rows: 4 }, &geometry((0, 0, 4, 4), 8)).is_err());
    }

    #[test]
    fn p010_shifts_down_from_the_high_bits() {
        let (stride, rows) = (8usize, 2usize);
        let mut luma = vec![0u8; stride * rows];
        for (i, s) in luma.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = (((i as u16) + 1) << 6).to_le_bytes();
        }
        let mut chroma = vec![0u8; stride];
        for (i, s) in chroma.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = ((500 + i as u16) << 6).to_le_bytes();
        }
        let f = to_frame(&Biplanar { luma: &luma, chroma: &chroma, stride, chroma_stride: stride, rows }, &geometry((0, 0, 4, 2), 10)).unwrap();
        let PixelData::Yuv16 { planes, bits, .. } = &f.data else { panic!("16-bit") };
        assert_eq!(*bits, 10);
        assert_eq!(&planes[0][..], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((&planes[1][..], &planes[2][..]), (&[500, 502][..], &[501, 503][..]));
    }

    #[test]
    fn p010_chroma_rows_use_their_own_pitch() {
        // a 4x4 P010 picture: luma 8 bytes per row, chroma 8 bytes padded to 12
        let (stride, chroma_stride, rows) = (8usize, 12usize, 4usize);
        let mut luma = vec![0u8; stride * rows];
        for (i, s) in luma.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = (((i as u16) + 1) << 6).to_le_bytes();
        }
        let mut chroma = vec![0u8; chroma_stride * 2];
        for row in 0..2 {
            for i in 0..4 {
                let at = row * chroma_stride + i * 2;
                chroma[at..at + 2].copy_from_slice(&((500 + row as u16 * 10 + i as u16) << 6).to_le_bytes());
            }
        }
        let f = to_frame(&Biplanar { luma: &luma, chroma: &chroma, stride, chroma_stride, rows }, &geometry((0, 0, 4, 4), 10)).unwrap();
        let PixelData::Yuv16 { planes, .. } = &f.data else { panic!("16-bit") };
        assert_eq!(&planes[0][..], &(1..=16).collect::<Vec<u16>>()[..]);
        assert_eq!((&planes[1][..], &planes[2][..]), (&[500, 502, 510, 512][..], &[501, 503, 511, 513][..]));
    }

    #[test]
    fn a_contiguous_block_splits_into_luma_and_chroma() {
        // 4x4 NV12 with a pitch of 6: four luma rows, two chroma rows
        let block: Vec<u8> = (0..36).collect();
        let b = Biplanar::contiguous(&block, 6, 4).unwrap();
        assert_eq!((b.stride, b.chroma_stride, b.rows), (6, 6, 4));
        assert_eq!(b.luma, &block[..24]);
        assert_eq!(b.chroma, &block[24..36]);
        let f = to_frame(&b, &geometry((0, 0, 4, 4), 8)).unwrap();
        let PixelData::Yuv8 { planes, .. } = &f.data else { panic!("8-bit") };
        assert_eq!(&planes[0][..], &[0, 1, 2, 3, 6, 7, 8, 9, 12, 13, 14, 15, 18, 19, 20, 21]);
        assert_eq!(&planes[1][..], &[24, 26, 30, 32]);
        assert_eq!(&planes[2][..], &[25, 27, 31, 33]);
        // an odd number of rows has a chroma row more than half
        assert_eq!(Biplanar::contiguous(&[0u8; 15], 3, 3).unwrap().chroma.len(), 6);
        // a block that is too short, or a surface with no size, is an error
        assert!(Biplanar::contiguous(&block[..35], 6, 4).is_err());
        assert!(Biplanar::contiguous(&block, 0, 4).is_err());
        assert!(Biplanar::contiguous(&block, 6, 0).is_err());
        assert!(Biplanar::contiguous(&block, usize::MAX, 4).is_err());
    }

    #[test]
    fn a_contiguous_p010_block_reads_like_a_mapped_surface() {
        // 2x2 P010: pitch 8 bytes (4 samples of 2 bytes), two luma rows, one chroma row
        let mut block = vec![0u8; 8 * 3];
        for (i, s) in block.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *s = (((i as u16) + 1) << 6).to_le_bytes();
        }
        let b = Biplanar::contiguous(&block, 8, 2).unwrap();
        let f = to_frame(&b, &geometry((0, 0, 2, 2), 10)).unwrap();
        let PixelData::Yuv16 { planes, bits, .. } = &f.data else { panic!("16-bit") };
        assert_eq!(*bits, 10);
        assert_eq!(&planes[0][..], &[1, 2, 5, 6]);
        assert_eq!((&planes[1][..], &planes[2][..]), (&[9][..], &[10][..]));
    }

    #[test]
    fn surfaces_smaller_than_the_picture_are_errors() {
        let luma = vec![0u8; 64];
        let chroma = vec![0u8; 32];
        let src = Biplanar { luma: &luma, chroma: &chroma, stride: 8, chroma_stride: 8, rows: 8 };
        for crop in [(0, 0, 9, 8), (0, 0, 8, 9), (4, 0, 8, 8), (0, 0, 0, 8), (u32::MAX, 0, 8, 8), (0, 0, 8, 8)] {
            let r = to_frame(&src, &geometry(crop, 8));
            assert_eq!(r.is_ok(), crop == (0, 0, 8, 8), "{crop:?}");
        }
        assert!(to_frame(&src, &geometry((0, 0, 4, 4), 12)).is_err());
        // a short chroma plane is an error, not a panic
        let short = Biplanar { luma: &luma, chroma: &chroma[..8], stride: 8, chroma_stride: 8, rows: 8 };
        assert!(to_frame(&short, &geometry((0, 0, 8, 8), 8)).is_err());
    }
}
