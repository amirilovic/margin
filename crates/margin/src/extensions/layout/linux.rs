//! Where things sit on Linux: next to the executable (an AppImage or a build folder), and the
//! tools in `/usr/bin`.

use std::path::{Path, PathBuf};

/// `extensions` next to the executable `<dir>/margin`.
pub fn bundled_extensions_dir(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("extensions"))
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
