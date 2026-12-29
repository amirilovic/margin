//! VectorCraft as a Margin editor: one embedded [`VectorcraftApp`] per open document, drawn by
//! `margin-editor`.
//!
//! - VectorCraft runs on the craft framework, so each document's egui context gets the craft
//!   runtime (`embed::install`) with no windows, and the app runs in embedded mode, Margin's patch
//!   of VectorCraft (`vendor/PATCHES.md`): no title bar, document tabs or Home screen, and no
//!   command that opens, saves, closes or switches documents.
//! - Saving encodes the open file's own format: SVG through VectorCraft's SVG writer, `.vectorcraft`
//!   through its native writer. A document that has not changed since it was opened or last saved
//!   gives back the bytes the file has, so opening and saving an SVG does not rewrite it.
//! - `encode` gives Margin history snapshots, cached by the document the session holds, so an
//!   unchanged drawing encodes to the same bytes.
//! - The selection names the selected object and carries its bounds in view points, for the "In
//!   chat" outline.
//! - File pickers are Margin's panels (`files.rs`): Place and the other one-file tools work; Open
//!   and Save As stay refused.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use craft::host::target::ShellInfo;
use craft::platform::clipboard::Clipboard;
#[cfg(not(target_os = "linux"))]
use craft::platform::clipboard::SystemClipboard;
use craft::ui::InstallSpec;
use craft::ui::shell::embed;
use craft::window::system::NoWindows;
use margin_editor::{DocRect, Editor, FileInfo, MarginFiles, Rect, Selection, ThemeMode};
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::{Services, VectorcraftApp};

use crate::files::CraftFiles;
use crate::mcp::McpHost;

/// The longest object name shown in a chip label.
const LABEL_TEXT: usize = 40;

/// What a `save` sent to Margin: the drawing as it was and the bytes written for it.
struct Sent {
    snapshot: Arc<Document>,
    bytes: Vec<u8>,
}

pub struct VectorcraftEditor {
    app: Rc<RefCell<VectorcraftApp>>,
    ctx: egui::Context,
    mcp: McpHost,
    files: Arc<dyn craft::host::Files>,
    /// The name Margin gave the file.
    name: String,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// The bytes the file has, as far as this editor knows: those it was opened with, or the last
    /// ones Margin wrote. An unchanged document encodes to them.
    bytes: Vec<u8>,
    /// Margin refused the last save, so the document stays dirty.
    failed: bool,
    /// Each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Sent>,
    /// The theme Margin last gave, which every new session starts with.
    brightness: &'static str,
    /// The last encoding and the drawing it encodes.
    encoded: Option<(Arc<Document>, Vec<u8>)>,
}

/// The system clipboard; on Linux the one through Margin (`margin_clipboard.rs`).
#[cfg(not(target_os = "linux"))]
fn system_clipboard() -> SystemClipboard {
    SystemClipboard::new()
}

#[cfg(target_os = "linux")]
fn system_clipboard() -> crate::margin_clipboard::MarginClipboard {
    crate::margin_clipboard::MarginClipboard::new()
}

