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

/// The documents' egui contexts, woken when the system fonts are indexed.
static CONTEXTS: std::sync::Mutex<Vec<egui::Context>> = std::sync::Mutex::new(Vec::new());

/// Indexes the system fonts on a background thread, as FigCraft's desktop app does, then redraws
/// every open document with them.
pub fn scan_fonts_in_background() {
    let spawned = std::thread::Builder::new()
        .name("font-scan".into())
        .spawn(|| {
            let started = std::time::Instant::now();
            figcraft_text::scan_system_fonts();
            log::info!("system fonts indexed in {:?}", started.elapsed());
            let contexts = CONTEXTS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for ctx in contexts.iter() {
                ctx.request_repaint();
            }
        });
    if let Err(error) = spawned {
        log::error!("couldn't start the font scan: {error}");
    }
}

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
    /// The board was just opened: fit it in view with nothing selected once the canvas has a size.
    fit_pending: bool,
}

impl FigcraftEditor {
    pub fn new(ctx: &egui::Context, files: margin_editor::MarginFiles) -> Self {
        Self::with_pasteboard(ctx, files, margin_editor::clipboard::system())
    }

    /// An editor whose copy and paste go through `pasteboard`.
    pub fn with_pasteboard(
        ctx: &egui::Context,
        files: margin_editor::MarginFiles,
        pasteboard: Box<dyn margin_editor::clipboard::Pasteboard>,
    ) -> Self {
        // The UI runtime FigCraft's egui UI is hosted by. Margin owns the window, so there is none.
        figcraft_ui_egui::framework::install_headless(ctx);
        CONTEXTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(ctx.clone());
        let want_save = Rc::new(Cell::new(false));
        let dark = Rc::new(Cell::new(false));
        let mut session = Session::empty();
        // Light or dark follows Margin, which arrives as egui's system theme.
        session.prefs.theme = "system".into();
        let services = MarginServices::new(want_save.clone(), dark.clone(), files, pasteboard);
        let mut app = FigApp::new(session, Box::new(services));
        // One file, no FigCraft tabs, panels, Share or built-in agent: Margin has those.
        app.set_embedded(true);
        let app = Rc::new(RefCell::new(app));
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
            fit_pending: false,
        }
    }

    /// Fits the whole board in view with nothing selected, the start state of a board tab. The
    /// fit needs the canvas's size, which the first frame sets, so it waits for that.
    fn fit_when_sized(&mut self, app: &mut FigApp) {
        if !self.fit_pending {
            return;
        }
        let sized = app
            .session
            .ds()
            .is_ok_and(|ds| ds.view.vw > 0.0 && ds.view.vh > 0.0);
        if !sized {
            return;
        }
        self.fit_pending = false;
        for (command, params) in [("select.none", json!({})), ("view.zoomFit", json!({}))] {
            if let Err(why) = app.session.execute(command, &params) {
                log::warn!("{command} on open: {why}");
            }
        }
        self.ctx.request_repaint();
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
        self.fit_pending = true;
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

    /// The snapshot is Arc clones plus the versions list; the thumbnail and the encoding run on a
    /// worker thread, so a large board does not stall frames.
    fn encode_job(&mut self) -> Option<Result<margin_editor::EncodeJob, String>> {
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so it is not saved",
                self.name
            )));
        }
        let app = match self.app.try_borrow() {
            Ok(app) => app,
            Err(_) => return Some(Err("FigCraft is busy".to_string())),
        };
        let ds = match app.session.ds() {
            Ok(ds) => ds,
            Err(e) => return Some(Err(e.to_string())),
        };
        if let Some((doc, bytes)) = &self.encoded
            && Arc::ptr_eq(doc, &ds.doc)
        {
            let bytes = bytes.clone();
            return Some(Ok(Box::new(move || Ok(bytes))));
        }
        let snapshot = FileSnapshot::of(ds);
        let name = self.name.clone();
        Some(Ok(Box::new(move || {
            snapshot
                .encode()
                .map_err(|e| format!("couldn't encode {name}: {e}"))
        })))
    }

    /// The snapshot is an `Arc<Document>` and the ids; the render runs on a worker thread. The
    /// export never touches the app, so the dirty flag, the undo stack and the file stay as they
    /// were, and nothing asks Margin to save.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        if !crate::export::knows(format) {
            return Some(Err(format!("FigCraft cannot export to {format}")));
        }
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            )));
        }
        let app = match self.app.try_borrow() {
            Ok(app) => app,
            Err(_) => return Some(Err("FigCraft is busy".to_string())),
        };
        if format == crate::export::HTML {
            // The whole file, whatever is selected or open: every page, opening on the current one.
            let doc = match app.session.ds() {
                Ok(ds) => ds.doc.clone(),
                Err(e) => return Some(Err(e.to_string())),
            };
            let current = match app.session.page() {
                Ok(page) => page,
                Err(e) => return Some(Err(e.to_string())),
            };
            let pages = doc.pages.clone();
            let name = std::path::Path::new(&self.name)
                .file_stem()
                .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned());
            return Some(Ok(Box::new(move || {
                crate::export::page_html(&doc, &pages, current, &name)
            })));
        }
        // The selected layers, else the top-level layers of the current page.
        let ids = match figcraft_engine::cmd::file::export_ids(&app.session, &json!({})) {
            Ok(ids) => ids,
            Err(_) => return Some(Err("nothing to export".to_string())),
        };
        let doc = match app.session.ds() {
            Ok(ds) => ds.doc.clone(),
            Err(e) => return Some(Err(e.to_string())),
        };
        let format = format.to_string();
        Some(Ok(Box::new(move || {
            crate::export::export(&doc, &ids, &format)
        })))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        match self.export_job(format) {
            Some(job) => job?(),
            None => Err(format!("FigCraft cannot export to {format}")),
        }
    }

    /// The first selected node, addressed by the id every FigCraft tool takes (`get_node`,
    /// `create_node` parents, `run_command` ids).
    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let app = self.app.try_borrow().ok()?;
        let ds = app.session.ds().ok()?;
        let id = *ds.selection.first()?;
        let node = ds.doc.node(id)?;
        let text = node_text(&ds.doc, node);
        let mut label = selection_label(&ds.doc, node, text.as_deref());
        if ds.selection.len() > 1 {
            label.push_str(&format!(" and {} more", ds.selection.len() - 1));
        }
        let kind = if node.kind.text().is_some() {
            "text"
        } else {
            "node"
        };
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
        // Pictures dropped on the board are placed on it; a document dropped here goes back to
        // Margin, which opens it as a tab.
        raw.dropped_files
            .retain(|f| !crate::services::is_document(f.path()));
        raw.hovered_files
            .retain(|f| !f.path.as_deref().is_some_and(crate::services::is_document));
        let Ok(mut app) = self.app.try_borrow_mut() else {
            raw.dropped_files.clear();
            return;
        };
        // What the desktop app's `App::raw_input_hook` does: the runtime's frame input, then the
        // input the control channel queued.
        app.before_input(ctx);
        let events = figcraft_ui_egui::windows::take_input(&mut app, raw.viewport_id);
        raw.events.extend(events);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let app = self.app.clone();
        if let Ok(mut app) = app.try_borrow_mut() {
            app.ui(ui);
            self.fit_when_sized(&mut app);
        }
    }
}

