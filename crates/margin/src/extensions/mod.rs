//! Extension editors: native processes that draw into IOSurfaces Margin shows, speaking the
//! editor protocol (`designs/PROTOCOL.md`, crate `margin-editor-protocol`).
//!
//! - [`manifest`]: an extension's `margin-extension.json`.
//! - [`catalog`]: the catalog of extensions Margin can install, and installing them.
//! - [`process`]: one running process per editor type, serving every tab of that type.
//! - [`view`]: the tab's view, which shows frames and forwards input, IME and the file lifecycle.
//! - [`agent`]: the agent core's way in: the editor's MCP tools and its document as bytes.
//! - [`panels`]: the Open and Save panels an editor asks for, as sheets on Margin's window.

pub mod agent;
pub mod catalog;
pub mod import;
pub(crate) mod layout;
pub mod manifest;
pub mod panels;
pub mod process;
pub mod surface;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub(crate) mod tests;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use futures::FutureExt as _;
use futures::future::Shared;
use gpui::{App, Global, Task};

use catalog::{Catalog, CatalogEntry, Installed, Progress};
use manifest::FileEditor;
use process::ExtensionProcess;

use crate::file_types::FileTypes;
pub use view::{ExtensionView, ExtensionViewEvent};

/// The extensions that ship inside the app (`Margin.app/Contents/Resources/extensions` on macOS,
/// `extensions` next to `margin.exe` on Windows, `usr/share/margin/extensions` in an AppImage), or the folder `MARGIN_BUNDLED_EXTENSIONS_DIR`
/// names. `None` outside a package.
pub fn bundled_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MARGIN_BUNDLED_EXTENSIONS_DIR") {
        return Some(PathBuf::from(dir));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = layout::bundled_extensions_dir(&exe)?;
    dir.is_dir().then_some(dir)
}

/// The editors of every extension in `install_dir` and `bundled_dir`, the highest version of
/// each id. When the highest does not load, the next one does, and the error is returned for
/// the row. Extensions in `dev` are skipped.
#[allow(clippy::type_complexity)]
fn load_all(
    install_dir: &Path,
    bundled_dir: Option<&Path>,
    dev: &HashSet<String>,
) -> (
    Vec<Option<Arc<FileEditor>>>,
    Vec<Installed>,
    HashMap<String, String>,
) {
    let mut candidates = catalog::all_versions(install_dir, false);
    if let Some(dir) = bundled_dir {
        candidates.extend(catalog::all_versions(dir, true));
    }
    // Highest version first, the bundled one before an equal one in the support folder.
    candidates.sort_by(|a, b| {
        a.id.cmp(&b.id)
            .then_with(|| catalog::compare_versions(&b.version, &a.version))
            .then_with(|| b.bundled.cmp(&a.bundled))
    });
    let mut slots = Vec::new();
    let mut installed: Vec<Installed> = Vec::new();
    let mut errors = HashMap::new();
    for ext in candidates {
        if installed.iter().any(|i| i.id == ext.id) {
            continue;
        }
        if dev.contains(&ext.id) {
            log::info!(
                "{} {} is installed, but the development folder has it too and wins",
                ext.id,
                ext.version
            );
            continue;
        }
        match manifest::load_extension(&ext.folder) {
            Ok(editors) => {
                log::info!("installed extension {} {}", ext.id, ext.version);
                slots.extend(editors.into_iter().map(|e| Some(Arc::new(e))));
                installed.push(ext);
            }
            Err(err) => {
                log::warn!("skipping {}: {err:#}", ext.folder.display());
                errors.insert(ext.id.clone(), format!("{err:#}"));
            }
        }
    }
    // An error counts only when a lower version took over.
    errors.retain(|id, _| installed.iter().any(|i| &i.id == id));
    (slots, installed, errors)
}

/// An install in progress, which every caller can wait on. Fails with the message to show.
pub type InstallTask = Shared<Task<Result<(), String>>>;

/// How often Margin reads the catalog again in the background, to find updates.
pub const CATALOG_CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// A catalog read that finished less than this long ago is not repeated before `margin
/// extensions` lists or installs.
pub const CATALOG_FRESH_FOR: Duration = Duration::from_secs(60);

