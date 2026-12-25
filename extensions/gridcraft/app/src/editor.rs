//! GridCraft as a Margin editor: one [`SheetApp`] per open document, drawn by `margin-editor`.
//!
//! Ported from Band's GridCraft extension (`band-extensions/extensions/gridcraft/app/src/editor.rs`)
//! to GridCraft v0.20.0 and to `margin_editor::Editor`. The changes: the app is native and
//! headless (`framework::install_headless`), every document gets its own app and egui context,
//! the title bar and the File tab are off (`Chrome`), the app is in single-document mode (see
//! `vendor/PATCHES.md`), `encode` gives Margin history snapshots, and the selection carries its
//! rectangle in view points. The compact layout and the HTML preview are Band's and are dropped.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use gridcraft_engine::Session;
use gridcraft_engine::model::Workbook;
use gridcraft_ui_egui::{Chrome, Services, SheetApp};
use margin_editor::clipboard::Pasteboard;
use margin_editor::{Editor, FileInfo, MarginFiles, Rect, Selection};
use serde_json::{Value, json};

use crate::files::Picks;
use crate::mcp::McpHost;

/// The egui contexts of documents opened before the system fonts were indexed, woken when they
/// are. Emptied then, so closed documents' contexts are not kept.
static CONTEXTS: std::sync::Mutex<Vec<egui::Context>> = std::sync::Mutex::new(Vec::new());

