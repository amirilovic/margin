//! Where things sit on Linux: in the AppImage's `usr/share/margin/extensions`, or next to the
//! executable in a build folder, and the tools in `/usr/bin`.

use std::path::{Path, PathBuf};

/// The default extensions. For the executable `<root>/usr/bin/margin`, the AppDir of an AppImage,
/// that is `<root>/usr/share/margin/extensions`. For any other executable `<dir>/margin`, it is
/// `<dir>/extensions`.
pub fn bundled_extensions_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    if dir.file_name()? == "bin"
        && let Some(prefix) = dir.parent()
    {
        let packaged = prefix.join("share/margin/extensions");
        if packaged.is_dir() {
            return Some(packaged);
        }
    }
    Some(dir.join("extensions"))
}

/// `catalog/index.json` next to the folder holding the executable, for
/// `<dist>/Margin/margin`. `None` when the executable is not in a folder named `Margin`.
pub fn catalog_next_to_app(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    // core-names: allow the core's own data file names
    (folder.file_name()? == "Margin")
        .then(|| folder.parent().map(|d| d.join("catalog/index.json")))?
    // core-names: end
}

/// The `curl` the system ships.
pub fn curl() -> PathBuf {
    PathBuf::from("/usr/bin/curl")
}

/// The `tar` the system ships.
pub fn tar() -> PathBuf {
    PathBuf::from("/usr/bin/tar")
}

/// The path part of the `file://` URL of `path`.
pub fn url_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The path a `file://` URL's path part names.
pub fn path_from_url_path(url_path: &str) -> PathBuf {
    PathBuf::from(url_path)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_appdir_keeps_its_extensions_under_usr_share() {
        let tmp = tempfile::tempdir().unwrap();
        let share = tmp.path().join("usr/share/margin/extensions");
        std::fs::create_dir_all(&share).unwrap();
        let exe = tmp.path().join("usr/bin/margin");
        assert_eq!(bundled_extensions_dir(&exe), Some(share));
    }

    #[test]
    fn a_bin_folder_without_the_share_folder_uses_the_folder_next_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("usr/bin/margin");
        assert_eq!(
            bundled_extensions_dir(&exe),
            Some(tmp.path().join("usr/bin/extensions"))
        );
    }

    #[test]
    fn a_build_folder_uses_the_folder_next_to_the_binary() {
        assert_eq!(
            bundled_extensions_dir(Path::new("/repo/target/release/margin")),
            Some(PathBuf::from("/repo/target/release/extensions"))
        );
    }
}
