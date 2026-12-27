//! The formats this extension does not decode, and the sentences that say so.
//!
//! The build has no ProRes, DNxHD or DNxHR decoder and no E-AC-3 decoder (`vendor/PATCHES.md`).
//! FilmCraft still reads the file's header and keeps the clip in the project, so the extension
//! reads the codec names the project holds and tells the user in the tab.

use std::fmt::Write as _;

use filmcraft_project::{ItemKind, Project};

/// What a clip holds that the build cannot decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    /// The clip's file name.
    pub clip: String,
    pub stream: Stream,
    /// The format in plain words, such as `ProRes`.
    pub format: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Video,
    Sound,
}

/// A codec name in lower case with everything but letters and digits removed.
fn normalized(codec: &str) -> String {
    codec
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase()
}

/// The unsupported video format a codec name from the project stands for.
fn video_format(codec: &str) -> Option<&'static str> {
    let name = normalized(codec);
    if name.contains("prores")
        || ["apch", "apcn", "apcs", "apco", "ap4h", "ap4x"].contains(&name.as_str())
    {
        Some("ProRes")
    } else if name.contains("dnxhd") && name.contains("dnxhr") {
        Some("DNxHD or DNxHR")
    } else if name.contains("dnxhr") || name == "avdh" {
        Some("DNxHR")
    } else if name.contains("dnxhd") || name == "avdn" {
        Some("DNxHD")
    } else if name.contains("dnx") {
        Some("DNxHD or DNxHR")
    } else {
        None
    }
}

/// The unsupported sound format a codec name from the project stands for.
fn sound_format(codec: &str) -> Option<&'static str> {
    let name = normalized(codec);
    matches!(name.as_str(), "eac3" | "ec3" | "enhancedac3").then_some("E-AC-3")
}

/// Every clip of the project with a stream the build cannot decode, in item order.
pub fn unsupported_in(project: &Project) -> Vec<Unsupported> {
    let mut found = Vec::new();
    for item in project.items.values() {
        let ItemKind::Media(clip) = &item.kind else {
            continue;
        };
        let name = clip.info.name.clone();
        if let Some(format) = clip
            .info
            .video
            .as_ref()
            .and_then(|v| video_format(&v.codec))
        {
            found.push(Unsupported {
                clip: name.clone(),
                stream: Stream::Video,
                format,
            });
        }
        // One notice per clip is enough when several sound streams share the format.
        if let Some(format) = clip
            .info
            .audio_streams
            .iter()
            .find_map(|a| sound_format(&a.codec))
        {
            found.push(Unsupported {
                clip: name,
                stream: Stream::Sound,
                format,
            });
        }
    }
    found
}

/// The sentence on the "did not open" screen for a video the extension cannot show.
pub fn cannot_open(found: &Unsupported) -> String {
    format!(
        "Its video is {}, which the FilmCraft extension does not support.",
        found.format
    )
}

/// The one-line notice for a clip that opened with a stream it cannot decode.
pub fn notice(found: &Unsupported) -> String {
    let mut line = String::new();
    match found.stream {
        Stream::Sound => {
            let _ = write!(
                line,
                "The sound in {} is {}, which the FilmCraft extension does not support. The clip plays and exports without sound.",
                found.clip, found.format
            );
        }
        Stream::Video => {
            let _ = write!(
                line,
                "The video in {} is {}, which the FilmCraft extension does not support. The clip stays in the project and cannot be played.",
                found.clip, found.format
            );
        }
    }
    line
}

/// The notice for a project whose ingest settings would encode ProRes and could not be switched off.
pub fn ingest_not_off() -> String {
    "Ingest in this project is set to make ProRes proxies or transcodes, which the FilmCraft extension does not support, and it could not be switched off. Imports may fail.".into()
}

/// The notice for a project whose ingest settings would have encoded ProRes on import.
pub fn ingest_off() -> String {
    "Ingest in this project was set to make ProRes proxies or transcodes, which the FilmCraft extension does not support. It is switched off.".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_names_map_to_plain_formats() {
        assert_eq!(video_format("Apple ProRes 422 HQ"), Some("ProRes"));
        assert_eq!(video_format("apcn"), Some("ProRes"));
        assert_eq!(video_format("DNxHR LB"), Some("DNxHR"));
        assert_eq!(video_format("DNxHD 1080p 36 (CID 1253)"), Some("DNxHD"));
        assert_eq!(video_format("DNxHD/DNxHR"), Some("DNxHD or DNxHR"));
        assert_eq!(video_format("H.264 (Baseline)"), None);
        assert_eq!(video_format("VP9"), None);
        assert_eq!(sound_format("eac3"), Some("E-AC-3"));
        assert_eq!(sound_format("E-AC-3"), Some("E-AC-3"));
        assert_eq!(sound_format("ec-3"), Some("E-AC-3"));
        assert_eq!(sound_format("ac3"), None);
        assert_eq!(sound_format("AC-3"), None);
    }
}
