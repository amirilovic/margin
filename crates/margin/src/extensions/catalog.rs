//! The extension catalog and installs (`designs/PROTOCOL.md`, "Catalog").
//!
//! The catalog is one `index.json`, read from the first of a list of addresses that answers
//! (the settings' `catalog_url` alone, else GitHub and then the folder next to the app). It lists each extension with the
//! files it opens, the files it creates, and per platform an archive and its sha256. Installed
//! extensions live in `<support dir>/extensions/<id>/<version>/`.
//!
//! Only the catalog's URL and the archive URLs in it are ever fetched. `file://` URLs are read
//! from disk; `https://` URLs go through `/usr/bin/curl`. Plain `http://` is refused: the
//! checksums come from the catalog, so a catalog anyone on the network can change proves nothing.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use super::manifest::{self, ANY_PLATFORM, ExtensionType, MANIFEST, PLATFORM};
use crate::file_types::FileTypeDecl;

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
    /// `component`, `web` or `surface` (the default).
    #[serde(default, rename = "type")]
    pub kind: ExtensionType,
    /// The host contract the extension needs. Margin skips an entry it does not speak.
    #[serde(default)]
    pub margin_api: Option<u32>,
    /// One of the default extensions, which ship inside the app.
    #[serde(default)]
    pub bundled: bool,
    /// The selectors of every file editor in the extension, for example `*.xlsx`.
    #[serde(default)]
    pub selector: Vec<String>,
    /// The file types it creates, for the "+" menu's "More".
    #[serde(default)]
    pub create: Vec<CatalogCreate>,
    /// The badge and chip of its file types, from the manifest's `contributes.fileTypes`. An
    /// older catalog has none, and its types get the neutral badge.
    #[serde(default)]
    pub file_types: Vec<FileTypeDecl>,
    /// By platform key, for example `macos-arm64`.
    #[serde(default)]
    pub platforms: HashMap<String, Archive>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CatalogCreate {
    pub label: String,
    pub extension: String,
    /// The submenu the entry sits in. A catalog extension's entries all sit under "More".
    #[serde(default)]
    pub group: Option<String>,
    /// The manifest's `order` for the entry, when it gives one.
    #[serde(default)]
    pub order: Option<i32>,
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
    /// The archive for this Mac, if the catalog has one. A component or web extension has one
    /// archive for every platform, under the key `any`.
    pub fn archive(&self) -> Option<&Archive> {
        match self.kind {
            ExtensionType::Surface => self.platforms.get(PLATFORM),
            _ => self
                .platforms
                .get(ANY_PLATFORM)
                .or_else(|| self.platforms.get(PLATFORM)),
        }
    }

    /// Whether this Margin speaks the host contract the entry needs.
    pub fn is_supported(&self) -> bool {
        self.margin_api
            .is_none_or(|api| manifest::MARGIN_API.contains(&api))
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
        Self::fetch_via(&Curl, url)
    }

    /// Reads the catalog at the first of `urls` that answers and parses. Its `url` is that
    /// address, so archives come from the same place. Every failure is logged; when all fail, the
    /// error names each address and why it failed.
    pub fn fetch_first(urls: &[String]) -> Result<Self> {
        Self::fetch_first_via(&Curl, urls)
    }

    pub(crate) fn fetch_first_via(transport: &dyn Transport, urls: &[String]) -> Result<Self> {
        let mut failures: Vec<String> = Vec::new();
        for url in urls {
            match Self::fetch_via(transport, url) {
                Ok(catalog) => return Ok(catalog),
                Err(err) => {
                    log::info!("catalog at {url} did not load: {err:#}");
                    failures.push(format!("{url}: {}", err.root_cause()));
                }
            }
        }
        if failures.is_empty() {
            bail!("there is no catalog address to read");
        }
        bail!("{}", failures.join("; "))
    }

    pub(crate) fn fetch_via(transport: &dyn Transport, url: &str) -> Result<Self> {
        let bytes = read_url(transport, url, INDEX_TIMEOUT_SECS)
            .with_context(|| format!("reading the catalog at {url}"))?;
        let mut catalog: Catalog = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing the catalog at {url}"))?;
        catalog.url = url.to_string();
        // An extension without a build for this Mac can't be installed here, and one whose id
        // or version can't be a folder name can't be installed at all.
        catalog.extensions.retain(|e| {
            let usable = e.archive().is_some()
                && e.is_supported()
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

/// Where the default catalog is: the `index.json` the publish job uploads to the `extensions`
/// release.
pub const GITHUB_CATALOG_URL: &str =
    // core-names: allow the core's own data file names
    "https://github.com/amirilovic/margin/releases/download/extensions/index.json";
// core-names: end

/// The catalog addresses Margin reads, in order, when the settings name none.
pub fn default_urls() -> Vec<String> {
    let exe = std::env::current_exe().ok();
    // core-names: allow the core's own data file names
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dist/catalog/index.json");
    // core-names: end
    default_urls_for(exe.as_deref(), &source, |p| p.is_file())
}

/// [`default_urls`] for the executable at `exe`, the source tree's `dist/catalog/index.json` at
/// `source`, and `exists`. From a `.app` bundle: GitHub, then `catalog/index.json` next to the
/// app when it exists. Outside a bundle with `source` present: that file alone, so a development
/// build never asks GitHub. Otherwise GitHub alone.
pub(crate) fn default_urls_for(
    exe: Option<&Path>,
    source: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Vec<String> {
    let local = |path: &Path| {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        file_url(&path)
    };
    // <dist>/Margin.app/Contents/MacOS/margin, or <dist>\Margin\margin.exe
    let next_to_app = exe.and_then(super::layout::catalog_next_to_app);
    match next_to_app {
        Some(next_to_app) => {
            let mut urls = vec![GITHUB_CATALOG_URL.to_string()];
            if exists(&next_to_app) {
                urls.push(local(&next_to_app));
            }
            urls
        }
        None if exists(source) => vec![local(source)],
        None => vec![GITHUB_CATALOG_URL.to_string()],
    }
}

/// `path` as a `file://` URL. Characters a URL path can't hold are percent-encoded.
pub fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in super::layout::url_path(path).bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            // The drive letter's colon in `/C:/Users`.
            b':' if cfg!(windows) => url.push(':'),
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
    Some(super::layout::path_from_url_path(
        &String::from_utf8(out).ok()?,
    ))
}

/// A short limit for reading `index.json`, so a dead network falls back to the next address soon.
const INDEX_TIMEOUT_SECS: u32 = 30;
/// The limit for an archive.
const ARCHIVE_TIMEOUT_SECS: u32 = 600;

/// How `https://` URLs are read. Production uses [`Curl`] only; tests give their own to serve
/// bytes or an error without the network.
pub(crate) trait Transport: Sync {
    /// The bytes at `url`, within `max_secs`.
    fn read(&self, url: &str, max_secs: u32) -> Result<Vec<u8>>;
    /// Writes the bytes at `url` to `to`, counting them in `progress` and stopping when it is
    /// cancelled.
    fn download(&self, url: &str, to: &Path, progress: &Progress) -> Result<()>;
}

/// `/usr/bin/curl`.
pub(crate) struct Curl;

impl Transport for Curl {
    fn read(&self, url: &str, max_secs: u32) -> Result<Vec<u8>> {
        #[cfg(test)]
        if let Some(result) = tests_hook::read(url) {
            return result;
        }
        let out = curl(url, max_secs)?
            .arg("--")
            .arg(url)
            .output()
            .context("running curl")?;
        if !out.status.success() {
            bail!(
                "downloading {url} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }

    fn download(&self, url: &str, to: &Path, progress: &Progress) -> Result<()> {
        #[cfg(test)]
        if let Some(result) = tests_hook::read(url) {
            std::fs::write(to, result?).context("writing the test download")?;
            progress.check()?;
            return Ok(());
        }
        download_with_curl(url, to, progress)
    }
}

/// The bytes at `url`: from disk for `file://`, else through `transport`.
pub(crate) fn read_url(transport: &dyn Transport, url: &str, max_secs: u32) -> Result<Vec<u8>> {
    if let Some(path) = file_path(url) {
        return std::fs::read(&path).with_context(|| format!("reading {}", path.display()));
    }
    transport.read(url, max_secs)
}

/// curl for an `https://` URL, which refuses everything else, redirects included.
fn curl(url: &str, max_secs: u32) -> Result<Command> {
    if !url.starts_with("https://") {
        bail!("Margin reads only file:// and https:// URLs, not {url}");
    }
    let mut curl = Command::new(super::layout::curl());
    curl.args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args([
            "--max-time",
            &max_secs.to_string(),
            "--connect-timeout",
            "20",
        ]);
    Ok(curl)
}

/// How far a download is, and whether the person cancelled it. Shared between the install
/// running in the background and the views that show it.
#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes written so far.
    pub done: AtomicU64,
    /// The archive's size from the catalog, when it gives one.
    pub total: Option<u64>,
    cancelled: AtomicBool,
    /// At most this many bytes a second, for tests and captures that need to see a download
    /// in progress. `None` is as fast as the disk or network goes.
    pub limit: Option<u64>,
}

/// The message of the error an install ends with when the person cancels it.
pub const CANCELLED: &str = "Cancelled";

impl Progress {
    pub fn new(total: Option<u64>, limit: Option<u64>) -> Arc<Self> {
        Arc::new(Self {
            total,
            limit,
            ..Self::default()
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn done(&self) -> u64 {
        self.done.load(Ordering::SeqCst)
    }

    fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            bail!(CANCELLED);
        }
        Ok(())
    }
}

/// Whether `err` is the person cancelling, not a failure.
pub fn is_cancelled(err: &anyhow::Error) -> bool {
    err.chain().any(|e| e.to_string() == CANCELLED)
}

/// Writes the bytes at `url` to `to`, counting them in `progress` and stopping when it is
/// cancelled.
pub(crate) fn download(
    transport: &dyn Transport,
    url: &str,
    to: &Path,
    progress: &Progress,
) -> Result<()> {
    if let Some(path) = file_path(url) {
        let mut from =
            std::fs::File::open(&path).with_context(|| format!("reading {}", path.display()))?;
        let mut out =
            std::fs::File::create(to).with_context(|| format!("writing {}", to.display()))?;
        let started = Instant::now();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            progress.check()?;
            let n = from
                .read(&mut buf)
                .with_context(|| format!("reading {}", path.display()))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .with_context(|| format!("writing {}", to.display()))?;
            let done = progress.done.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
            if let Some(limit) = progress.limit.filter(|l| *l > 0) {
                let due = Duration::from_secs_f64(done as f64 / limit as f64);
                if let Some(wait) = due.checked_sub(started.elapsed()) {
                    std::thread::sleep(wait);
                }
            }
        }
        return Ok(());
    }
    transport.download(url, to, progress)
}

/// [`download`] of an `https://` URL through curl.
fn download_with_curl(url: &str, to: &Path, progress: &Progress) -> Result<()> {
    let mut child = curl(url, ARCHIVE_TIMEOUT_SECS)?
        .arg("--output")
        .arg(to)
        .arg("--")
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running curl")?;
    // curl writes the file as it downloads; its size is the progress.
    let status = loop {
        if progress.is_cancelled() {
            child.kill().ok();
            child.wait().ok();
            bail!(CANCELLED);
        }
        if let Some(status) = child.try_wait().context("waiting for curl")? {
            break status;
        }
        if let Ok(meta) = std::fs::metadata(to) {
            progress.done.store(meta.len(), Ordering::SeqCst);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        let mut err = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            stderr.read_to_string(&mut err).ok();
        }
        bail!("downloading {url} failed: {}", err.trim());
    }
    if let Ok(meta) = std::fs::metadata(to) {
        progress.done.store(meta.len(), Ordering::SeqCst);
    }
    Ok(())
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
    /// Bytes the folder takes on disk.
    pub size: u64,
    /// The folder is inside the app (`Contents/Resources/extensions`), not the support folder.
    pub bundled: bool,
}

/// The bytes the files under `path` take, symlinks not followed.
pub fn folder_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| folder_size(&e.path()))
                .sum()
        })
        .unwrap_or(0)
}

/// Every extension installed in `dir` (`<support dir>/extensions`), one version each: the
/// highest one there. Folders that are not a version with a manifest, such as an install still
/// unpacking, are skipped.
pub fn installed(dir: &Path) -> Vec<Installed> {
    installed_in(dir, false)
}

/// [`installed`] for the folder of default extensions inside the app.
pub fn bundled(dir: &Path) -> Vec<Installed> {
    installed_in(dir, true)
}

fn installed_in(dir: &Path, bundled: bool) -> Vec<Installed> {
    let mut best: Vec<Installed> = Vec::new();
    for ext in all_versions(dir, bundled) {
        match best
            .iter_mut()
            .find(|b| b.folder.parent() == ext.folder.parent())
        {
            Some(b) => {
                if compare_versions(&ext.version, &b.version).is_gt() {
                    *b = ext;
                }
            }
            None => best.push(ext),
        }
    }
    best
}

/// Every version of every extension in `dir`, one entry per `<id>/<version>` folder with a
/// readable manifest. Folders that are not a version with a manifest, such as an install still
/// unpacking, are skipped.
pub fn all_versions(dir: &Path, bundled: bool) -> Vec<Installed> {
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
        let mut folders: Vec<PathBuf> = versions
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| !is_hidden(p) && p.join(MANIFEST).is_file())
            .collect();
        folders.sort_by(|a, b| compare_versions(&dir_name(a), &dir_name(b)));
        for folder in folders {
            match read_header(&folder) {
                Ok((id, name, version)) => found.push(Installed {
                    id,
                    name,
                    version,
                    size: folder_size(&folder),
                    folder,
                    bundled,
                }),
                Err(err) => log::warn!("skipping {}: {err:#}", folder.display()),
            }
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

/// Compares versions number by number, so 0.10.0 is above 0.9.0, and 0.21 equals 0.21.0. A
/// pre-release (`1.0.0-beta`) is below its release; build metadata (`+3`) is ignored.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |v: &str| -> (Vec<u64>, Option<String>) {
        let v = v.trim().trim_start_matches('v');
        let v = v.split('+').next().unwrap_or(v);
        let (core, pre) = match v.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (v, None),
        };
        let mut nums: Vec<u64> = core.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        while nums.len() > 1 && nums.last() == Some(&0) {
            nums.pop();
        }
        (nums, pre)
    };
    let (an, ap) = split(a);
    let (bn, bp) = split(b);
    an.cmp(&bn).then_with(|| match (ap, bp) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => compare_versions(&a, &b).then_with(|| a.cmp(&b)),
    })
}