impl VectorcraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        // The craft UI runtime VectorCraft's interface needs, with no native windows: Margin owns
        // the window. The clipboard is the system's: VectorCraft's paste reads the installed
        // clipboard (pictures, other Craft apps' objects), not egui's paste event.
        let spec = InstallSpec::new(ShellInfo::current(), Arc::new(NoWindows))
            .app_id("vectorcraft")
            .clipboard(Clipboard::new(system_clipboard()));
        if let Err(error) = embed::install(ctx, spec, &vectorcraft_ui_egui::ui_fonts()) {
            log::error!("the craft runtime did not install: {error:?}");
        }
        // The default host with Margin's file panels (`files.rs`) and in-memory settings, so
        // nothing in the person's own VectorCraft settings changes.
        let files: Arc<dyn craft::host::Files> = Arc::new(CraftFiles::new(files));
        let app = Rc::new(RefCell::new(blank_app(&files)));
        Self {
            mcp: McpHost::new(app.clone(), ctx.clone()),
            app,
            ctx: ctx.clone(),
            files,
            name: String::new(),
            broken: false,
            bytes: Vec::new(),
            failed: false,
            sent: VecDeque::new(),
            brightness: "light",
            encoded: None,
        }
    }

    /// Replace whatever is open with `bytes` as the only document.
    fn replace_with(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.encoded = None;
        self.sent.clear();
        self.failed = false;
        self.ctx.request_repaint();
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("VectorCraft is busy".into());
        };
        match open_session(&self.name, &bytes) {
            Ok(mut session) => {
                session.prefs.ui_brightness = self.brightness.to_string();
                *app = new_app(session, &self.files);
                self.bytes = bytes;
                self.broken = false;
                Ok(())
            }
            Err(why) => {
                log::error!("couldn't open {}: {why}", self.name);
                app.status(format!("{}: {why}", self.name));
                self.broken = true;
                Err(why)
            }
        }
    }

    /// The document's bytes and the drawing they encode. A drawing that has not changed since the
    /// file was opened or last written gives the file's own bytes.
    fn encode_doc(&mut self) -> Result<(Vec<u8>, Arc<Document>), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let app = self
            .app
            .try_borrow()
            .map_err(|_| "VectorCraft is busy".to_string())?;
        let state = app.session.active().ok_or("no document is open")?;
        let doc = state.doc.clone();
        if !state.is_dirty() {
            return Ok((self.bytes.clone(), doc));
        }
        if let Some((at, bytes)) = &self.encoded
            && Arc::ptr_eq(at, &doc)
        {
            return Ok((bytes.clone(), doc));
        }
        drop(app);
        let format = save_format(&self.name);
        let bytes = vectorcraft_engine::cmd::fileio::encode(&doc, format, &json!({}))
            .map_err(|e| format!("couldn't encode {}: {e}", self.name))?;
        self.encoded = Some((doc.clone(), bytes.clone()));
        Ok((bytes, doc))
    }
}

/// The format `name` is written in: `.vectorcraft` natively, anything else as SVG.
pub fn save_format(name: &str) -> &'static str {
    match extension(name).as_str() {
        "vectorcraft" => "vectorcraft",
        _ => "svg",
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// A session with `bytes` open as `name`. Empty bytes make a blank drawing.
pub fn open_session(name: &str, bytes: &[u8]) -> Result<Session, String> {
    let mut session = Session::new();
    // Margin is the only place a drawing is saved or recovered from.
    session.prefs.autosave_recovery = false;
    if bytes.is_empty() {
        session
            .execute("file.new", &json!({"width": 800, "height": 600}))
            .map_err(|e| e.to_string())?;
    } else {
        vectorcraft_engine::cmd::fileio::open_bytes(&mut session, name, bytes, None)
            .map_err(|e| e.to_string())?;
    }
    Ok(session)
}

/// An embedded app around `session`, with Margin's file panels.
fn new_app(session: Session, files: &Arc<dyn craft::host::Files>) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(session, services(files)).with_files(files.clone());
    app.embedded = true;
    app
}

/// The services VectorCraft's exports write through. An export writes whole files: a new file is
/// created without replacing anything and removed again when the write fails part way, and a file
/// the person agreed to replace is written to a temporary file next to it and renamed over it, so
/// a failed or cancelled export leaves nothing half written at the target.
fn services(files: &Arc<dyn craft::host::Files>) -> Services {
    let replace = |files: Arc<dyn craft::host::Files>| {
        move |path: &str, bytes: &[u8]| -> Result<(), String> {
            files
                .write(Path::new(path), bytes, craft::host::WriteIntent::Copy)
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
    };
    let once = replace(files.clone());
    Services {
        write: Some(Box::new(move |path, bytes| once(path, bytes))),
        write_shared: Some(Arc::new(replace(files.clone()))),
        write_new: Some(Arc::new(|path, bytes| {
            match vectorcraft_engine::cmd::fileio::write_new_file_with(path, |file| {
                std::io::Write::write_all(file, bytes)
            }) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                Err(error) => Err(error.to_string()),
            }
        })),
        exists: Some(Arc::new(|path| Path::new(path).exists())),
        ..Services::default()
    }
}

