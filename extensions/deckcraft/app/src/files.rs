//! DeckCraft's file pickers inside Margin: its asynchronous open (`Services::open_async`) over
//! Margin's file panels (`margin_editor::MarginFiles`). Insert › Pictures, audio, video and the
//! other one-file picks show Margin's Open panel; the chosen file is read here and reaches
//! DeckCraft through its inbox, as a browser's file picker does. A pick that would open another
//! presentation is answered cancelled without a panel.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use deckcraft_ui_egui::{Inbox, InboxEvent, InboxFile, OpenAsyncFn};
use margin_editor::{FileFilter, MarginFiles, PickKind, PickRequest, Picked};

/// Pick purposes that open or replace a presentation.
const REFUSED: &[&str] = &["open", "theme", "reuse"];

/// Whether DeckCraft's pick for `purpose` stays refused inside Margin.
pub fn refused(purpose: &str) -> bool {
    REFUSED.contains(&purpose)
}

fn filter(purpose: &str) -> Option<FileFilter> {
    let (name, extensions): (&str, &[&str]) = match purpose {
        "picture" => (
            "Pictures",
            &[
                "png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "tif", "tiff",
            ],
        ),
        "audio" => ("Audio", &["mp3", "wav", "m4a", "aac", "ogg", "flac"]),
        "video" => ("Video", &["mp4", "mov", "m4v", "webm"]),
        _ => return None,
    };
    Some(FileFilter {
        name: name.into(),
        extensions: extensions.iter().map(|e| e.to_string()).collect(),
    })
}

/// The picks on screen or waiting: Margin's pick id and DeckCraft's request id.
#[derive(Clone)]
pub struct Picks {
    files: MarginFiles,
    inbox: Inbox,
    waiting: Rc<RefCell<Vec<(u64, u64)>>>,
}

impl Picks {
    pub fn new(files: MarginFiles) -> Self {
        Self {
            files,
            inbox: Inbox::default(),
            waiting: Rc::default(),
        }
    }

    pub fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }

    fn push(&self, event: InboxEvent) {
        self.inbox
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(event);
    }

    /// DeckCraft's `open_async`: a panel for `purpose`, answered later through the inbox.
    pub fn open_async(&self) -> OpenAsyncFn {
        let picks = self.clone();
        Box::new(move |purpose: &str, id: u64| {
            if refused(purpose) {
                log::info!("refused a pick for {purpose}");
                picks.push(InboxEvent::Cancelled { id });
                return;
            }
            let request = PickRequest {
                kind: PickKind::Open,
                filters: filter(purpose).into_iter().collect(),
                ..Default::default()
            };
            let pick = picks.files.pick(request);
            picks.waiting.borrow_mut().push((pick, id));
        })
    }

    /// Hands DeckCraft the files Margin's panels chose since the last pass. Call before each
    /// pass.
    pub fn poll(&self) {
        let mut answered = Vec::new();
        self.waiting
            .borrow_mut()
            .retain(|&(pick, id)| match self.files.take_answer(pick) {
                Some(picked) => {
                    answered.push((id, picked));
                    false
                }
                None => true,
            });
        for (id, picked) in answered {
            let event = match picked {
                Picked::Paths(paths) if !paths.is_empty() => {
                    let path = &paths[0];
                    match self.files.read(path) {
                        Ok(bytes) => InboxEvent::File(InboxFile {
                            id,
                            name: name_of(path),
                            bytes,
                        }),
                        Err(error) => {
                            log::warn!("reading {}: {error}", path.display());
                            InboxEvent::Cancelled { id }
                        }
                    }
                }
                _ => InboxEvent::Cancelled { id },
            };
            self.push(event);
        }
    }
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_open_pick_is_cancelled_and_a_picture_pick_asks_margin() {
        let files = MarginFiles::new(egui::Context::default());
        let picks = Picks::new(files.clone());
        let mut open = picks.open_async();
        open("open", 1);
        assert!(!files.pending());
        assert!(matches!(
            picks.inbox().lock().unwrap().as_slice(),
            [InboxEvent::Cancelled { id: 1 }]
        ));
        open("picture", 2);
        assert!(files.pending());
    }
}