/// Where an install of a catalog extension stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallStatus {
    Installing,
    Failed(String),
}

/// The extension editors Margin knows and their running processes.
#[derive(Default)]
pub struct ExtensionHost {
    /// Every editor Margin has loaded, by the index [`crate::editors::EditorKind::Extension`]
    /// holds. A removed extension leaves `None`, so the other indices stay valid.
    slots: Vec<Option<Arc<FileEditor>>>,
    /// Extensions from the development folder, which win over installed ones.
    dev: HashSet<String>,
    /// Extensions installed in the support folder.
    installed: Vec<Installed>,
    /// `<support dir>/extensions`.
    install_dir: PathBuf,
    /// `Margin.app/Contents/Resources/extensions`: the default extensions that ship in the app.
    bundled_dir: Option<PathBuf>,
    /// Why a newer version in the support folder did not load, by extension id. The bundled
    /// version runs instead.
    load_errors: HashMap<String, String>,
    catalog: Option<Arc<Catalog>>,
    /// Where the catalog is read from, in order.
    catalog_urls: Vec<String>,
    /// Why the last read of the catalog failed, until one succeeds.
    catalog_error: Option<String>,
    /// The same error as `catalog_error`, without the sentence around it.
    catalog_failure: Option<String>,
    /// A catalog read is running.
    checking_catalog: bool,
    /// When the last read finished, whether it worked or not.
    catalog_checked_at: Option<Instant>,
    /// When the loaded catalog was read.
    catalog_read_at: Option<Instant>,
    /// The running read, which a command can wait for.
    catalog_read: Option<Shared<Task<()>>>,
    /// Installs that are running or failed, by extension id.
    status: HashMap<String, InstallStatus>,
    running_installs: HashMap<String, InstallTask>,
    /// How far each running install's download is, by extension id.
    progress: HashMap<String, Arc<Progress>>,
    /// Downloads go no faster than this many bytes a second. For tests and captures.
    download_limit: Option<u64>,
    /// Goes up whenever the editors, the catalog or an install's status change, so windows know
    /// to look at their tabs again.
    generation: u64,
    /// The badge and chip table, built for the generation it is stored with.
    file_types: Mutex<Option<(u64, Arc<FileTypes>)>>,
    /// By editor id.
    processes: HashMap<String, Arc<ExtensionProcess>>,
    next_doc: u64,
}

impl Global for ExtensionHost {}

impl ExtensionHost {
    /// Loads the extensions installed in `<support_dir>/extensions`, the default extensions in
    /// the app and those in `MARGIN_EXTENSIONS_DIR`, which win, then reads the catalog at
    /// the first of `catalog_urls` that answers.
    pub fn init(support_dir: &Path, catalog_urls: &[String], cx: &mut App) {
        Self::init_with_bundled(support_dir, bundled_dir().as_deref(), catalog_urls, cx);
    }

