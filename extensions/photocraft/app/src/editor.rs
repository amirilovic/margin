//! PhotoCraft as a Margin editor: one embedded [`PhotocraftApp`] per open document, drawn by
//! `margin-editor`.
//!
//! - PhotoCraft runs on the craft framework, so each document's egui context gets the craft
//!   runtime (`PhotocraftApp::setup_context`) with no windows, and the app runs in embedded mode,
//!   Margin's patch of PhotoCraft (`vendor/PATCHES.md`): no title bar, document tabs or Home
//!   screen, and no command that opens, saves, closes or switches documents.
//! - Saving encodes the open file's own format through `photocraft_io::export`. A document that
//!   has not changed since it was opened or last saved gives back the bytes the file has, so
//!   opening and saving a PNG, JPEG or PSD does not rewrite it.
//! - A flat file (PNG, JPEG, WebP, TIFF) keeps one plain raster layer. A document with more is
//!   not written: `save` answers with a sentence and the tab shows PhotoCraft's alert with
//!   Flatten and Save, which flattens as one undo step and asks Margin to save.
//! - `encode` gives Margin history snapshots and the Preview picture, cached by the document the
//!   session holds, so an unchanged picture encodes to the same bytes. A layered document encodes
//!   flattened, as the file would hold it.
//! - The selection chip reads "Selection W × H" with a pixel selection and "Canvas W × H"
//!   without one.
//! - `export_job` renders PNG, JPEG or PSD from the session's current snapshot on the worker
//!   thread. It changes nothing in the editor: not the dirty flag, the history or the caches.
//! - `begin_export` does the same into the file Margin names, on a worker thread that `poll_export`
//!   and `cancel_export` only look at (`export.rs`), so an export of any size never travels as
//!   bytes. The JPEG format has a `quality` option.
//! - File pickers are Margin's panels (`files.rs`): Place and the other one-file tools work; Open
//!   and Save As stay refused.
//! - File > Export (`show_export`) opens PhotoCraft's own Export As screen in the tab. Its Export
//!   button asks Margin's Save panel for one file and writes it through Margin's file service,
//!   never over the open file. The edits show in the export and the document stays as it is. The
//!   agent has Margin's export instead (`mcp.rs`, `authorize_step`).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use craft::host::WriteIntent;
use eframe::App as _;
use margin_editor::{
    DocRect, Editor, EncodeJob, ExportJob, ExportRequest, ExportStatus, Exported, FileInfo,
    MarginFiles, Rect, Selection, ThemeMode,
};
use photocraft_doc::Document;
use photocraft_engine::Session;
use photocraft_engine::prefs::AppearanceMode;
use photocraft_io::ExportOptions;
use photocraft_ui_egui::theme::AppTheme;
use photocraft_ui_egui::{PhotocraftApp, Services};
use serde_json::{Value, json};

use crate::export;
use crate::files::{CraftFiles, OwnFileGuard};
use crate::mcp::McpHost;

/// The formats that keep one plain raster layer.
const FLAT: &[&str] = &["png", "jpg", "jpeg", "webp", "tif", "tiff"];

/// What a `save` sent to Margin: the revision of the document as it was and the bytes written.
struct Sent {
    revision: u64,
    doc: Arc<Document>,
    bytes: Vec<u8>,
}

pub struct PhotocraftEditor {
    app: Rc<RefCell<PhotocraftApp>>,
    ctx: egui::Context,
    /// The frame PhotoCraft's `logic` and `ui` take. It never reaches a window: with no wgpu
    /// render state the app draws on its CPU path.
    frame: eframe::Frame,
    mcp: McpHost,
    files: Arc<dyn craft::host::Files>,
    /// The same service, to tell it which file the tab has open.
    guard: Arc<OwnFileGuard>,
    /// The name Margin gave the file.
    name: String,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// The bytes the file has, as far as this editor knows: those it was opened with, or the last
    /// ones Margin wrote. An unchanged document encodes to them.
    bytes: Vec<u8>,
    /// The document as the file has it: as opened or as last saved. PhotoCraft counts every
    /// undo as a new revision, so a document is unchanged when it equals this one.
    clean: Option<Arc<Document>>,
    /// The answer of the last `changed` check, by revision.
    changed_at: std::cell::Cell<Option<(u64, bool)>>,
    /// Margin refused the last save, so the document stays dirty.
    failed: bool,
    /// Each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Sent>,
    /// The theme Margin last gave, which every new session starts with.
    appearance: AppearanceMode,
    /// The last encoding and the document it encodes.
    encoded: Option<(Arc<Document>, Vec<u8>)>,
    /// The exports into a file Margin named that have not finished, by request id.
    file_exports: HashMap<u64, export::Running>,
}

