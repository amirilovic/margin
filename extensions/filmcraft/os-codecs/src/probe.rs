//! What this machine's system codecs can do, as the editor needs to know it to tell the user what
//! is missing. On Windows the answer comes from Media Foundation (`mf::probe`); elsewhere nothing
//! is missing, because macOS has its codecs and Linux is not covered yet.

/// Which system codecs exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemCodecs {
    /// Media Foundation loaded and started. Without it nothing below can exist.
    pub media_foundation: bool,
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
        media_foundation: true,
        h264_decoder: true,
        hevc_decoder: true,
        aac_decoder: true,
        h264_encoder: true,
        aac_encoder: true,
    };

    /// Nothing present, not even Media Foundation.
    pub const NONE: Self = Self {
        media_foundation: false,
        h264_decoder: false,
        hevc_decoder: false,
        aac_decoder: false,
        h264_encoder: false,
        aac_encoder: false,
    };

    /// A one-line state for logs.
    pub fn describe(&self) -> String {
        if !self.media_foundation {
            return "not installed".into();
        }
        let yes = |b: bool| if b { "yes" } else { "no" };
        format!(
            "present (H.264 decoder {}, HEVC decoder {}, AAC decoder {}, H.264 encoder {}, AAC encoder {})",
            yes(self.h264_decoder),
            yes(self.hevc_decoder),
            yes(self.aac_decoder),
            yes(self.h264_encoder),
            yes(self.aac_encoder)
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
    #[cfg(not(windows))]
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
