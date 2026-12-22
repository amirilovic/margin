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
pub mod manifest;
pub mod panels;
pub mod process;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
pub mod view;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use futures::FutureExt as _;
use futures::future::Shared;
use gpui::{App, Global, Task};

use catalog::{Catalog, CatalogEntry, Installed, Progress};
use manifest::FileEditor;
use process::ExtensionProcess;
pub use view::{ExtensionView, ExtensionViewEvent};

/// An install in progress, which every caller can wait on. Fails with the message to show.
pub type InstallTask = Shared<Task<Result<(), String>>>;

/// How often Margin reads the catalog again in the background, to find updates.
pub const CATALOG_CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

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
    catalog: Option<Arc<Catalog>>,
    /// Where the catalog is read from.
    catalog_url: String,
    /// Why the last read of the catalog failed, until one succeeds.
    catalog_error: Option<String>,
    /// A catalog read is running.
    checking_catalog: bool,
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
    /// By editor id.
    processes: HashMap<String, Arc<ExtensionProcess>>,
    next_doc: u64,
}

impl Global for ExtensionHost {}

impl ExtensionHost {
    /// Loads the extensions installed in `<support_dir>/extensions` and those in
    /// `MARGIN_EXTENSIONS_DIR`, which win, then reads the catalog at `catalog_url`.
    pub fn init(support_dir: &Path, catalog_url: &str, cx: &mut App) {
        let install_dir = support_dir.join(catalog::INSTALL_DIR);
        let dev_editors = manifest::from_env();
        let dev: HashSet<String> = dev_editors.iter().map(|e| e.extension.clone()).collect();
        let mut slots = Vec::new();
        let mut installed = Vec::new();
        for ext in catalog::installed(&install_dir) {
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
                Err(err) => log::warn!("skipping {}: {err:#}", ext.folder.display()),
            }
        }
        slots.extend(dev_editors.into_iter().map(|e| Some(Arc::new(e))));
        cx.set_global(Self {
            slots,
            dev,
            installed,
            install_dir,
            catalog_url: catalog_url.to_string(),
            ..Self::default()
        });
        Self::load_catalog(catalog_url.to_string(), cx);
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
        if host.checking_catalog || host.catalog_url.is_empty() {
            return;
        }
        let url = host.catalog_url.clone();
        Self::load_catalog(url, cx);
    }

    /// Reads the catalog from `url` from now on, and reads it now.
    pub fn set_catalog_url(url: &str, cx: &mut App) {
        Self::host(cx).catalog_url = url.to_string();
        Self::load_catalog(url.to_string(), cx);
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
    }

    /// Uses `catalog` and installs into `install_dir`. For tests: the catalog is not read again
    /// from its URL.
    pub fn set_catalog_for_tests(catalog: Catalog, install_dir: PathBuf, cx: &mut App) {
        let host = Self::host(cx);
        host.catalog_url = String::new();
        host.catalog = Some(Arc::new(catalog));
        host.install_dir = install_dir;
        host.generation += 1;
    }

    /// Loads the extensions installed in `install_dir`, as [`Self::init`] does at start, and
    /// uses `catalog`. For tests.
    pub fn init_installed_for_tests(catalog: Catalog, install_dir: PathBuf, cx: &mut App) {
        let mut slots = Vec::new();
        let mut installed = Vec::new();
        for ext in catalog::installed(&install_dir) {
            if let Ok(editors) = manifest::load_extension(&ext.folder) {
                slots.extend(editors.into_iter().map(|e| Some(Arc::new(e))));
                installed.push(ext);
            }
        }
        cx.set_global(Self {
            slots,
            installed,
            install_dir,
            ..Self::default()
        });
        Self::set_catalog_for_tests(catalog, Self::host(cx).install_dir.clone(), cx);
    }

    /// Downloads go no faster than `bytes_per_second`, so a test or capture sees one running.
    pub fn set_download_limit(bytes_per_second: Option<u64>, cx: &mut App) {
        Self::host(cx).download_limit = bytes_per_second;
    }

    /// Reads the catalog: at once for a `file://` URL, in the background for a web one.
    fn load_catalog(url: String, cx: &mut App) {
        Self::host(cx).checking_catalog = true;
        if url.starts_with("file://") {
            let catalog = Catalog::fetch(&url);
            Self::catalog_loaded(&url, catalog, cx);
            return;
        }
        let fetch = cx.background_executor().spawn({
            let url = url.clone();
            async move { Catalog::fetch(&url) }
        });
        cx.spawn(async move |cx| {
            let catalog = fetch.await;
            cx.update(|cx| Self::catalog_loaded(&url, catalog, cx));
        })
        .detach();
    }

    fn catalog_loaded(url: &str, catalog: Result<Catalog>, cx: &mut App) {
        match catalog {
            Ok(catalog) => {
                log::info!(
                    "catalog at {url}: {}",
                    catalog
                        .extensions
                        .iter()
                        .map(|e| format!("{} {}", e.id, e.version))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let host = Self::host(cx);
                host.checking_catalog = false;
                host.catalog_error = None;
                host.catalog = Some(Arc::new(catalog));
                host.generation += 1;
            }
            Err(err) => {
                log::warn!("no extension catalog: {err:#}");
                let host = Self::host(cx);
                host.checking_catalog = false;
                host.catalog_error = Some(format!(
                    "Margin can't read the catalog at {url}: {}.",
                    err.root_cause()
                ));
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

    /// The extensions installed in the support folder (not those from the development folder).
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
                host.installed.push(ext);
                host.slots
                    .extend(editors.into_iter().map(|e| Some(Arc::new(e))));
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
        if !host.installed.iter().any(|i| i.id == id) {
            bail!("{id} is not installed.");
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
        host.status.remove(id);
        host.running_installs.remove(id);
        if let Some(progress) = host.progress.remove(id) {
            progress.cancel();
        }
        host.generation += 1;
        log::info!("removed extension {id}");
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
