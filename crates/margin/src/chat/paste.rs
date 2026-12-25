//! What a paste may put in the composer, and how a pasted picture becomes a file the agent
//! accepts. Pure functions, so the limits and the conversion are tested without a window.

/// A pasted text longer than this many characters becomes a file attachment.
pub const PASTE_CHARS: usize = 4000;
/// A pasted text with more lines than this becomes a file attachment.
pub const PASTE_LINES: usize = 60;
/// The most text the composer takes from a saved draft or a queued message.
pub const DRAFT_LIMIT: usize = 64 * 1024;

/// Whether `text` is over the limits: more than `PASTE_CHARS` characters or more than
/// `PASTE_LINES` lines. One trailing newline does not count as a line. Stops counting once a
/// limit is passed, so a 10 MB text costs a few thousand steps.
pub fn exceeds_paste_limits(text: &str) -> bool {
    // A character is at most 4 bytes, so a text under PASTE_CHARS bytes is under the limit
    // and a text over 4 * PASTE_CHARS bytes cannot be under it.
    if text.len() > PASTE_CHARS * 4 {
        return true;
    }
    if text.chars().nth(PASTE_CHARS).is_some() {
        return true;
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    if body.is_empty() {
        return false;
    }
    body.bytes()
        .filter(|b| *b == b'\n')
        .take(PASTE_LINES)
        .count()
        >= PASTE_LINES
}

/// Whether `text` is a whole SVG document: after optional whitespace, an XML declaration or a
/// comment, it starts with an `<svg` element and ends with `</svg>`.
pub fn is_svg(text: &str) -> bool {
    // core-names: allow SVG detection for pasted text
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if rest.starts_with("<?") {
            match rest.find("?>") {
                Some(end) => rest = rest[end + 2..].trim_start(),
                None => return false,
            }
        } else if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => rest = rest[end + 3..].trim_start(),
                None => return false,
            }
        } else if rest.len() >= 9
            && rest.is_char_boundary(9)
            && rest[..9].eq_ignore_ascii_case("<!doctype")
        {
            match rest.find('>') {
                Some(end) => rest = rest[end + 1..].trim_start(),
                None => return false,
            }
        } else {
            break;
        }
    }
    let starts = rest.len() >= 4
        && rest.is_char_boundary(4)
        && rest[..4].eq_ignore_ascii_case("<svg")
        && rest[4..]
            .chars()
            .next()
            .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/');
    let tail = rest.trim_end();
    let ends = tail.len() >= 6
        && tail.is_char_boundary(tail.len() - 6)
        && tail[tail.len() - 6..].eq_ignore_ascii_case("</svg>");
    starts && ends
    // core-names: end
}

