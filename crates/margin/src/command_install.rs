//! Margin › Install margin command…: the `margin` link in `~/.local/bin`.
//!
//! The command is a symlink to the binary inside `Margin.app`, so a rebuilt or updated app is
//! the one the link runs. On Linux it links to the AppImage (`$APPIMAGE`), or to the running
//! binary when Margin does not run from one. This module holds the file system and PATH logic without GPUI; the
//! menu handler is `workspace/command.rs`. See `designs/CLI.md`, "Installing the command".

use std::ffi::OsStr;
use std::os::unix::fs::{DirBuilderExt as _, symlink};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

/// The folder the command goes in: `MARGIN_BIN_DIR` (for tests and screenshots), else
/// `~/.local/bin`.
pub fn bin_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARGIN_BIN_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").unwrap_or_default();
    Path::new(&home).join(".local/bin")
}

/// The `.app` folder when `exe` is `<x>.app/Contents/MacOS/margin`.
pub fn bundle_of(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (exe.file_name()? == "margin"
        && macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app")
        .then_some(bundle)
}

/// The file the command should run. On Linux that is the AppImage when Margin runs from one
/// (`appimage` is `$APPIMAGE`), since the running binary sits in a mount that is gone when Margin
/// quits; otherwise the running binary. On macOS it is the running binary, and only inside a
/// `.app` bundle.
pub fn command_target(appimage: Option<&OsStr>, running: Option<PathBuf>) -> Option<PathBuf> {
    if cfg!(target_os = "linux") {
        let image = appimage
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute() && path.is_file());
        return image.or(running);
    }
    running.filter(|exe| bundle_of(exe).is_some())
}

/// Whether a link's target is something Margin installs: a binary in a `.app` bundle, and on
/// Linux also a file whose name starts with `margin`, such as `Margin-0.4.0-linux-x64.AppImage`
/// or the `margin` binary of a build folder.
fn is_ours(target: &Path) -> bool {
    if bundle_of(target).is_some() {
        return true;
    }
    cfg!(target_os = "linux")
        && target
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.to_ascii_lowercase().starts_with("margin"))
}

/// What is at `<dir>/margin`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Existing {
    Missing,
    /// A link Margin put there: its target is `<x>.app/Contents/MacOS/margin` (on Linux, a
    /// `margin*` file). `current` when the target is this app's binary. A link to an app that moved is still ours.
    Ours {
        target: PathBuf,
        current: bool,
    },
    Foreign(Foreign),
    Folder,
}

/// Something at `<dir>/margin` that Margin did not put there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foreign {
    Script,
    File,
    Link(PathBuf),
}

impl Foreign {
    /// What the Replace prompt says is there.
    pub fn describe(&self) -> String {
        match self {
            Foreign::Script => "a shell script".into(),
            Foreign::File => "a file".into(),
            Foreign::Link(target) => format!("a link to {}", target.display()),
        }
    }
}

fn link_path(dir: &Path) -> PathBuf {
    dir.join("margin")
}

/// Looks at `<dir>/margin` without following it, so a dangling link is not "missing".
pub fn inspect(dir: &Path, exe: &Path) -> Existing {
    let path = link_path(dir);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Existing::Missing;
    };
    let kind = meta.file_type();
    if kind.is_dir() {
        return Existing::Folder;
    }
    if kind.is_symlink() {
        let Ok(stored) = std::fs::read_link(&path) else {
            return Existing::Foreign(Foreign::File);
        };
        // A relative target is relative to the link's folder.
        let target = if stored.is_absolute() {
            stored
        } else {
            dir.join(stored)
        };
        if !is_ours(&target) {
            return Existing::Foreign(Foreign::Link(target));
        }
        let current = target == exe
            || matches!(
                (std::fs::canonicalize(&target), std::fs::canonicalize(exe)),
                (Ok(a), Ok(b)) if a == b
            );
        return Existing::Ours { target, current };
    }
    let script = std::fs::read(&path).is_ok_and(|bytes| bytes.starts_with(b"#!"));
    Existing::Foreign(if script {
        Foreign::Script
    } else {
        Foreign::File
    })
}

/// What `install` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// There was nothing, or the person chose to replace what was there.
    Created,
    /// A link of Margin's pointed somewhere else, and now points at this app.
    Repaired,
    /// The link already pointed at this app; nothing changed.
    Unchanged,
    /// A folder, or something foreign without `replace`. Nothing changed.
    Refused(Existing),
}

