//! The extension catalog and installs (`designs/PROTOCOL.md`, "Catalog").
//!
//! The catalog is one `index.json` at a URL from the settings. It lists each extension with the
//! files it opens, the files it creates, and per platform an archive and its sha256. Installed
//! extensions live in `<support dir>/extensions/<id>/<version>/`.
//!
//! Only the catalog's URL and the archive URLs in it are ever fetched. `file://` URLs are read
//! from disk; `https://` URLs go through `/usr/bin/curl`. Plain `http://` is refused: the
//! checksums come from the catalog, so a catalog anyone on the network can change proves nothing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::manifest::{self, MANIFEST, PLATFORM};

/// The folder installed extensions live in, inside Margin's support folder.
pub const INSTALL_DIR: &str = "extensions";

/// The catalog file, as `scripts/package-extensions.sh` writes it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    #[serde(default)]
    pub extensions: Vec<CatalogEntry>,
    /// The URL the catalog came from; archive URLs are relative to it.
    #[serde(skip)]
    pub url: String,
}

/// One extension in the catalog.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// The selectors of every file editor in the extension, for example `*.xlsx`.
    #[serde(default)]
    pub selector: Vec<String>,
    /// The file types it creates, for the "+" menu's "More".
    #[serde(default)]
    pub create: Vec<CatalogCreate>,
    /// By platform key, for example `macos-arm64`.
    #[serde(default)]
    pub platforms: HashMap<String, Archive>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogCreate {
    pub label: String,
    pub extension: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Archive {
    /// Absolute, or relative to the catalog's URL.
    pub url: String,
    /// Lowercase hex.
    pub sha256: String,
    /// Bytes, as downloaded.
    #[serde(default)]
    pub size: Option<u64>,
}

impl CatalogEntry {
    /// The archive for this Mac, if the catalog has one.
    pub fn archive(&self) -> Option<&Archive> {
        self.platforms.get(PLATFORM)
    }

    /// The file extensions it opens, lowercase, without the dot.
    pub fn extensions(&self) -> Vec<String> {
        self.selector
            .iter()
            .filter_map(|s| s.strip_prefix("*."))
            .filter(|ext| !ext.contains(['*', '/']))
            .map(str::to_ascii_lowercase)
            .collect()
    }

    /// Whether one of its editors opens `path`.
    pub fn opens(&self, path: &Path) -> bool {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        self.selector.iter().any(|s| s == name)
            || ext.is_some_and(|ext| self.extensions().contains(&ext))
    }
}

impl Catalog {
    /// Reads the catalog at `url`.
    pub fn fetch(url: &str) -> Result<Self> {
        let bytes = fetch(url, None).with_context(|| format!("reading the catalog at {url}"))?;
        let mut catalog: Catalog = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing the catalog at {url}"))?;
        catalog.url = url.to_string();
        // An extension without a build for this Mac can't be installed here, and one whose id
        // or version can't be a folder name can't be installed at all.
        catalog.extensions.retain(|e| {
            let usable = e.archive().is_some()
                && safe_component(&e.id).is_ok()
                && safe_component(&e.version).is_ok();
            if !usable && e.archive().is_some() {
                log::warn!("the catalog's {:?} {:?} is skipped", e.id, e.version);
            }
            usable
        });
        Ok(catalog)
    }

    /// The extension that opens `path`, if any.
    pub fn for_path(&self, path: &Path) -> Option<&CatalogEntry> {
        self.extensions.iter().find(|e| e.opens(path))
    }

    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.extensions.iter().find(|e| e.id == id)
    }

    /// `relative` resolved against the catalog's URL.
    pub fn resolve(&self, relative: &str) -> String {
        if relative.contains("://") {
            return relative.to_string();
        }
        match self.url.rfind('/') {
            Some(slash) => format!("{}/{}", &self.url[..slash], relative),
            None => relative.to_string(),
        }
    }
}

/// The catalog URL Margin uses when the settings name none: `catalog/index.json` next to
/// `Margin.app` when it runs from a bundle, otherwise this source tree's `dist/catalog`.
pub fn default_url() -> String {
    let next_to_app = std::env::current_exe().ok().and_then(|exe| {
        // <dist>/Margin.app/Contents/MacOS/margin
        let app = exe.parent()?.parent()?.parent()?;
        (app.extension()? == "app").then(|| app.parent().map(|d| d.join("catalog/index.json")))?
    });
    let path = next_to_app.filter(|p| p.is_file()).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/catalog/index.json")
    });
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    file_url(&path)
}

