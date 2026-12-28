//! What this machine's system codecs can do, as the editor needs to know it to tell the user what
//! is missing. On Windows the answer comes from Media Foundation (`mf::probe`), on Linux from
//! GStreamer (`gst::probe`); on macOS nothing is missing.

use crate::distro::Family;

/// The framework that supplies the system's codecs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framework {
    MediaFoundation,
    GStreamer,
}

/// Which system codecs exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemCodecs {
    /// Which framework the flags below are about.
    pub framework: Framework,
    /// The framework loaded and started. Without it nothing below can exist.
    pub loaded: bool,
    /// Linux: the distribution, for the package to install. `Other` elsewhere.
    pub family: Family,
    /// Linux: a hardware decoder (VA-API or NVDEC) takes typical H.264 and HEVC streams, so a
    /// missing GStreamer decoder does not stop those from playing.
    pub hw_h264: bool,
    pub hw_hevc: bool,
    pub h264_decoder: bool,
    pub hevc_decoder: bool,
    pub aac_decoder: bool,
    /// A synchronous H.264 encoder, which is what the export uses.
    pub h264_encoder: bool,
    pub aac_encoder: bool,
}

impl SystemCodecs {
    /// Every codec present.
    pub const ALL: Self = Self {
        framework: Framework::MediaFoundation,
        loaded: true,
        family: Family::Other,
        hw_h264: false,
        hw_hevc: false,
        h264_decoder: true,
        hevc_decoder: true,
        aac_decoder: true,
        h264_encoder: true,
        aac_encoder: true,
    };

    /// Nothing present, not even Media Foundation.
    pub const NONE: Self = Self {
        framework: Framework::MediaFoundation,
        loaded: false,
        family: Family::Other,
        hw_h264: false,
        hw_hevc: false,
        h264_decoder: false,
        hevc_decoder: false,
        aac_decoder: false,
        h264_encoder: false,
        aac_encoder: false,
    };

    /// Every codec present in GStreamer on a `family` system.
    pub const fn gstreamer_all(family: Family) -> Self {
        Self {
            framework: Framework::GStreamer,
            family,
            ..Self::ALL
        }
    }

    /// No GStreamer on a `family` system.
    pub const fn gstreamer_none(family: Family) -> Self {
        Self {
            framework: Framework::GStreamer,
            family,
            ..Self::NONE
        }
    }

    /// A one-line state for logs.
    pub fn describe(&self) -> String {
        if !self.loaded {
            return "not installed".into();
        }
        let yes = |b: bool| if b { "yes" } else { "no" };
        format!(
            "present (H.264 decoder {}, HEVC decoder {}, AAC decoder {}, H.264 encoder {}, AAC encoder {}{})",
            yes(self.h264_decoder),
            yes(self.hevc_decoder),
            yes(self.aac_decoder),
            yes(self.h264_encoder),
            yes(self.aac_encoder),
            if self.hw_h264 || self.hw_hevc {
                format!(
                    ", hardware decoding of {}",
                    match (self.hw_h264, self.hw_hevc) {
                        (true, true) => "H.264 and HEVC",
                        (true, false) => "H.264",
                        _ => "HEVC",
                    }
                )
            } else {
                String::new()
            }
        )
    }
}

/// The system codecs of this machine, asked once.
pub fn system_codecs() -> SystemCodecs {
    #[cfg(windows)]
    {
        static CODECS: std::sync::OnceLock<SystemCodecs> = std::sync::OnceLock::new();
        *CODECS.get_or_init(crate::mf::probe)
    }
    #[cfg(target_os = "linux")]
    {
        static CODECS: std::sync::OnceLock<SystemCodecs> = std::sync::OnceLock::new();
        *CODECS.get_or_init(crate::gst::probe)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        SystemCodecs::ALL
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_state_line_says_what_is_missing() {
        assert_eq!(SystemCodecs::NONE.describe(), "not installed");
        let some = SystemCodecs {
            hevc_decoder: false,
            ..SystemCodecs::ALL
        };
        assert!(
            some.describe().contains("HEVC decoder no"),
            "{}",
            some.describe()
        );
        assert!(some.describe().contains("H.264 decoder yes"));
    }
}
