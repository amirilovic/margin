//! Which files the built-in media preview shows: chosen by extension and checked against the
//! file's first bytes, so a renamed or broken file falls through to the other editors.

use std::path::Path;

/// What a media preview shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Image => "image",
            MediaKind::Video => "video",
            MediaKind::Audio => "audio",
        }
    }
}

/// The container a file's first bytes say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Magic {
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Tiff,
    Ico,
    Svg,
    /// ISO base media (`ftyp`): mp4, mov, m4v, m4a and HEIC.
    IsoMedia,
    /// A QuickTime file that starts with another atom than `ftyp`.
    QuickTime,
    Mp3,
    Adts,
    Wav,
    Aiff,
    Flac,
    Caf,
}

/// The file extensions the media preview shows, as [`media_kind`] accepts them.
pub const PREVIEW_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "svg", "heic", "heif", "mp4",
    "m4v", "mov", "m4a", "mp3", "aac", "wav", "aif", "aiff", "aifc", "flac", "caf",
];

/// The media kind of `path`, when its extension is one the preview shows and `head`, the file's
/// first bytes, agrees.
pub fn media_kind(path: &Path, head: &[u8]) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let (kind, accepts): (MediaKind, &[Magic]) = match ext.as_str() {
        "png" => (MediaKind::Image, &[Magic::Png]),
        "jpg" | "jpeg" => (MediaKind::Image, &[Magic::Jpeg]),
        "gif" => (MediaKind::Image, &[Magic::Gif]),
        "webp" => (MediaKind::Image, &[Magic::Webp]),
        "bmp" => (MediaKind::Image, &[Magic::Bmp]),
        "tif" | "tiff" => (MediaKind::Image, &[Magic::Tiff]),
        "ico" => (MediaKind::Image, &[Magic::Ico]),
        "svg" => (MediaKind::Image, &[Magic::Svg]),
        "heic" | "heif" => (MediaKind::Image, &[Magic::IsoMedia]),
        "mp4" | "m4v" => (MediaKind::Video, &[Magic::IsoMedia]),
        "mov" => (MediaKind::Video, &[Magic::IsoMedia, Magic::QuickTime]),
        "m4a" => (MediaKind::Audio, &[Magic::IsoMedia]),
        "mp3" => (MediaKind::Audio, &[Magic::Mp3]),
        "aac" => (MediaKind::Audio, &[Magic::Adts]),
        "wav" => (MediaKind::Audio, &[Magic::Wav]),
        "aif" | "aiff" | "aifc" => (MediaKind::Audio, &[Magic::Aiff]),
        "flac" => (MediaKind::Audio, &[Magic::Flac]),
        "caf" => (MediaKind::Audio, &[Magic::Caf]),
        _ => return None,
    };
    let magic = magic(head)?;
    accepts.contains(&magic).then_some(kind)
}

/// Extensions of media files macOS cannot play in Margin. Their tab shows the no-editor card
/// with "Open with default app".
pub fn is_unplayable_media(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "webm"
            | "mkv"
            | "avi"
            | "ogv"
            | "ogg"
            | "oga"
            | "opus"
            | "wmv"
            | "wma"
            | "flv"
            | "mpg"
            | "mpeg"
            | "3gp"
    )
}

fn magic(head: &[u8]) -> Option<Magic> {
    let at = |offset: usize, bytes: &[u8]| head.get(offset..offset + bytes.len()) == Some(bytes);
    if at(0, b"\x89PNG\r\n\x1a\n") {
        return Some(Magic::Png);
    }
    if at(0, &[0xff, 0xd8, 0xff]) {
        return Some(Magic::Jpeg);
    }
    if at(0, b"GIF87a") || at(0, b"GIF89a") {
        return Some(Magic::Gif);
    }
    if at(0, b"RIFF") && at(8, b"WEBP") {
        return Some(Magic::Webp);
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return Some(Magic::Wav);
    }
    if at(0, b"BM") {
        return Some(Magic::Bmp);
    }
    if at(0, b"II*\0") || at(0, b"MM\0*") {
        return Some(Magic::Tiff);
    }
    if at(0, &[0, 0, 1, 0]) {
        return Some(Magic::Ico);
    }
    if at(4, b"ftyp") {
        return Some(Magic::IsoMedia);
    }
    if at(4, b"moov") || at(4, b"mdat") || at(4, b"wide") || at(4, b"free") || at(4, b"skip") {
        return Some(Magic::QuickTime);
    }
    if at(0, b"ID3") {
        return Some(Magic::Mp3);
    }
    if at(0, b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        return Some(Magic::Aiff);
    }
    if at(0, b"fLaC") {
        return Some(Magic::Flac);
    }
    if at(0, b"caff") {
        return Some(Magic::Caf);
    }
    if let [0xff, second, ..] = head {
        // ADTS has layer bits 00; an MPEG audio frame has a non-zero layer.
        if second & 0xf6 == 0xf0 {
            return Some(Magic::Adts);
        }
        if second & 0xe0 == 0xe0 {
            return Some(Magic::Mp3);
        }
    }
    if is_svg(head) {
        return Some(Magic::Svg);
    }
    None
}