impl PhotocraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        Self::with_files(ctx, Arc::new(CraftFiles::new(files)))
    }

    /// An editor over file service `files`, which `new` makes from Margin's panels.
    fn with_files(ctx: &egui::Context, files: Arc<dyn craft::host::Files>) -> Self {
        // The craft UI runtime PhotoCraft's interface needs, with no native windows: Margin owns
        // the window.
        PhotocraftApp::setup_context(ctx, AppTheme::default());
        let guard = Arc::new(OwnFileGuard::new(files));
        let files: Arc<dyn craft::host::Files> = guard.clone();
        let app = Rc::new(RefCell::new(new_app(ctx, Session::new(), &files)));
        Self {
            mcp: McpHost::new(app.clone(), ctx.clone()),
            app,
            ctx: ctx.clone(),
            frame: eframe::Frame::_new_kittest(),
            files,
            guard,
            name: String::new(),
            broken: false,
            bytes: Vec::new(),
            failed: false,
            clean: None,
            changed_at: std::cell::Cell::new(None),
            sent: VecDeque::new(),
            appearance: AppearanceMode::Light,
            encoded: None,
            file_exports: HashMap::new(),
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
            return Err("PhotoCraft is busy".into());
        };
        let mut session = Session::new();
        let appearance = self.appearance;
        session.edit_prefs(|prefs| prefs.interface.appearance_mode = appearance);
        let mut fresh = new_app(&self.ctx, session, &self.files);
        match fresh.open_bytes(&self.name, &bytes) {
            Ok(warnings) => {
                for warning in warnings {
                    log::info!("{}: {warning}", self.name);
                }
            }
            Err(why) => {
                log::error!("couldn't open {}: {why}", self.name);
                self.broken = true;
                *app = fresh;
                return Err(why);
            }
        }
        if fresh.session.active().is_none() {
            self.broken = true;
            *app = fresh;
            return Err(format!("{} did not open", self.name));
        }
        self.clean = fresh.session.active().map(|st| st.doc.clone());
        *app = fresh;
        self.changed_at.set(None);
        self.bytes = bytes;
        self.broken = false;
        Ok(())
    }

    /// Whether the document differs from the file's. PhotoCraft's own flag is set by every undo,
    /// so it only rules out a document that cannot have changed.
    fn changed(&self, state: &photocraft_engine::DocState) -> bool {
        if !state.is_dirty() {
            return false;
        }
        if let Some((revision, changed)) = self.changed_at.get()
            && revision == state.revision
        {
            return changed;
        }
        let changed = match &self.clean {
            Some(clean) => !Arc::ptr_eq(clean, &state.doc) && **clean != *state.doc,
            None => true,
        };
        self.changed_at.set(Some((state.revision, changed)));
        changed
    }

    /// The document as it is now: the session's current snapshot and its revision, or why there
    /// is none.
    fn current(&self) -> Result<(Arc<Document>, u64, bool), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let app = self
            .app
            .try_borrow()
            .map_err(|_| "PhotoCraft is busy".to_string())?;
        let state = app.session.active().ok_or("no document is open")?;
        Ok((state.doc.clone(), state.revision, self.changed(state)))
    }

    /// What an export needs, taken on the editor thread: the current snapshot, the file name the
    /// format is picked from and the codec options. Changes nothing in the editor.
    fn export_snapshot(
        &self,
        format: &str,
        options: &Value,
    ) -> Result<(Arc<Document>, &'static str, ExportOptions), String> {
        let (file, options) = export::plan(format, options)?;
        if self.broken {
            return Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            ));
        }
        let (doc, _, _) = self.current()?;
        Ok((doc, file, options))
    }

    /// The document's bytes in the file's own format. A document that has not changed since the
    /// file was opened or last written gives the file's own bytes. With `for_save`, a flat file
    /// whose document holds more than one plain raster layer is refused.
    fn encode_doc(&mut self, for_save: bool) -> Result<(Vec<u8>, u64), String> {
        let (doc, revision, dirty) = self.current()?;
        if !dirty {
            return Ok((self.bytes.clone(), revision));
        }
        if for_save && let Some(sentence) = flat_refusal(&self.name, &doc) {
            if let Ok(mut app) = self.app.try_borrow_mut() {
                app.ask_flatten_and_save(&sentence);
            }
            self.ctx.request_repaint();
            return Err(sentence);
        }
        if let Some((at, bytes)) = &self.encoded
            && Arc::ptr_eq(at, &doc)
        {
            return Ok((bytes.clone(), revision));
        }
        let bytes = encode_bytes(&doc, &self.name)?;
        self.encoded = Some((doc, bytes.clone()));
        Ok((bytes, revision))
    }
}

