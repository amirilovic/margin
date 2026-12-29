//! PhotoCraft's file service inside Margin: `craft::host::Files` over Margin's file panels
//! (`margin_editor::MarginFiles`).
//!
//! The one-file tools pick through Margin: Place, ICC and lens profiles, displacement maps, where a
//! saved library goes, and where Export As writes its one file (a Save pick with purpose `export`).
//! Picks that would open, save as or make another document, pick a folder, or
//! change the app's own settings, scripts, plug-ins or workspaces, are answered cancelled without
//! a panel, as `designs/PROTOCOL.md` "One file per tab" requires.
//!
//! [`OwnFileGuard`] wraps the service for one tab. It never lets a pick or a write end at the file
//! the tab has open: Margin owns that file and saves it itself.
//!
//! PhotoCraft pins the same craft-libs `Files` trait as WordCraft and VectorCraft (save answers
//! are `Picked::Saved`, the pending pick is a `PendingPick`), so this adapter follows theirs. Only
//! the refused purposes are PhotoCraft's own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use craft::host::{
    FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, WriteIntent,
};
use margin_editor::MarginFiles;

/// Pick purposes that open, save as or make other documents, or change the app's settings.
const REFUSED: &[&str] = &[
    // Open, Open Many and Save As of other documents.
    "document",
    // Folder pickers of batch and processing dialogs, and of the scratch disk setting.
    "folder",
    "dialog",
    "scratch",
    // Actions libraries and data sets are the app's own files, not this document's.
    "actions",
    "data-set-import",
];

/// Whether PhotoCraft's pick of `kind` for `purpose` stays refused inside Margin. Export As asks
/// for one file with a Save pick, which goes to Margin's Save panel. Its folder picks (Scale All
/// with several sizes, several layers, Layers to Files) stay refused.
pub fn refused(purpose: &str, kind: PickKind) -> bool {
    if purpose == "export" {
        return kind != PickKind::Save;
    }
    REFUSED.contains(&purpose)
}

pub struct CraftFiles {
    files: MarginFiles,
    /// Each pick not answered yet, to remember its folder and to say what is pending.
    purposes: Mutex<HashMap<u64, PickRequest>>,
    /// The folder each purpose last picked in, for the next pick of that purpose.
    folders: Mutex<HashMap<String, PathBuf>>,
}

impl CraftFiles {
    pub fn new(files: MarginFiles) -> Self {
        Self {
            files,
            purposes: Mutex::default(),
            folders: Mutex::default(),
        }
    }

    fn request(&self, request: &PickRequest) -> margin_editor::PickRequest {
        let directory = request
            .directory
            .clone()
            .or_else(|| self.last_folder(&request.purpose))
            .or_else(|| request.default_directory.clone());
        let file_name = request
            .file_name
            .clone()
            .map(|name| match &request.suggested_extension {
                Some(ext) if Path::new(&name).extension().is_none() => format!("{name}.{ext}"),
                _ => name,
            });
        margin_editor::PickRequest {
            kind: match request.kind {
                PickKind::Open => margin_editor::PickKind::Open,
                PickKind::OpenMany => margin_editor::PickKind::OpenMany,
                PickKind::Folder => margin_editor::PickKind::Folder,
                PickKind::Save => margin_editor::PickKind::Save,
            },
            title: request.title.clone(),
            filters: request
                .filters
                .iter()
                .map(|f| margin_editor::FileFilter {
                    name: f.name.clone(),
                    extensions: f.extensions.clone(),
                })
                .collect(),
            directory: directory.map(|d| d.to_string_lossy().into_owned()),
            file_name,
        }
    }

    fn track(&self, id: u64, request: &PickRequest) -> PickId {
        lock(&self.purposes).insert(id, request.clone());
        PickId(id)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Files for CraftFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        if refused(&request.purpose, request.kind) {
            log::info!("refused a {:?} pick for {}", request.kind, request.purpose);
            return PickId(self.files.refuse());
        }
        let id = self.files.pick(self.request(&request));
        self.track(id, &request)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let picked = self.files.take_answer(id.0)?;
        let request = lock(&self.purposes).remove(&id.0);
        let save = request.as_ref().is_some_and(|r| r.kind == PickKind::Save);
        let purpose = request.map(|r| r.purpose);
        Some(match picked {
            margin_editor::Picked::Cancelled => Picked::Cancelled,
            margin_editor::Picked::Failed(why) => Picked::Failed(why),
            margin_editor::Picked::Paths(paths) => {
                if let (Some(purpose), Some(first)) = (purpose, paths.first()) {
                    let folder = if first.is_dir() {
                        Some(first.clone())
                    } else {
                        first.parent().map(Path::to_path_buf)
                    };
                    if let Some(folder) = folder {
                        lock(&self.folders).insert(purpose, folder);
                    }
                }
                if save {
                    match paths.into_iter().next() {
                        Some(path) => Picked::Saved {
                            path,
                            file_type: None,
                        },
                        None => Picked::Cancelled,
                    }
                } else {
                    Picked::Paths(paths)
                }
            }
        })
    }

