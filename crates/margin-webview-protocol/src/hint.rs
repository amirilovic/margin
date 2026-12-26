//! What Margin tells a person whose system has no usable WebKitGTK, or cannot start WebKit's
//! sandbox: the message for the rendered view, with the command for the running system. Pure
//! functions, so every system has a unit test.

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
    /// WebKit's sandbox cannot start. The page never runs without it.
    Sandbox(SandboxReason),
}

/// Why WebKit's bubblewrap sandbox cannot start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxReason {
    /// There is no `bwrap` at `path`, where WebKit looks for it.
    BubblewrapMissing { path: String },
    /// `bwrap` is there but cannot make its namespaces.
    UserNamespaces(UsernsCause),
    /// The probe passed, but WebKit's web process ended before it loaded anything.
    WebProcessFailed,
}

/// What blocks unprivileged user namespaces, read from `/proc/sys`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsernsCause {
    /// Ubuntu 23.10 and later: `kernel.apparmor_restrict_unprivileged_userns` is 1.
    AppArmor,
    /// Debian and Ubuntu kernels: `kernel.unprivileged_userns_clone` is 0.
    UnprivilegedUsernsClone,
    /// `user.max_user_namespaces` is 0.
    MaxUserNamespaces,
    /// None of the files says so.
    Unknown,
}

impl UsernsCause {
    pub fn as_str(self) -> &'static str {
        match self {
            UsernsCause::AppArmor => "apparmor",
            UsernsCause::UnprivilegedUsernsClone => "clone",
            UsernsCause::MaxUserNamespaces => "max",
            UsernsCause::Unknown => "unknown",
        }
    }

    pub fn parse(text: &str) -> UsernsCause {
        match text.trim() {
            "apparmor" => UsernsCause::AppArmor,
            "clone" => UsernsCause::UnprivilegedUsernsClone,
            "max" => UsernsCause::MaxUserNamespaces,
            _ => UsernsCause::Unknown,
        }
    }
}

/// The text of the three files that say whether unprivileged user namespaces are allowed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sysctls {
    /// `/proc/sys/kernel/apparmor_restrict_unprivileged_userns`
    pub apparmor_restrict: Option<String>,
    /// `/proc/sys/kernel/unprivileged_userns_clone`
    pub userns_clone: Option<String>,
    /// `/proc/sys/user/max_user_namespaces`
    pub max_user_namespaces: Option<String>,
}

impl Sysctls {
    /// Reads the three files; one that does not exist is `None`.
    pub fn read() -> Sysctls {
        let read = |path: &str| std::fs::read_to_string(path).ok();
        Sysctls {
            apparmor_restrict: read("/proc/sys/kernel/apparmor_restrict_unprivileged_userns"),
            userns_clone: read("/proc/sys/kernel/unprivileged_userns_clone"),
            max_user_namespaces: read("/proc/sys/user/max_user_namespaces"),
        }
    }
}

/// Which file says why user namespaces are blocked. The most basic switch counts first.
pub fn userns_cause(sysctls: &Sysctls) -> UsernsCause {
    let is = |value: &Option<String>, wanted: &str| value.as_deref().map(str::trim) == Some(wanted);
    if is(&sysctls.max_user_namespaces, "0") {
        UsernsCause::MaxUserNamespaces
    } else if is(&sysctls.userns_clone, "0") {
        UsernsCause::UnprivilegedUsernsClone
    } else if is(&sysctls.apparmor_restrict, "1") {
        UsernsCause::AppArmor
    } else {
        UsernsCause::Unknown
    }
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
    bubblewrap: &'static str,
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
        bubblewrap: "sudo apt install bubblewrap",
    },
    Family {
        names: &["fedora", "rhel", "centos", "rocky", "almalinux"],
        command: "sudo dnf install webkit2gtk4.1",
        bubblewrap: "sudo dnf install bubblewrap",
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
        bubblewrap: "sudo zypper install bubblewrap",
    },
    Family {
        names: &["arch", "manjaro", "endeavouros", "archlinux"],
        command: "sudo pacman -S webkit2gtk-4.1",
        bubblewrap: "sudo pacman -S bubblewrap",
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

/// The command that installs bubblewrap on `distro`, or `None` outside the four families.
pub fn bubblewrap_command(distro: &Distro) -> Option<&'static str> {
    std::iter::once(&distro.id)
        .chain(distro.id_like.iter())
        .find_map(|name| {
            FAMILIES
                .iter()
                .find(|family| family.names.contains(&name.as_str()))
                .map(|family| family.bubblewrap)
        })
}