    /// [`Self::init`] with the folder of default extensions given.
    pub fn init_with_bundled(
        support_dir: &Path,
        bundled_dir: Option<&Path>,
        catalog_urls: &[String],
        cx: &mut App,
    ) {
        let install_dir = support_dir.join(catalog::INSTALL_DIR);
        let dev_editors = manifest::from_env();
        let dev: HashSet<String> = dev_editors.iter().map(|e| e.extension.clone()).collect();
        let (mut slots, installed, load_errors) = load_all(&install_dir, bundled_dir, &dev);
        slots.extend(dev_editors.into_iter().map(|e| Some(Arc::new(e))));
        crate::component::warm(slots.iter().flatten().cloned().collect());
        cx.set_global(Self {
            slots,
            dev,
            installed,
            install_dir,
            bundled_dir: bundled_dir.map(Path::to_path_buf),
            load_errors,
            catalog_urls: catalog_urls.to_vec(),
            ..Self::default()
        });
        crate::languages::sync(cx);
        drop(Self::load_catalog(catalog_urls.to_vec(), cx));
        // Read the catalog again once a day, so Settings › Extensions shows updates. Nothing is
        // updated without the person asking.
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(CATALOG_CHECK_EVERY).await;
                cx.update(Self::check_catalog);
            }
        })
        .detach();
    }

    /// Reads the catalog again from the URL it came from, unless a read is running. Settings
    /// calls this when it opens.
    pub fn check_catalog(cx: &mut App) {
        if !cx.has_global::<Self>() {
            return;
        }
        let host = Self::host(cx);
        if host.checking_catalog || host.catalog_urls.is_empty() {
            return;
        }
        let urls = host.catalog_urls.clone();
        drop(Self::load_catalog(urls, cx));
    }

    /// A task that is done when the catalog is as fresh as a command needs it: at once when
    /// there is no address to read, or when a read finished within [`CATALOG_FRESH_FOR`] (a
    /// `file://` address is read every time, it costs a disk read). It joins a read that is
    /// running, and otherwise starts one. The window never waits on it.
    pub fn fresh_catalog(cx: &mut App) -> Shared<Task<()>> {
        let ready = || Task::ready(()).shared();
        if !cx.has_global::<Self>() {
            return ready();
        }
        let host = Self::host(cx);
        if host.catalog_urls.is_empty() {
            return ready();
        }
        if host.checking_catalog
            && let Some(read) = &host.catalog_read
        {
            return read.clone();
        }
        let remote = host.catalog_urls.iter().any(|u| !u.starts_with("file://"));
        let fresh = host
            .catalog_checked_at
            .is_some_and(|at| at.elapsed() < CATALOG_FRESH_FOR);
        if remote && fresh {
            return ready();
        }
        let urls = host.catalog_urls.clone();
        Self::load_catalog(urls, cx)
    }

    /// How long ago the loaded catalog was read.
    pub fn catalog_age(cx: &App) -> Option<Duration> {
        let host = cx.try_global::<Self>()?;
        host.catalog.as_ref()?;
        host.catalog_read_at.map(|at| at.elapsed())
    }

    /// Why the last read failed, when a catalog from an earlier read is still in use.
    pub fn stale_catalog_error(cx: &App) -> Option<String> {
        let host = cx.try_global::<Self>()?;
        host.catalog.as_ref()?;
        host.catalog_failure.clone()
    }

    /// Makes the last read old enough that the next command reads again. For tests.
    #[cfg(test)]
    pub fn expire_catalog_for_tests(cx: &mut App) {
        Self::host(cx).catalog_checked_at = None;
    }

    /// Reads from `urls` again for a test, with the catalog it has kept.
    #[cfg(test)]
    pub fn set_catalog_urls_for_tests(urls: Vec<String>, cx: &mut App) {
        Self::host(cx).catalog_urls = urls;
    }

    /// Reads the catalog from `url` from now on, and reads it now.
    pub fn set_catalog_url(url: &str, cx: &mut App) {
        let urls = vec![url.to_string()];
        Self::host(cx).catalog_urls = urls.clone();
        drop(Self::load_catalog(urls, cx));
    }

    /// Whether a catalog read is running, and why the last one failed.
    pub fn catalog_state(cx: &App) -> (bool, Option<String>) {
        cx.try_global::<Self>()
            .map(|h| (h.checking_catalog, h.catalog_error.clone()))
            .unwrap_or_default()
    }

    /// Only the given editors, as if they came from the development folder. For tests.
    pub fn init_with(editors: Vec<FileEditor>, cx: &mut App) {
        cx.set_global(Self {
            dev: editors.iter().map(|e| e.extension.clone()).collect(),
            slots: editors.into_iter().map(|e| Some(Arc::new(e))).collect(),
            ..Self::default()
        });
        crate::languages::sync(cx);
    }

    /// Uses `catalog` and installs into `install_dir`. For tests: the catalog is not read again
    /// from its URL.
    pub fn set_catalog_for_tests(catalog: Catalog, install_dir: PathBuf, cx: &mut App) {
        let host = Self::host(cx);
        host.catalog_urls = Vec::new();
        host.catalog = Some(Arc::new(catalog));
        host.install_dir = install_dir;
        host.generation += 1;
    }

    /// Loads the extensions installed in `install_dir` and the default ones in `bundled_dir`, as
    /// [`Self::init`] does at start, and uses `catalog`. For tests.
    pub fn init_installed_for_tests(catalog: Catalog, install_dir: PathBuf, cx: &mut App) {
        Self::init_installed_with_bundled_for_tests(catalog, install_dir, None, cx);
    }

    /// [`Self::init_installed_for_tests`] with a folder of default extensions.
    pub fn init_installed_with_bundled_for_tests(
        catalog: Catalog,
        install_dir: PathBuf,
        bundled_dir: Option<PathBuf>,
        cx: &mut App,
    ) {
        let (slots, installed, load_errors) =
            load_all(&install_dir, bundled_dir.as_deref(), &HashSet::new());
        cx.set_global(Self {
            slots,
            installed,
            install_dir,
            bundled_dir,
            load_errors,
            ..Self::default()
        });
        Self::set_catalog_for_tests(catalog, Self::host(cx).install_dir.clone(), cx);
        crate::languages::sync(cx);
    }

    /// Downloads go no faster than `bytes_per_second`, so a test or capture sees one running.
    pub fn set_download_limit(bytes_per_second: Option<u64>, cx: &mut App) {
        Self::host(cx).download_limit = bytes_per_second;
    }

    /// Reads the catalog from the first of `urls` that answers: at once when every address is a
    /// `file://` URL, else in the background, so a slow network never holds up the window. The
    /// returned task is done when the read is.
    ///
    /// When the loaded catalog came from `urls[k]`, only `urls[..=k]` are tried, so an address
    /// that is down does not replace a newer list with an older one from a later address.
    fn load_catalog(urls: Vec<String>, cx: &mut App) -> Shared<Task<()>> {
        let host = Self::host(cx);
        host.checking_catalog = true;
        let urls = match host
            .catalog
            .as_ref()
            .and_then(|c| urls.iter().position(|u| *u == c.url))
        {
            Some(k) => urls[..=k].to_vec(),
            None => urls,
        };
        if urls.iter().all(|u| u.starts_with("file://")) {
            let catalog = Catalog::fetch_first(&urls);
            Self::catalog_loaded(catalog, cx);
            return Task::ready(()).shared();
        }
        let fetch = cx
            .background_executor()
            .spawn(async move { Catalog::fetch_first(&urls) });
        let read = cx
            .spawn(async move |cx| {
                let catalog = fetch.await;
                cx.update(|cx| Self::catalog_loaded(catalog, cx));
            })
            .shared();
        Self::host(cx).catalog_read = Some(read.clone());
        read
    }

    fn catalog_loaded(catalog: Result<Catalog>, cx: &mut App) {
        match catalog {
            Ok(catalog) => {
                log::info!(
                    "catalog at {}: {}",
                    catalog.url,
                    catalog
                        .extensions
                        .iter()
                        .map(|e| format!("{} {}", e.id, e.version))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let host = Self::host(cx);
                host.checking_catalog = false;
                host.catalog_read = None;
                host.catalog_checked_at = Some(Instant::now());
                host.catalog_read_at = host.catalog_checked_at;
                host.catalog_error = None;
                host.catalog_failure = None;
                host.catalog = Some(Arc::new(catalog));
                host.generation += 1;
            }
            Err(err) => {
                log::warn!("no extension catalog: {err:#}");
                let host = Self::host(cx);
                host.checking_catalog = false;
                host.catalog_read = None;
                host.catalog_checked_at = Some(Instant::now());
                host.catalog_failure = Some(err.to_string());
                host.catalog_error =
                    Some(format!("Margin can't load the extension catalog. {err}."));
                host.generation += 1;
            }
        }
    }

    fn host(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        cx.global_mut::<Self>()
    }

    /// Changes whenever the editors, the catalog or an install's status change.
    pub fn generation(cx: &App) -> u64 {
        cx.try_global::<Self>().map_or(0, |h| h.generation)
    }

    /// The badge and chip of every file type, from the loaded extensions, the catalog entries not
    /// installed and the core. Built again only when [`Self::generation`] has changed since the
    /// last call, so a caller that draws a tab pays for a lock and a reference count.
    pub fn file_types(cx: &App) -> Arc<FileTypes> {
        let Some(host) = cx.try_global::<Self>() else {
            return FileTypes::core();
        };
        let mut cached = host
            .file_types
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((generation, table)) = cached.as_ref()
            && *generation == host.generation
        {
            return table.clone();
        }
        let editors: Vec<Arc<FileEditor>> = Self::editors(cx).into_iter().map(|(_, e)| e).collect();
        let table = Arc::new(FileTypes::build(&editors, &Self::not_installed(cx)));
        *cached = Some((host.generation, table.clone()));
        table
    }

    /// The live extension editors, each with the index [`crate::editors::EditorKind::Extension`]
    /// holds. Installed ones come first and the development folder's last, so those win.
    pub fn editors(cx: &App) -> Vec<(usize, Arc<FileEditor>)> {
        let Some(host) = cx.try_global::<Self>() else {
            return Vec::new();
        };
        let mut live: Vec<(usize, Arc<FileEditor>)> = host
            .slots
            .iter()
            .enumerate()
            .filter_map(|(ix, e)| Some((ix, e.clone()?)))
            .collect();
        live.sort_by_key(|(ix, e)| (host.dev.contains(&e.extension), *ix));
        live
    }

    pub fn editor(index: usize, cx: &App) -> Option<Arc<FileEditor>> {
        cx.try_global::<Self>()?.slots.get(index)?.clone()
    }

    /// The loaded component editor that lays out the controls of the media view: the one
    /// whose world is `media-view`.
    pub fn media_editor(cx: &App) -> Option<Arc<FileEditor>> {
        let host = cx.try_global::<Self>()?;
        host.slots
            .iter()
            .flatten()
            .rev()
            .find(|e| {
                e.kind == manifest::ExtensionType::Component
                    && e.component
                        .as_ref()
                        .is_some_and(|c| c.world.starts_with("margin:ext/media-view@"))
            })
            .cloned()
    }

    /// Whether the editor `id` is still loaded (its extension was not removed).
    pub fn is_live(editor_id: &str, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|host| {
            host.slots
                .iter()
                .flatten()
                .any(|editor| editor.id == editor_id)
        })
    }

    /// Whether `editor` is the one loaded now for its id, and not one an update replaced.
    pub fn is_current(editor: &FileEditor, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|host| {
            host.slots
                .iter()
                .flatten()
                .any(|e| e.id == editor.id && e.executable == editor.executable)
        })
    }

    /// The editor loaded now with id `editor_id`.
    pub fn current_editor(editor_id: &str, cx: &App) -> Option<Arc<FileEditor>> {
        cx.try_global::<Self>()?
            .slots
            .iter()
            .flatten()
            .find(|e| e.id == editor_id)
            .cloned()
    }

    /// Whether extension `id` comes from the development folder.
    pub fn is_dev(id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|host| host.dev.contains(id))
    }

    /// Every loaded editor, including those of the development folder, for listing.
    pub fn loaded_editors(cx: &App) -> Vec<Arc<FileEditor>> {
        Self::editors(cx).into_iter().map(|(_, e)| e).collect()
    }

    /// The installed extensions the catalog has a newer version of, each with that entry.
    pub fn updates(cx: &App) -> Vec<(Installed, CatalogEntry)> {
        let Some(catalog) = Self::catalog(cx) else {
            return Vec::new();
        };
        Self::installed(cx)
            .into_iter()
            .filter(|i| !Self::is_dev(&i.id, cx))
            .filter_map(|i| {
                let entry = catalog.get(&i.id)?;
                catalog::is_newer(&entry.version, &i.version).then(|| (i, entry.clone()))
            })
            .collect()
    }

    /// Whether extension `id` has an editor loaded, installed or from the development folder.
    pub fn has_extension(id: &str, cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|host| host.slots.iter().flatten().any(|e| e.extension == id))
    }

    /// Why the newer version of extension `id` in the support folder did not load, when the
    /// bundled one runs instead.
    pub fn load_error(id: &str, cx: &App) -> Option<String> {
        cx.try_global::<Self>()?.load_errors.get(id).cloned()
    }

    /// The extensions that are installed or ship in the app (not those from the development
    /// folder).
    pub fn installed(cx: &App) -> Vec<Installed> {
        cx.try_global::<Self>()
            .map(|host| host.installed.clone())
            .unwrap_or_default()
    }

    pub fn catalog(cx: &App) -> Option<Arc<Catalog>> {
        cx.try_global::<Self>()?.catalog.clone()
    }

    /// The catalog extension that would open `path`, when no loaded editor does.
    pub fn catalog_entry_for(path: &Path, cx: &App) -> Option<CatalogEntry> {
        let catalog = Self::catalog(cx)?;
        let entry = catalog.for_path(path)?;
        (!Self::has_extension(&entry.id, cx)).then(|| entry.clone())
    }

    /// The catalog extensions not loaded yet, in catalog order.
    pub fn not_installed(cx: &App) -> Vec<CatalogEntry> {
        let Some(catalog) = Self::catalog(cx) else {
            return Vec::new();
        };
        catalog
            .extensions
            .iter()
            .filter(|e| !Self::has_extension(&e.id, cx))
            .cloned()
            .collect()
    }

    pub fn install_status(id: &str, cx: &App) -> Option<InstallStatus> {
        cx.try_global::<Self>()?.status.get(id).cloned()
    }

    /// Whether an install of any extension is running.
    pub fn any_installing(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|host| {
            host.status
                .values()
                .any(|s| *s == InstallStatus::Installing)
        })
    }

    /// Bytes downloaded so far and the archive's size, while an install of `id` runs.
    pub fn install_progress(id: &str, cx: &App) -> Option<(u64, Option<u64>)> {
        let host = cx.try_global::<Self>()?;
        (host.status.get(id) == Some(&InstallStatus::Installing))
            .then(|| host.progress.get(id))
            .flatten()
            .map(|p| (p.done(), p.total))
    }

    /// Stops the running install of `id`. Nothing is installed, and an installed version
    /// stays as it was.
    pub fn cancel_install(id: &str, cx: &mut App) {
        if let Some(progress) = cx.try_global::<Self>().and_then(|h| h.progress.get(id)) {
            log::info!("cancelling the install of {id}");
            progress.cancel();
        }
    }

    /// Forgets a failed install's error, so its row or card shows as before.
    pub fn clear_failure(id: &str, cx: &mut App) {
        let host = Self::host(cx);
        if matches!(host.status.get(id), Some(InstallStatus::Failed(_))) {
            host.status.remove(id);
            host.generation += 1;
        }
    }

    /// Installs catalog extension `id`, or joins the install already running. When it is done,
    /// its editors are loaded and [`Self::generation`] goes up.
    pub fn install(id: &str, cx: &mut App) -> InstallTask {
        let host = Self::host(cx);
        // `Shared::peek` stays empty until someone polls the task, so ask the status instead.
        if let Some(task) = host.running_installs.get(id)
            && host.status.get(id) == Some(&InstallStatus::Installing)
        {
            return task.clone();
        }
        let entry = host
            .catalog
            .as_ref()
            .and_then(|c| Some((c.clone(), c.get(id)?.clone())));
        let Some((catalog, entry)) = entry else {
            return Task::ready(Err(format!("The catalog has no extension {id}."))).shared();
        };
        let dir = host.install_dir.clone();
        host.status
            .insert(id.to_string(), InstallStatus::Installing);
        let progress = Progress::new(entry.archive().and_then(|a| a.size), host.download_limit);
        host.progress.insert(id.to_string(), progress.clone());
        host.generation += 1;
        log::info!("installing {} {}", entry.id, entry.version);
        let work = cx
            .background_executor()
            .spawn(async move { catalog::install_with(&catalog, &entry, &dir, &progress) });
        let id = id.to_string();
        let task = cx
            .spawn({
                let id = id.clone();
                async move |cx| {
                    let result = work.await;
                    cx.update(|cx| Self::install_finished(&id, result, cx))
                }
            })
            .shared();
        Self::host(cx).running_installs.insert(id, task.clone());
        task
    }

    fn install_finished(id: &str, result: Result<Installed>, cx: &mut App) -> Result<(), String> {
        let loaded = result.and_then(|ext| {
            let editors = manifest::load_extension(&ext.folder)?;
            Ok((ext, editors))
        });
        let host = Self::host(cx);
        host.generation += 1;
        host.progress.remove(id);
        host.running_installs.remove(id);
        match loaded {
            Ok((ext, editors)) => {
                log::info!(
                    "installed {} {} at {}",
                    ext.id,
                    ext.version,
                    ext.folder.display()
                );
                host.status.remove(id);
                // An update: the old version's editors leave, and the tabs that use them move
                // to the new ones once their window sees the new generation. Processes already
                // running keep serving those tabs until then.
                for slot in &mut host.slots {
                    if slot.as_ref().is_some_and(|e| e.extension == ext.id)
                        && let Some(editor) = slot.take()
                    {
                        host.processes.remove(&editor.id);
                    }
                }
                match catalog::remove_other_versions(&host.install_dir, &ext.id, &ext.version) {
                    Ok(old) if !old.is_empty() => {
                        log::info!("removed {} {}", ext.id, old.join(", "))
                    }
                    Ok(_) => {}
                    Err(err) => log::warn!("removing old versions of {}: {err:#}", ext.id),
                }
                host.installed.retain(|i| i.id != ext.id);
                host.load_errors.remove(&ext.id);
                host.installed.push(ext);
                host.slots
                    .extend(editors.into_iter().map(|e| Some(Arc::new(e))));
                crate::languages::sync(cx);
                Ok(())
            }
            Err(err) if catalog::is_cancelled(&err) => {
                log::info!("the install of {id} was cancelled");
                host.status.remove(id);
                Err(catalog::CANCELLED.to_string())
            }
            Err(err) => {
                let message = format!("{err:#}");
                log::warn!("installing {id} failed: {message}");
                host.status
                    .insert(id.to_string(), InstallStatus::Failed(message.clone()));
                Err(message)
            }
        }
    }

    /// Removes the installed extension `id`: its editors are unloaded, its processes let go and
    /// its folder deleted. Tabs that showed its files show the install card once their window
    /// sees the new [`Self::generation`].
    pub fn remove(id: &str, cx: &mut App) -> Result<()> {
        let host = Self::host(cx);
        if host.dev.contains(id) {
            bail!(
                "{id} comes from the development folder (MARGIN_EXTENSIONS_DIR), so Margin can't remove it."
            );
        }
        let Some(current) = host.installed.iter().find(|i| i.id == id) else {
            bail!("{id} is not installed.");
        };
        if current.bundled {
            bail!("{id} is a default extension that ships with Margin, so it can't be removed.");
        }
        // The files go first: if that fails, the extension stays loaded and installed.
        catalog::remove(&host.install_dir, id)?;
        for slot in &mut host.slots {
            if slot.as_ref().is_some_and(|e| e.extension == id)
                && let Some(editor) = slot.take()
            {
                host.processes.remove(&editor.id);
            }
        }
        host.installed.retain(|i| i.id != id);
        host.load_errors.remove(id);
        host.status.remove(id);
        host.running_installs.remove(id);
        if let Some(progress) = host.progress.remove(id) {
            progress.cancel();
        }
        // Removing an update returns to the default version that ships in the app.
        if let Some(dir) = host.bundled_dir.clone()
            && let Some(ext) = catalog::bundled(&dir).into_iter().find(|i| i.id == id)
            && let Ok(editors) = manifest::load_extension(&ext.folder)
        {
            host.slots
                .extend(editors.into_iter().map(|e| Some(Arc::new(e))));
            host.installed.push(ext);
        }
        host.generation += 1;
        log::info!("removed extension {id}");
        crate::languages::sync(cx);
        Ok(())
    }

    /// The running process of `editor`, started when there is none or the last one stopped.
    pub fn process_for(editor: &FileEditor, cx: &mut App) -> Result<Arc<ExtensionProcess>> {
        let host = Self::host(cx);
        if let Some(process) = host.processes.get(&editor.id)
            && process.is_alive()
        {
            return Ok(process.clone());
        }
        let process = ExtensionProcess::spawn(&editor.executable)?;
        host.processes.insert(editor.id.clone(), process.clone());
        Ok(process)
    }

    /// The running process of `editor_id`, if any.
    pub fn running(editor_id: &str, cx: &App) -> Option<Arc<ExtensionProcess>> {
        cx.try_global::<Self>()?
            .processes
            .get(editor_id)
            .filter(|p| p.is_alive())
            .cloned()
    }

    /// A new document id, unique in this Margin.
    pub fn next_doc_id(cx: &mut App) -> String {
        let host = Self::host(cx);
        host.next_doc += 1;
        format!("doc-{}", host.next_doc)
    }

    /// Lets the process of `editor_id` go once it serves no document: dropping the last handle
    /// closes its control channel, and the editor exits.
    pub fn release_if_idle(editor_id: &str, cx: &mut App) {
        let Some(host) = cx.try_global::<Self>() else {
            return;
        };
        if host
            .processes
            .get(editor_id)
            .is_some_and(|p| p.documents() == 0)
        {
            cx.global_mut::<Self>().processes.remove(editor_id);
        }
    }
}