/// `doc` as the bytes of file `name`.
fn encode_bytes(doc: &Document, name: &str) -> Result<Vec<u8>, String> {
    let result = photocraft_io::export(doc, name, &ExportOptions::default())
        .map_err(|e| format!("couldn't encode {name}: {e}"))?;
    for warning in &result.warnings {
        log::info!("{name}: {warning}");
    }
    Ok(result.bytes)
}

/// `doc` as export file `file`. PNG and JPEG hold the visible layers flattened, PSD keeps the
/// layers. The warnings are PhotoCraft's own, unchanged.
fn export_bytes(doc: &Document, file: &str, options: &ExportOptions) -> Result<Exported, String> {
    let result = photocraft_io::export(doc, file, options)
        .map_err(|e| format!("couldn't export {file}: {e}"))?;
    Ok(Exported {
        bytes: result.bytes,
        warnings: result.warnings,
        script_hashes: Vec::new(),
    })
}

/// The extension of `name`, lower case.
fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The sentence that says a flat file cannot hold `doc`, when it cannot. It names the layer count
/// and the ways out: flatten, or export a PSD.
pub fn flat_refusal(name: &str, doc: &Document) -> Option<String> {
    let ext = extension(name);
    if !FLAT.contains(&ext.as_str()) || photocraft_ui_egui::embedded::is_plain_raster(doc) {
        return None;
    }
    let format = match ext.as_str() {
        "jpg" | "jpeg" => "JPEG",
        "png" => "PNG",
        "webp" => "WebP",
        _ => "TIFF",
    };
    let count = doc.layers.len();
    let layers = if count == 1 {
        "1 layer with settings".to_string()
    } else {
        format!("{count} layers")
    };
    Some(format!(
        "{name} has {layers} and {format} keeps one. Flatten and save, or export a .psd to keep them."
    ))
}

