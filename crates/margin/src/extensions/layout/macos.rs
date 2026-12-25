//! The `Margin.app` bundle and the tools in `/usr/bin`.

use std::path::{Path, PathBuf};

/// `<app>/Contents/Resources/extensions` for the executable `<app>/Contents/MacOS/margin`.
pub fn bundled_extensions_dir(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.parent()?.join("Resources").join("extensions"))
}

/// `catalog/index.json` next to `Margin.app`, for the executable
/// `<dist>/Margin.app/Contents/MacOS/margin`. `None` when the executable is not in a bundle.
pub fn catalog_next_to_app(exe: &Path) -> Option<PathBuf> {
    let app = exe.parent()?.parent()?.parent()?;
    // core-names: allow the core's own data file names
    (app.extension()? == "app").then(|| app.parent().map(|d| d.join("catalog/index.json")))?
    // core-names: end
}

/// The `curl` that ships with the system.
pub fn curl() -> PathBuf {
    PathBuf::from("/usr/bin/curl")
}

/// The `tar` (bsdtar) that ships with the system.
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
