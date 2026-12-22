//! PdfCraft's file service inside Margin: `craft::host::Files` over Margin's file panels
//! (`margin_editor::MarginFiles`).
//!
//! The one-file tools pick through Margin: Fill & Sign's Choose photo, Insert image, custom
//! stamps, a signature's picture, attachments, and where an exported image or data file goes.
//! Picks that would open or make another document (Open, Save As, combining, creating PDFs from
//! other files, batch work over folders) are answered cancelled without a panel, as
//! `designs/PROTOCOL.md` "One file per tab" requires.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use craft::host::{FileError, Files, PickId, PickKind, PickRequest, Picked, WriteIntent};
use margin_editor::MarginFiles;

/// Pick purposes that open, save as or make other documents, or work over other files.
const REFUSED: &[&str] = &[
    "open",
    "document",
    "pin-folder",
    "combine",
    "combine.folder",
    "ocr",
    "create.multiple",
    "create.separate",
    "create.images",
    "action.files",
    "action.results",
    "reduce",
    "print",
];

/// Whether PdfCraft's pick for `purpose` stays refused inside Margin.
pub fn refused(purpose: &str) -> bool {
    REFUSED.contains(&purpose)
}

pub struct CraftFiles {
    files: MarginFiles,
    /// The purpose of each pick not answered yet, to remember its folder.
    purposes: Mutex<HashMap<u64, String>>,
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
        lock(&self.purposes).insert(id, request.purpose.clone());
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
        let purpose = lock(&self.purposes).remove(&id.0);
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
                Picked::Paths(paths)
            }
        })
    }

    fn forget(&self, id: PickId) {
        lock(&self.purposes).remove(&id.0);
        self.files.forget(id.0);
    }

    fn pick_pending(&self) -> bool {
        self.files.pending()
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
        for purpose in ["open", "document", "combine", "create.images", "pin-folder"] {
            assert!(refused(purpose), "{purpose}");
        }
        for purpose in [
            "signature-photo",
            "image",
            "stamp",
            "sign.graphic",
            "snapshot",
            "attachment",
            "export.data",
        ] {
            assert!(!refused(purpose), "{purpose}");
        }
    }
}