fn blank_app(files: &Arc<dyn craft::host::Files>) -> VectorcraftApp {
    new_app(Session::new(), files)
}

impl Editor for VectorcraftEditor {
    /// VectorCraft's paste reads the installed `SystemClipboard`, not egui's paste event.
    fn reads_clipboard(&self) -> bool {
        true
    }

    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Drawing.svg".to_string()
        } else {
            file.name.clone()
        };
        self.replace_with(bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a document without unsaved edits, or one whose edits it undoes, so
        // replacing it loses nothing. A `saved` for the old document is not coming.
        if let Err(why) = self.replace_with(bytes) {
            log::error!("reload failed: {why}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed
            || self
                .app
                .try_borrow()
                .is_ok_and(|app| app.session.active().is_some_and(|st| st.is_dirty()))
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, snapshot) = self.encode_doc()?;
        self.sent.push_back(Sent {
            snapshot,
            bytes: bytes.clone(),
        });
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(sent) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        if saved {
            self.bytes = sent.bytes;
            // Edits made since the save stay unsaved: only the drawing as sent counts as saved.
            if let Ok(mut app) = self.app.try_borrow_mut()
                && let Some(state) = app.session.active_mut()
            {
                state.mark_saved_as(&sent.snapshot);
            }
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_doc().map(|(bytes, _)| bytes)
    }

    /// The snapshot is an `Arc<Document>`; the encoding runs on a worker thread. The export never
    /// runs a command or touches the encode cache, so the dirty flag, the undo stack and the file
    /// stay as they were, and nothing asks Margin to save.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        self.export_job_with(format, &json!({}))
    }

    fn export_job_with(
        &mut self,
        format: &str,
        options: &Value,
    ) -> Option<Result<margin_editor::ExportJob, String>> {
        if !crate::export::knows(format) {
            return Some(Err(format!("VectorCraft cannot export to {format}")));
        }
        if let Err(error) = crate::export::check_options(format, options) {
            return Some(Err(error));
        }
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            )));
        }
        let doc = {
            let app = match self.app.try_borrow() {
                Ok(app) => app,
                Err(_) => return Some(Err("VectorCraft is busy".to_string())),
            };
            match app.session.active() {
                Some(state) => state.doc.clone(),
                None => return Some(Err("no document is open".to_string())),
            }
        };
        let format = format.to_string();
        let options = options.clone();
        Some(Ok(Box::new(move || {
            crate::export::export(&doc, &format, &options)
        })))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        self.export_with(format, &json!({}))
    }

    fn export_with(
        &mut self,
        format: &str,
        options: &Value,
    ) -> Result<margin_editor::Exported, String> {
        match self.export_job_with(format, options) {
            Some(job) => job?(),
            None => Err(format!("VectorCraft cannot export to {format}")),
        }
    }

    /// File > Export: VectorCraft's own Export As screen opens in the tab. The screen writes
    /// nothing until the person confirms it and picks a file in Margin's save panel.
    fn show_export(&mut self) {
        if self.broken {
            return;
        }
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        if let Err(error) = app.run("file.exportAs", json!({})) {
            log::warn!("Export As did not open: {error}");
        }
        self.ctx.request_repaint();
    }

    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let app = self.app.try_borrow().ok()?;
        selection(&app, ctx)
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        self.brightness = match mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.session.prefs.ui_brightness = self.brightness.to_string();
        }
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Margin opens dropped files as its own tabs. A file dropped here would open as a second
        // document or be placed, so drops never reach VectorCraft.
        raw.dropped_files.clear();
        raw.hovered_files.clear();
        // What the desktop app's shell does before each frame: the app's raw-input hook, the
        // runtime's output to the app and the app's input to the coming passes, then the app's
        // own per-frame logic.
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        app.adopt_context(ctx);
        app.raw_input(ctx, raw);
        embed::before_input(ctx, |out| app.frame_input(out));
        // The file flows (Export As, Place) look the service up on the context, where the runtime
        // installs none. Without the app's host there, a file panel is never asked for and the
        // flow ends without a word. The host is installed again when the app replaces it.
        if craft::host::Host::try_of_ctx(ctx).map(|host| host.generation())
            != Some(app.host.generation())
        {
            (*app.host).clone().install(ctx);
        }
        app.tick(ctx);
        embed::logic(ctx, || embed::CloseDecision::Hold);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.ui(ui);
        }
    }
}

