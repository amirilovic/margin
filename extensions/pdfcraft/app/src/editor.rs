//! PdfCraft as a Margin editor: one embedded [`PdfCraftApp`] per open PDF, drawn by
//! `margin-editor`.
//!
//! - The app runs in embedded mode, Margin's patch of PdfCraft (`vendor/PATCHES.md`): no title bar,
//!   document tabs, Home, menu bar or AI assistant, and no command that opens, saves, prints,
//!   exports, closes or switches documents or windows. Its mode bar, tool panels, side panels,
//!   page view, find, zoom and page navigation stay.
//! - Opening goes through the app's own open, so an encrypted file asks for its password inside
//!   the tab. Saving writes what PdfCraft's own Save writes: an incremental update of the file.
//! - `encode` gives Margin history snapshots, cached by the document's edit generation so an
//!   unchanged document encodes to the same bytes: the file's own, while nothing changed.
//! - The agent's tool calls run on the app's own session (`mcp.rs`), so they show at once and
//!   share PdfCraft's undo history.
//! - File pickers are Margin's panels (`files.rs`), and files dropped on a dialog or the page grid
//!   reach the app; dropped elsewhere they go back to Margin, which opens them as tabs.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use margin_editor::{DocRect, Editor, FileInfo, MarginFiles, Rect, Selection, ThemeMode};
use pdfcraft_ui_egui::PdfCraftApp;
use serde_json::Value;

use crate::files::CraftFiles;
use crate::mcp::McpHost;

pub struct PdfcraftEditor {
    app: Rc<RefCell<PdfCraftApp>>,
    ctx: egui::Context,
    mcp: McpHost,
    /// The name Margin gave the file.
    name: String,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// Margin refused the last save, so the document stays dirty.
    failed: bool,
    /// Each `save` Margin has not answered yet, oldest first: the bytes and the edit generation
    /// they encode.
    sent: VecDeque<(u64, Arc<Vec<u8>>)>,
    /// The last snapshot and the edit generation it encodes.
    encoded: Option<(u64, Vec<u8>)>,
}

impl PdfcraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        let files: Arc<dyn craft::host::Files> = Arc::new(CraftFiles::new(files));
        let app = Rc::new(RefCell::new(PdfCraftApp::embedded_with_files(
            ctx,
            Some(files),
        )));
        Self {
            mcp: McpHost::new(app.clone(), ctx.clone()),
            app,
            ctx: ctx.clone(),
            name: String::new(),
            broken: false,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
        }
    }

    fn not_open(&self) -> String {
        if self.broken {
            format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            )
        } else {
            format!("{} is not open yet: it waits for its password", self.name)
        }
    }
}