/// An embedded app around `session`, with Margin's file panels and no way to reach the person's
/// own files.
fn new_app(
    ctx: &egui::Context,
    session: Session,
    files: &Arc<dyn craft::host::Files>,
) -> PhotocraftApp {
    let services = Services {
        files: Some(files.clone()),
        import: Some(Box::new(|name, bytes, opts| {
            photocraft_io::import_with_options(name, bytes, opts)
                .map(|r| (r.document, r.warnings))
                .map_err(|e| e.to_string())
        })),
        // Export As encodes the document the way Save does, with the settings the screen chose,
        // and writes through Margin's file service, which refuses the open file's own path.
        export: Some(Box::new(|doc, path, settings| {
            photocraft_io::export(doc, path, &settings.io_options())
                .map(|result| (result.bytes, result.warnings))
                .map_err(|e| format!("couldn't export {path}: {e}"))
        })),
        write: Some({
            let files = files.clone();
            Box::new(move |path, bytes| {
                files
                    .write(std::path::Path::new(path), bytes, WriteIntent::SaveAs)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
        }),
        // Steps of a played action go through the engine, not the app's command entry, so the
        // same refusals apply to them.
        automation_command: Some(Box::new(|id, params| {
            if photocraft_ui_egui::embedded::blocked_call(id, params) {
                Err(format!(
                    "{id} is not available here: the host owns the file"
                ))
            } else {
                Ok(())
            }
        })),
        automation_authorize: Some(authorize_step),
        ..Services::default()
    };
    let mut app = PhotocraftApp::with_context(ctx.clone(), session, services);
    app.embedded = true;
    *app
}

/// The gate for each step of a played action.
fn authorize_step(id: &str, params: &Value) -> photocraft_engine::Result<()> {
    if photocraft_ui_egui::embedded::blocked_call(id, params) {
        return Err(photocraft_engine::EngineError::Disabled(
            id.to_string(),
            "the host owns the file and its window".to_string(),
        ));
    }
    Ok(())
}

impl Editor for PhotocraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Image.png".to_string()
        } else {
            file.name.clone()
        };
        self.guard
            .set_own(file.path.as_ref().map(std::path::PathBuf::from));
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
                .is_ok_and(|app| app.session.active().is_some_and(|st| self.changed(st)))
    }

    fn take_save_request(&mut self) -> bool {
        self.app
            .try_borrow_mut()
            .is_ok_and(|mut app| app.take_embedded_save())
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, revision) = self.encode_doc(true)?;
        let doc = self.current()?.0;
        self.sent.push_back(Sent {
            revision,
            doc,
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
            self.clean = Some(sent.doc);
            self.changed_at.set(None);
            // Edits made since the save stay unsaved: only the revision as sent counts as saved.
            if let Ok(mut app) = self.app.try_borrow_mut()
                && let Some(state) = app.session.active_mut()
                && state.revision >= sent.revision
            {
                state.saved_revision = sent.revision;
            }
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_doc(false).map(|(bytes, _)| bytes)
    }

    fn encode_job(&mut self) -> Option<Result<EncodeJob, String>> {
        Some(self.current().map(|(doc, _, dirty)| {
            let name = self.name.clone();
            let held = self.bytes.clone();
            let job: EncodeJob = Box::new(move || {
                if dirty {
                    encode_bytes(&doc, &name)
                } else {
                    Ok(held)
                }
            });
            job
        }))
    }

    fn export_job(&mut self, format: &str) -> Option<Result<ExportJob, String>> {
        self.export_job_with(format, &json!({}))
    }

    fn export_job_with(
        &mut self,
        format: &str,
        options: &Value,
    ) -> Option<Result<ExportJob, String>> {
        Some(
            self.export_snapshot(format, options)
                .map(|(doc, file, options)| {
                    let job: ExportJob = Box::new(move || export_bytes(&doc, file, &options));
                    job
                }),
        )
    }

    fn export(&mut self, format: &str) -> Result<Exported, String> {
        self.export_with(format, &json!({}))
    }

    fn export_with(&mut self, format: &str, options: &Value) -> Result<Exported, String> {
        match self.export_job_with(format, options) {
            Some(job) => job?(),
            None => Err(format!("PhotoCraft cannot export to {format}")),
        }
    }

    fn begin_export(&mut self, request: ExportRequest) -> Option<Result<(), String>> {
        let (doc, name, options) = match self.export_snapshot(&request.format, &request.options) {
            Ok(snapshot) => snapshot,
            Err(error) => return Some(Err(error)),
        };
        let running = export::Running::start(request.file, export::encoder(doc, name, options));
        Some(running.map(|running| {
            self.file_exports.insert(request.id, running);
        }))
    }

    fn poll_export(&mut self, id: u64) -> ExportStatus {
        let Some(running) = self.file_exports.get(&id) else {
            return ExportStatus::Failed(format!("PhotoCraft has no export {id}"));
        };
        match running.finished() {
            None => ExportStatus::Running(None),
            Some(outcome) => {
                self.file_exports.remove(&id);
                match outcome {
                    Ok(warnings) => ExportStatus::Written(warnings),
                    Err(error) => ExportStatus::Failed(error),
                }
            }
        }
    }

    fn cancel_export(&mut self, id: u64) {
        if let Some(running) = self.file_exports.remove(&id) {
            running.cancel();
        }
    }

    fn show_export(&mut self) {
        if self.broken {
            return;
        }
        // The route a person's menu or shortcut takes, so Export As opens as it does there.
        if let Ok(mut app) = self.app.try_borrow_mut()
            && let Err(why) = app.run_command_for_host("file.export.exportAs", json!({}))
        {
            log::warn!("Export As did not open: {why}");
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
        self.appearance = match mode {
            ThemeMode::Dark => AppearanceMode::Dark,
            ThemeMode::Light => AppearanceMode::Light,
        };
        let appearance = self.appearance;
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.session
                .edit_prefs(|prefs| prefs.interface.appearance_mode = appearance);
        }
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Margin opens dropped files as its own tabs. A file dropped here would open as a second
        // document or be placed, so drops never reach PhotoCraft.
        raw.dropped_files.clear();
        raw.hovered_files.clear();
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        // What the desktop app's window loop does before each frame: the app's raw-input hook (the
        // runtime's output to the app and the app's input to the coming passes), then its
        // per-frame logic.
        app.raw_input_hook(ctx, raw);
        app.logic(ctx, &mut self.frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.ui(ui, &mut self.frame);
        }
    }
}