/// Whether `candidate` is a newer version than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare_versions(candidate, current) == std::cmp::Ordering::Greater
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
    install_with(catalog, entry, dir, &Progress::default())
}

/// [`install`], counting the download in `progress` and stopping, with nothing installed, when
/// it is cancelled. Cancelling is checked up to the moment the folder moves into place.
pub fn install_with(
    catalog: &Catalog,
    entry: &CatalogEntry,
    dir: &Path,
    progress: &Progress,
) -> Result<Installed> {
    install_via(&Curl, catalog, entry, dir, progress)
}

pub(crate) fn install_via(
    transport: &dyn Transport,
    catalog: &Catalog,
    entry: &CatalogEntry,
    dir: &Path,
    progress: &Progress,
) -> Result<Installed> {
    let archive = entry
        .archive()
        .with_context(|| format!("{} has no build for this system ({PLATFORM})", entry.name))?;
    safe_component(&entry.id)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let staging = tempfile::Builder::new()
        .prefix(&format!(".install-{}-", entry.id))
        .tempdir_in(dir)
        .with_context(|| format!("creating a temporary folder in {}", dir.display()))?;
    let archive_path = staging.path().join("archive.tar.gz");
    let url = catalog.resolve(&archive.url);
    download(transport, &url, &archive_path, progress).map_err(|err| {
        if is_cancelled(&err) {
            err
        } else {
            err.context("The download failed")
        }
    })?;
    progress.check()?;

    let actual = sha256_file(&archive_path)?;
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
    let out = Command::new(super::layout::tar())
        .arg("-xzf")
        .arg(&archive_path)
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

    progress.check()?;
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
        size: folder_size(&target),
        folder: target,
        bundled: false,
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

/// Removes every installed version of `id` but `keep`, after an update. Returns the versions
/// it removed.
pub fn remove_other_versions(dir: &Path, id: &str, keep: &str) -> Result<Vec<String>> {
    let folder = dir.join(safe_component(id)?);
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(&folder) else {
        return Ok(removed);
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let name = dir_name(&path);
        if name == keep || !path.is_dir() {
            continue;
        }
        std::fs::remove_dir_all(&path).with_context(|| format!("removing {}", path.display()))?;
        removed.push(name);
    }
    removed.sort_by(|a, b| compare_versions(a, b));
    Ok(removed)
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
pub(crate) mod tests_hook {
    //! Lets a test serve one `https://` URL to the real curl path, for code that reaches the
    //! network through the host. Keyed by URL, so tests running in parallel use their own.
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};

    use anyhow::Result;

    type Serve = Arc<dyn Fn() -> Result<Vec<u8>> + Send + Sync>;

    static SERVED: LazyLock<Mutex<HashMap<String, Serve>>> = LazyLock::new(Default::default);

    pub(crate) fn serve(url: &str, serve: impl Fn() -> Result<Vec<u8>> + Send + Sync + 'static) {
        if let Ok(mut served) = SERVED.lock() {
            served.insert(url.to_string(), Arc::new(serve));
        }
    }

    pub(super) fn read(url: &str) -> Option<Result<Vec<u8>>> {
        let serve = SERVED.lock().ok()?.get(url).cloned()?;
        Some(serve())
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
            "executable":{{"{PLATFORM}":"bin/{id}-margin"}}}}]}}}}"#
        ),
    )
    .unwrap();
    if exe {
        std::fs::write(src.join(format!("bin/{id}-margin")), b"#!/bin/sh\n").unwrap();
    }
    let out = dir.join("catalog");
    std::fs::create_dir_all(&out).unwrap();
    let archive = out.join(format!("{id}-{version}.tar.gz"));
    let status = Command::new(super::layout::tar())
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
            "platforms": {(PLATFORM): {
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
                extension: "xlsx".into(),
                group: None,
                order: None,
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
    fn an_entry_with_only_a_mac_archive_is_listed_on_a_mac_and_nowhere_else() {
        // FilmCraft is published for macos-arm64 only: its entry has no windows-x64 or linux-x64
        // archive, and the other extensions' entries have all three.
        let dir = tempfile::tempdir().unwrap();
        let index = serde_json::json!({
            "extensions": [{
                "id": "filmcraft", "name": "FilmCraft", "version": "0.1.0",
                "selector": ["*.mp4", "*.fcproj"],
                "platforms": {"macos-arm64": {"url": "filmcraft.tar.gz", "sha256": "00", "size": 1}},
            }, {
                "id": "gridcraft", "name": "Grid", "version": "1.0.0", "selector": ["*.xlsx"],
                "platforms": {
                    "macos-arm64": {"url": "g-mac.tar.gz", "sha256": "00", "size": 1},
                    "windows-x64": {"url": "g-win.tar.gz", "sha256": "00", "size": 1},
                    "linux-x64": {"url": "g-linux.tar.gz", "sha256": "00", "size": 1},
                },
            }]
        });
        let path = dir.path().join("index.json");
        std::fs::write(&path, serde_json::to_vec(&index).unwrap()).unwrap();
        let catalog = Catalog::fetch(&file_url(&path)).unwrap();
        let film = catalog.get("filmcraft");
        if PLATFORM == "macos-arm64" {
            let film = film.unwrap();
            assert_eq!(film.archive().unwrap().url, "filmcraft.tar.gz");
            assert!(catalog.for_path(Path::new("/a/clip.MP4")).is_some());
            assert!(catalog.for_path(Path::new("/a/clip.fcproj")).is_some());
        } else {
            assert!(film.is_none());
            assert!(catalog.for_path(Path::new("/a/clip.fcproj")).is_none());
        }
        assert!(catalog.get("gridcraft").unwrap().archive().is_some());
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
        assert!(Catalog::fetch("http://example.com/index.json").is_err());
    }

    #[test]
    fn versions_compare_by_number() {
        use std::cmp::Ordering::*;
        for (a, b, order) in [
            ("0.21.1", "0.21.0", Greater),
            ("0.10.0", "0.9.0", Greater),
            ("1.0.0", "0.99.99", Greater),
            ("0.21", "0.21.0", Equal),
            ("v1.2.0", "1.2.0", Equal),
            ("1.0.0+3", "1.0.0", Equal),
            ("1.0.0-beta", "1.0.0", Less),
            ("1.0.0-beta.2", "1.0.0-beta.10", Less),
            ("0.20.9", "0.21.0", Less),
        ] {
            assert_eq!(compare_versions(a, b), order, "{a} vs {b}");
        }
        assert!(is_newer("0.21.1", "0.21.0"));
        assert!(!is_newer("0.21.0", "0.21.0"));
        assert!(!is_newer("0.20.0", "0.21.0"));
    }

    #[test]
    fn an_update_replaces_the_version_folder() {
        let dir = tempfile::tempdir().unwrap();
        let installs = dir.path().join("support/extensions");
        let old_dir = dir.path().join("old");
        let old = packed(&old_dir, "gridcraft", "0.21.0", true);
        install(&old, &old.extensions[0], &installs).unwrap();
        let new_dir = dir.path().join("new");
        let new = packed(&new_dir, "gridcraft", "0.21.1", true);
        let progress = Progress::new(new.extensions[0].archive().and_then(|a| a.size), None);
        let done = install_with(&new, &new.extensions[0], &installs, &progress).unwrap();
        // The download was counted, to the archive's size.
        assert_eq!(Some(progress.done()), progress.total);
        assert_eq!(done.folder, installs.join("gridcraft/0.21.1"));
        assert!(done.size > 0);
        // Both are there until the old one is removed; the newer one is loaded.
        assert_eq!(installed(&installs)[0].version, "0.21.1");
        assert!(installs.join("gridcraft/0.21.0").is_dir());
        assert_eq!(
            remove_other_versions(&installs, "gridcraft", "0.21.1").unwrap(),
            vec!["0.21.0".to_string()]
        );
        assert!(!installs.join("gridcraft/0.21.0").exists());
        assert_eq!(installed(&installs), vec![done]);
    }

    #[test]
    fn a_cancelled_install_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let catalog = packed(dir.path(), "gridcraft", "0.20.0", true);
        let installs = dir.path().join("support/extensions");
        let progress = Progress::new(None, None);
        progress.cancel();
        let err = install_with(&catalog, &catalog.extensions[0], &installs, &progress).unwrap_err();
        assert!(is_cancelled(&err), "{err:#}");
        assert!(installed(&installs).is_empty());
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);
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

    /// Serves the files of `dir/catalog` under `base`, and 404 for everything else, noting each
    /// URL it was asked for.
    struct Stub {
        base: String,
        dir: PathBuf,
        asked: std::sync::Mutex<Vec<String>>,
        /// Replaces the archive's bytes.
        archive: Option<Vec<u8>>,
    }

    impl Stub {
        fn new(base: &str, dir: &Path) -> Self {
            Self {
                base: base.to_string(),
                dir: dir.join("catalog"),
                asked: Default::default(),
                archive: None,
            }
        }

        fn serve(&self, url: &str) -> Result<Vec<u8>> {
            self.asked.lock().unwrap().push(url.to_string());
            let name = url.strip_prefix(&self.base).with_context(|| {
                format!("downloading {url} failed: The requested URL returned error: 404")
            })?;
            if name != "index.json"
                && let Some(bytes) = &self.archive
            {
                return Ok(bytes.clone());
            }
            Ok(std::fs::read(self.dir.join(name))?)
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Transport for Stub {
        fn read(&self, url: &str, _max_secs: u32) -> Result<Vec<u8>> {
            self.serve(url)
        }

        fn download(&self, url: &str, to: &Path, progress: &Progress) -> Result<()> {
            let bytes = self.serve(url)?;
            progress.done.store(bytes.len() as u64, Ordering::SeqCst);
            std::fs::write(to, bytes)?;
            Ok(())
        }
    }

    const GITHUB_BASE: &str = "https://github.com/amirilovic/margin/releases/download/extensions/";

    #[test]
    fn installs_from_the_github_release_and_checks_the_checksum() {
        let dir = tempfile::tempdir().unwrap();
        packed(dir.path(), "gridcraft", "0.20.0", true);
        let stub = Stub::new(GITHUB_BASE, dir.path());
        let catalog = Catalog::fetch_first_via(&stub, &[GITHUB_CATALOG_URL.to_string()]).unwrap();
        assert_eq!(catalog.url, GITHUB_CATALOG_URL);
        let installs = dir.path().join("support/extensions");
        let done = install_via(
            &stub,
            &catalog,
            &catalog.extensions[0],
            &installs,
            &Progress::default(),
        )
        .unwrap();
        assert_eq!(
            stub.asked(),
            vec![
                GITHUB_CATALOG_URL.to_string(),
                format!("{GITHUB_BASE}gridcraft-0.20.0.tar.gz"),
            ]
        );
        assert_eq!(done.folder, installs.join("gridcraft/0.20.0"));
        assert!(manifest::load_extension(&done.folder).is_ok_and(|e| !e.is_empty()));
        assert_eq!(installed(&installs), vec![done]);
    }

    #[test]
    fn a_wrong_archive_from_github_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        packed(dir.path(), "gridcraft", "0.20.0", true);
        let mut stub = Stub::new(GITHUB_BASE, dir.path());
        stub.archive = Some(b"not the archive in the catalog".to_vec());
        let catalog = Catalog::fetch_first_via(&stub, &[GITHUB_CATALOG_URL.to_string()]).unwrap();
        let installs = dir.path().join("support/extensions");
        let err = install_via(
            &stub,
            &catalog,
            &catalog.extensions[0],
            &installs,
            &Progress::default(),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("checksum"), "{err:#}");
        assert!(installed(&installs).is_empty());
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);
    }

    #[test]
    fn a_404_from_github_falls_back_to_the_local_folder() {
        let dir = tempfile::tempdir().unwrap();
        packed(dir.path(), "gridcraft", "0.20.0", true);
        let local = file_url(&dir.path().join("catalog/index.json"));
        // The stub serves nothing under GitHub's address.
        let stub = Stub::new("https://elsewhere.test/", dir.path());
        let urls = vec![GITHUB_CATALOG_URL.to_string(), local.clone()];
        let catalog = Catalog::fetch_first_via(&stub, &urls).unwrap();
        assert_eq!(catalog.url, local);
        assert_eq!(stub.asked(), vec![GITHUB_CATALOG_URL.to_string()]);
        let installs = dir.path().join("support/extensions");
        install_via(
            &stub,
            &catalog,
            &catalog.extensions[0],
            &installs,
            &Progress::default(),
        )
        .unwrap();
        assert_eq!(installed(&installs).len(), 1);
    }

    #[test]
    fn when_every_address_fails_the_error_names_each() {
        let dir = tempfile::tempdir().unwrap();
        let stub = Stub::new("https://elsewhere.test/", dir.path());
        let missing = file_url(&dir.path().join("none/index.json"));
        let err =
            Catalog::fetch_first_via(&stub, &[GITHUB_CATALOG_URL.to_string(), missing.clone()])
                .unwrap_err();
        let text = format!("{err:#}");
        assert!(
            text.contains(GITHUB_CATALOG_URL) && text.contains(&missing),
            "{text}"
        );
        assert!(text.contains("404"), "{text}");
        assert!(Catalog::fetch_first_via(&stub, &[]).is_err());
    }

    #[test]
    fn the_default_addresses_depend_on_where_margin_runs() {
        let github = vec![GITHUB_CATALOG_URL.to_string()];
        let source = Path::new("/src/margin/dist/catalog/index.json");
        let bundled = Path::new(if cfg!(any(windows, target_os = "linux")) {
            "/dist/Margin/margin.exe"
        } else {
            "/dist/Margin.app/Contents/MacOS/margin"
        });
        let next_to_app = Path::new("/dist/catalog/index.json");
        let has = |files: &[&Path]| {
            let files: Vec<PathBuf> = files.iter().map(|f| f.to_path_buf()).collect();
            move |p: &Path| files.iter().any(|f| f == p)
        };
        // From a bundle: GitHub, then the folder next to the app when it exists.
        assert_eq!(
            default_urls_for(Some(bundled), source, has(&[next_to_app])),
            vec![GITHUB_CATALOG_URL.to_string(), file_url(next_to_app)]
        );
        assert_eq!(
            default_urls_for(Some(bundled), source, has(&[source])),
            github
        );
        // Outside a bundle with the source tree's catalog: that file alone, no GitHub.
        let dev = Path::new("/src/margin/target/debug/margin");
        assert_eq!(
            default_urls_for(Some(dev), source, has(&[source])),
            vec![file_url(source)]
        );
        assert_eq!(default_urls_for(Some(dev), source, has(&[])), github);
        assert_eq!(default_urls_for(None, source, has(&[])), github);
    }

    #[test]
    fn a_component_or_web_entry_uses_the_any_archive_and_needs_a_known_api() {
        let entry: CatalogEntry = serde_json::from_str(
            r#"{"id":"html","name":"HTML","version":"1.0.0","type":"web","marginApi":2,
            "bundled":true,"selector":["*.html"],
            "platforms":{"any":{"url":"html-1.0.0-any.tar.gz","sha256":"00"}}}"#,
        )
        .unwrap();
        assert_eq!(entry.kind, ExtensionType::Web);
        assert!(entry.bundled && entry.is_supported());
        assert_eq!(entry.archive().unwrap().url, "html-1.0.0-any.tar.gz");
        // A surface entry has no `any` archive to use, and an unknown api is not supported.
        let mut surface = entry.clone();
        surface.kind = ExtensionType::Surface;
        assert!(surface.archive().is_none());
        let mut future = entry;
        future.margin_api = Some(9);
        assert!(!future.is_supported());
    }
}