/// A node's own text, or for a sticky or shape the text inside it.
fn node_text(doc: &Document, node: &figcraft_doc::Node) -> Option<String> {
    if let Some(text) = node.kind.text() {
        return Some(text.characters.clone());
    }
    node.children
        .iter()
        .filter_map(|child| doc.node(*child))
        .find_map(|child| child.kind.text().map(|t| t.characters.clone()))
}

/// What the chat chip says: the node's name and where it is, for example `Sticky · Went well`
/// for a sticky in the "Went well" section, or `Text · Retrospective` for a loose text.
fn selection_label(doc: &Document, node: &figcraft_doc::Node, text: Option<&str>) -> String {
    let type_name = title_case(node.kind.type_name());
    let name = if node.name.is_empty() || node.kind.text().is_some() {
        type_name
    } else {
        node.name.clone()
    };
    let section = node
        .parent
        .and_then(|parent| doc.node(parent))
        .filter(|parent| parent.kind.type_name() == "SECTION" && !parent.name.is_empty())
        .map(|parent| parent.name.clone());
    let detail = section.or_else(|| {
        text.map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    });
    match detail {
        Some(detail) if detail != name => format!("{name} · {}", shorten(&detail, LABEL_TEXT)),
        _ => name,
    }
}

/// `FRAME` as `Frame`.
fn title_case(name: &str) -> String {
    let lower = name.to_lowercase().replace('_', " ");
    let mut chars = lower.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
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
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_clipboard_tests.rs"]
mod clipboard_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_export_tests.rs"]
mod export_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn type_names_read_as_words() {
        assert_eq!(title_case("FRAME"), "Frame");
        assert_eq!(title_case("BOOLEAN_OPERATION"), "Boolean operation");
    }

    /// A board's bytes, as `--new-board empty` writes them.
    fn empty_board() -> Vec<u8> {
        let mut session = figcraft_engine::Session::empty();
        session
            .execute("file.newBoard", &json!({"name": "Board"}))
            .unwrap();
        FileSnapshot::of(session.ds().unwrap()).encode().unwrap()
    }

    #[test]
    fn an_open_board_is_the_only_file_and_no_command_opens_another() {
        let ctx = egui::Context::default();
        let mut editor = FigcraftEditor::new(&ctx, margin_editor::MarginFiles::new(ctx.clone()));
        let file = FileInfo {
            name: "plan.figcraft".into(),
            ..FileInfo::default()
        };
        editor.open(&file, empty_board()).unwrap();
        let mut app = editor.app.borrow_mut();
        assert!(app.embedded);
        for command in [
            "file.new",
            "file.newBoard",
            "file.open",
            "file.close",
            "file.reopenClosed",
            "doc.nextTab",
            "doc.home",
            "window.new",
            "app.preferences",
            "agent.renameLayers",
        ] {
            assert!(app.run(command, json!({})).is_none(), "{command} ran");
            assert_eq!(
                app.session.docs.len(),
                1,
                "{command} changed the open files"
            );
        }
        // The rest still runs.
        assert!(app.run("view.zoomFit", json!({})).is_some());
        assert!(figcraft_ui_egui::embedded::refuses("file.new"));
    }

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(shorten("Went well", 40), "Went well");
        assert_eq!(shorten("Went well\nand more", 40), "Went well…");
        assert_eq!(shorten("abcdefgh", 4), "abcd…");
    }
}