/// Makes `<dir>/margin` a link to `exe`, creating `dir` (0755) when it is missing. It replaces
/// something foreign only with `replace`, and never removes a folder.
pub fn install(dir: &Path, exe: &Path, replace: bool) -> Result<Installed> {
    let existing = inspect(dir, exe);
    let result = match &existing {
        Existing::Folder => return Ok(Installed::Refused(existing)),
        Existing::Foreign(_) if !replace => return Ok(Installed::Refused(existing)),
        Existing::Ours { current: true, .. } => return Ok(Installed::Unchanged),
        Existing::Ours { .. } => Installed::Repaired,
        Existing::Missing | Existing::Foreign(_) => Installed::Created,
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o755)
        .create(dir)
        .with_context(|| format!("creating {}", dir.display()))?;
    // A link under a temporary name, renamed over the old path, so the command is never missing.
    let temp = dir.join(format!(".margin.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    symlink(exe, &temp).with_context(|| format!("linking {}", temp.display()))?;
    if let Err(err) = std::fs::rename(&temp, link_path(dir)) {
        let _ = std::fs::remove_file(&temp);
        return Err(err).with_context(|| format!("replacing {}", link_path(dir).display()));
    }
    Ok(result)
}

/// Whether `dir` is one of the `:`-separated folders of `path_var`.
pub fn on_path(path_var: &str, dir: &Path) -> bool {
    let same = |entry: &Path| {
        let trim = |p: &Path| PathBuf::from(p.to_string_lossy().trim_end_matches('/').to_string());
        let (a, b) = (trim(entry), trim(dir));
        if a == b {
            return true;
        }
        match (std::fs::canonicalize(&a), std::fs::canonicalize(&b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    };
    path_var
        .split(':')
        .filter(|entry| !entry.is_empty())
        .any(|entry| same(Path::new(entry)))
}

/// The person's shell, as far as the advice differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
    Other,
}

impl Shell {
    /// From the shell's path, such as `/bin/zsh`.
    pub fn from_path(shell: &OsStr) -> Shell {
        match Path::new(shell).file_name().and_then(OsStr::to_str) {
            Some("zsh") => Shell::Zsh,   // core-names: allow the user's shell names
            Some("bash") => Shell::Bash, // core-names: allow the user's shell names
            Some("fish") => Shell::Fish,
            _ => Shell::Other,
        }
    }
}

/// What to tell someone whose PATH lacks the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advice {
    /// The file to add the line to. `None` for fish, which keeps the PATH itself.
    pub file: Option<String>,
    /// The line to add (or, for fish, the command to run once).
    pub line: String,
}

/// `path` with the home folder as `~`.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() => {
            if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => path.display().to_string(),
    }
}

/// The line to add per shell. Margin edits no startup file.
pub fn advice(shell: Shell, dir: &Path, home: &Path) -> Advice {
    let under_home = |prefix: &str| match dir.strip_prefix(home) {
        Ok(rest) if !home.as_os_str().is_empty() && !rest.as_os_str().is_empty() => {
            format!("{prefix}/{}", rest.display())
        }
        _ => dir.display().to_string(),
    };
    let export = format!("export PATH=\"{}:$PATH\"", under_home("$HOME"));
    match shell {
        Shell::Zsh => Advice {
            file: Some("~/.zshrc".into()), // core-names: allow the user's shell names
            line: export,
        },
        Shell::Bash => Advice {
            file: Some("~/.bash_profile".into()), // core-names: allow the user's shell names
            line: export,
        },
        Shell::Fish => Advice {
            file: None,
            line: format!("fish_add_path {}", under_home("~")),
        },
        Shell::Other => Advice {
            file: Some("your shell's startup file".into()),
            line: export,
        },
    }
}

