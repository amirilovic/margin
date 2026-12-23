//! The `Margin` folder of the zip, and the tools in `System32`.

use std::path::{Path, PathBuf};

/// `extensions` next to `margin.exe`.
pub fn bundled_extensions_dir(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("extensions"))
}

/// `catalog\index.json` next to the `Margin` folder, for the executable
/// `<dist>\Margin\margin.exe`.
pub fn catalog_next_to_app(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.parent()?.join("catalog/index.json"))
}

/// `System32\curl.exe`, which Windows 10 and 11 ship.
pub fn curl() -> PathBuf {
    system32("curl.exe")
}

/// `System32\tar.exe` (bsdtar), which Windows 10 and 11 ship.
pub fn tar() -> PathBuf {
    system32("tar.exe")
}

fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&root).join("System32").join(name)
}