/// `text` cut to at most `DRAFT_LIMIT` bytes, at a character boundary.
pub fn bound_draft(text: &str) -> &str {
    if text.len() <= DRAFT_LIMIT {
        return text;
    }
    let mut end = DRAFT_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Converts a picture in `format` to PNG bytes: for pictures the agent does not take as they
/// are (TIFF, BMP and the like). The error says why in a few words.
#[cfg(target_os = "macos")]
pub fn to_png(bytes: &[u8], _format: gpui::ImageFormat) -> Result<Vec<u8>, String> {
    use objc2_core_foundation::{CFData, CFMutableData, CFString};
    use objc2_image_io::{CGImageDestination, CGImageSource};

    if bytes.is_empty() {
        return Err("the picture is empty".into());
    }
    let data = unsafe { CFData::new(None, bytes.as_ptr(), bytes.len() as isize) }
        .ok_or_else(|| "out of memory".to_string())?;
    // SAFETY: ImageIO calls with valid CF objects. `out` outlives the destination and the
    // copy of its bytes.
    unsafe {
        let source = CGImageSource::with_data(&data, None)
            .ok_or_else(|| "the picture is not in a format macOS reads".to_string())?;
        if source.count() == 0 {
            return Err("the picture holds no image".into());
        }
        let image = source
            .image_at_index(source.primary_image_index(), None)
            .ok_or_else(|| "the picture could not be decoded".to_string())?;
        let out = CFMutableData::new(None, 0).ok_or_else(|| "out of memory".to_string())?;
        // core-names: allow the pasted picture's output format
        let png = CFString::from_static_str("public.png");
        // core-names: end
        let destination = CGImageDestination::with_data(&out, &png, 1, None)
            .ok_or_else(|| "macOS cannot write the picture".to_string())?;
        destination.add_image(&image, None);
        if !destination.finalize() {
            return Err("macOS could not convert the picture".into());
        }
        let len = out.length();
        let ptr = out.byte_ptr();
        if ptr.is_null() || len <= 0 {
            return Err("macOS wrote no data".into());
        }
        Ok(std::slice::from_raw_parts(ptr, len as usize).to_vec())
    }
}

/// Converts a picture in `format` to PNG bytes. See the macOS version.
#[cfg(not(target_os = "macos"))]
pub fn to_png(bytes: &[u8], format: gpui::ImageFormat) -> Result<Vec<u8>, String> {
    use gpui::ImageFormat as F;
    // core-names: allow the pasted picture's formats
    let format = match format {
        F::Png => image::ImageFormat::Png,
        F::Jpeg => image::ImageFormat::Jpeg,
        F::Gif => image::ImageFormat::Gif,
        F::Webp => image::ImageFormat::WebP,
        F::Bmp => image::ImageFormat::Bmp,
        F::Tiff => image::ImageFormat::Tiff,
        F::Svg => return Err("a vector picture".into()),
        F::Ico => image::ImageFormat::Ico,
        F::Pnm => image::ImageFormat::Pnm,
    };
    // core-names: end
    let decoded = image::load_from_memory_with_format(bytes, format).map_err(|e| e.to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    decoded
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn the_limits_are_inclusive() {
        assert!(!exceeds_paste_limits(&"a".repeat(4000)));
        assert!(exceeds_paste_limits(&"a".repeat(4001)));
        let lines = |n: usize| vec!["x"; n].join("\n");
        assert!(!exceeds_paste_limits(&lines(60)));
        assert!(exceeds_paste_limits(&lines(61)));
    }

    #[test]
    fn a_trailing_newline_is_not_a_line() {
        let sixty = format!("{}\n", vec!["x"; 60].join("\n"));
        assert!(!exceeds_paste_limits(&sixty));
        assert!(!exceeds_paste_limits(""));
        assert!(!exceeds_paste_limits("\n"));
    }

    #[test]
    fn characters_are_counted_not_bytes() {
        assert!(!exceeds_paste_limits(&"é".repeat(4000)));
        assert!(exceeds_paste_limits(&"é".repeat(4001)));
        assert!(exceeds_paste_limits(&"😀".repeat(20_000)));
    }

    #[test]
    fn svg_is_told_from_text() {
        assert!(is_svg("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"));
        assert!(is_svg(
            "  <?xml version=\"1.0\"?>\n<!-- c -->\n<SVG width=\"1\"/></SVG>\n"
        ));
        assert!(is_svg("<svg>x</svg>"));
        assert!(!is_svg("<svgfoo></svg>"));
        assert!(!is_svg("<html><svg></svg></html>"));
        assert!(!is_svg("<svg>never closed"));
        assert!(!is_svg("plain"));
        assert!(!is_svg("<?xml"));
    }

    #[test]
    fn a_draft_is_cut_at_a_character_boundary() {
        let text = "é".repeat(DRAFT_LIMIT);
        let cut = bound_draft(&text);
        assert!(cut.len() <= DRAFT_LIMIT);
        assert!(cut.len() >= DRAFT_LIMIT - 1);
        assert_eq!(bound_draft("short"), "short");
    }

    #[test]
    fn bytes_that_are_no_picture_are_refused() {
        assert!(to_png(b"not a picture", gpui::ImageFormat::Tiff).is_err());
        assert!(to_png(&[], gpui::ImageFormat::Bmp).is_err());
    }

    /// A 2x1 24-bit BMP: one red and one blue pixel.
    fn bmp() -> Vec<u8> {
        let mut b = vec![b'B', b'M'];
        let row = [0u8, 0, 255, 255, 0, 0, 0, 0]; // BGR, BGR, 2 bytes of padding
        let size = 14 + 40 + row.len() as u32;
        b.extend(size.to_le_bytes());
        b.extend([0, 0, 0, 0]);
        b.extend(54u32.to_le_bytes());
        b.extend(40u32.to_le_bytes());
        b.extend(2i32.to_le_bytes());
        b.extend(1i32.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(24u16.to_le_bytes());
        b.extend([0u8; 24]);
        b.extend(row);
        b
    }

    #[test]
    fn a_bmp_becomes_a_png_with_the_same_pixels() {
        let png = to_png(&bmp(), gpui::ImageFormat::Bmp).expect("converts");
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .expect("a png");
        let mut buf = vec![0; reader.output_buffer_size().expect("size")];
        let info = reader.next_frame(&mut buf).expect("decodes");
        assert_eq!((info.width, info.height), (2, 1));
        let px = &buf[..info.buffer_size()];
        let channels = px.len() / 2;
        assert_eq!(&px[..3], &[255, 0, 0]);
        assert_eq!(&px[channels..channels + 3], &[0, 0, 255]);
    }
}
