//! Which packages give each codec on each Linux distribution family, and the command that installs
//! them. The editor's sentences read this table. Nothing here calls the system, so it is tested on
//! every OS.
//!
//! The table below was filled from clean containers of each distribution: the candidate package
//! was installed and `gst-inspect-1.0` said which elements it brought. Arch was checked as an amd64 image under qemu with `gst-inspect-1.0` only.
//!
//! | Family | H.264 decode | HEVC decode | AAC decode and encode | H.264 encode | GStreamer itself |
//! |---|---|---|---|---|---|
//! | apt (Ubuntu 22.04 and 24.04, Debian 12) | `gstreamer1.0-libav` (`avdec_h264`) | `gstreamer1.0-libav` (`avdec_h265`) | `gstreamer1.0-libav` (`avdec_aac`, `avenc_aac`) | `gstreamer1.0-plugins-ugly` (`x264enc`) | `gstreamer1.0-plugins-base` |
//! | dnf (Fedora 41) | `gstreamer1-plugin-openh264` (`openh264dec`) | none in the distribution's packages | `gstreamer1-plugin-libav` (`avdec_aac`, `avenc_aac`; `gstreamer1-plugins-bad-free` has `fdkaacdec` and `fdkaacenc`) | `gstreamer1-plugin-openh264` (`openh264enc`) | `gstreamer1-plugins-base` |
//! | zypper (openSUSE Tumbleweed) | `gstreamer-plugins-bad` (`openh264dec`) | none in the distribution's packages | `gstreamer-plugins-libav` (`avdec_aac`, `avenc_aac`) | `gstreamer-plugins-bad` (`openh264enc`) | `gstreamer-plugins-base` |
//! | pacman (Arch) | `gst-libav` | `gst-libav` | `gst-libav` | `gst-plugins-ugly` (`x264enc`) | `gst-plugins-base` |
//!
//! Fedora's and openSUSE's `libav` plugin has no H.264 or HEVC element, so those are not listed for it.

use crate::distro::Family;

/// What the user is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    H264Decoder,
    HevcDecoder,
    AacDecoder,
    /// H.264 export: the H.264 encoder, the AAC encoder, or both.
    H264Export {
        video: bool,
        audio: bool,
    },
}

/// What the table says about a need on a family.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remedy {
    /// This command installs it.
    Install(String),
    /// The distribution's own packages have none.
    NotInDistribution,
    /// A system the table does not know.
    Unknown,
}

/// One family's packages.
struct Packages {
    /// The command up to the package names.
    command: &'static str,
    /// GStreamer and the plugin set every other package builds on.
    base: &'static [&'static str],
    h264_decoder: &'static [&'static str],
    hevc_decoder: &'static [&'static str],
    aac_decoder: &'static [&'static str],
    h264_encoder: &'static [&'static str],
    aac_encoder: &'static [&'static str],
}

fn packages(family: Family) -> Option<Packages> {
    Some(match family {
        Family::Apt => Packages {
            command: "sudo apt install",
            base: &["gstreamer1.0-plugins-base"],
            h264_decoder: &["gstreamer1.0-libav"],
            hevc_decoder: &["gstreamer1.0-libav"],
            aac_decoder: &["gstreamer1.0-libav"],
            h264_encoder: &["gstreamer1.0-plugins-ugly"],
            aac_encoder: &["gstreamer1.0-libav"],
        },
        Family::Dnf => Packages {
            command: "sudo dnf install",
            base: &["gstreamer1-plugins-base"],
            h264_decoder: &["gstreamer1-plugin-openh264"],
            hevc_decoder: &[],
            aac_decoder: &["gstreamer1-plugin-libav"],
            h264_encoder: &["gstreamer1-plugin-openh264"],
            aac_encoder: &["gstreamer1-plugin-libav"],
        },
        Family::Zypper => Packages {
            command: "sudo zypper install",
            base: &["gstreamer-plugins-base"],
            h264_decoder: &["gstreamer-plugins-bad"],
            hevc_decoder: &[],
            aac_decoder: &["gstreamer-plugins-libav"],
            h264_encoder: &["gstreamer-plugins-bad"],
            aac_encoder: &["gstreamer-plugins-libav"],
        },
        Family::Pacman => Packages {
            command: "sudo pacman -S",
            base: &["gst-plugins-base"],
            h264_decoder: &["gst-libav"],
            hevc_decoder: &["gst-libav"],
            aac_decoder: &["gst-libav"],
            h264_encoder: &["gst-plugins-ugly"],
            aac_encoder: &["gst-libav"],
        },
        Family::Other => return None,
    })
}

