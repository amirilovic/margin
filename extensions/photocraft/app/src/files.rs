//! PhotoCraft's file service inside Margin: `craft::host::Files` over Margin's file panels
//! (`margin_editor::MarginFiles`).
//!
//! The one-file tools pick through Margin: Place, ICC and lens profiles, displacement maps, and where a
//! saved library goes. Picks that would open, save as or make another document, or
//! change the app's own settings, scripts, plug-ins or workspaces, are answered cancelled without
//! a panel, as `designs/PROTOCOL.md` "One file per tab" requires.
//!
//! PhotoCraft pins the same craft-libs `Files` trait as WordCraft and VectorCraft (save answers
//! are `Picked::Saved`, the pending pick is a `PendingPick`), so this adapter follows theirs. Only
//! the refused purposes are PhotoCraft's own.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use craft::host::{
    FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, WriteIntent,
};
use margin_editor::MarginFiles;

/// Pick purposes that open, save as or make other documents, or change the app's settings.
const REFUSED: &[&str] = &[
    // Open, Open Many and Save As of other documents.
    "document",
    // Folder pickers of batch, export and processing dialogs, and of the scratch disk setting.
    "folder",
    "export",
    "dialog",
    "scratch",
    // Actions libraries and data sets are the app's own files, not this document's.
    "actions",
    "data-set-import",
];

/// Whether PhotoCraft's pick for `purpose` stays refused inside Margin.
pub fn refused(purpose: &str) -> bool {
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
        if refused(&request.purpose) {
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
        if refused(&request.purpose) {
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

fn file_error(error: std::io::Error, path: &Path) -> FileError {
    match error.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound(path.to_path_buf()),
        std::io::ErrorKind::PermissionDenied => FileError::PermissionDenied(path.to_path_buf()),
        _ => FileError::Other(format!("{}: {error}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_picks_are_refused_and_tool_picks_are_not() {
        for purpose in ["document", "folder", "export", "scratch", "actions"] {
            assert!(refused(purpose), "{purpose}");
        }
        for purpose in ["file", "iccProfile", "lensProfile", "displacementMap"] {
            assert!(!refused(purpose), "{purpose}");
        }
    }
}
