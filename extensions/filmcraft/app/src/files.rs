//! FilmCraft's file dialogs inside Margin: `HostHooks::run_dialog` over Margin's own panels
//! (`margin_editor::MarginFiles`, the `files/pick` message of `designs/PROTOCOL.md`).
//!
//! FilmCraft asks for a dialog with a [`FileDialog`] and waits on a channel, so its frames keep
//! running. [`Dialogs::runner`] turns each one into a Margin pick and [`Dialogs::poll`], called
//! once per pass, sends the answer down the channel. Dialogs that would open, save or switch the
//! project are answered cancelled without a panel, as "One file per tab" in the protocol requires.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

use filmcraft_ui_egui::native_dialogs::FileDialog;
use margin_editor::{FileFilter, MarginFiles, PickKind, PickRequest, Picked};

/// A pick Margin has not answered yet, and where its answer goes.
struct Waiting {
    id: u64,
    answer: Sender<Vec<String>>,
}

/// The bridge between FilmCraft's dialogs and Margin's panels.
#[derive(Clone)]
pub struct Dialogs {
    files: MarginFiles,
    waiting: Rc<RefCell<Vec<Waiting>>>,
}

/// The panel a dialog asks for, or `None` when the dialog is refused.
pub fn request(dialog: &FileDialog) -> Option<PickRequest> {
    let filters = |name: &str, exts: &[String]| {
        let extensions: Vec<String> = exts
            .iter()
            .filter(|e| !e.is_empty() && *e != "*")
            .map(|e| e.to_ascii_lowercase())
            .collect();
        if extensions.is_empty() {
            Vec::new()
        } else {
            vec![FileFilter {
                name: name.to_string(),
                extensions,
            }]
        }
    };
    match dialog {
        FileDialog::OpenFiles { exts } => Some(PickRequest {
            kind: PickKind::OpenMany,
            filters: filters("Media", exts),
            ..PickRequest::default()
        }),
        FileDialog::OpenFile { filter, exts } => Some(PickRequest {
            kind: PickKind::Open,
            filters: filters(filter, exts),
            ..PickRequest::default()
        }),
        FileDialog::Relink { exts, .. } => Some(PickRequest {
            kind: PickKind::Open,
            title: Some("Locate the file".into()),
            filters: filters("Media", exts),
            ..PickRequest::default()
        }),
        FileDialog::Folder { at } => Some(PickRequest {
            kind: PickKind::Folder,
            directory: at.clone(),
            ..PickRequest::default()
        }),
        FileDialog::SaveAs {
            filter, exts, name, ..
        } => {
            let path = std::path::Path::new(name);
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.clone());
            let directory = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned());
            Some(PickRequest {
                kind: PickKind::Save,
                filters: filters(filter, exts),
                directory,
                file_name: Some(file_name),
                ..PickRequest::default()
            })
        }
        // Opening or saving a project is Margin's job: it owns the file.
        FileDialog::OpenProject | FileDialog::SaveProject { .. } => None,
    }
}

impl Dialogs {
    pub fn new(files: MarginFiles) -> Self {
        Self {
            files,
            waiting: Rc::default(),
        }
    }

    /// The function for `HostHooks::run_dialog`.
    pub fn runner(&self) -> Box<dyn FnMut(FileDialog) -> Receiver<Vec<String>>> {
        let this = self.clone();
        Box::new(move |dialog| this.ask(&dialog))
    }

    fn ask(&self, dialog: &FileDialog) -> Receiver<Vec<String>> {
        let (answer, receiver) = channel();
        match request(dialog) {
            Some(request) => {
                let id = self.files.pick(request);
                self.waiting.borrow_mut().push(Waiting { id, answer });
            }
            None => {
                log::info!("refused the dialog {dialog:?}");
                // The receiver is held by the caller: sending cannot fail, and a failure means
                // it is gone and nothing waits.
                let _ = answer.send(Vec::new());
            }
        }
        receiver
    }

    /// Hands each answer Margin has sent to the dialog that asked. Returns whether one arrived.
    pub fn poll(&self) -> bool {
        let mut waiting = self.waiting.borrow_mut();
        let mut arrived = false;
        waiting.retain(|wait| {
            let Some(picked) = self.files.take_answer(wait.id) else {
                return true;
            };
            let paths = match picked {
                Picked::Paths(paths) => paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                Picked::Cancelled | Picked::Failed(_) => Vec::new(),
            };
            let _ = wait.answer.send(paths);
            arrived = true;
            false
        });
        arrived
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn project_dialogs_are_refused_and_media_dialogs_are_not() {
        assert!(request(&FileDialog::OpenProject).is_none());
        assert!(
            request(&FileDialog::SaveProject {
                name: "a.fcproj".into()
            })
            .is_none()
        );
        let open = request(&FileDialog::open_files(&["mp4", "wav"])).unwrap();
        assert_eq!(open.kind, PickKind::OpenMany);
        assert_eq!(open.filters[0].extensions, ["mp4", "wav"]);
        let save = request(&FileDialog::save_as("MP4", &["mp4"], "/tmp/out/clip.mp4")).unwrap();
        assert_eq!(save.kind, PickKind::Save);
        assert_eq!(save.file_name.as_deref(), Some("clip.mp4"));
        assert_eq!(save.directory.as_deref(), Some("/tmp/out"));
        let folder = request(&FileDialog::Folder { at: None }).unwrap();
        assert_eq!(folder.kind, PickKind::Folder);
    }

    #[test]
    fn a_refused_dialog_answers_cancelled_at_once() {
        let dialogs = Dialogs::new(MarginFiles::new(egui::Context::default()));
        let mut run = dialogs.runner();
        let answer = run(FileDialog::OpenProject);
        assert_eq!(answer.try_recv().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn an_answer_reaches_the_dialog_that_asked() {
        let files = MarginFiles::new(egui::Context::default());
        let dialogs = Dialogs::new(files.clone());
        let mut run = dialogs.runner();
        let answer = run(FileDialog::open_file("Media", &["mp4"]));
        assert!(answer.try_recv().is_err());
        assert!(!dialogs.poll());
        assert!(files.pending());
    }
}