/// The paragraph about the PATH for the result alert: `None` when the folder is on it. `path` is
/// the login shell's PATH, `None` when it could not be read.
pub fn path_note(
    path: Option<&str>,
    dir: &Path,
    shell: Shell,
    home: &Path,
) -> Option<(String, String)> {
    if path.is_some_and(|p| on_path(p, dir)) {
        return None;
    }
    let advice = advice(shell, dir, home);
    let shown = tilde(dir, home);
    let lead = match path {
        Some(_) => format!("{shown} is not on the terminal's PATH."),
        None => format!(
            "Margin could not read your shell's PATH, so it can't tell whether {shown} is on it."
        ),
    };
    let how = match &advice.file {
        Some(file) => format!("To use margin in a new terminal window, add this line to {file}:"),
        None => "To use margin in a new terminal window, run this once in fish:".to_string(),
    };
    Some((format!("{lead}\n\n{how}\n\n{}", advice.line), advice.line))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt as _;

    /// A fake bundle binary and a command folder in a temp dir.
    struct Fixture {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        exe: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let exe = root.join("Margin.app/Contents/MacOS/margin");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "binary").unwrap();
        Fixture {
            dir: root.join("bin"),
            exe,
            _tmp: tmp,
        }
    }

    #[test]
    fn the_path_note_fits_the_alert_box_for_every_shell_and_a_long_home() {
        use crate::alert::{DETAIL_EM, widest_line, wrap};
        let home = Path::new("/home/averyveryverylongusername");
        for dir in [
            home.join(".local/bin"),
            PathBuf::from("/opt/margin/command-folder/with/a/rather/deep/path/bin"),
        ] {
            for shell in [Shell::Zsh, Shell::Bash, Shell::Fish, Shell::Other] {
                for path in [Some("/usr/bin"), None] {
                    let (text, line) = path_note(path, &dir, shell, home).unwrap();
                    let fitted = wrap(&text, DETAIL_EM);
                    assert!(widest_line(&fitted) <= DETAIL_EM, "{fitted}");
                    // The line to copy is whole, and the alert shows all of its words.
                    assert!(!line.contains('\n'));
                    for word in line.split_whitespace() {
                        let shown = fitted.replace('\n', "");
                        assert!(shown.contains(word.trim_matches('"')), "{word} in {fitted}");
                    }
                }
            }
        }
    }

    #[test]
    fn bundle_shape_is_app_contents_macos_margin() {
        assert_eq!(
            bundle_of(Path::new("/Applications/Margin.app/Contents/MacOS/margin")),
            Some(Path::new("/Applications/Margin.app"))
        );
        assert_eq!(bundle_of(Path::new("/repo/target/debug/margin")), None);
        assert_eq!(
            bundle_of(Path::new("/x/Margin.app/Contents/MacOS/other")),
            None
        );
    }

    #[test]
    fn the_target_is_the_appimage_on_linux_and_the_bundle_binary_on_a_mac() {
        let f = fixture();
        let image = f.dir.with_file_name("Margin-0.4.0-linux-x64.AppImage");
        std::fs::write(&image, "image").unwrap();
        let running = Some(PathBuf::from("/tmp/.mount_x/usr/bin/margin"));
        let target = command_target(Some(image.as_os_str()), running.clone());
        if cfg!(target_os = "linux") {
            assert_eq!(target, Some(image.clone()));
            // No AppImage, an empty or a relative value, or a file that is gone: the binary.
            for none in [None, Some(OsStr::new("")), Some(OsStr::new("a.AppImage"))] {
                assert_eq!(command_target(none, running.clone()), running);
            }
            assert_eq!(
                command_target(Some(f.dir.join("gone").as_os_str()), running.clone()),
                running
            );
        } else {
            assert_eq!(target, None, "outside a .app bundle there is no command");
            assert_eq!(command_target(None, Some(f.exe.clone())), Some(f.exe));
        }
    }

    #[test]
    fn on_linux_a_link_to_an_appimage_is_ours_and_a_link_to_another_program_is_not() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        let image = f.dir.join("Margin-0.4.0-linux-x64.AppImage");
        std::fs::write(&image, "image").unwrap();
        symlink(&image, f.dir.join("margin")).unwrap();
        let found = inspect(&f.dir, &image);
        if cfg!(target_os = "linux") {
            assert_eq!(
                found,
                Existing::Ours {
                    target: image.clone(),
                    current: true
                }
            );
            assert_eq!(
                install(&f.dir, &image, false).unwrap(),
                Installed::Unchanged
            );
            let other = f.dir.join("Margin-0.3.0-linux-x64.AppImage");
            std::fs::write(&other, "old").unwrap();
            assert_eq!(install(&f.dir, &other, false).unwrap(), Installed::Repaired);
            assert_eq!(std::fs::read_link(f.dir.join("margin")).unwrap(), other);
            std::fs::remove_file(f.dir.join("margin")).unwrap();
            symlink("/usr/bin/true", f.dir.join("margin")).unwrap();
            assert!(matches!(
                inspect(&f.dir, &image),
                Existing::Foreign(Foreign::Link(_))
            ));
        } else {
            assert!(matches!(found, Existing::Foreign(Foreign::Link(_))));
        }
    }

    #[test]
    fn a_missing_folder_is_created_and_linked() {
        let f = fixture();
        assert_eq!(inspect(&f.dir, &f.exe), Existing::Missing);
        assert_eq!(install(&f.dir, &f.exe, false).unwrap(), Installed::Created);
        assert_eq!(std::fs::read_link(f.dir.join("margin")).unwrap(), f.exe);
        let mode = std::fs::metadata(&f.dir).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o755);
        assert_eq!(
            inspect(&f.dir, &f.exe),
            Existing::Ours {
                target: f.exe.clone(),
                current: true
            }
        );
    }

    #[test]
    fn installing_again_changes_nothing() {
        let f = fixture();
        install(&f.dir, &f.exe, false).unwrap();
        let link = f.dir.join("margin");
        let before = std::fs::symlink_metadata(&link).unwrap().ino();
        assert_eq!(
            install(&f.dir, &f.exe, false).unwrap(),
            Installed::Unchanged
        );
        assert_eq!(std::fs::symlink_metadata(&link).unwrap().ino(), before);
        assert_eq!(std::fs::read_link(&link).unwrap(), f.exe);
    }

    #[test]
    fn a_link_to_a_moved_app_is_ours_and_is_repaired_without_asking() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        let gone = f.dir.join("../Old.app/Contents/MacOS/margin");
        symlink(&gone, f.dir.join("margin")).unwrap();
        assert!(matches!(
            inspect(&f.dir, &f.exe),
            Existing::Ours { current: false, .. }
        ));
        assert_eq!(install(&f.dir, &f.exe, false).unwrap(), Installed::Repaired);
        assert_eq!(std::fs::read_link(f.dir.join("margin")).unwrap(), f.exe);
    }

    #[test]
    fn a_link_to_another_app_is_repaired() {
        let f = fixture();
        let other = f
            .exe
            .parent()
            .unwrap()
            .join("../../../Other.app/Contents/MacOS/margin");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, "x").unwrap();
        std::fs::create_dir_all(&f.dir).unwrap();
        symlink(&other, f.dir.join("margin")).unwrap();
        assert_eq!(install(&f.dir, &f.exe, false).unwrap(), Installed::Repaired);
    }

    #[test]
    fn a_relative_target_is_resolved_against_the_link_folder() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        symlink("../Margin.app/Contents/MacOS/margin", f.dir.join("margin")).unwrap();
        match inspect(&f.dir, &f.exe) {
            Existing::Ours { current, .. } => assert!(current),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn foreign_things_are_refused_unless_replacing() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        let path = f.dir.join("margin");

        std::fs::write(&path, "#!/bin/sh\necho hi\n").unwrap();
        assert_eq!(inspect(&f.dir, &f.exe), Existing::Foreign(Foreign::Script));
        assert!(matches!(
            install(&f.dir, &f.exe, false).unwrap(),
            Installed::Refused(Existing::Foreign(Foreign::Script))
        ));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "#!/bin/sh\necho hi\n"
        );

        std::fs::write(&path, [0u8, 1, 2]).unwrap();
        assert_eq!(inspect(&f.dir, &f.exe), Existing::Foreign(Foreign::File));

        std::fs::remove_file(&path).unwrap();
        symlink("/usr/bin/true", &path).unwrap();
        assert_eq!(
            inspect(&f.dir, &f.exe),
            Existing::Foreign(Foreign::Link("/usr/bin/true".into()))
        );
        assert_eq!(install(&f.dir, &f.exe, true).unwrap(), Installed::Created);
        assert_eq!(std::fs::read_link(&path).unwrap(), f.exe);
        // No temporary link is left behind.
        let names: Vec<_> = std::fs::read_dir(&f.dir).unwrap().collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn replacing_a_file_makes_a_link() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        std::fs::write(f.dir.join("margin"), "#!/bin/sh\n").unwrap();
        assert_eq!(install(&f.dir, &f.exe, true).unwrap(), Installed::Created);
        assert_eq!(std::fs::read_link(f.dir.join("margin")).unwrap(), f.exe);
    }

    #[test]
    fn a_folder_is_never_removed() {
        let f = fixture();
        std::fs::create_dir_all(f.dir.join("margin")).unwrap();
        std::fs::write(f.dir.join("margin/keep"), "x").unwrap();
        assert_eq!(inspect(&f.dir, &f.exe), Existing::Folder);
        for replace in [false, true] {
            assert_eq!(
                install(&f.dir, &f.exe, replace).unwrap(),
                Installed::Refused(Existing::Folder)
            );
        }
        assert!(f.dir.join("margin/keep").is_file());
    }

    #[test]
    fn the_path_check_ignores_trailing_slashes_and_follows_links() {
        let f = fixture();
        std::fs::create_dir_all(&f.dir).unwrap();
        let d = f.dir.display().to_string();
        assert!(on_path(&format!("/usr/bin:{d}/:/bin"), &f.dir));
        assert!(!on_path("/usr/bin:/bin", &f.dir));
        assert!(!on_path("", &f.dir));
        let alias = f.dir.parent().unwrap().join("alias");
        symlink(&f.dir, &alias).unwrap();
        assert!(on_path(&format!("/usr/bin:{}", alias.display()), &f.dir));
    }

    #[test]
    fn advice_per_shell() {
        let home = Path::new("/Users/me");
        let dir = Path::new("/Users/me/.local/bin");
        let export = "export PATH=\"$HOME/.local/bin:$PATH\"";
        assert_eq!(
            advice(Shell::Zsh, dir, home),
            Advice {
                file: Some("~/.zshrc".into()),
                line: export.into()
            }
        );
        assert_eq!(
            advice(Shell::Bash, dir, home),
            Advice {
                file: Some("~/.bash_profile".into()),
                line: export.into()
            }
        );
        assert_eq!(
            advice(Shell::Fish, dir, home),
            Advice {
                file: None,
                line: "fish_add_path ~/.local/bin".into()
            }
        );
        assert_eq!(
            advice(Shell::Other, dir, home),
            Advice {
                file: Some("your shell's startup file".into()),
                line: export.into()
            }
        );
        let far = advice(Shell::Zsh, Path::new("/opt/bin"), home);
        assert_eq!(far.line, "export PATH=\"/opt/bin:$PATH\"");
    }

    #[test]
    fn shells_are_told_apart_by_name() {
        assert_eq!(Shell::from_path(OsStr::new("/bin/zsh")), Shell::Zsh);
        assert_eq!(
            Shell::from_path(OsStr::new("/opt/homebrew/bin/fish")),
            Shell::Fish
        );
        assert_eq!(Shell::from_path(OsStr::new("/bin/bash")), Shell::Bash);
        assert_eq!(Shell::from_path(OsStr::new("/bin/tcsh")), Shell::Other);
    }

    #[test]
    fn the_note_is_absent_when_the_folder_is_on_the_path() {
        let home = Path::new("/Users/me");
        let dir = Path::new("/Users/me/.local/bin");
        assert!(path_note(Some("/bin:/Users/me/.local/bin"), dir, Shell::Zsh, home).is_none());
        let (text, line) = path_note(Some("/bin"), dir, Shell::Zsh, home).unwrap();
        assert!(
            text.starts_with("~/.local/bin is not on the terminal's PATH."),
            "{text}"
        );
        assert!(text.contains("~/.zshrc"));
        assert!(text.ends_with(&line));
        let (text, _) = path_note(None, dir, Shell::Fish, home).unwrap();
        assert!(text.contains("could not read your shell's PATH"), "{text}");
        assert!(text.contains("fish_add_path ~/.local/bin"));
    }

    #[test]
    fn tilde_shortens_only_paths_under_home() {
        let home = Path::new("/Users/me");
        assert_eq!(
            tilde(Path::new("/Users/me/.local/bin/margin"), home),
            "~/.local/bin/margin"
        );
        assert_eq!(tilde(Path::new("/tmp/x"), home), "/tmp/x");
        assert_eq!(tilde(Path::new("/tmp/x"), Path::new("")), "/tmp/x");
    }
}