/// Ubuntu's own AppArmor profile that lets `bwrap` make user namespaces. On 24.04 it is in the
/// `apparmor-profiles` package; Ubuntu loads it by default from 25.04.
pub const UBUNTU_USERNS_COMMAND: &str = "sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict";

fn sandbox_message(reason: &SandboxReason, distro: &Distro) -> String {
    match reason {
        SandboxReason::BubblewrapMissing { path } => {
            let mut text = format!(
                "The page cannot open safely because bubblewrap is missing: WebKit runs the page inside it and looks for {path}."
            );
            match bubblewrap_command(distro) {
                Some(command) => text.push_str(&format!(" Run: {command}")),
                None => text.push_str(" Use your system's package manager to install bubblewrap."),
            }
            text
        }
        SandboxReason::UserNamespaces(UsernsCause::AppArmor) => format!(
            "The page cannot open safely because the system blocks the sandbox it runs in: AppArmor restricts unprivileged user namespaces. On Ubuntu, run: {UBUNTU_USERNS_COMMAND}"
        ),
        SandboxReason::UserNamespaces(UsernsCause::UnprivilegedUsernsClone) => String::from(
            "The page cannot open safely because the system blocks the sandbox it runs in: kernel.unprivileged_userns_clone is 0. Run: sudo sysctl -w kernel.unprivileged_userns_clone=1 && echo kernel.unprivileged_userns_clone=1 | sudo tee /etc/sysctl.d/60-userns.conf",
        ),
        SandboxReason::UserNamespaces(UsernsCause::MaxUserNamespaces) => String::from(
            "The page cannot open safely because the system blocks the sandbox it runs in: user.max_user_namespaces is 0. Run: sudo sysctl -w user.max_user_namespaces=15000 && echo user.max_user_namespaces=15000 | sudo tee /etc/sysctl.d/60-userns.conf",
        ),
        SandboxReason::UserNamespaces(UsernsCause::Unknown) | SandboxReason::WebProcessFailed => {
            String::from(
                "The page cannot open safely because the sandbox it runs in did not start. It needs bubblewrap and unprivileged user namespaces: install bubblewrap and allow unprivileged user namespaces on this system.",
            )
        }
    }
}

