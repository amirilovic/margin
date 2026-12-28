//! The formats this extension does not decode, and the sentences that say so.
//!
//! The build has no ProRes, DNxHD or DNxHR decoder and no E-AC-3 decoder (`vendor/PATCHES.md`).
//! FilmCraft still reads the file's header and keeps the clip in the project, so the extension
//! reads the codec names the project holds and tells the user in the tab.
//!
//! H.264, HEVC and AAC go through the system's codecs. On Windows a machine can lack them: no
//! Media Foundation at all (Windows N, Windows Server), no HEVC Video Extensions, no AAC decoder.
//! On Linux they come from GStreamer (or, for video, a hardware decoder): GStreamer can be missing,
//! or have no decoder, and the sentence names the package to install for the running distribution.
//! [`unsupported_in`] takes what the machine has ([`SystemCodecs`]) and names what is missing, with
//! what to install. On macOS every codec is present and nothing is added.

use std::fmt::Write as _;

use filmcraft_os_codecs::{Family, Framework, Need, Remedy, SystemCodecs, remedy};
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
    /// Linux: GStreamer is not installed.
    NoGstreamer(Family),
    /// Linux: GStreamer has no decoder for the format.
    NoGstDecoder(Family),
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
    if codecs.framework == Framework::GStreamer {
        // a hardware decoder takes the stream whatever GStreamer has
        let hardware = match format {
            "H.264" => codecs.hw_h264,
            "HEVC" => codecs.hw_hevc,
            _ => false,
        };
        if hardware {
            return None;
        }
        if !codecs.loaded {
            return Some(Why::NoGstreamer(codecs.family));
        }
        let there = match format {
            "H.264" => codecs.h264_decoder,
            "HEVC" => codecs.hevc_decoder,
            "AAC" => codecs.aac_decoder,
            _ => true,
        };
        return (!there).then_some(Why::NoGstDecoder(codecs.family));
    }
    if !codecs.loaded {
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
        (Why::NoGstreamer(family), format) => {
            gst_sentence(format, found.why, family, &Ending::OpenAgain, "Its video is")
        }
        (Why::NoGstDecoder(family), format) => {
            gst_sentence(format, found.why, family, &Ending::OpenAgain, "Its video is")
        }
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
        (Stream::Sound, Why::NoGstreamer(family) | Why::NoGstDecoder(family)) => {
            line = gst_sentence(
                found.format,
                found.why,
                family,
                &Ending::Tail("The clip plays without sound."),
                &format!("The sound in {} is", found.clip),
            );
        }
        (Stream::Video, Why::NoGstreamer(family) | Why::NoGstDecoder(family)) => {
            line = gst_sentence(
                found.format,
                found.why,
                family,
                &Ending::Tail("The clip stays in the project and cannot be played."),
                &format!("The video in {} is", found.clip),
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

/// How a Linux sentence ends: asking to open the file again, or a closing sentence of its own.
enum Ending<'a> {
    OpenAgain,
    Tail(&'a str),
}

/// The sentence for a codec GStreamer cannot supply. `lead` is `Its video is` or `The sound in
/// <name> is`. The command comes from the package table for the running distribution.
fn gst_sentence(format: &str, why: Why, family: Family, ending: &Ending, lead: &str) -> String {
    let need = match format {
        "H.264" => Need::H264Decoder,
        "HEVC" => Need::HevcDecoder,
        _ => Need::AacDecoder,
    };
    let installed = matches!(why, Why::NoGstDecoder(_));
    let no_decoder = format!("{lead} {format}, and this system has no {format} decoder.");
    let close = |text: String, reopen_clause: bool| match ending {
        // "<text>, then open the file again." replaces the closing full stop
        Ending::OpenAgain if reopen_clause => format!("{text}, then open the file again."),
        Ending::OpenAgain => format!("{text}."),
        Ending::Tail(tail) => format!("{text}. {tail}"),
    };
    match remedy(family, need, installed) {
        Remedy::Install(command) if installed => {
            close(format!("{no_decoder} Install one with: {command}"), true)
        }
        Remedy::Install(command) => close(
            format!(
                "{lead} {format}, and FilmCraft plays it through GStreamer, which is not installed. Install it with: {command}"
            ),
            true,
        ),
        Remedy::NotInDistribution => match ending {
            Ending::OpenAgain => {
                format!("{no_decoder} The packages of this distribution do not include one.")
            }
            Ending::Tail(tail) => {
                format!("{no_decoder} The packages of this distribution do not include one. {tail}")
            }
        },
        Remedy::Unknown => close(
            format!(
                "{no_decoder} Install GStreamer 1.x with an {format} decoder from your distribution"
            ),
            true,
        ),
    }
}

/// The notice for an H.264 export this machine cannot make, `None` when it can or where the
/// extension has no such limit. Linux only: Windows has its own sentences and the export screen
/// does not list H.264 there either.
pub fn export_notice(codecs: &SystemCodecs) -> Option<String> {
    if codecs.framework != Framework::GStreamer || (codecs.h264_encoder && codecs.aac_encoder) {
        return None;
    }
    let video = !codecs.loaded || !codecs.h264_encoder;
    let audio = !codecs.loaded || !codecs.aac_encoder;
    let which = match (video, audio) {
        (true, true) => "H.264 or AAC encoder",
        (true, false) => "H.264 encoder",
        _ => "AAC encoder",
    };
    let head = format!(
        "H.264 export needs an H.264 encoder and an AAC encoder, and this system has no {which}."
    );
    Some(
        match remedy(
            codecs.family,
            Need::H264Export { video, audio },
            codecs.loaded,
        ) {
            Remedy::Install(command) => format!("{head} Install them with: {command}."),
            Remedy::NotInDistribution => {
                format!("{head} The packages of this distribution do not include one.")
            }
            Remedy::Unknown => format!(
                "{head} Install GStreamer 1.x with an H.264 encoder and an AAC encoder from your distribution."
            ),
        },
    )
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

    fn found(stream: Stream, format: &'static str, why: Why) -> Unsupported {
        Unsupported {
            clip: "a.mp4".into(),
            stream,
            format,
            why,
        }
    }

    #[test]
    fn linux_decides_from_gstreamer_and_hardware_decoders() {
        let none = SystemCodecs::gstreamer_none(Family::Apt);
        assert_eq!(missing("H.264", &none), Some(Why::NoGstreamer(Family::Apt)));
        assert_eq!(missing("AAC", &none), Some(Why::NoGstreamer(Family::Apt)));
        let all = SystemCodecs::gstreamer_all(Family::Dnf);
        for format in ["H.264", "HEVC", "AAC"] {
            assert_eq!(missing(format, &all), None);
        }
        let no_hevc = SystemCodecs {
            hevc_decoder: false,
            ..all
        };
        assert_eq!(
            missing("HEVC", &no_hevc),
            Some(Why::NoGstDecoder(Family::Dnf))
        );
        assert_eq!(missing("H.264", &no_hevc), None);
        // a hardware decoder takes the stream, with or without GStreamer
        let hardware = SystemCodecs {
            hw_h264: true,
            ..none
        };
        assert_eq!(missing("H.264", &hardware), None);
        assert_eq!(
            missing("HEVC", &hardware),
            Some(Why::NoGstreamer(Family::Apt))
        );
        assert_eq!(
            missing("AAC", &hardware),
            Some(Why::NoGstreamer(Family::Apt))
        );
        let hw_hevc = SystemCodecs {
            hw_hevc: true,
            hevc_decoder: false,
            ..all
        };
        assert_eq!(missing("HEVC", &hw_hevc), None);
    }

    #[test]
    fn the_video_sentences_on_linux() {
        let open = |why, format| cannot_open(&found(Stream::Video, format, why));
        assert_eq!(
            open(Why::NoGstreamer(Family::Apt), "H.264"),
            "Its video is H.264, and FilmCraft plays it through GStreamer, which is not installed. Install it with: sudo apt install gstreamer1.0-plugins-base gstreamer1.0-libav, then open the file again."
        );
        assert_eq!(
            open(Why::NoGstDecoder(Family::Apt), "HEVC"),
            "Its video is HEVC, and this system has no HEVC decoder. Install one with: sudo apt install gstreamer1.0-libav, then open the file again."
        );
        assert_eq!(
            open(Why::NoGstDecoder(Family::Pacman), "H.264"),
            "Its video is H.264, and this system has no H.264 decoder. Install one with: sudo pacman -S gst-libav, then open the file again."
        );
        assert_eq!(
            open(Why::NoGstDecoder(Family::Dnf), "HEVC"),
            "Its video is HEVC, and this system has no HEVC decoder. The packages of this distribution do not include one."
        );
        assert_eq!(
            open(Why::NoGstreamer(Family::Dnf), "HEVC"),
            "Its video is HEVC, and this system has no HEVC decoder. The packages of this distribution do not include one."
        );
        assert_eq!(
            open(Why::NoGstDecoder(Family::Other), "H.264"),
            "Its video is H.264, and this system has no H.264 decoder. Install GStreamer 1.x with an H.264 decoder from your distribution, then open the file again."
        );
    }

    #[test]
    fn the_sound_and_project_clip_sentences_on_linux() {
        let line = |stream, format, why| notice(&found(stream, format, why));
        assert_eq!(
            line(Stream::Sound, "AAC", Why::NoGstreamer(Family::Apt)),
            "The sound in a.mp4 is AAC, and FilmCraft plays it through GStreamer, which is not installed. Install it with: sudo apt install gstreamer1.0-plugins-base gstreamer1.0-libav. The clip plays without sound."
        );
        assert_eq!(
            line(Stream::Sound, "AAC", Why::NoGstDecoder(Family::Dnf)),
            "The sound in a.mp4 is AAC, and this system has no AAC decoder. Install one with: sudo dnf install gstreamer1-plugin-libav. The clip plays without sound."
        );
        assert_eq!(
            line(Stream::Sound, "AAC", Why::NoGstDecoder(Family::Other)),
            "The sound in a.mp4 is AAC, and this system has no AAC decoder. Install GStreamer 1.x with an AAC decoder from your distribution. The clip plays without sound."
        );
        assert_eq!(
            line(Stream::Video, "H.264", Why::NoGstDecoder(Family::Zypper)),
            "The video in a.mp4 is H.264, and this system has no H.264 decoder. Install one with: sudo zypper install gstreamer-plugins-bad. The clip stays in the project and cannot be played."
        );
        assert_eq!(
            line(Stream::Video, "HEVC", Why::NoGstDecoder(Family::Dnf)),
            "The video in a.mp4 is HEVC, and this system has no HEVC decoder. The packages of this distribution do not include one. The clip stays in the project and cannot be played."
        );
    }

    #[test]
    fn the_export_notice_names_what_is_missing() {
        let all = SystemCodecs::gstreamer_all(Family::Apt);
        assert_eq!(export_notice(&all), None);
        assert_eq!(
            export_notice(&SystemCodecs::ALL),
            None,
            "Windows has its own"
        );
        let no_video = SystemCodecs {
            h264_encoder: false,
            ..all
        };
        assert_eq!(
            export_notice(&no_video).as_deref(),
            Some(
                "H.264 export needs an H.264 encoder and an AAC encoder, and this system has no H.264 encoder. Install them with: sudo apt install gstreamer1.0-plugins-ugly."
            )
        );
        let no_audio = SystemCodecs {
            aac_encoder: false,
            ..SystemCodecs::gstreamer_all(Family::Dnf)
        };
        assert_eq!(
            export_notice(&no_audio).as_deref(),
            Some(
                "H.264 export needs an H.264 encoder and an AAC encoder, and this system has no AAC encoder. Install them with: sudo dnf install gstreamer1-plugin-libav."
            )
        );
        assert_eq!(
            export_notice(&SystemCodecs::gstreamer_none(Family::Apt)).as_deref(),
            Some(
                "H.264 export needs an H.264 encoder and an AAC encoder, and this system has no H.264 or AAC encoder. Install them with: sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-ugly gstreamer1.0-libav."
            )
        );
        let other = export_notice(&SystemCodecs {
            h264_encoder: false,
            ..SystemCodecs::gstreamer_all(Family::Other)
        });
        assert!(
            other
                .as_deref()
                .is_some_and(|text| text.ends_with("from your distribution.")),
            "{other:?}"
        );
    }
}
