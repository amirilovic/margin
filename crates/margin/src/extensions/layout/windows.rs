//! The `Margin` folder of the zip, and the tools in `System32`.

use std::path::{Path, PathBuf};

/// `extensions` next to `margin.exe`.
pub fn bundled_extensions_dir(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("extensions"))
}

/// `catalog\index.json` next to the `Margin` folder, for the executable
/// `<dist>\Margin\margin.exe`. `None` when the executable is not in a folder named `Margin`.
pub fn catalog_next_to_app(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    folder
        .file_name()?
        .eq_ignore_ascii_case("Margin")
        // core-names: allow the core's own data file names
        .then(|| folder.parent().map(|d| d.join("catalog/index.json")))?
    // core-names: end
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

/// The path part of the `file://` URL of `path`: `/C:/Users/me/a b.md`. A verbatim prefix
/// (`\\?\`, which `canonicalize` adds) is dropped.
pub fn url_path(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    if text.starts_with('/') {
        text.to_string()
    } else {
        format!("/{text}")
    }
}

/// The path a `file://` URL's path part names: `/C:/Users/me` is `C:\Users\me`.
pub fn path_from_url_path(url_path: &str) -> PathBuf {
    let bytes = url_path.as_bytes();
    let drive =
        bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
    let path = if drive { &url_path[1..] } else { url_path };
    PathBuf::from(path.replace('/', "\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_path_is_a_file_url_path_and_back() {
        let path = Path::new(r"C:\Users\me\My Files\index.json");
        assert_eq!(url_path(path), "/C:/Users/me/My Files/index.json");
        assert_eq!(path_from_url_path(&url_path(path)), path);
    }

    #[test]
    fn a_verbatim_prefix_is_dropped() {
        let path = Path::new(r"\\?\C:\dist\catalog\index.json");
        assert_eq!(url_path(path), "/C:/dist/catalog/index.json");
    }
}
