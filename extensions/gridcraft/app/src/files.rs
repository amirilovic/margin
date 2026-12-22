//! GridCraft's picture picker inside Margin: its asynchronous picker (`pick_picture_async`) over
//! Margin's file panels (`margin_editor::MarginFiles`). Insert › Picture's Browse shows Margin's
//! Open panel filtered to PNG and JPEG; the chosen picture is read here and reaches the dialog
//! through the dialog's own inbox, as a browser's picker does. GridCraft asks for no other panel
//! that way: its workbook Open and Save As stay off in Margin.

use std::cell::RefCell;
use std::rc::Rc;

use gridcraft_ui_egui::Inbox;
use margin_editor::{FileFilter, MarginFiles, PickKind, PickRequest, Picked};

/// The picture picks on screen or waiting, each with the inbox of the dialog that asked.
#[derive(Clone)]
pub struct Picks {
    files: MarginFiles,
    waiting: Rc<RefCell<Vec<(u64, Inbox)>>>,
}

impl Picks {
    pub fn new(files: MarginFiles) -> Self {
        Self {
            files,
            waiting: Rc::default(),
        }
    }

    /// GridCraft's `pick_picture_async`.
    pub fn pick_picture(&self) -> Box<dyn Fn(Inbox)> {
        let picks = self.clone();
        Box::new(move |inbox: Inbox| {
            let request = PickRequest {
                kind: PickKind::Open,
                title: Some("Insert Picture".into()),
                filters: vec![FileFilter {
                    name: "PNG or JPEG".into(),
                    extensions: vec!["png".into(), "jpg".into(), "jpeg".into()],
                }],
                ..Default::default()
            };
            let id = picks.files.pick(request);
            picks.waiting.borrow_mut().push((id, inbox));
        })
    }

    /// Hands the dialogs the pictures Margin's panels chose since the last pass. A cancelled
    /// pick leaves its dialog as it was. Call before each pass.
    pub fn poll(&self) {
        let mut answered = Vec::new();
        self.waiting
            .borrow_mut()
            .retain(|(id, inbox)| match self.files.take_answer(*id) {
                Some(picked) => {
                    answered.push((picked, inbox.clone()));
                    false
                }
                None => true,
            });
        for (picked, inbox) in answered {
            let Picked::Paths(paths) = picked else {
                continue;
            };
            let Some(path) = paths.first() else { continue };
            match self.files.read(path) {
                Ok(bytes) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    inbox
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push((name, bytes));
                }
                Err(error) => log::warn!("reading {}: {error}", path.display()),
            }
        }
    }
}