/// Starts GridCraft's system font scan and redraws every open document once it is done.
/// GridCraft binds a workbook's fonts on the first frame after the scan finishes, but asks for no
/// frame when it does, so an idle document would keep its fallback fonts until the next input.
pub fn scan_fonts_in_background() {
    gridcraft_ui_egui::fonts::start_scan();
    let spawned = std::thread::Builder::new()
        .name("font-scan-wait".into())
        .spawn(|| {
            let started = std::time::Instant::now();
            while !gridcraft_ui_egui::fonts::scan_done() {
                if started.elapsed() > std::time::Duration::from_secs(60) {
                    log::warn!("the system font scan did not finish in 60 s");
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            log::info!("system fonts indexed in {:?}", started.elapsed());
            let contexts = std::mem::take(
                &mut *CONTEXTS
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            for ctx in &contexts {
                ctx.request_repaint();
            }
        });
    if let Err(error) = spawned {
        log::error!("couldn't wait for the font scan: {error}");
    }
}

/// Most cells whose text goes into a selection. A larger range is still addressed, without text.
const MAX_TEXT_CELLS: u64 = 5000;

/// What a selection was computed from, so the costly parts (the cells' text, the grid geometry)
/// are only redone when it changes.
#[derive(PartialEq, Clone)]
struct SelectionKey {
    uid: u64,
    revision: u64,
    sheet: usize,
    address: String,
}

#[derive(PartialEq, Clone, Copy)]
struct ViewKey {
    /// The workbook itself: a sheet zoom or a freeze changes it without a new revision.
    workbook: usize,
    rect: Option<egui::Rect>,
    scroll: egui::Vec2,
    zoom: f32,
}

pub struct GridcraftEditor {
    app: Rc<RefCell<SheetApp>>,
    /// Pictures picked with Margin's panel, on their way to Insert › Picture.
    picks: Picks,
    ctx: egui::Context,
    mcp: McpHost,
    /// The name Margin gave the file, which tells GridCraft the format.
    name: String,
    /// What saving writes: `xlsx` or `csv`, the format the file was opened in.
    format: &'static str,
    /// Set by GridCraft's own Save through `Services::download`.
    want_save: Rc<Cell<bool>>,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// Margin refused the last save, so the file stays dirty.
    failed: bool,
    /// The workbook as of each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Arc<Workbook>>,
    /// The last encoding, kept while the workbook is the same, so a snapshot of an unchanged
    /// workbook gives the same bytes.
    encoded: Option<(Arc<Workbook>, Vec<u8>)>,
    /// The selection last computed, without its rectangle.
    selection: Option<(SelectionKey, Selection)>,
    /// The rectangle last computed for that selection.
    view_rect: Option<(ViewKey, Option<Rect>)>,
}

impl GridcraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        Self::with_pasteboard(ctx, files, margin_editor::clipboard::system())
    }

    /// An editor whose ribbon Paste reads `pasteboard`.
    pub fn with_pasteboard(
        ctx: &egui::Context,
        files: MarginFiles,
        pasteboard: Box<dyn Pasteboard>,
    ) -> Self {
        let picks = Picks::new(files);
        // The UI runtime GridCraft's egui UI is hosted by. Margin owns the window, so there is none.
        gridcraft_ui_egui::framework::install_headless(ctx);
        let mut contexts = CONTEXTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !gridcraft_ui_egui::fonts::scan_done() {
            contexts.push(ctx.clone());
        }
        drop(contexts);
        let want_save = Rc::new(Cell::new(false));
        let mut app = SheetApp::new(
            Session::new(),
            services(want_save.clone(), &picks, pasteboard.into()),
        );
        // Light or dark follows Margin, which arrives as egui's system theme.
        app.ui.system_theme = true;
        // Margin draws the tabs and owns the file: no title bar, no File tab or Backstage view.
        app.chrome = Chrome {
            title_bar: false,
            file_tab: false,
        };
        app.set_single_document(true);
        let app = Rc::new(RefCell::new(app));
        let mcp = McpHost::new(app.clone(), ctx.clone());
        Self {
            app,
            picks,
            ctx: ctx.clone(),
            mcp,
            name: String::new(),
            format: "xlsx",
            want_save,
            broken: false,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
            selection: None,
            view_rect: None,
        }
    }

    /// Close every workbook and open `bytes` as the only one.
    fn replace_with(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.encoded = None;
        self.selection = None;
        self.view_rect = None;
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("GridCraft is busy".into());
        };
        // Margin replaces a document only when it has no unsaved edits, or to undo them. A cell or
        // text box being typed into and an open dialog go first: closing the workbook would
        // otherwise try to settle them, and a draft that doesn't settle would stop the close.
        app.editor = None;
        app.text_box_editor = None;
        app.dialog = None;
        app.message = None;
        app.selected_object = None;
        let open = app.session.documents().len();
        for _ in 0..open {
            if let Err(error) = app.host_run("file.close", json!({"force": true, "document": true}))
            {
                log::warn!("couldn't close a workbook: {error}");
                break;
            }
        }
        if !app.session.documents().is_empty() {
            self.broken = true;
            let why = format!(
                "couldn't replace {}: the open workbook did not close",
                self.name
            );
            log::error!("{why}");
            return Err(why);
        }
        let base64 = gridcraft_engine::io::base64_encode(bytes);
        let opened = app.host_run("file.open", json!({"name": self.name, "base64": base64}));
        self.ctx.request_repaint();
        match opened {
            Ok(reply) => {
                app.after_open(None, &reply);
                self.broken = false;
                Ok(())
            }
            Err(error) => {
                let why = if error.contains(gridcraft_engine::io::PASSWORD_REQUIRED)
                    || error.contains(gridcraft_engine::io::MODIFY_PASSWORD_REQUIRED)
                {
                    format!(
                        "{} has a password, which Margin can't ask for yet",
                        self.name
                    )
                } else {
                    gridcraft_ui_egui::clean_error(&error)
                };
                log::error!("couldn't open {}: {why}", self.name);
                app.message = Some(("GridCraft".into(), why.clone()));
                self.broken = true;
                Err(why)
            }
        }
    }

    /// The bytes of the open workbook in the file's format, and the workbook they encode.
    fn encode_workbook(&mut self) -> Result<(Vec<u8>, Arc<Workbook>), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "GridCraft is busy".to_string())?;
        let wb = app
            .session
            .active()
            .map(|d| d.wb.clone())
            .ok_or("no workbook is open")?;
        // A CSV file holds one sheet, and GridCraft writes the active one: with more than one, a
        // save would replace the file's data with whichever sheet is showing.
        if self.format == "csv" && wb.sheets.len() > 1 {
            return Err(format!(
                "{} is a CSV file, which holds one sheet, and this workbook now has {}. Move what you need into one sheet and delete the others before saving.",
                self.name,
                wb.sheets.len()
            ));
        }
        if let Some((cached, bytes)) = &self.encoded
            && Arc::ptr_eq(cached, &wb)
        {
            return Ok((bytes.clone(), wb));
        }
        // The session's own command, not `SheetApp::run`, which first stores the scroll position
        // in the workbook: a snapshot must not change when the person only scrolls.
        let reply = app
            .session
            .run("file.saveBytes", json!({"format": self.format}))
            .map_err(|e| format!("couldn't encode {}: {e}", self.name))?;
        let bytes = reply
            .get("base64")
            .and_then(Value::as_str)
            .and_then(gridcraft_engine::io::base64_decode)
            .ok_or_else(|| format!("couldn't encode {}: no bytes came back", self.name))?;
        drop(app);
        self.encoded = Some((wb.clone(), bytes.clone()));
        Ok((bytes, wb))
    }

    /// Where `range` on the active sheet is on screen, in view points, or `None` when it is
    /// scrolled out of the grid.
    fn range_view_rect(
        app: &SheetApp,
        ctx: &egui::Context,
        range: gridcraft_engine::core::RangeRef,
    ) -> Option<Rect> {
        let sheet = app.session.active()?.wb.active()?;
        let grid = app.grid.rect?;
        let geo = gridcraft_ui_egui::grid::Geo::new(sheet, grid, app.view().scroll);
        let start = geo.screen_cell_rect(sheet, range.start);
        let end = geo.screen_cell_rect(sheet, range.end);
        let shown = start.union(end).intersect(geo.cells);
        if !shown.is_positive() {
            return None;
        }
        // egui's points are the view's points divided by GridCraft's interface size.
        let zoom = ctx.zoom_factor();
        Some(Rect {
            x: shown.min.x * zoom,
            y: shown.min.y * zoom,
            width: shown.width() * zoom,
            height: shown.height() * zoom,
        })
    }
}