/// `path` as a `file://` URL. Characters a URL path can't hold are percent-encoded.
pub fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// The path of a `file://` URL.
fn file_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// The bytes at `url`. With `to`, they are written to that file instead and nothing is returned.
fn fetch(url: &str, to: Option<&Path>) -> Result<Vec<u8>> {
    if let Some(path) = file_path(url) {
        let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        return match to {
            Some(to) => {
                std::fs::write(to, &bytes).with_context(|| format!("writing {}", to.display()))?;
                Ok(Vec::new())
            }
            None => Ok(bytes),
        };
    }
    if !url.starts_with("https://") {
        bail!("Margin reads only file:// and https:// URLs, not {url}");
    }
    let mut curl = Command::new("/usr/bin/curl");
    curl.args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--max-time", "600", "--connect-timeout", "20"]);
    if let Some(to) = to {
        curl.arg("--output").arg(to);
    }
    let out = curl.arg("--").arg(url).output().context("running curl")?;
    if !out.status.success() {
        bail!(
            "downloading {url} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(if to.is_some() { Vec::new() } else { out.stdout })
}

/// The lowercase hex sha256 of the file at `path`.
pub fn sha256_file(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// An installed extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// `<install dir>/<id>/<version>`.
    pub folder: PathBuf,
}

/// Every extension installed in `dir` (`<support dir>/extensions`), one version each: the
/// highest one there. Folders that are not a version with a manifest, such as an install still
/// unpacking, are skipped.
pub fn installed(dir: &Path) -> Vec<Installed> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut ids: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir() && !is_hidden(p))
        .collect();
    ids.sort();
    for id_dir in ids {
        let Ok(versions) = std::fs::read_dir(&id_dir) else {
            continue;
        };
        let best = versions
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| !is_hidden(p) && p.join(MANIFEST).is_file())
            .max_by(|a, b| compare_versions(&dir_name(a), &dir_name(b)));
        let Some(folder) = best else { continue };
        match read_header(&folder) {
            Ok((id, name, version)) => found.push(Installed {
                id,
                name,
                version,
                folder,
            }),
            Err(err) => log::warn!("skipping {}: {err:#}", folder.display()),
        }
    }
    found
}

fn is_hidden(path: &Path) -> bool {
    dir_name(path).starts_with('.')
}

fn dir_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Compares dotted versions number by number, so 0.10.0 is above 0.9.0.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a).cmp(&parts(b)).then_with(|| a.cmp(b))
}