/// The selection as Margin's chip and outline.
///
/// The address is VectorCraft's own `select.set` parameters, `{"ids": [..]}`: the agent restores
/// the selection with `run_command select.set <address>`, after which the paint and transform
/// commands act on it. The label names the object by type and name, `Path · moon`, or counts a
/// group of them.
fn selection(app: &VectorcraftApp, ctx: &egui::Context) -> Option<Selection> {
    let state = app.session.active()?;
    let ids = &state.selection.objects;
    if ids.is_empty() {
        return None;
    }
    let address = serde_json::to_string(&json!({"ids": ids})).ok()?;
    let (kind, label, text) = match ids.as_slice() {
        [id] => {
            let node = state.doc.node(*id)?;
            let named = node
                .name
                .as_deref()
                .map(str::trim)
                .filter(|n| !n.is_empty());
            let text = match &node.kind {
                vectorcraft_doc::NodeKind::Text(t) => Some(t.plain_text()),
                _ => None,
            };
            let label = match (named, &text) {
                (Some(name), _) => format!("{} · {}", node.kind_label(), shorten(name, LABEL_TEXT)),
                (None, Some(text)) if !text.trim().is_empty() => {
                    format!("{} · {}", node.kind_label(), shorten(text, LABEL_TEXT))
                }
                _ => node.kind_label().to_string(),
            };
            ("object", label, text)
        }
        many => ("objects", format!("{} objects", many.len()), None),
    };
    let bounds = state.doc.bounds_of(ids, true);
    let rect = bounds.map(|b| DocRect {
        x: b.x0,
        y: b.y0,
        width: b.width(),
        height: b.height(),
    });
    let view_rect = bounds.and_then(|b| view_rect(app, ctx, b));
    Some(Selection {
        address,
        kind: kind.into(),
        label,
        text,
        rect,
        view_rect,
    })
}

/// `bounds`, in document points, as the canvas showed them in the last pass: in view points,
/// cut to the canvas.
fn view_rect(app: &VectorcraftApp, ctx: &egui::Context, bounds: craft_geom::Rect) -> Option<Rect> {
    let view = app.canvas_view()?;
    let corners = [
        craft_geom::Point::new(bounds.x0, bounds.y0),
        craft_geom::Point::new(bounds.x1, bounds.y0),
        craft_geom::Point::new(bounds.x1, bounds.y1),
        craft_geom::Point::new(bounds.x0, bounds.y1),
    ]
    .map(|p| view.to_screen(p));
    let shown = egui::Rect::from_points(&corners).intersect(view.rect);
    if !shown.is_positive() {
        return None;
    }
    let zoom = ctx.zoom_factor();
    Some(Rect {
        x: shown.min.x * zoom,
        y: shown.min.y * zoom,
        width: shown.width() * zoom,
        height: shown.height() * zoom,
    })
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
#[path = "editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_export_tests.rs"]
mod editor_export_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "export_screen_tests.rs"]
mod export_screen_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(shorten("moon", 40), "moon");
        assert_eq!(shorten("moon\nmore", 40), "moon…");
        assert_eq!(shorten("abcdefgh", 4), "abcd…");
    }

    #[test]
    fn svg_and_vectorcraft_files_save_as_themselves() {
        assert_eq!(save_format("Logo.SVG"), "svg");
        assert_eq!(save_format("feature-sheet.vectorcraft"), "vectorcraft");
        assert_eq!(save_format("Drawing"), "svg");
    }
}
