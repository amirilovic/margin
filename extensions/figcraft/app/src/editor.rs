//! FigCraft as a Margin editor: one [`FigApp`] per open document, drawn by `margin-editor`.
//!
//! Ported from Band's FigCraft extension (`band-extensions/extensions/figcraft/app/src/editor.rs`)
//! to FigCraft v0.21.0 and to `margin_editor::Editor`. The changes: the app is native and
//! headless (`framework::install_headless`), every document gets its own app and egui context,
//! saving always writes `.figcraft` (FigCraft cannot write `.jam`), `encode` gives Margin
//! history snapshots, and the selection carries its rectangle in view points.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use figcraft_doc::Document;
use figcraft_engine::Session;
use figcraft_engine::cmd::file::FileSnapshot;
use figcraft_ui_egui::{FigApp, control};
use margin_editor::{DocRect, Editor, FileInfo, Rect, Selection, ThemeMode};
use serde_json::{Value, json};

use crate::mcp::McpHost;
use crate::services::MarginServices;

/// The longest node text shown in a selection label.
const LABEL_TEXT: usize = 40;

pub struct FigcraftEditor {
    app: Rc<RefCell<FigApp>>,
    ctx: egui::Context,
    mcp: McpHost,
    /// The name Margin gave the file, which tells FigCraft the format.
    name: String,
    /// Set by FigCraft's own File > Save through `Services::download`.
    want_save: Rc<Cell<bool>>,
    dark: Rc<Cell<bool>>,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// Margin refused the last save, so the file stays dirty even if FigCraft marked it saved.
    failed: bool,
    /// The document as of each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Arc<Document>>,
    /// The last encoding, kept while the document is the same, so a snapshot of an unchanged
    /// document gives the same bytes.
    encoded: Option<(Arc<Document>, Vec<u8>)>,
}

impl FigcraftEditor {
    pub fn new(ctx: &egui::Context) -> Self {
        // The UI runtime FigCraft's egui UI is hosted by. Margin owns the window, so there is none.
        figcraft_ui_egui::framework::install_headless(ctx);
        let want_save = Rc::new(Cell::new(false));
        let dark = Rc::new(Cell::new(false));
        let mut session = Session::empty();
        // Light or dark follows Margin, which arrives as egui's system theme.
        session.prefs.theme = "system".into();
        let services = MarginServices::new(want_save.clone(), dark.clone());
        let app = Rc::new(RefCell::new(FigApp::new(session, Box::new(services))));
        let mcp = McpHost::new(app.clone(), ctx.clone());
        Self {
            app,
            ctx: ctx.clone(),
            mcp,
            name: String::new(),
            want_save,
            dark,
            broken: false,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
        }
    }

    /// Close every FigCraft tab and open `bytes` as the only one.
    fn replace_with(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.encoded = None;
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("FigCraft is busy".into());
        };
        while !app.session.docs.is_empty() {
            let closed = control::handle(
                &mut app,
                &self.ctx,
                "engine.execute",
                &json!({"command": "file.close", "params": {"force": true}}),
            );
            if closed.is_err() {
                break;
            }
        }
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        let opened = control::handle(
            &mut app,
            &self.ctx,
            "engine.execute",
            &json!({"command": "file.open", "params": {"name": self.name, "data": data}}),
        );
        self.ctx.request_repaint();
        match opened {
            Ok(_) => {
                self.broken = false;
                Ok(())
            }
            Err(why) => {
                log::error!("couldn't open {}: {why}", self.name);
                app.show_error(why.clone());
                self.broken = true;
                Err(why)
            }
        }
    }

    /// The `.figcraft` bytes of the open document, and the document they encode.
    fn encode_figcraft(&mut self) -> Result<(Vec<u8>, Arc<Document>), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let app = self
            .app
            .try_borrow()
            .map_err(|_| "FigCraft is busy".to_string())?;
        let ds = app.session.ds().map_err(|e| e.to_string())?;
        if let Some((doc, bytes)) = &self.encoded
            && Arc::ptr_eq(doc, &ds.doc)
        {
            return Ok((bytes.clone(), doc.clone()));
        }
        let bytes = FileSnapshot::of(ds)
            .encode()
            .map_err(|e| format!("couldn't encode {}: {e}", self.name))?;
        let doc = ds.doc.clone();
        drop(app);
        self.encoded = Some((doc.clone(), bytes.clone()));
        Ok((bytes, doc))
    }
}

