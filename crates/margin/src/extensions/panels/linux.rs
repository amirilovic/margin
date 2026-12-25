//! The desktop's file chooser, through GPUI's Linux platform layer and the
//! `org.freedesktop.portal.FileChooser` portal. The portal has no file type filter in GPUI's
//! call, so the filters of the request are not shown. A desktop without the portal answers with
//! an error, which is logged once and read as a cancelled panel.

use std::path::PathBuf;

use futures::channel::oneshot;
use gpui::{App, PathPromptOptions, Window};
use margin_editor_protocol::protocol::PickKind;

use super::{FilePanels, PanelRequest};

pub struct SystemPanels;

impl FilePanels for SystemPanels {
    fn show(
        &self,
        request: PanelRequest,
        _window: &mut Window,
        cx: &mut App,
    ) -> oneshot::Receiver<Option<Vec<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        if request.kind == PickKind::Save {
            let directory = request
                .directory
                .clone()
                .filter(|d| d.is_dir())
                .or_else(margin_agent::platform::home_dir)
                .unwrap_or_else(|| PathBuf::from("/"));
            let answer = cx.prompt_for_new_path(&directory, request.file_name.as_deref());
            cx.foreground_executor()
                .spawn(async move {
                    let result = answer.await;
                    crate::dialogs::log_failure(&result);
                    let _ = tx.send(match result {
                        Ok(Ok(Some(path))) => Some(vec![path]),
                        _ => None,
                    });
                })
                .detach();
        } else {
            let answer = cx.prompt_for_paths(PathPromptOptions {
                files: request.kind != PickKind::Folder,
                directories: request.kind == PickKind::Folder,
                multiple: request.kind == PickKind::OpenMany,
                prompt: request.title.clone().map(Into::into),
            });
            cx.foreground_executor()
                .spawn(async move {
                    let result = answer.await;
                    crate::dialogs::log_failure(&result);
                    let _ = tx.send(match result {
                        Ok(Ok(Some(paths))) if !paths.is_empty() => Some(paths),
                        _ => None,
                    });
                })
                .detach();
        }
        rx
    }
}