/// The extensions in `fixtures/extensions` named in `names`, in that order, as the core's own
/// tests load them.
#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) fn fixture_editors(names: &[&str]) -> Vec<FileEditor> {
    names
        .iter()
        .flat_map(|name| {
            let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures/extensions")
                .join(name);
            manifest::load_extension(&folder).unwrap()
        })
        .collect()
}

/// Loads the fixtures `names` into the host, as the development folder would.
#[cfg(test)]
pub(crate) fn init_fixtures(names: &[&str], cx: &mut App) {
    ExtensionHost::init_with(fixture_editors(names), cx);
}

/// The four default extensions' fixtures.
#[cfg(test)]
pub(crate) const BUNDLED_FIXTURES: [&str; 4] = ["markdown", "html", "code", "media"];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod bundled_tests {
    use super::*;

    /// A web extension `id` at `version` in `<dir>/<id>/<version>`, which opens `*.<ext>`.
    fn web_extension(dir: &Path, id: &str, version: &str, ext: &str, broken: bool) {
        let folder = dir.join(id).join(version);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("index.html"), b"<html></html>").unwrap();
        let entry = if broken { "missing.html" } else { "index.html" };
        std::fs::write(
            folder.join(manifest::MANIFEST),
            format!(
                r#"{{"id":"{id}","name":"{id}","version":"{version}","type":"web","marginApi":2,
                "web":{{"entry":"{entry}"}},
                "contributes":{{"fileEditors":[{{"id":"editor","label":"E","selector":["*.{ext}"],"text":true}}]}}}}"#
            ),
        )
        .unwrap();
    }

    #[test]
    fn the_highest_version_of_each_id_loads_from_either_folder() {
        let support = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        web_extension(app.path(), "html", "1.0.0", "html", false);
        web_extension(app.path(), "notes", "1.0.0", "note", false);
        web_extension(support.path(), "html", "1.2.0", "html", false);
        let (slots, installed, errors) =
            load_all(support.path(), Some(app.path()), &HashSet::new());
        let mut found: Vec<(String, String, bool)> = installed
            .iter()
            .map(|i| (i.id.clone(), i.version.clone(), i.bundled))
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("html".to_string(), "1.2.0".to_string(), false),
                ("notes".to_string(), "1.0.0".to_string(), true),
            ]
        );
        assert_eq!(slots.len(), 2);
        assert!(errors.is_empty());
        let editor = slots[0].as_ref().unwrap();
        assert_eq!(editor.kind, manifest::ExtensionType::Web);
        assert!(editor.text && editor.executable.as_os_str().is_empty());
    }

    #[test]
    fn a_support_version_that_fails_to_load_falls_back_to_the_bundled_one() {
        let support = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        web_extension(app.path(), "html", "1.0.0", "html", false);
        web_extension(support.path(), "html", "1.1.0", "html", true);
        let (slots, installed, errors) =
            load_all(support.path(), Some(app.path()), &HashSet::new());
        assert_eq!(installed.len(), 1);
        assert!(installed[0].bundled && installed[0].version == "1.0.0");
        assert_eq!(slots.len(), 1);
        assert!(errors["html"].contains("missing.html"));
    }

    #[test]
    fn with_no_support_folder_and_no_network_the_bundled_extensions_load() {
        let support = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        web_extension(app.path(), "html", "1.0.0", "html", false);
        let (slots, installed, _) = load_all(
            &support.path().join("never-created"),
            Some(app.path()),
            &HashSet::new(),
        );
        assert_eq!(slots.len(), 1);
        assert!(installed[0].bundled);
    }
}
