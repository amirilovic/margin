//! File › Export: asks where to save, runs the export service off the GPUI thread and shows the
//! warnings or the failure. The service itself lives in [`crate::export`].

use std::path::{Path, PathBuf};

use gpui::{AppContext, Context, PromptLevel, Window};
use margin_editor_protocol::protocol::{FileFilter, PickKind};

use super::{MarginWindow, TabEditor, TabId, absolute, file_name};
use crate::export::surface::SurfaceProducer;
use crate::export::text::{TextProducer, Themes};
use crate::export::{EXPORT_TIMEOUT, Producer, export, write};
use crate::extensions::catalog::human_size;
use crate::extensions::manifest::ExportFormat;
use crate::extensions::panels::{self, PanelRequest};

/// How long the window waits for an editor. Tests with an editor that never answers shorten it.
#[cfg(not(test))]
fn export_timeout() -> std::time::Duration {
    EXPORT_TIMEOUT
}

#[cfg(test)]
pub(super) static TEST_TIMEOUT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

#[cfg(test)]
fn export_timeout() -> std::time::Duration {
    match TEST_TIMEOUT_MS.load(std::sync::atomic::Ordering::Relaxed) {
        0 => EXPORT_TIMEOUT,
        ms => std::time::Duration::from_millis(ms),
    }
}