/// An SVG is XML whose first element is `<svg`, after an optional declaration, comments and a
/// doctype.
fn is_svg(head: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(head).or_else(|err| {
        // The head may end inside a character.
        std::str::from_utf8(&head[..err.valid_up_to()])
    }) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = after[end + 2..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = after[end + 3..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!") {
            let Some(end) = after.find('>') else {
                return false;
            };
            rest = after[end + 1..].trim_start();
        } else {
            return rest.starts_with("<svg");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(name: &str, head: &[u8]) -> Option<MediaKind> {
        media_kind(Path::new(name), head)
    }

    #[test]
    fn images_by_extension_and_bytes() {
        assert_eq!(
            kind("a.png", b"\x89PNG\r\n\x1a\n\0\0"),
            Some(MediaKind::Image)
        );
        assert_eq!(
            kind("a.JPG", &[0xff, 0xd8, 0xff, 0xe0]),
            Some(MediaKind::Image)
        );
        assert_eq!(kind("a.gif", b"GIF89a\x01\0"), Some(MediaKind::Image));
        assert_eq!(
            kind("a.webp", b"RIFF\0\0\0\0WEBPVP8 "),
            Some(MediaKind::Image)
        );
        assert_eq!(kind("a.bmp", b"BM\0\0"), Some(MediaKind::Image));
        assert_eq!(kind("a.tiff", b"MM\0*\0\0"), Some(MediaKind::Image));
        assert_eq!(kind("a.ico", &[0, 0, 1, 0, 1, 0]), Some(MediaKind::Image));
        assert_eq!(
            kind("a.heic", b"\0\0\0\x20ftypheic\0\0\0\0"),
            Some(MediaKind::Image)
        );
        assert_eq!(
            kind(
                "a.svg",
                b"<?xml version=\"1.0\"?>\n<!-- c -->\n<!DOCTYPE svg>\n<svg xmlns"
            ),
            Some(MediaKind::Image)
        );
    }

    #[test]
    fn video_and_audio() {
        let mp4 = b"\0\0\0\x20ftypisom\0\0\x02\0";
        assert_eq!(kind("a.mp4", mp4), Some(MediaKind::Video));
        assert_eq!(kind("a.m4v", mp4), Some(MediaKind::Video));
        assert_eq!(kind("a.mov", b"\0\0\0\x08wide\0\0"), Some(MediaKind::Video));
        assert_eq!(kind("a.m4a", b"\0\0\0\x1cftypM4A "), Some(MediaKind::Audio));
        assert_eq!(kind("a.mp3", b"ID3\x04\0"), Some(MediaKind::Audio));
        assert_eq!(
            kind("a.mp3", &[0xff, 0xfb, 0x90, 0x64]),
            Some(MediaKind::Audio)
        );
        assert_eq!(
            kind("a.aac", &[0xff, 0xf1, 0x50, 0x80]),
            Some(MediaKind::Audio)
        );
        assert_eq!(
            kind("a.wav", b"RIFF\0\0\0\0WAVEfmt "),
            Some(MediaKind::Audio)
        );
        assert_eq!(
            kind("a.aiff", b"FORM\0\0\0\0AIFFCOMM"),
            Some(MediaKind::Audio)
        );
        assert_eq!(kind("a.flac", b"fLaC\0"), Some(MediaKind::Audio));
        assert_eq!(kind("a.caf", b"caff\0\x01"), Some(MediaKind::Audio));
    }

    #[test]
    fn wrong_bytes_or_unknown_types_are_not_media() {
        assert_eq!(kind("a.png", b"hello"), None);
        assert_eq!(kind("a.png", b""), None);
        assert_eq!(kind("a.mp4", b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(kind("a.svg", b"<html><svg"), None);
        assert_eq!(kind("a.webm", &[0x1a, 0x45, 0xdf, 0xa3]), None);
        assert_eq!(kind("png", b"\x89PNG\r\n\x1a\n"), None);
        assert!(is_unplayable_media(Path::new("a.WEBM")));
        assert!(is_unplayable_media(Path::new("a.mkv")));
        assert!(!is_unplayable_media(Path::new("a.mp4")));
    }
}
