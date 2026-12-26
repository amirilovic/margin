//! What Margin tells a person whose system has no usable WebKitGTK: the message for the
//! rendered view, with the install command for the running system. Pure functions, so every
//! system has a unit test.

/// The oldest WebKitGTK 4.1 Margin supports: it needs the navigation action's main frame flag.
pub const MIN_WEBKIT: (u32, u32) = (2, 44);

/// Why the web view cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The library is not installed, or the helper could not load it.
    Missing,
    /// The library is older than [`MIN_WEBKIT`]; `found` is its version, if known.
    TooOld { found: String },
    /// The helper program is not next to Margin, or it did not start.
    Helper(String),
}

/// The fields of `/etc/os-release` that name the distribution.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Distro {
    pub id: String,
    pub id_like: Vec<String>,
}

impl Distro {
    /// Reads the text of `/etc/os-release`: `ID` and the words of `ID_LIKE`.
    pub fn parse(os_release: &str) -> Distro {
        let mut distro = Distro::default();
        for line in os_release.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().trim_matches(['"', '\'']).to_ascii_lowercase();
            match key.trim() {
                "ID" => distro.id = value,
                "ID_LIKE" => {
                    distro.id_like = value.split_whitespace().map(str::to_string).collect()
                }
                _ => {}
            }
        }
        distro
    }
}

/// How a family of distributions installs the library.
struct Family {
    names: &'static [&'static str],
    command: &'static str,
}

/// The package and command per family (from the availability table of the WebKitGTK trial).
const FAMILIES: &[Family] = &[
    Family {
        names: &[
            "ubuntu",
            "debian",
            "linuxmint",
            "pop",
            "elementary",
            "raspbian",
            "zorin",
        ],
        command: "sudo apt install libwebkit2gtk-4.1-0",
    },
    Family {
        names: &["fedora", "rhel", "centos", "rocky", "almalinux"],
        command: "sudo dnf install webkit2gtk4.1",
    },
    Family {
        names: &[
            "opensuse",
            "opensuse-leap",
            "opensuse-tumbleweed",
            "suse",
            "sles",
        ],
        command: "sudo zypper install libwebkit2gtk-4_1-0",
    },
    Family {
        names: &["arch", "manjaro", "endeavouros", "archlinux"],
        command: "sudo pacman -S webkit2gtk-4.1",
    },
];

/// The command that installs WebKitGTK 4.1 on `distro`, or `None` when the system is not one
/// of the four families. `ID` is tried first, then each word of `ID_LIKE`.
pub fn install_command(distro: &Distro) -> Option<&'static str> {
    std::iter::once(&distro.id)
        .chain(distro.id_like.iter())
        .find_map(|name| {
            FAMILIES
                .iter()
                .find(|family| family.names.contains(&name.as_str()))
                .map(|family| family.command)
        })
}

/// The text the Rendered view shows.
pub fn message(problem: &Problem, distro: &Distro) -> String {
    let (min_major, min_minor) = MIN_WEBKIT;
    let mut text = String::from("Install WebKitGTK 4.1 to see the rendered page.");
    match problem {
        Problem::Helper(why) => {
            return format!(
                "The rendered page needs Margin's web view helper (margin-webview), which did not start: {why}. Reinstall Margin."
            );
        }
        Problem::TooOld { found } if !found.is_empty() => {
            text.push_str(&format!(
                " The installed version is {found}, and Margin needs {min_major}.{min_minor} or newer."
            ));
        }
        Problem::TooOld { .. } => {
            text.push_str(&format!(
                " The installed version is older than {min_major}.{min_minor}, which Margin needs."
            ));
        }
        Problem::Missing => {}
    }
    match install_command(distro) {
        Some(command) => text.push_str(&format!(" Run: {command}")),
        None => text.push_str(&format!(
            " Use your system's package manager to install WebKitGTK 4.1, version {min_major}.{min_minor} or newer."
        )),
    }
    text
}

/// Reads what `margin-webview probe` did: whether it ran, what it printed and what it said on
/// stderr. The helper prints `webkit <version>` and exits 0 when it can load the library.
pub fn classify_probe(
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
) -> Result<String, Problem> {
    if exit_code == Some(0)
        && let Some(version) = stdout.trim().strip_prefix("webkit ")
    {
        return match parse_version(version) {
            Some(found) if found >= MIN_WEBKIT => Ok(version.to_string()),
            _ => Err(Problem::TooOld {
                found: version.to_string(),
            }),
        };
    }
    if let Some(version) = stdout.trim().strip_prefix("webkit ") {
        return Err(Problem::TooOld {
            found: version.to_string(),
        });
    }
    // The dynamic loader names what it could not load, and says nothing of ours.
    if stderr.contains("undefined symbol") {
        return Err(Problem::TooOld {
            found: String::new(),
        });
    }
    if stderr.contains("error while loading shared libraries")
        || stderr.contains("cannot open shared object file")
    {
        return Err(Problem::Missing);
    }
    let first = stderr.lines().next().unwrap_or("").trim();
    Err(Problem::Helper(if first.is_empty() {
        format!("it exited with {exit_code:?}")
    } else {
        first.to_string()
    }))
}