impl Editor for PdfcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Document.pdf".to_string()
        } else {
            file.name.clone()
        };
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("PdfCraft is busy".into());
        };
        let opened = app.host_open(&self.ctx, &self.name, bytes);
        self.ctx.request_repaint();
        self.broken = opened.is_err();
        if let Err(why) = &opened {
            log::error!("couldn't open {}: {why}", self.name);
        }
        opened
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a document without unsaved edits, or one whose edits it undoes, so
        // replacing it loses nothing. A `saved` for the old document is not coming.
        self.sent.clear();
        self.failed = false;
        self.encoded = None;
        let Ok(mut app) = self.app.try_borrow_mut() else {
            log::error!("reload: PdfCraft is busy");
            return;
        };
        let result = if app.host_document().is_some() {
            app.host_reload(&self.ctx, bytes)
        } else if app.host_asks_password() {
            // Still waiting for the password of the version before: that one is gone.
            Err("the file changed while its password was asked for; reopen the tab".to_string())
        } else {
            app.host_open(&self.ctx, &self.name, bytes)
        };
        match result {
            Ok(()) => self.broken = false,
            Err(why) => {
                // What is on screen is not what Margin asked for: the tab shows unsaved changes, so
                // the person sees it and a save writes what is shown, not a stale mix.
                log::error!("reload failed: {why}");
                self.failed = true;
            }
        }
        self.ctx.request_repaint();
    }

    fn is_dirty(&self) -> bool {
        self.failed || self.app.try_borrow().is_ok_and(|app| app.host_dirty())
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "PdfCraft is busy".to_string())?;
        if self.broken || app.host_document().is_none() {
            return Err(self.not_open());
        }
        let bytes = app.host_save_bytes(&self.ctx)?;
        let generation = app.host_generation().unwrap_or_default();
        self.sent.push_back((generation, bytes.clone()));
        Ok(bytes.as_ref().clone())
    }

    fn save_answered(&mut self, saved: bool) {
        let Some((generation, bytes)) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        // Edits made since the save stay unsaved: only the document as sent counts as saved, and
        // rebasing it on bytes without those edits would lose them.
        if saved
            && let Ok(mut app) = self.app.try_borrow_mut()
            && app.host_generation() == Some(generation)
            && !app.host_saved(&self.ctx, bytes)
        {
            log::warn!(
                "{} was written, but PdfCraft could not reopen it",
                self.name
            );
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        let app = self
            .app
            .try_borrow()
            .map_err(|_| "PdfCraft is busy".to_string())?;
        if self.broken || app.host_document().is_none() {
            return Err(self.not_open());
        }
        let generation = app.host_generation().unwrap_or_default();
        if let Some((at, bytes)) = &self.encoded
            && *at == generation
        {
            return Ok(bytes.clone());
        }
        let bytes = app.host_snapshot_bytes()?.as_ref().clone();
        drop(app);
        self.encoded = Some((generation, bytes.clone()));
        Ok(bytes)
    }

    /// Only the snapshot is taken here: the displayed bytes, the working bytes, the page list and
    /// the permission check. The rendering, zipping, text extraction and flattening run in the job
    /// on a worker thread. Nothing is saved, so the dirty flag, the undo stack and the file stay
    /// as they were.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        let Some(kind) = crate::export::Format::parse(format) else {
            return Some(Err(format!("PdfCraft cannot export to {format}")));
        };
        let app = match self.app.try_borrow() {
            Ok(app) => app,
            Err(_) => return Some(Err("PdfCraft is busy".to_string())),
        };
        let Some(id) = app.host_document().filter(|_| !self.broken) else {
            return Some(Err(self.not_open()));
        };
        let Some(doc) = app.session.get(id) else {
            return Some(Err(self.not_open()));
        };
        if !doc.allows_copying() {
            return Some(Err(crate::export::NO_COPYING.to_string()));
        }
        let src = doc.export_source();
        let Some(view) = app.views.first() else {
            return Some(Err(self.not_open()));
        };
        let pages =
            match crate::export::pages_for(kind, view.current(), &view.selected.items, src.pages) {
                Ok(pages) => pages,
                Err(e) => return Some(Err(e)),
            };
        // Only a flattened PDF starts from the working file.
        let bytes = if kind == crate::export::Format::Flattened {
            match app.host_snapshot_bytes() {
                Ok(bytes) => bytes,
                Err(e) => return Some(Err(crate::export::sentence(&e))),
            }
        } else {
            Arc::default()
        };
        let snapshot = crate::export::Snapshot {
            src,
            pages,
            stem: std::path::Path::new(&self.name)
                .file_stem()
                .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned()),
            bytes,
            password: doc.password.clone(),
            name: self.name.clone(),
        };
        Some(Ok(Box::new(move || crate::export::run(kind, snapshot))))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        match self.export_job(format) {
            Some(job) => job?(),
            None => Err(format!("PdfCraft cannot export to {format}")),
        }
    }

    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let selected = self.app.try_borrow().ok()?.host_selection(ctx)?;
        let zoom = ctx.zoom_factor();
        Some(Selection {
            address: selected.address.to_string(),
            kind: selected.kind.to_string(),
            label: selected.label,
            text: selected.text,
            rect: selected.page_rect.map(|(_, r)| DocRect {
                x: f64::from(r.min.x),
                y: f64::from(r.min.y),
                width: f64::from(r.width()),
                height: f64::from(r.height()),
            }),
            view_rect: selected.view_rect.map(|v| Rect {
                x: v.min.x * zoom,
                y: v.min.y * zoom,
                width: v.width() * zoom,
                height: v.height() * zoom,
            }),
        })
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.host_set_dark(mode == ThemeMode::Dark);
        }
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // What the desktop app's eframe shell does before each frame: the runtime's output to the
        // app and the app's input to the coming passes, then the app's own per-frame logic.
        let Ok(mut app) = self.app.try_borrow_mut() else {
            raw.dropped_files.clear();
            raw.hovered_files.clear();
            return;
        };
        // Files dropped where they would open as other documents go back to Margin, which opens
        // them as tabs; a dialog (Fill & Sign's Scan) or the page grid takes them.
        if !app.host_takes_drops() {
            raw.dropped_files.clear();
            raw.hovered_files.clear();
        }
        app.host_before_input(ctx, raw);
        app.host_logic(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.host_ui(ui);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_export_tests.rs"]
mod export_tests;
