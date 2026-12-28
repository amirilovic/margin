//! The formats this extension does not decode, and the sentences that say so.
//!
//! The build has no ProRes, DNxHD or DNxHR decoder and no E-AC-3 decoder (`vendor/PATCHES.md`).
//! FilmCraft still reads the file's header and keeps the clip in the project, so the extension
//! reads the codec names the project holds and tells the user in the tab.
//!
//! H.264, HEVC and AAC go through the system's codecs. On Windows a machine can lack them: no
//! Media Foundation at all (Windows N, Windows Server), no HEVC Video Extensions, no AAC decoder.
//! [`unsupported_in`] takes what the machine has ([`SystemCodecs`]) and names what is missing, with
//! what to install. Anywhere else every codec is present and nothing is added.

use std::fmt::Write as _;

use filmcraft_os_codecs::SystemCodecs;
use filmcraft_project::{ItemKind, Project};

/// What a clip holds that the build cannot decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported {
    /// The clip's file name.
    pub clip: String,
    pub stream: Stream,
    /// The format in plain words, such as `ProRes`.
    pub format: &'static str,
    pub why: Why,
}

/// Why a clip cannot be played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The build has no decoder for it, whatever the machine.
    Removed,
    /// The system decoder is not there because Media Foundation is not.
    NoMediaFoundation,
    /// Media Foundation is there and has no decoder for the format.
    NoDecoder,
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

/// The system codec a video codec name from the project stands for: `H.264` or `HEVC`.
fn system_video(codec: &str) -> Option<&'static str> {
    let name = normalized(codec);
    if name.contains("h264") || name.contains("avc") {
        Some("H.264")
    } else if name.contains("hevc")
        || name.contains("h265")
        || name.starts_with("hvc")
        || name.starts_with("hev")
    {
        Some("HEVC")
    } else {
        None
    }
}

/// The system codec a sound codec name from the project stands for: `AAC`.
fn system_sound(codec: &str) -> Option<&'static str> {
    let name = normalized(codec);
    (name.contains("aac") || name == "mp4a").then_some("AAC")
}

/// Why the machine cannot decode `format` (`H.264`, `HEVC` or `AAC`), if it cannot.
pub fn missing(format: &str, codecs: &SystemCodecs) -> Option<Why> {
    if !codecs.media_foundation {
        return Some(Why::NoMediaFoundation);
    }
    let there = match format {
        "H.264" => codecs.h264_decoder,
        "HEVC" => codecs.hevc_decoder,
        "AAC" => codecs.aac_decoder,
        _ => true,
    };
    (!there).then_some(Why::NoDecoder)
}

/// Every clip of the project with a stream the build or the machine cannot decode, in item order.
pub fn unsupported_in(project: &Project, codecs: &SystemCodecs) -> Vec<Unsupported> {
    let mut found = Vec::new();
    for item in project.items.values() {
        let ItemKind::Media(clip) = &item.kind else {
            continue;
        };
        let name = clip.info.name.clone();
        let video = clip.info.video.as_ref();
        if let Some(format) = video.and_then(|v| video_format(&v.codec)) {
            found.push(Unsupported {
                clip: name.clone(),
                stream: Stream::Video,
                format,
                why: Why::Removed,
            });
        } else if let Some((format, why)) = video
            .and_then(|v| system_video(&v.codec))
            .and_then(|format| Some((format, missing(format, codecs)?)))
        {
            found.push(Unsupported {
                clip: name.clone(),
                stream: Stream::Video,
                format,
                why,
            });
        }
        // One notice per clip is enough when several sound streams share the format.
        let sound = &clip.info.audio_streams;
        if let Some(format) = sound.iter().find_map(|a| sound_format(&a.codec)) {
            found.push(Unsupported {
                clip: name,
                stream: Stream::Sound,
                format,
                why: Why::Removed,
            });
        } else if let Some((format, why)) = sound
            .iter()
            .find_map(|a| system_sound(&a.codec))
            .and_then(|format| Some((format, missing(format, codecs)?)))
        {
            found.push(Unsupported {
                clip: name,
                stream: Stream::Sound,
                format,
                why,
            });
        }
    }
    found
}

/// The sentence on the "did not open" screen for a video the extension cannot show.
pub fn cannot_open(found: &Unsupported) -> String {
    match (found.why, found.format) {
        (Why::Removed, format) => {
            format!("Its video is {format}, which the FilmCraft extension does not support.")
        }
        (Why::NoMediaFoundation, format) => format!(
            "Its video is {format}, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings, then open the file again."
        ),
        (Why::NoDecoder, "HEVC") => "Its video is HEVC. To play it, install HEVC Video Extensions from the Microsoft Store, then open the file again.".into(),
        (Why::NoDecoder, format) => {
            format!("Its video is {format}, and Windows on this computer has no {format} decoder.")
        }
    }
}

/// The one-line notice for a clip that opened with a stream it cannot decode.
pub fn notice(found: &Unsupported) -> String {
    let mut line = String::new();
    match (found.stream, found.why) {
        (Stream::Sound, Why::NoMediaFoundation) => {
            let _ = write!(
                line,
                "The sound in {} is {}, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings. The clip plays without sound.",
                found.clip, found.format
            );
        }
        (Stream::Sound, Why::NoDecoder) => {
            let _ = write!(
                line,
                "The sound in {} is {}, and this copy of Windows has no {} decoder. Install the Media Feature Pack in Settings. The clip plays without sound.",
                found.clip, found.format, found.format
            );
        }
        (Stream::Video, Why::NoMediaFoundation) => {
            let _ = write!(
                line,
                "The video in {} is {}, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings. The clip stays in the project and cannot be played.",
                found.clip, found.format
            );
        }
        (Stream::Video, Why::NoDecoder) if found.format == "HEVC" => {
            let _ = write!(
                line,
                "The video in {} is HEVC. To play it, install HEVC Video Extensions from the Microsoft Store. The clip stays in the project and cannot be played.",
                found.clip
            );
        }
        (Stream::Video, Why::NoDecoder) => {
            let _ = write!(
                line,
                "The video in {} is {}, and Windows on this computer has no {} decoder. The clip stays in the project and cannot be played.",
                found.clip, found.format, found.format
            );
        }
        (Stream::Sound, Why::Removed) => {
            let _ = write!(
                line,
                "The sound in {} is {}, which the FilmCraft extension does not support. The clip plays and exports without sound.",
                found.clip, found.format
            );
        }
        (Stream::Video, Why::Removed) => {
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
