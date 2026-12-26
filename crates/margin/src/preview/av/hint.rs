//! What the media card says when GStreamer, or a plugin for the file, is missing: the package
//! command for the running system, read from `/etc/os-release`. No decoding and no GStreamer
//! call is here, so the decision runs and tests on every system.

/// What is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// `libgstreamer-1.0.so.0` or a library of its base plugins does not load.
    Library,
    /// GStreamer runs but has no demuxer or decoder for the file.
    Plugin,
}

/// The package manager of the running system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Apt,
    Dnf,
    Zypper,
    Pacman,
    Other,
}

/// The value of `key` in `os-release` text, without quotes.
fn value<'a>(os_release: &'a str, key: &str) -> Option<&'a str> {
    os_release.lines().find_map(|line| {
        let (name, rest) = line.trim().split_once('=')?;
        (name == key).then(|| rest.trim().trim_matches(['"', '\'']))
    })
}

/// The package manager for `os_release` (the text of `/etc/os-release`): `ID` first, then each
/// word of `ID_LIKE`.
pub fn family(os_release: &str) -> Family {
    let id = value(os_release, "ID").unwrap_or("");
    let like = value(os_release, "ID_LIKE").unwrap_or("");
    for word in std::iter::once(id).chain(like.split_whitespace()) {
        match word.to_ascii_lowercase().as_str() {
            "ubuntu" | "debian" => return Family::Apt,
            "fedora" | "rhel" | "centos" => return Family::Dnf,
            "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "suse" | "sles" => {
                return Family::Zypper;
            }
            "arch" => return Family::Pacman,
            _ => {}
        }
    }
    Family::Other
}

/// The command that installs GStreamer and the plugin sets the preview needs, or `None` when the
/// system is not one Margin knows. The packages are the sets in the table in `linux.rs`.
pub fn install_command(family: Family) -> Option<&'static str> {
    match family {
        Family::Apt => Some(
            "sudo apt install gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav",
        ),
        Family::Dnf => Some(
            "sudo dnf install gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugin-libav gstreamer1-plugin-openh264",
        ),
        Family::Zypper => Some(
            "sudo zypper install gstreamer-plugins-base gstreamer-plugins-good gstreamer-plugins-libav",
        ),
        Family::Pacman => {
            Some("sudo pacman -S gstreamer gst-plugins-base gst-plugins-good gst-libav")
        }
        Family::Other => None,
    }
}

/// The card's line for `missing` on the system `os_release` describes.
pub fn install_hint(missing: Missing, os_release: &str) -> String {
    let what = match missing {
        Missing::Library => {
            "Margin plays audio and video through GStreamer, which is not installed."
        }
        Missing::Plugin => "GStreamer has no plugin that plays this file.",
    };
    match install_command(family(os_release)) {
        Some(command) => format!("{what} Install it with: {command}"),
        None => format!(
            "{what} Install GStreamer 1.x with its base, good and libav plugin sets from your distribution."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU: &str = "NAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian\n";
    const DEBIAN: &str = "PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"\nID=debian\n";
    const MINT: &str = "NAME=\"Linux Mint\"\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
    const FEDORA: &str = "NAME=\"Fedora Linux\"\nID=fedora\nVERSION_ID=41\n";
    const NOBARA: &str = "ID=nobara\nID_LIKE=\"rhel centos fedora\"\n";
    const SUSE: &str =
        "NAME=\"openSUSE Tumbleweed\"\nID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n";
    const ARCH: &str = "NAME=\"Arch Linux\"\nID=arch\n";
    const MANJARO: &str = "NAME=\"Manjaro Linux\"\nID=manjaro\nID_LIKE=arch\n";
    const ALPINE: &str = "NAME=\"Alpine Linux\"\nID=alpine\n";

    #[test]
    fn each_system_gets_its_package_manager() {
        assert_eq!(family(UBUNTU), Family::Apt);
        assert_eq!(family(DEBIAN), Family::Apt);
        assert_eq!(family(MINT), Family::Apt);
        assert_eq!(family(FEDORA), Family::Dnf);
        assert_eq!(family(NOBARA), Family::Dnf);
        assert_eq!(family(SUSE), Family::Zypper);
        assert_eq!(family(ARCH), Family::Pacman);
        assert_eq!(family(MANJARO), Family::Pacman);
        assert_eq!(family(ALPINE), Family::Other);
        assert_eq!(family(""), Family::Other);
    }

    #[test]
    fn ubuntu_and_debian_get_apt() {
        for text in [UBUNTU, DEBIAN, MINT] {
            let hint = install_hint(Missing::Plugin, text);
            assert!(
                hint.contains("sudo apt install gstreamer1.0-plugins-base"),
                "{hint}"
            );
            assert!(hint.contains("gstreamer1.0-libav"), "{hint}");
        }
    }

    #[test]
    fn fedora_gets_dnf() {
        let hint = install_hint(Missing::Library, FEDORA);
        assert!(
            hint.starts_with("Margin plays audio and video through GStreamer"),
            "{hint}"
        );
        assert!(
            hint.contains("sudo dnf install gstreamer1-plugins-base"),
            "{hint}"
        );
        assert!(hint.contains("gstreamer1-plugin-libav"), "{hint}");
        assert!(hint.contains("gstreamer1-plugin-openh264"), "{hint}");
    }

    #[test]
    fn opensuse_gets_zypper() {
        let hint = install_hint(Missing::Plugin, SUSE);
        assert!(
            hint.contains("sudo zypper install gstreamer-plugins-base"),
            "{hint}"
        );
    }

    #[test]
    fn arch_gets_pacman() {
        for text in [ARCH, MANJARO] {
            let hint = install_hint(Missing::Plugin, text);
            assert!(
                hint.contains("sudo pacman -S gstreamer gst-plugins-base"),
                "{hint}"
            );
            assert!(hint.contains("gst-libav"), "{hint}");
        }
    }

    #[test]
    fn another_system_gets_a_generic_line() {
        let hint = install_hint(Missing::Plugin, ALPINE);
        assert!(!hint.contains("sudo"), "{hint}");
        assert!(hint.contains("GStreamer 1.x"), "{hint}");
        assert!(hint.contains("base, good and libav"), "{hint}");
        assert_eq!(install_hint(Missing::Plugin, ""), hint);
    }

    #[test]
    fn the_line_says_what_is_missing() {
        assert!(install_hint(Missing::Library, UBUNTU).contains("is not installed"));
        assert!(install_hint(Missing::Plugin, UBUNTU).contains("no plugin"));
    }
}