impl MarginWindow {
    /// The formats of the tab at `ix`, in manifest order: its surface editor's, or the ones the
    /// extension that claimed a text tab's file exports through its exporter module. Empty when
    /// there is no such tab or its editor declares none.
    pub(super) fn export_formats_at(&self, ix: usize, cx: &gpui::App) -> Vec<ExportFormat> {
        let Some(tab) = self.tabs.get(ix) else {
            return Vec::new();
        };
        match &tab.editor {
            TabEditor::Extension(view) => view.read(cx).editor().exports.clone(),
            TabEditor::Text(_) => tab
                .exporter
                .as_ref()
                .map(|editor| editor.exports.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// The producer of the tab with id `tab_id`, with the text it holds now. `None` when the tab
    /// is gone, exports nothing, or its exporter's runtime did not start.
    pub(super) fn export_producer(
        &self,
        tab_id: TabId,
        cx: &gpui::App,
    ) -> Option<Box<dyn Producer + Send>> {
        let tab = self.tabs.iter().find(|tab| tab.id == tab_id)?;
        let document = tab.file_path().map(Path::to_path_buf);
        match &tab.editor {
            TabEditor::Extension(view) => {
                let view = view.read(cx);
                Some(Box::new(SurfaceProducer::new(
                    view.editor().exports.clone(),
                    view.link(),
                    document,
                )))
            }
            TabEditor::Text(editor) => {
                let text = editor.read(cx).text(cx);
                let exporter = tab.exporter.as_ref()?;
                let producer = TextProducer::for_editor(
                    exporter,
                    document,
                    tab.name(),
                    std::sync::Arc::new(move || text.clone()),
                    Themes::current(cx),
                    Some(std::sync::Arc::new(
                        crate::component::imports::Imports::current(exporter, cx),
                    )),
                )?;
                Some(Box::new(producer))
            }
            _ => None,
        }
    }

    /// The formats of the active tab's editor, in manifest order. Empty without a tab or when
    /// its editor declares none.
    pub(super) fn active_export_formats(&self, cx: &gpui::App) -> Vec<ExportFormat> {
        self.active
            .map(|ix| self.export_formats_at(ix, cx))
            .unwrap_or_default()
    }

    /// Whether the editor of the tab at `ix` shows its own export screen. A surface editor whose
    /// manifest says `exportScreen` has one while it has not started (a Preview tab), and
    /// afterwards when its process declared `export.screen` in `hello`.
    pub(super) fn export_screen_at(&self, ix: usize, cx: &gpui::App) -> bool {
        match self.tabs.get(ix).map(|tab| &tab.editor) {
            Some(TabEditor::Extension(view)) => view.read(cx).has_export_screen(),
            _ => false,
        }
    }

    /// What File › Export shows: the formats as (id, label), and whether an export of the active
    /// tab is running.
    pub(super) fn export_menu(&self, cx: &gpui::App) -> (Vec<(String, String)>, bool) {
        let formats = self
            .active_export_formats(cx)
            .into_iter()
            .map(|f| (f.id, f.label))
            .collect();
        let exporting = self
            .active
            .and_then(|ix| self.tabs.get(ix))
            .is_some_and(|tab| self.exporting.contains(&tab.id));
        (formats, exporting)
    }

    /// Whether the Export action is available: the active tab has formats and none of its
    /// exports is running.
    pub(super) fn can_export(&self, cx: &gpui::App) -> bool {
        let (formats, exporting) = self.export_menu(cx);
        let screen = self.active.is_some_and(|ix| self.export_screen_at(ix, cx));
        (!formats.is_empty() || screen) && !exporting
    }

    /// File › Export… for an editor with its own export screen. A tab that shows its Preview
    /// switches to Edit first, which starts the editor, and the editor gets `showExport` once it
    /// is ready. Writes no file.
    pub(super) fn show_export_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active.filter(|ix| *ix < self.tabs.len()) else {
            return;
        };
        if !self.export_screen_at(ix, cx) {
            return;
        }
        self.set_surface_preview(ix, false, window, cx);
        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
            view.update(cx, |view, cx| view.show_export(window, cx));
        }
    }

    /// Exports the active tab in the format `format`: the Save panel as a sheet, then the service
    /// on the background executor. Cancelling the panel exports nothing.
    pub(super) fn export_active(
        &mut self,
        format: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.active.filter(|ix| *ix < self.tabs.len()) else {
            return;
        };
        let tab_id = self.tabs[ix].id;
        if self.exporting.contains(&tab_id) {
            return;
        }
        let formats = self.export_formats_at(ix, cx);
        let Some(chosen) = formats.iter().find(|f| f.id == format).cloned() else {
            return;
        };
        let document = self.tabs[ix].file_path().map(Path::to_path_buf);
        let name = self.tabs[ix].name();

        let stem = Path::new(&name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        let directory = document
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| margin_agent::platform::home_dir().map(|h| h.join("Documents")));
        let panel = PanelRequest {
            kind: PickKind::Save,
            title: None,
            filters: vec![FileFilter {
                name: chosen.label.clone(),
                extensions: vec![chosen.extension.clone()],
            }],
            directory,
            file_name: Some(match &document {
                Some(document) => write::default_target(document, &chosen.id, &chosen.extension)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| format!("{stem}.{}", chosen.extension)),
                None => format!("{stem}.{}", chosen.extension),
            }),
        };
        self.exporting.push(tab_id);
        let answer = panels::show(panel, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let target: Option<PathBuf> = answer
                .await
                .ok()
                .flatten()
                .and_then(|paths| paths.into_iter().next());
            let Some(target) = target else {
                this.update(cx, |this, cx| this.finish_export(tab_id, cx))
                    .ok();
                return;
            };
            let target = absolute(&target).unwrap_or(target);
            let id = chosen.id.clone();
            // The text is read now, after the panel closed, so the file holds what the tab holds
            // when the person confirms.
            let producer = this
                .update(cx, |this, cx| this.export_producer(tab_id, cx))
                .ok()
                .flatten();
            let Some(producer) = producer else {
                this.update(cx, |this, cx| this.finish_export(tab_id, cx))
                    .ok();
                return;
            };
            let result = cx
                .background_spawn(async move {
                    export(
                        producer.as_ref(),
                        &id,
                        &Default::default(),
                        &target,
                        true,
                        export_timeout(),
                    )
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.finish_export(tab_id, cx);
                let (message, detail, level) = match result {
                    Ok(done) => {
                        let size = human_size(done.bytes as u64);
                        let notice = format!("Exported {} ({size}).", file_name(&done.path));
                        if let Some(tab) = this.tabs.iter().find(|tab| tab.id == tab_id) {
                            tab.chat.update(cx, |chat, cx| chat.push_notice(notice, cx));
                        }
                        if done.warnings.is_empty() {
                            return;
                        }
                        (
                            format!("Exported \"{name}\" ({size})."),
                            done.warnings.join("\n"),
                            PromptLevel::Info,
                        )
                    }
                    Err(error) => (
                        format!("Couldn't export \"{name}\" as {}.", chosen.label),
                        error.message,
                        PromptLevel::Warning,
                    ),
                };
                drop(crate::alert::prompt(
                    window,
                    level,
                    &message,
                    Some(&detail),
                    &["OK"],
                    cx,
                ));
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_export(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.exporting.retain(|id| *id != tab);
        cx.notify();
    }
}
