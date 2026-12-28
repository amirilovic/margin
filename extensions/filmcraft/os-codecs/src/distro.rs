//! The Linux distribution family, read from `/etc/os-release`, which says how to install a package.
//! Nothing here calls the system, so it is tested on every OS.
//!
//! The matching follows `crates/margin/src/preview/av/hint.rs` of the Margin core (same repository
//! and licence), which does the same for its media preview: `ID` first, then each word of `ID_LIKE`.

/// The package manager of the running system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// Ubuntu, Debian, Linux Mint and what is like them (`apt`).
    Apt,
    /// Fedora, Red Hat and what is like them (`dnf`).
    Dnf,
    /// openSUSE and SUSE (`zypper`).
    Zypper,
    /// Arch Linux and what is like it (`pacman`).
    Pacman,
    /// Anything else, and every system that is not Linux.
    Other,
}

/// The value of `key` in `os-release` text, without quotes.
fn value<'a>(os_release: &'a str, key: &str) -> Option<&'a str> {
    os_release.lines().find_map(|line| {
        let (name, rest) = line.trim().split_once('=')?;
        (name == key).then(|| rest.trim().trim_matches(['"', '\'']))
    })
}

/// The package manager for `os_release` (the text of `/etc/os-release`).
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

/// The text of `/etc/os-release`, empty when the system has none.
#[cfg(target_os = "linux")]
pub(crate) fn os_release() -> String {
    ["/etc/os-release", "/usr/lib/os-release"]
        .iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default()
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
    fn quotes_and_spaces_around_the_value_do_not_matter() {
        assert_eq!(family("ID='debian'"), Family::Apt);
        assert_eq!(family("ID=\"fedora\"\n"), Family::Dnf);
    }
}