/// `2.50.4` as `(2, 50)`.
pub fn parse_version(version: &str) -> Option<(u32, u32)> {
    let mut parts = version.trim().split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(text: &str) -> Distro {
        Distro::parse(text)
    }

    #[test]
    fn ubuntu_and_its_relatives_use_apt() {
        let cmd = Some("sudo apt install libwebkit2gtk-4.1-0");
        assert_eq!(install_command(&os("ID=ubuntu\nID_LIKE=debian\n")), cmd);
        assert_eq!(install_command(&os("ID=debian\n")), cmd);
        // Kubuntu and Mint say ubuntu or debian in ID_LIKE, or are Ubuntu themselves.
        assert_eq!(
            install_command(&os("ID=neon\nID_LIKE=\"ubuntu debian\"\n")),
            cmd
        );
        assert_eq!(
            install_command(&os("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n")),
            cmd
        );
    }

    #[test]
    fn fedora_uses_dnf() {
        let cmd = Some("sudo dnf install webkit2gtk4.1");
        assert_eq!(install_command(&os("ID=fedora\nVERSION_ID=41\n")), cmd);
        assert_eq!(
            install_command(&os("ID=\"nobara\"\nID_LIKE=\"rhel centos fedora\"\n")),
            cmd
        );
    }

    #[test]
    fn opensuse_uses_zypper() {
        let cmd = Some("sudo zypper install libwebkit2gtk-4_1-0");
        assert_eq!(
            install_command(&os(
                "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"
            )),
            cmd
        );
        assert_eq!(install_command(&os("ID=\"sles\"\nID_LIKE=\"suse\"\n")), cmd);
    }

    #[test]
    fn arch_uses_pacman() {
        let cmd = Some("sudo pacman -S webkit2gtk-4.1");
        assert_eq!(install_command(&os("ID=arch\n")), cmd);
        assert_eq!(install_command(&os("ID=endeavouros\nID_LIKE=arch\n")), cmd);
    }

    #[test]
    fn another_system_gets_a_generic_line_with_the_minimum() {
        let text = message(&Problem::Missing, &os("ID=alpine\n"));
        assert_eq!(
            text,
            "Install WebKitGTK 4.1 to see the rendered page. Use your system's package manager to install WebKitGTK 4.1, version 2.44 or newer."
        );
        assert!(!text.contains("sudo"));
        assert_eq!(install_command(&Distro::default()), None);
    }

    #[test]
    fn the_message_names_the_command_for_the_system() {
        assert_eq!(
            message(&Problem::Missing, &os("ID=ubuntu\n")),
            "Install WebKitGTK 4.1 to see the rendered page. Run: sudo apt install libwebkit2gtk-4.1-0"
        );
        let old = message(
            &Problem::TooOld {
                found: "2.38.6".into(),
            },
            &os("ID=fedora\n"),
        );
        assert!(old.starts_with("Install WebKitGTK 4.1 to see the rendered page."));
        assert!(old.contains("2.38.6") && old.contains("2.44"));
        assert!(old.ends_with("Run: sudo dnf install webkit2gtk4.1"));
    }

    #[test]
    fn a_helper_that_did_not_start_is_not_blamed_on_webkit() {
        let text = message(&Problem::Helper("no such file".into()), &os("ID=ubuntu\n"));
        assert!(text.contains("margin-webview") && !text.contains("apt"));
    }

    #[test]
    fn the_probe_tells_missing_old_and_fine_apart() {
        assert_eq!(
            classify_probe(Some(0), "webkit 2.50.4\n", ""),
            Ok("2.50.4".into())
        );
        assert_eq!(
            classify_probe(Some(0), "webkit 2.44.0\n", ""),
            Ok("2.44.0".into())
        );
        assert_eq!(
            classify_probe(Some(0), "webkit 2.42.5\n", ""),
            Err(Problem::TooOld {
                found: "2.42.5".into()
            })
        );
        assert_eq!(
            classify_probe(Some(3), "webkit 2.38.6\n", ""),
            Err(Problem::TooOld {
                found: "2.38.6".into()
            })
        );
        assert_eq!(
            classify_probe(
                Some(127),
                "",
                "margin-webview: error while loading shared libraries: libwebkit2gtk-4.1.so.0: cannot open shared object file"
            ),
            Err(Problem::Missing)
        );
        assert_eq!(
            classify_probe(
                Some(127),
                "",
                "symbol lookup error: undefined symbol: webkit_x"
            ),
            Err(Problem::TooOld {
                found: String::new()
            })
        );
        assert!(
            matches!(classify_probe(Some(1), "", "boom\nmore"), Err(Problem::Helper(w)) if w == "boom")
        );
    }

    #[test]
    fn versions_read_major_and_minor() {
        assert_eq!(parse_version("2.50.4"), Some((2, 50)));
        assert_eq!(parse_version("2.9"), Some((2, 9)));
        assert_eq!(parse_version("x"), None);
        assert!((2, 9) < MIN_WEBKIT && (2, 44) >= MIN_WEBKIT);
    }
}