impl Editor for FigcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Board.figcraft".to_string()
        } else {
            file.name.clone()
        };
        self.replace_with(&bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a document without unsaved edits, or one whose edits it undoes, so
        // closing the open file loses nothing. A `saved` for the old file is not coming.
        self.sent.clear();
        self.failed = false;
        if let Err(why) = self.replace_with(&bytes) {
            log::error!("reload failed: {why}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed
            || self.app.try_borrow().is_ok_and(|app| {
                app.session
                    .docs
                    .iter()
                    .any(figcraft_engine::DocState::is_dirty)
            })
    }

    fn take_save_request(&mut self) -> bool {
        self.want_save.replace(false)
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, doc) = self.encode_figcraft()?;
        self.sent.push_back(doc);
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(snapshot) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        if saved
            && let Ok(mut app) = self.app.try_borrow_mut()
            && let Some(ds) = app
                .session
                .docs
                .iter_mut()
                .find(|d| Arc::ptr_eq(&d.doc, &snapshot))
        {
            // Edits made since the save stay unsaved: only the document as sent counts as saved.
            ds.mark_saved();
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_figcraft().map(|(bytes, _)| bytes)
    }

    /// The first selected node, addressed by the id every FigCraft tool takes (`get_node`,
    /// `create_node` parents, `run_command` ids).
    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let app = self.app.try_borrow().ok()?;
        let ds = app.session.ds().ok()?;
        let id = *ds.selection.first()?;
        let node = ds.doc.node(id)?;
        let kind_name = node.kind.type_name();
        let text = node.kind.text().map(|t| t.characters.clone());
        let named = if node.name.is_empty() {
            None
        } else {
            Some(node.name.clone())
        };
        let detail = text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .or(named);
        let mut label = match detail {
            Some(detail) if detail != kind_name => {
                format!("{kind_name} · {}", shorten(&detail, LABEL_TEXT))
            }
            _ => kind_name.to_string(),
        };
        if ds.selection.len() > 1 {
            label.push_str(&format!(" and {} more", ds.selection.len() - 1));
        }
        let kind = if text.is_some() { "text" } else { "node" };
        let bounds = ds.doc.world_bounds(id);
        let rect = bounds.map(|b| DocRect {
            x: b.x0,
            y: b.y0,
            width: b.x1 - b.x0,
            height: b.y1 - b.y0,
        });
        // egui's points are the view's points divided by FigCraft's interface zoom.
        let zoom = ctx.zoom_factor();
        let canvas = app.canvas.rect;
        let view_rect = bounds.and_then(|b| {
            let min = app.to_screen(b.x0, b.y0);
            let max = app.to_screen(b.x1, b.y1);
            let shown = egui::Rect::from_min_max(min, max);
            canvas.intersects(shown).then(|| Rect {
                x: shown.min.x * zoom,
                y: shown.min.y * zoom,
                width: shown.width() * zoom,
                height: shown.height() * zoom,
            })
        });
        Some(Selection {
            address: id.to_string(),
            kind: kind.into(),
            label,
            text,
            rect,
            view_rect,
        })
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        self.dark.set(mode == ThemeMode::Dark);
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        // What the desktop app's `App::raw_input_hook` does: the runtime's frame input, then the
        // input the control channel queued.
        app.before_input(ctx);
        let events = figcraft_ui_egui::windows::take_input(&mut app, raw.viewport_id);
        raw.events.extend(events);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.ui(ui);
        }
    }
}

/// `text` on one line, cut to `max` characters with an ellipsis.
fn shorten(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= max && !text.trim().contains('\n') {
        return line.to_string();
    }
    let cut: String = line.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(shorten("Went well", 40), "Went well");
        assert_eq!(shorten("Went well\nand more", 40), "Went well…");
        assert_eq!(shorten("abcdefgh", 4), "abcd…");
    }
}