#[derive(Deserialize)]
struct Header {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

/// The id, name and version from the manifest in `folder`.
fn read_header(folder: &Path) -> Result<(String, String, String)> {
    let path = folder.join(MANIFEST);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let header: Header =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let name = header.name.unwrap_or_else(|| header.id.clone());
    Ok((header.id, name, header.version.unwrap_or_default()))
}

/// Installs `entry` from `catalog` into `dir` (`<support dir>/extensions`): downloads the
/// archive, checks its sha256, unpacks it into a temporary folder next to the installs, checks
/// the manifest and the executable, and only then moves it to `<id>/<version>`. A failure at any
/// step leaves nothing installed. Blocking; run it off the main thread.
pub fn install(catalog: &Catalog, entry: &CatalogEntry, dir: &Path) -> Result<Installed> {
    let archive = entry
        .archive()
        .with_context(|| format!("{} has no build for this Mac ({PLATFORM})", entry.name))?;
    safe_component(&entry.id)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let staging = tempfile::Builder::new()
        .prefix(&format!(".install-{}-", entry.id))
        .tempdir_in(dir)
        .with_context(|| format!("creating a temporary folder in {}", dir.display()))?;
    let download = staging.path().join("archive.tar.gz");
    let url = catalog.resolve(&archive.url);
    fetch(&url, Some(&download)).context("The download failed")?;

    let actual = sha256_file(&download)?;
    if !actual.eq_ignore_ascii_case(archive.sha256.trim()) {
        bail!(
            "The download's checksum does not match the catalog (expected {}, got {actual}). \
             Nothing was installed.",
            archive.sha256.trim()
        );
    }

    let unpacked = staging.path().join("unpacked");
    std::fs::create_dir(&unpacked)?;
    // bsdtar refuses absolute paths and `..` in an archive unless told otherwise.
    let out = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(&download)
        .arg("-C")
        .arg(&unpacked)
        .output()
        .context("running tar")?;
    if !out.status.success() {
        bail!(
            "The archive could not be unpacked: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let (id, name, version) = read_header(&unpacked).context("The archive has no manifest")?;
    if id != entry.id {
        bail!(
            "The archive holds the extension {id}, not {}. Nothing was installed.",
            entry.id
        );
    }
    let editors = manifest::load_extension(&unpacked)
        .context("The extension in the archive can't run on this Mac")?;
    if editors.is_empty() {
        bail!("The extension in the archive has no editors.");
    }

    let target = dir
        .join(safe_component(&id)?)
        .join(safe_component(&version)?);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if target.exists() {
        std::fs::remove_dir_all(&target)
            .with_context(|| format!("replacing {}", target.display()))?;
    }
    std::fs::rename(&unpacked, &target)
        .with_context(|| format!("moving the extension to {}", target.display()))?;
    Ok(Installed {
        id,
        name,
        version,
        folder: target,
    })
}

/// An id or version is used as a folder name, so it must be one plain path component: letters,
/// digits, `.`, `-`, `_` and `+`, not starting with a dot.
fn safe_component(name: &str) -> Result<&str> {
    let plain = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'));
    if name.is_empty() || name.starts_with('.') || !plain || name.len() > 64 {
        bail!("{name:?} can't be the name of an extension's folder.");
    }
    Ok(name)
}

/// Removes every installed version of `id` from `dir`.
pub fn remove(dir: &Path, id: &str) -> Result<()> {
    let folder = dir.join(safe_component(id)?);
    if folder.exists() {
        std::fs::remove_dir_all(&folder)
            .with_context(|| format!("removing {}", folder.display()))?;
    }
    Ok(())
}

/// A human size: "4.8 MB".
pub fn human_size(bytes: u64) -> String {
    const MB: f64 = 1_000_000.0;
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
/// A packed extension `id` at `version`, as `package-extensions.sh` makes it, and the catalog
/// that lists it. `exe` false leaves the executable out.
pub(crate) fn packed_for_tests(dir: &Path, id: &str, version: &str, exe: bool) -> Catalog {
    packed_with_selector_for_tests(dir, id, version, exe, &["*.xlsx", "*.csv"])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
/// [`packed_for_tests`] for an extension that opens the files `selector` matches.
pub(crate) fn packed_with_selector_for_tests(
    dir: &Path,
    id: &str,
    version: &str,
    exe: bool,
    selector: &[&str],
) -> Catalog {
    let selector_json = serde_json::to_string(selector).unwrap();
    let src = dir.join(format!("src-{id}"));
    std::fs::create_dir_all(src.join("bin")).unwrap();
    std::fs::write(
        src.join(MANIFEST),
        format!(
            r#"{{"id":"{id}","name":"Grid","version":"{version}","marginApi":1,
            "contributes":{{"fileEditors":[{{"id":"sheet","label":"Grid","selector":{selector_json},
                "create":[{{"label":"Spreadsheet","extension":"xlsx","init":"empty"}}],
            "executable":{{"macos-arm64":"bin/{id}-margin"}}}}]}}}}"#
        ),
    )
    .unwrap();
    if exe {
        std::fs::write(src.join(format!("bin/{id}-margin")), b"#!/bin/sh\n").unwrap();
    }
    let out = dir.join("catalog");
    std::fs::create_dir_all(&out).unwrap();
    let archive = out.join(format!("{id}-{version}.tar.gz"));
    let status = Command::new("/usr/bin/tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&src)
        .arg(".")
        .status()
        .unwrap();
    assert!(status.success());
    let index = serde_json::json!({
        "extensions": [{
            "id": id, "name": "Grid", "version": version, "description": "Sheets",
            "selector": selector,
            "create": [{"label": "Spreadsheet", "extension": "xlsx"}],
            "platforms": {"macos-arm64": {
                "url": format!("{id}-{version}.tar.gz"),
                "sha256": sha256_file(&archive).unwrap(),
                "size": std::fs::metadata(&archive).unwrap().len(),
            }},
        }, {
            "id": "intel-only", "name": "Old", "version": "1.0.0", "selector": ["*.old"],
            "platforms": {"macos-x64": {"url": "x.tar.gz", "sha256": "00"}},
        }]
    });
    let index_path = out.join("index.json");
    std::fs::write(&index_path, serde_json::to_vec(&index).unwrap()).unwrap();
    Catalog::fetch(&file_url(&index_path)).unwrap()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn packed(dir: &Path, id: &str, version: &str, exe: bool) -> Catalog {
        packed_for_tests(dir, id, version, exe)
    }

    #[test]
    fn reads_the_catalog_and_finds_the_extension_for_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = packed(dir.path(), "gridcraft", "0.20.0", true);
        // Only extensions with a build for this Mac are kept.
        assert_eq!(catalog.extensions.len(), 1);
        let entry = catalog.for_path(Path::new("/a/Budget.XLSX")).unwrap();
        assert_eq!(entry.id, "gridcraft");
        assert!(catalog.for_path(Path::new("/a/b.csv")).is_some());
        assert!(catalog.for_path(Path::new("/a/b.old")).is_none());
        assert!(catalog.for_path(Path::new("/a/b.md")).is_none());
        assert_eq!(
            entry.create,
            vec![CatalogCreate {
                label: "Spreadsheet".into(),
                extension: "xlsx".into()
            }]
        );
        assert!(
            catalog
                .resolve("gridcraft-0.20.0.tar.gz")
                .ends_with("/catalog/gridcraft-0.20.0.tar.gz")
        );
        assert_eq!(
            catalog.resolve("https://x.dev/a.tar.gz"),
            "https://x.dev/a.tar.gz"
        );
    }

    #[test]
    fn installs_into_id_and_version_and_lists_it() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = packed(dir.path(), "gridcraft", "0.20.0", true);
        let installs = dir.path().join("support/extensions");
        assert!(installed(&installs).is_empty());
        let done = install(&catalog, &catalog.extensions[0], &installs).unwrap();
        assert_eq!(done.folder, installs.join("gridcraft/0.20.0"));
        assert!(done.folder.join("bin/gridcraft-margin").is_file());
        assert_eq!(installed(&installs), vec![done.clone()]);
        // Nothing is left of the temporary folder.
        let names: Vec<String> = std::fs::read_dir(&installs)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["gridcraft"]);
        remove(&installs, "gridcraft").unwrap();
        assert!(installed(&installs).is_empty());
    }

    #[test]
    fn a_wrong_checksum_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut catalog = packed(dir.path(), "gridcraft", "0.20.0", true);
        let entry = &mut catalog.extensions[0];
        if let Some(archive) = entry.platforms.get_mut(PLATFORM) {
            archive.sha256 = "0".repeat(64);
        }
        let entry = catalog.extensions[0].clone();
        let installs = dir.path().join("support/extensions");
        let err = install(&catalog, &entry, &installs).unwrap_err();
        assert!(format!("{err:#}").contains("checksum"), "{err:#}");
        assert!(installed(&installs).is_empty());
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);
    }

    #[test]
    fn a_missing_executable_or_a_bad_archive_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = packed(dir.path(), "gridcraft", "0.20.0", false);
        let installs = dir.path().join("support/extensions");
        let err = install(&catalog, &catalog.extensions[0], &installs).unwrap_err();
        assert!(format!("{err:#}").contains("missing"), "{err:#}");
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);

        // Not a tar.gz, with a matching checksum.
        let archive = dir.path().join("catalog/gridcraft-0.20.0.tar.gz");
        std::fs::write(&archive, b"not an archive").unwrap();
        let mut catalog = catalog;
        if let Some(a) = catalog.extensions[0].platforms.get_mut(PLATFORM) {
            a.sha256 = sha256_file(&archive).unwrap();
        }
        let err = install(&catalog, &catalog.extensions[0], &installs).unwrap_err();
        assert!(format!("{err:#}").contains("unpacked"), "{err:#}");
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);
    }

    #[test]
    fn the_highest_version_wins_and_partial_installs_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let installs = dir.path().join("ext");
        for version in ["0.9.0", "0.10.0"] {
            let folder = installs.join("gridcraft").join(version);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join(MANIFEST),
                format!(r#"{{"id":"gridcraft","name":"GridCraft","version":"{version}"}}"#),
            )
            .unwrap();
        }
        std::fs::create_dir_all(installs.join(".install-x-123/unpacked")).unwrap();
        let found = installed(&installs);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].version, "0.10.0");
    }

    #[test]
    fn ids_and_versions_must_be_plain_folder_names() {
        for bad in ["", "..", ".hidden", "a/b", "a\\b", "x y", "é"] {
            assert!(safe_component(bad).is_err(), "{bad:?}");
        }
        for good in ["figcraft", "0.21.0", "1.0.0-beta+3", "word_craft"] {
            assert!(safe_component(good).is_ok(), "{good:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(remove(dir.path(), "..").is_err());
        assert!(fetch("http://example.com/index.json", None).is_err());
    }

    #[test]
    fn file_urls_round_trip() {
        let path = Path::new("/Users/me/My Files/dist/catalog/index.json");
        let url = file_url(path);
        assert_eq!(url, "file:///Users/me/My%20Files/dist/catalog/index.json");
        assert_eq!(file_path(&url).unwrap(), path);
        assert_eq!(human_size(4_800_000), "4.8 MB");
        assert_eq!(human_size(1_500), "2 KB");
    }
}