/// GridCraft's platform services inside Margin. Margin owns the file: GridCraft's own Save
/// (⌘S, the Quick Access Save) becomes a save request to Margin, and nothing is written anywhere
/// else. Insert › Picture picks with Margin's panel (`files.rs`). The ribbon and menu Paste read the
/// pasteboard's text, or its picture when it has no text, as Cmd+V does. The other pickers, URLs
/// and printing keep GridCraft's defaults, which do nothing.
fn services(want_save: Rc<Cell<bool>>, picks: &Picks, pasteboard: Rc<dyn Pasteboard>) -> Services {
    let for_picture = pasteboard.clone();
    Services {
        paste_text: Some(Box::new(move || pasteboard.read_text())),
        paste_image: Some(Box::new(move || {
            let image = for_picture.read_image()?;
            image::RgbaImage::from_raw(image.width, image.height, image.rgba)
        })),
        pick_picture_async: Some(picks.pick_picture()),
        download: Some(Box::new(move |name: &str, _bytes: &[u8]| {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".xlsx") || lower.ends_with(".csv") {
                want_save.set(true);
            } else {
                log::info!("refused a download of {name}: Margin keeps only the open file");
            }
        })),
        ..Services::default()
    }
}

impl Editor for GridcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Book.xlsx".to_string()
        } else {
            file.name.clone()
        };
        self.format = format_of(&self.name);
        self.replace_with(&bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a document without unsaved edits, or one whose edits it undoes, so
        // closing the open workbook loses nothing. A `saved` for the old workbook is not coming.
        self.sent.clear();
        self.failed = false;
        if let Err(why) = self.replace_with(&bytes) {
            log::error!("reload failed: {why}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed
            || self
                .app
                .try_borrow()
                .is_ok_and(|app| app.session.documents().iter().any(|d| d.is_dirty()))
    }

    fn take_save_request(&mut self) -> bool {
        self.want_save.replace(false)
    }

    /// Saves the workbook as it is. A cell still being typed into is not part of it until the
    /// person finishes it: the save after an agent turn must not end what the person is typing.
    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, wb) = self.encode_workbook()?;
        self.sent.push_back(wb);
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(snapshot) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        if saved
            && let Ok(mut app) = self.app.try_borrow_mut()
            && let Some(doc) = app.session.active_mut()
        {
            // Edits made since the save stay unsaved: only the workbook as sent counts as saved.
            doc.saved = snapshot;
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_workbook().map(|(bytes, _)| bytes)
    }

    /// The snapshot is an `Arc<Workbook>`; the export runs on a worker thread. It never touches
    /// the app, so the dirty flag, the undo history and the file stay as they were and nothing
    /// asks Margin to save. A cell still being typed into is not in the export, as with `save`.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        if !crate::export::knows(format) {
            return Some(Err(format!("GridCraft cannot export to {format}")));
        }
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            )));
        }
        let Ok(app) = self.app.try_borrow() else {
            return Some(Err("GridCraft is busy".to_string()));
        };
        let Some(wb) = app.session.active().map(|d| d.wb.clone()) else {
            return Some(Err("no workbook is open".to_string()));
        };
        drop(app);
        let stem = std::path::Path::new(&self.name)
            .file_stem()
            .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned());
        let format = format.to_string();
        Some(Ok(Box::new(move || {
            crate::export::export(&wb, &format, &stem)
        })))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        match self.export_job(format) {
            Some(job) => job?(),
            None => Err(format!("GridCraft cannot export to {format}")),
        }
    }

    /// The selected range, addressed as GridCraft's tools take it: `Budget!F5:F14`.
    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let mut app = self.app.try_borrow_mut().ok()?;
        let (key, current, cells) = {
            let doc = app.session.active()?;
            let sheet = doc.wb.sheet(doc.wb.active_sheet())?;
            let sel = &doc.selection;
            let address = format!(
                "{}!{}",
                gridcraft_engine::core::addr::quote_sheet(&sheet.name),
                sel.a1()
            );
            // The cells' text is read for one area only: `sheet.read` takes one range.
            let cells = if sel.ranges.len() == 1 {
                sel.current().count()
            } else {
                u64::MAX
            };
            (
                SelectionKey {
                    uid: doc.uid,
                    revision: doc.revision,
                    sheet: doc.wb.active_sheet(),
                    address,
                },
                sel.current(),
                cells,
            )
        };
        let mut selection = match &self.selection {
            Some((cached, selection)) if *cached == key => selection.clone(),
            _ => {
                let single = app
                    .session
                    .active()
                    .is_some_and(|d| d.selection.is_single_cell());
                let kind = if single { "cell" } else { "range" };
                let text = (cells <= MAX_TEXT_CELLS)
                    .then(|| {
                        app.session
                            .run(
                                "sheet.read",
                                json!({"range": key.address, "formatted": true}),
                            )
                            .ok()
                    })
                    .flatten()
                    .map(|read| tsv(&read));
                let selection = Selection {
                    address: key.address.clone(),
                    kind: kind.into(),
                    label: key.address.clone(),
                    text,
                    rect: None,
                    view_rect: None,
                };
                self.selection = Some((key.clone(), selection.clone()));
                self.view_rect = None;
                selection
            }
        };
        let view = ViewKey {
            workbook: app
                .session
                .active()
                .map_or(0, |d| Arc::as_ptr(&d.wb) as usize),
            rect: app.grid.rect,
            scroll: app.view().scroll,
            zoom: ctx.zoom_factor(),
        };
        let view_rect = match &self.view_rect {
            Some((cached, rect)) if *cached == view => *rect,
            _ => {
                let rect = Self::range_view_rect(&app, ctx, current);
                self.view_rect = Some((view, rect));
                rect
            }
        };
        selection.view_rect = view_rect;
        Some(selection)
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, _mode: margin_editor::ThemeMode) {
        // The theme arrives with every frame as egui's system theme, which GridCraft follows.
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Keys GridCraft would use to make, open or close a workbook. Margin handles these itself
        // and does not forward them; this is for any that still arrive.
        raw.events.retain(|event| !is_file_shortcut(event));
        self.picks.poll();
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        // What the desktop app's `raw_input_hook` does: the agents' synthetic input and the
        // capture geometry, then the UI runtime's frame input.
        app.raw_input_hook(ctx, raw);
        app.before_input(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Ok(mut app) = self.app.try_borrow_mut() {
            // eframe calls `App::logic` inside the pass, before `ui`; the desktop app's `logic`
            // is `SheetApp::logic` followed by the close path, which has no window to close here.
            app.logic(&ctx);
            app.ui(ui);
        }
    }
}