    fn forget(&self, id: PickId) {
        lock(&self.purposes).remove(&id.0);
        self.files.forget(id.0);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        if !self.files.pending() {
            return None;
        }
        let purposes = lock(&self.purposes);
        let (_, request) = purposes.iter().min_by_key(|(id, _)| **id)?;
        Some(PendingPick {
            request: request.clone(),
            sheet: true,
        })
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.files.read(path).map_err(|e| file_error(e, path))
    }

    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        self.files
            .write(path, bytes)
            .map(|()| false)
            .map_err(|e| file_error(e, path))
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        lock(&self.folders).get(purpose).cloned()
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        if refused(&request.purpose, PickKind::Save) {
            log::info!("refused a save pick for {}", request.purpose);
            return PickId(self.files.refuse());
        }
        let id = self.files.save(self.request(&request), bytes);
        self.track(id, &request)
    }

    fn can_pick(&self) -> bool {
        true
    }

    fn browser_saves(&self) -> bool {
        false
    }
}

/// The file service of one tab: `inner`, except that nothing ends at the file the tab has open.
/// A Save pick that answers that file fails with a sentence, and a write to it is refused, so
/// Export As never replaces the file Margin saves.
pub struct OwnFileGuard {
    inner: Arc<dyn Files>,
    own: Mutex<Option<PathBuf>>,
}

impl OwnFileGuard {
    pub fn new(inner: Arc<dyn Files>) -> Self {
        Self {
            inner,
            own: Mutex::default(),
        }
    }

    /// The path of the file the tab has open, or `None` for a file with no path.
    pub fn set_own(&self, path: Option<PathBuf>) {
        *lock(&self.own) = path;
    }

    fn is_own(&self, path: &Path) -> bool {
        let own = lock(&self.own);
        let Some(own) = own.as_deref() else {
            return false;
        };
        if own == path {
            return true;
        }
        match (own.canonicalize(), path.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }

    fn sentence(path: &Path) -> String {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        format!("{name} is the file open in this tab. Choose another name or folder.")
    }
}

impl Files for OwnFileGuard {
    fn pick(&self, request: PickRequest) -> PickId {
        self.inner.pick(request)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        Some(match self.inner.take_answer(id)? {
            Picked::Saved { path, .. } if self.is_own(&path) => {
                Picked::Failed(Self::sentence(&path))
            }
            other => other,
        })
    }

    fn forget(&self, id: PickId) {
        self.inner.forget(id);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        self.inner.pending_pick()
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        self.inner.read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8], intent: WriteIntent) -> Result<bool, FileError> {
        if self.is_own(path) {
            return Err(FileError::Other(Self::sentence(path)));
        }
        self.inner.write(path, bytes, intent)
    }

    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }

    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        self.inner.last_folder(purpose)
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        self.inner.save(request, bytes)
    }

    fn can_pick(&self) -> bool {
        self.inner.can_pick()
    }

    fn browser_saves(&self) -> bool {
        self.inner.browser_saves()
    }
}

fn file_error(error: std::io::Error, path: &Path) -> FileError {
    match error.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound(path.to_path_buf()),
        std::io::ErrorKind::PermissionDenied => FileError::PermissionDenied(path.to_path_buf()),
        _ => FileError::Other(format!("{}: {error}", path.display())),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn document_picks_are_refused_and_tool_picks_are_not() {
        for purpose in ["document", "folder", "scratch", "actions"] {
            for kind in [PickKind::Open, PickKind::Save, PickKind::Folder] {
                assert!(refused(purpose, kind), "{purpose} {kind:?}");
            }
        }
        for purpose in ["file", "iccProfile", "lensProfile", "displacementMap"] {
            assert!(!refused(purpose, PickKind::Open), "{purpose}");
        }
    }

    #[test]
    fn an_export_may_pick_one_file_but_no_folder() {
        assert!(!refused("export", PickKind::Save));
        assert!(refused("export", PickKind::Folder));
        assert!(refused("export", PickKind::Open));
        assert!(refused("folder", PickKind::Folder));
    }

    fn files() -> (CraftFiles, margin_editor::MarginFiles) {
        let margin = margin_editor::MarginFiles::new(egui::Context::default());
        (CraftFiles::new(margin.clone()), margin)
    }

    #[test]
    fn a_folder_pick_from_export_is_answered_cancelled_without_a_panel() {
        let (files, margin) = files();
        let id = files.pick(PickRequest::folder("export"));
        assert!(!margin.pending(), "no panel was asked for");
        assert_eq!(files.take_answer(id), Some(Picked::Cancelled));
    }

    #[test]
    fn a_save_pick_from_export_goes_to_margins_save_panel() {
        let (files, margin) = files();
        let request = PickRequest::save("export").file_name("Sky.jpg");
        let _id = files.pick(request);
        assert!(margin.pending(), "Margin's Save panel was asked for");
        let pending = files.pending_pick().unwrap();
        assert_eq!(pending.request.kind, PickKind::Save);
        assert_eq!(pending.request.purpose, "export");
        assert_eq!(pending.request.file_name.as_deref(), Some("Sky.jpg"));
    }
}