/// The selection chip: "Selection W × H" for a pixel selection, "Canvas W × H" without one.
///
/// The address is the parameters of PhotoCraft's `select.rect`: the agent restores the area with
/// `command_run select.rect <address>`.
fn selection(app: &PhotocraftApp, ctx: &egui::Context) -> Option<Selection> {
    let state = app.session.active()?;
    let size = state.doc.size;
    let picked = state
        .doc
        .selection
        .as_ref()
        .map(|s| s.content_bounds())
        .filter(|b| !b.is_empty());
    let (kind, rect) = match picked {
        Some(b) => (
            "selection",
            (
                b.x0,
                b.y0,
                (b.x1 - b.x0).max(0) as u32,
                (b.y1 - b.y0).max(0) as u32,
            ),
        ),
        None => ("canvas", (0, 0, size.width, size.height)),
    };
    let (x, y, width, height) = rect;
    let (label, address) = chip(kind, (x, y, width, height));
    let view_rect = (kind == "selection")
        .then(|| view_rect(app, ctx, (x, y, width, height)))
        .flatten();
    Some(Selection {
        address,
        kind: kind.into(),
        label,
        text: None,
        rect: Some(DocRect {
            x: f64::from(x),
            y: f64::from(y),
            width: f64::from(width),
            height: f64::from(height),
        }),
        view_rect,
    })
}

/// The chip's label and address for an area of the picture.
pub fn chip(kind: &str, (x, y, width, height): (i32, i32, u32, u32)) -> (String, String) {
    let name = if kind == "selection" {
        "Selection"
    } else {
        "Canvas"
    };
    (
        format!("{name} {width} × {height}"),
        json!({"x": x, "y": y, "width": width, "height": height}).to_string(),
    )
}

/// The area `(x, y, width, height)` of the picture, as the canvas showed it in the last pass: in
/// view points, cut to the canvas.
fn view_rect(
    app: &PhotocraftApp,
    ctx: &egui::Context,
    (x, y, width, height): (i32, i32, u32, u32),
) -> Option<Rect> {
    let view = photocraft_ui_egui::canvas::active_view(app)?;
    // The canvas's own map from screen to picture, read at two points to get its scale and
    // offset in each direction.
    let a = egui::pos2(0.0, 0.0);
    let b = egui::pos2(100.0, 100.0);
    let (da, db) = (view.to_doc(a), view.to_doc(b));
    let (ax, ay, bx, by) = (da.x, da.y, db.x, db.y);
    if (bx - ax).abs() < f64::EPSILON || (by - ay).abs() < f64::EPSILON {
        return None;
    }
    let (sx, sy) = (100.0 / (bx - ax), 100.0 / (by - ay));
    let to_screen = |px: f64, py: f64| egui::pos2((sx * (px - ax)) as f32, (sy * (py - ay)) as f32);
    let corner_min = to_screen(f64::from(x), f64::from(y));
    let corner_max = to_screen(
        f64::from(x) + f64::from(width),
        f64::from(y) + f64::from(height),
    );
    let shown = egui::Rect::from_two_pos(corner_min, corner_max).intersect(view.rect);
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "export_tests.rs"]
mod export_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "export_screen_tests.rs"]
mod export_screen_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_names_the_selection_or_the_canvas() {
        let (label, address) = chip("selection", (10, 20, 300, 200));
        assert_eq!(label, "Selection 300 × 200");
        assert_eq!(
            serde_json::from_str::<Value>(&address).unwrap(),
            json!({"x": 10, "y": 20, "width": 300, "height": 200})
        );
        let (label, _) = chip("canvas", (0, 0, 1920, 1080));
        assert_eq!(label, "Canvas 1920 × 1080");
    }

    #[test]
    fn flat_files_are_named_by_their_extension() {
        assert_eq!(extension("Great Wave.JPG"), "jpg");
        assert_eq!(extension("poster"), "");
    }
}
