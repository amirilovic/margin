//! The small coloured file badge shown in tabs, as in the mockups.

use std::path::Path;

use gpui::{Hsla, rgb};

pub struct FileBadge {
    pub letter: &'static str,
    pub color: Hsla,
}

pub fn badge_for(path: &Path) -> FileBadge {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let (letter, color) = match extension.as_str() {
        "md" | "markdown" => ("M", 0x6e7781),
        "txt" | "text" => ("T", 0x6e7781),
        "figcraft" | "fig" | "jam" => ("F", 0x7b5cd6),
        "html" | "htm" => ("H", 0xd4642a),
        "css" => ("C", 0x5a6fd6),
        "rs" => ("R", 0xb7410e),
        "toml" => ("T", 0x8a7a12),
        "json" | "jsonc" => ("J", 0x8a7a12),
        "js" | "mjs" | "cjs" | "jsx" => ("J", 0xb59a00),
        "ts" | "mts" | "cts" | "tsx" => ("T", 0x2f6fde),
        "py" | "pyi" => ("P", 0x3572a5),
        "sh" | "bash" | "zsh" => ("$", 0x3b3b3b),
        "xlsx" | "xls" | "csv" => ("X", 0x1d7f45),
        "docx" | "doc" => ("W", 0x2b63c6),
        "pptx" | "ppt" => ("P", 0xc4532a),
        "pdf" => ("P", 0xd0342c),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "heic"
        | "heif" => ("I", 0x8a5cd0),
        "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" => ("V", 0xc4532a),
        "mp3" | "m4a" | "aac" | "wav" | "aif" | "aiff" | "aifc" | "flac" | "caf" | "ogg"
        | "opus" => ("A", 0xd4467d),
        "svg" => ("S", 0xd4467d),
        "blend" => ("B", 0xe87d0d),
        _ => ("F", 0x6e7781),
    };
    FileBadge {
        letter,
        color: rgb(color).into(),
    }
}