/// The command for `need` on `family`. With `gstreamer` false, GStreamer's own packages come first.
pub fn remedy(family: Family, need: Need, gstreamer: bool) -> Remedy {
    let Some(table) = packages(family) else {
        return Remedy::Unknown;
    };
    let mut wanted: Vec<&'static str> = Vec::new();
    let mut add = |names: &'static [&'static str]| {
        for name in names {
            if !wanted.contains(name) {
                wanted.push(name);
            }
        }
    };
    let missing_from_distribution = match need {
        Need::H264Decoder => table.h264_decoder.is_empty(),
        Need::HevcDecoder => table.hevc_decoder.is_empty(),
        Need::AacDecoder => table.aac_decoder.is_empty(),
        Need::H264Export { video, audio } => {
            (video && table.h264_encoder.is_empty()) || (audio && table.aac_encoder.is_empty())
        }
    };
    if missing_from_distribution {
        return Remedy::NotInDistribution;
    }
    if !gstreamer {
        add(table.base);
    }
    match need {
        Need::H264Decoder => add(table.h264_decoder),
        Need::HevcDecoder => add(table.hevc_decoder),
        Need::AacDecoder => add(table.aac_decoder),
        Need::H264Export { video, audio } => {
            if video {
                add(table.h264_encoder);
            }
            if audio {
                add(table.aac_encoder);
            }
        }
    }
    Remedy::Install(format!("{} {}", table.command, wanted.join(" ")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn install(family: Family, need: Need, gstreamer: bool) -> String {
        match remedy(family, need, gstreamer) {
            Remedy::Install(command) => command,
            other => panic!("{family:?} {need:?}: {other:?}"),
        }
    }

    #[test]
    fn apt_installs_libav_for_every_decoder_and_ugly_for_the_h264_encoder() {
        for need in [Need::H264Decoder, Need::HevcDecoder, Need::AacDecoder] {
            assert_eq!(
                install(Family::Apt, need, true),
                "sudo apt install gstreamer1.0-libav"
            );
            assert_eq!(
                install(Family::Apt, need, false),
                "sudo apt install gstreamer1.0-plugins-base gstreamer1.0-libav"
            );
        }
        let export = |video, audio, gstreamer| {
            install(Family::Apt, Need::H264Export { video, audio }, gstreamer)
        };
        assert_eq!(
            export(true, false, true),
            "sudo apt install gstreamer1.0-plugins-ugly"
        );
        assert_eq!(
            export(false, true, true),
            "sudo apt install gstreamer1.0-libav"
        );
        assert_eq!(
            export(true, true, true),
            "sudo apt install gstreamer1.0-plugins-ugly gstreamer1.0-libav"
        );
        assert_eq!(
            export(true, true, false),
            "sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-ugly gstreamer1.0-libav"
        );
    }

    #[test]
    fn fedora_has_openh264_and_libav_but_no_hevc_decoder() {
        assert_eq!(
            install(Family::Dnf, Need::H264Decoder, true),
            "sudo dnf install gstreamer1-plugin-openh264"
        );
        assert_eq!(
            install(Family::Dnf, Need::AacDecoder, false),
            "sudo dnf install gstreamer1-plugins-base gstreamer1-plugin-libav"
        );
        assert_eq!(
            remedy(Family::Dnf, Need::HevcDecoder, true),
            Remedy::NotInDistribution
        );
        assert_eq!(
            install(
                Family::Dnf,
                Need::H264Export {
                    video: true,
                    audio: true
                },
                true
            ),
            "sudo dnf install gstreamer1-plugin-openh264 gstreamer1-plugin-libav"
        );
    }

    #[test]
    fn arch_and_suse_have_their_own_names() {
        assert_eq!(
            install(Family::Pacman, Need::H264Decoder, false),
            "sudo pacman -S gst-plugins-base gst-libav"
        );
        assert_eq!(
            install(Family::Zypper, Need::AacDecoder, true),
            "sudo zypper install gstreamer-plugins-libav"
        );
        assert_eq!(
            install(Family::Zypper, Need::H264Decoder, false),
            "sudo zypper install gstreamer-plugins-base gstreamer-plugins-bad"
        );
        assert_eq!(
            remedy(Family::Zypper, Need::HevcDecoder, true),
            Remedy::NotInDistribution
        );
    }

    #[test]
    fn an_unknown_system_gets_no_command() {
        assert_eq!(
            remedy(Family::Other, Need::H264Decoder, true),
            Remedy::Unknown
        );
    }
}