/// The text the Rendered view shows.
pub fn message(problem: &Problem, distro: &Distro) -> String {
    if let Problem::Sandbox(reason) = problem {
        return sandbox_message(reason, distro);
    }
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
        Problem::Missing | Problem::Sandbox(_) => {}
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
    let line = |prefix: &str| {
        stdout
            .lines()
            .find_map(|l| l.trim().strip_prefix(prefix))
            .map(str::trim)
    };
    if let Some(version) = line("webkit ") {
        let current = parse_version(version).is_some_and(|found| found >= MIN_WEBKIT);
        if !current {
            return Err(Problem::TooOld {
                found: version.to_string(),
            });
        }
        return match line("sandbox ") {
            None | Some("ok") if exit_code == Some(0) => Ok(version.to_string()),
            Some(state) => Err(Problem::Sandbox(parse_sandbox(state))),
            None => Err(Problem::Helper(format!("it exited with {exit_code:?}"))),
        };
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

/// The probe's `sandbox` line: `missing <path>` or `userns <cause>`.
fn parse_sandbox(state: &str) -> SandboxReason {
    match state.split_once(' ') {
        Some(("missing", path)) => SandboxReason::BubblewrapMissing {
            path: path.trim().to_string(),
        },
        Some(("userns", cause)) => SandboxReason::UserNamespaces(UsernsCause::parse(cause)),
        _ => SandboxReason::UserNamespaces(UsernsCause::Unknown),
    }
}

/// The probe's `sandbox` line for a reason, the other half of [`classify_probe`].
pub fn sandbox_line(reason: &SandboxReason) -> String {
    match reason {
        SandboxReason::BubblewrapMissing { path } => format!("sandbox missing {path}"),
        SandboxReason::UserNamespaces(cause) => format!("sandbox userns {}", cause.as_str()),
        SandboxReason::WebProcessFailed => "sandbox userns unknown".to_string(),
    }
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
    fn bubblewrap_installs_with_the_package_manager_of_the_family() {
        let text = |id: &str| {
            message(
                &Problem::Sandbox(SandboxReason::BubblewrapMissing {
                    path: "/usr/bin/bwrap".into(),
                }),
                &os(id),
            )
        };
        assert!(text("ID=ubuntu\n").ends_with("Run: sudo apt install bubblewrap"));
        assert!(text("ID=fedora\n").ends_with("Run: sudo dnf install bubblewrap"));
        assert!(
            text("ID=opensuse-leap\nID_LIKE=\"suse opensuse\"\n")
                .ends_with("Run: sudo zypper install bubblewrap")
        );
        assert!(text("ID=arch\n").ends_with("Run: sudo pacman -S bubblewrap"));
        let generic = text("ID=alpine\n");
        assert!(generic.contains("/usr/bin/bwrap") && !generic.contains("sudo"));
        assert!(generic.ends_with("install bubblewrap."));
    }

    #[test]
    fn each_blocked_user_namespace_case_has_its_own_command() {
        let blocked = |cause| {
            message(
                &Problem::Sandbox(SandboxReason::UserNamespaces(cause)),
                &os("ID=ubuntu\n"),
            )
        };
        let apparmor = blocked(UsernsCause::AppArmor);
        assert!(apparmor.contains("AppArmor") && apparmor.ends_with(UBUNTU_USERNS_COMMAND));
        assert!(UBUNTU_USERNS_COMMAND.contains("apparmor_parser -r"));
        let clone = blocked(UsernsCause::UnprivilegedUsernsClone);
        assert!(clone.contains("kernel.unprivileged_userns_clone") && clone.contains("sysctl -w"));
        let max = blocked(UsernsCause::MaxUserNamespaces);
        assert!(max.contains("user.max_user_namespaces") && max.contains("sysctl -w"));
        for generic in [
            blocked(UsernsCause::Unknown),
            message(
                &Problem::Sandbox(SandboxReason::WebProcessFailed),
                &Distro::default(),
            ),
        ] {
            assert!(
                generic.contains("unprivileged user namespaces") && generic.contains("bubblewrap")
            );
            assert!(!generic.contains("sudo"));
        }
    }

    #[test]
    fn the_sysctl_files_name_the_cause() {
        let files = |a: Option<&str>, c: Option<&str>, m: Option<&str>| Sysctls {
            apparmor_restrict: a.map(str::to_string),
            userns_clone: c.map(str::to_string),
            max_user_namespaces: m.map(str::to_string),
        };
        assert_eq!(
            userns_cause(&files(Some("1\n"), None, Some("62000\n"))),
            UsernsCause::AppArmor
        );
        assert_eq!(
            userns_cause(&files(Some("0\n"), Some("0\n"), Some("62000\n"))),
            UsernsCause::UnprivilegedUsernsClone
        );
        assert_eq!(
            userns_cause(&files(Some("1\n"), Some("0\n"), Some("0\n"))),
            UsernsCause::MaxUserNamespaces
        );
        assert_eq!(
            userns_cause(&files(Some("0\n"), Some("1\n"), Some("62000\n"))),
            UsernsCause::Unknown
        );
        // A system with none of the files.
        assert_eq!(userns_cause(&Sysctls::default()), UsernsCause::Unknown);
    }

    #[test]
    fn the_probe_reports_the_sandbox() {
        let ok = "webkit 2.44.0\nsandbox ok\n";
        assert_eq!(classify_probe(Some(0), ok, ""), Ok("2.44.0".into()));
        for reason in [
            SandboxReason::BubblewrapMissing {
                path: "/usr/bin/bwrap".into(),
            },
            SandboxReason::UserNamespaces(UsernsCause::AppArmor),
            SandboxReason::UserNamespaces(UsernsCause::UnprivilegedUsernsClone),
            SandboxReason::UserNamespaces(UsernsCause::MaxUserNamespaces),
            SandboxReason::UserNamespaces(UsernsCause::Unknown),
        ] {
            let out = format!("webkit 2.44.0\n{}\n", sandbox_line(&reason));
            assert_eq!(
                classify_probe(Some(4), &out, ""),
                Err(Problem::Sandbox(reason))
            );
        }
        // An old library is reported before the sandbox.
        assert!(matches!(
            classify_probe(Some(3), "webkit 2.38.6\nsandbox userns apparmor\n", ""),
            Err(Problem::TooOld { .. })
        ));
    }

    #[test]
    fn versions_read_major_and_minor() {
        assert_eq!(parse_version("2.50.4"), Some((2, 50)));
        assert_eq!(parse_version("2.9"), Some((2, 9)));
        assert_eq!(parse_version("x"), None);
        assert!((2, 9) < MIN_WEBKIT && (2, 44) >= MIN_WEBKIT);
    }
}
