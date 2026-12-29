//! Exports that write into a file Margin named and run across frames (capability `export.file`).
//! The editor starts one with [`Editor::begin_export`] and is asked about it from `tick`. This
//! module holds the running exports and turns each poll into the messages for Margin.

use std::path::PathBuf;
use std::time::Duration;

use margin_editor_protocol::protocol::EditorMessage;
use serde_json::Value;

use crate::Editor;

/// How often a running export is asked how far it is. Each poll sends one `exportProgress`, so
/// Margin's timeout, which counts from the last news, never runs out while the editor works.
pub(crate) const POLL_EVERY: Duration = Duration::from_millis(200);

/// One `export` request that names a file.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportRequest {
    /// The id Margin gave the request. [`Editor::poll_export`] and [`Editor::cancel_export`]
    /// name the export by it.
    pub id: u64,
    /// The manifest's format id.
    pub format: String,
    /// The values of the format's options by option id. An empty object when it has none.
    pub options: Value,
    /// The temporary file to write the whole export into. Margin names it and removes it when
    /// the export fails or is cancelled. It does not exist yet.
    pub file: PathBuf,
    /// The path Margin moves `file` to when the export is complete. Refuse it, with a sentence
    /// for the person, when it is one of the editor's own source files.
    pub target: PathBuf,
}

/// How far an export started with [`Editor::begin_export`] is.
#[derive(Clone, Debug, PartialEq)]
pub enum ExportStatus {
    /// Still working. The fraction, from 0 to 1, when the editor knows it.
    Running(Option<f32>),
    /// The whole export is in the request's file. One short sentence per thing that could not be
    /// exported faithfully.
    Written(Vec<String>),
    /// The export failed, or was cancelled. The sentence is shown to the person.
    Failed(String),
}

/// What a poll found, for the document to send.
#[derive(Debug, PartialEq)]
pub(crate) enum Report {
    Progress { id: u64, fraction: Option<f32> },
    Written { id: u64, warnings: Vec<String> },
    Failed { id: u64, error: String },
}

impl Report {
    /// The message for Margin.
    pub(crate) fn message(self, doc: &str) -> EditorMessage {
        let doc = doc.to_string();
        match self {
            Self::Progress { id, fraction } => EditorMessage::ExportProgress {
                doc,
                id,
                fraction,
                detail: None,
            },
            Self::Written { id, warnings } => EditorMessage::Exported {
                doc,
                id,
                error: None,
                warnings,
                script_hashes: Vec::new(),
                written: true,
            },
            Self::Failed { id, error } => EditorMessage::Exported {
                doc,
                id,
                error: Some(error),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
                written: false,
            },
        }
    }
}

/// The file exports of one document that have not finished.
#[derive(Default)]
pub(crate) struct FileExports {
    running: Vec<u64>,
}

impl FileExports {
    pub(crate) fn is_empty(&self) -> bool {
        self.running.is_empty()
    }

    /// Hands `request` to the editor. `None`: the editor does not export into files, so the
    /// caller falls back to sending bytes. `Some(Err)` is the answer to send.
    pub(crate) fn begin(
        &mut self,
        editor: &mut dyn Editor,
        request: ExportRequest,
    ) -> Option<Result<(), String>> {
        let id = request.id;
        let started = editor.begin_export(request)?;
        if started.is_ok() {
            self.running.push(id);
        }
        Some(started)
    }

    /// Asks every running export where it is. A finished one leaves the list.
    pub(crate) fn poll(&mut self, editor: &mut dyn Editor) -> Vec<Report> {
        let mut reports = Vec::new();
        self.running.retain(|&id| match editor.poll_export(id) {
            ExportStatus::Running(fraction) => {
                reports.push(Report::Progress { id, fraction });
                true
            }
            ExportStatus::Written(warnings) => {
                reports.push(Report::Written { id, warnings });
                false
            }
            ExportStatus::Failed(error) => {
                reports.push(Report::Failed { id, error });
                false
            }
        });
        reports
    }