/// `xlsx` or `csv`, from the file name.
fn format_of(name: &str) -> &'static str {
    if name.to_ascii_lowercase().ends_with(".csv") {
        "csv"
    } else {
        "xlsx"
    }
}

/// ⌘N, ⌘O, ⌘W and ⌘F4: GridCraft's New, Open and Close.
fn is_file_shortcut(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Key { key, modifiers, .. }
            if modifiers.command
                && !modifiers.alt
                && matches!(key, egui::Key::N | egui::Key::O | egui::Key::W | egui::Key::F4)
    )
}

/// The `values` rows of a `sheet.read` reply as tab-separated text.
fn tsv(read: &Value) -> String {
    let cell = |v: &Value| match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    read.get("values")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.as_array()
                        .map(|cols| cols.iter().map(cell).collect::<Vec<_>>().join("\t"))
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
#[path = "editor_export_tests.rs"]
mod export_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "editor_clipboard_tests.rs"]
mod clipboard_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_names_are_quoted_as_in_formulas() {
        use gridcraft_engine::core::addr::quote_sheet;
        assert_eq!(quote_sheet("Budget"), "Budget");
        assert_eq!(quote_sheet("My Sheet"), "'My Sheet'");
        assert_eq!(quote_sheet("Q1"), "'Q1'");
    }

    #[test]
    fn csv_files_save_as_csv() {
        assert_eq!(format_of("data.CSV"), "csv");
        assert_eq!(format_of("Budget.xlsx"), "xlsx");
    }

    #[test]
    fn file_shortcuts_are_dropped_and_others_kept() {
        let key = |key, command| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                command,
                mac_cmd: command,
                ..Default::default()
            },
        };
        assert!(is_file_shortcut(&key(egui::Key::N, true)));
        assert!(is_file_shortcut(&key(egui::Key::W, true)));
        assert!(!is_file_shortcut(&key(egui::Key::B, true)));
        assert!(!is_file_shortcut(&key(egui::Key::N, false)));
    }

    #[test]
    fn reads_become_tab_separated_text() {
        let read = json!({"values": [["Item", "Cost"], ["Rent", 1200], [null, true]]});
        assert_eq!(tsv(&read), "Item\tCost\nRent\t1200\n\ttrue");
    }
}