    /// Margin gave up on export `id`: the editor stops it and nothing more is sent for it.
    pub(crate) fn cancel(&mut self, editor: &mut dyn Editor, id: u64) {
        if let Some(at) = self.running.iter().position(|&running| running == id) {
            self.running.remove(at);
            editor.cancel_export(id);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::{Exported, FileInfo, Selection};

    /// An editor whose file exports follow a script.
    #[derive(Default)]
    struct Filmer {
        supports: bool,
        refuse: Option<String>,
        polls: Vec<ExportStatus>,
        began: Vec<ExportRequest>,
        cancelled: Vec<u64>,
    }

    impl Editor for Filmer {
        fn open(&mut self, _: &FileInfo, _: Vec<u8>) -> Result<(), String> {
            Ok(())
        }
        fn reload(&mut self, _: Vec<u8>) {}
        fn is_dirty(&self) -> bool {
            false
        }
        fn save(&mut self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
        fn save_answered(&mut self, _: bool) {}
        fn encode(&mut self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
        fn selection(&mut self, _: &egui::Context) -> Option<Selection> {
            None
        }
        fn mcp(&mut self, _: Value) -> Option<Value> {
            None
        }
        fn ui(&mut self, _: &mut egui::Ui) {}
        fn export(&mut self, _: &str) -> Result<Exported, String> {
            Ok(Exported::default())
        }
        fn begin_export(&mut self, request: ExportRequest) -> Option<Result<(), String>> {
            if !self.supports {
                return None;
            }
            self.began.push(request);
            Some(match &self.refuse {
                Some(error) => Err(error.clone()),
                None => Ok(()),
            })
        }
        fn poll_export(&mut self, _: u64) -> ExportStatus {
            if self.polls.is_empty() {
                ExportStatus::Failed("no script".into())
            } else {
                self.polls.remove(0)
            }
        }
        fn cancel_export(&mut self, id: u64) {
            self.cancelled.push(id);
        }
    }

    fn request(id: u64) -> ExportRequest {
        ExportRequest {
            id,
            format: "mp4".into(),
            options: serde_json::json!({"quality": 3}),
            file: "/v/.a.mp4.margin-export-x".into(),
            target: "/v/a.mp4".into(),
        }
    }

    #[test]
    fn progress_is_forwarded_and_a_written_file_is_answered_without_bytes() {
        let mut editor = Filmer {
            supports: true,
            polls: vec![
                ExportStatus::Running(Some(0.25)),
                ExportStatus::Running(None),
                ExportStatus::Written(vec!["No audio.".into()]),
            ],
            ..Filmer::default()
        };
        let mut exports = FileExports::default();
        assert_eq!(exports.begin(&mut editor, request(7)), Some(Ok(())));
        assert_eq!(editor.began, vec![request(7)]);
        let first = exports.poll(&mut editor);
        assert_eq!(
            first,
            vec![Report::Progress {
                id: 7,
                fraction: Some(0.25)
            }]
        );
        assert_eq!(
            serde_json::to_value(first.into_iter().next().unwrap().message("d1")).unwrap(),
            serde_json::json!({"type":"exportProgress","doc":"d1","id":7,"fraction":0.25})
        );
        assert_eq!(
            exports.poll(&mut editor),
            vec![Report::Progress {
                id: 7,
                fraction: None
            }]
        );
        let done = exports.poll(&mut editor);
        assert_eq!(
            serde_json::to_value(done.into_iter().next().unwrap().message("d1")).unwrap(),
            serde_json::json!({"type":"exported","doc":"d1","id":7,
                "warnings":["No audio."],"written":true})
        );
        assert!(exports.is_empty());
        assert!(exports.poll(&mut editor).is_empty());
    }

    #[test]
    fn a_cancel_reaches_the_editor_once_and_silences_the_export() {
        let mut editor = Filmer {
            supports: true,
            polls: vec![ExportStatus::Running(None)],
            ..Filmer::default()
        };
        let mut exports = FileExports::default();
        exports.begin(&mut editor, request(3));
        exports.begin(&mut editor, request(4));
        exports.cancel(&mut editor, 3);
        exports.cancel(&mut editor, 3);
        exports.cancel(&mut editor, 99);
        assert_eq!(editor.cancelled, vec![3]);
        let reports = exports.poll(&mut editor);
        assert_eq!(
            reports,
            vec![Report::Progress {
                id: 4,
                fraction: None
            }]
        );
    }

    #[test]
    fn a_refused_start_and_a_failure_are_answered_with_the_error() {
        let mut editor = Filmer {
            supports: true,
            refuse: Some("That is one of the clips.".into()),
            ..Filmer::default()
        };
        let mut exports = FileExports::default();
        assert_eq!(
            exports.begin(&mut editor, request(1)),
            Some(Err("That is one of the clips.".into()))
        );
        assert!(exports.is_empty());
        let mut editor = Filmer {
            supports: true,
            polls: vec![ExportStatus::Failed("cancelled".into())],
            ..Filmer::default()
        };
        exports.begin(&mut editor, request(2));
        let reports = exports.poll(&mut editor);
        assert_eq!(
            serde_json::to_value(reports.into_iter().next().unwrap().message("d1")).unwrap(),
            serde_json::json!({"type":"exported","doc":"d1","id":2,"error":"cancelled"})
        );
    }

    #[test]
    fn an_editor_without_file_exports_leaves_the_request_to_the_bytes_path() {
        let mut editor = Filmer::default();
        let mut exports = FileExports::default();
        assert_eq!(exports.begin(&mut editor, request(1)), None);
        assert!(exports.is_empty());
    }

    #[test]
    fn export_file_is_declared_only_when_asked_for() {
        let none = crate::Options {
            capabilities: Vec::new(),
        };
        assert!(none.capabilities.is_empty());
        let some = none.with_export_file().with_export_file();
        assert_eq!(some.capabilities, vec![crate::CAP_EXPORT_FILE]);
    }
}
