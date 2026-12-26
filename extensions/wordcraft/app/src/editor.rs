//! WordCraft as a Margin editor: one embedded [`WordApp`] per open document, drawn by
//! `margin-editor`.
//!
//! Ported from Band's WordCraft extension (`band-extensions/extensions/wordcraft/app/src/editor.rs`)
//! to WordCraft v0.21.0 and to `margin_editor::Editor`. The changes:
//!
//! - WordCraft 0.21 runs on the craft framework, so each document's egui context gets the craft
//!   runtime (`embed::install`) with no windows, and the app runs in embedded mode, Margin's patch
//!   of WordCraft (`vendor/PATCHES.md`): no title bar, File tab, Backstage or Share, and no command
//!   that opens, saves, closes or switches documents.
//! - Saving encodes the open file's own format when WordCraft writes it (`.docx`, `.odt`, `.rtf`
//!   and the other Word packages); Margin saves a format it cannot write as `<name>.docx`.
//! - `encode` gives Margin history snapshots, cached by the session's revision so an unchanged
//!   document encodes to the same bytes.
//! - The selection carries its rectangle in view points, for the "In chat" outline.
//! - Band's compact reading view is gone: Margin has no compact layout.
//! - File pickers are Margin's panels (`files.rs`): Insert › Picture and the other one-file
//!   tools work; Open and Save As stay refused.

use std::cell::RefCell;
use std::collections::VecDeque;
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
use wordcraft_engine::Session;
use wordcraft_ui_egui::theme::Appearance;
use wordcraft_ui_egui::{Services, WordApp};

use crate::files::CraftFiles;
use crate::mcp::McpHost;

/// The longest heading or selected text shown in a chip label.
const LABEL_TEXT: usize = 40;

/// The formats WordCraft writes back as themselves. Anything else it opens is saved as `.docx`.
pub const WRITES: &[&str] = &["docx", "docm", "dotx", "dotm", "odt", "rtf"];

pub struct WordcraftEditor {
    app: Rc<RefCell<WordApp>>,
    ctx: egui::Context,
    mcp: McpHost,
    /// The name Margin gave the file.
    name: String,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// The caret as the document opened. A word processor always has a caret, so the selection is
    /// reported only once it moved from here: an untouched document gives the chat no chip.
    opened_at: Option<String>,
    /// Margin refused the last save, so the document stays dirty.
    failed: bool,
    /// The version of each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Version>,
    /// The last encoding and the version it encodes.
    encoded: Option<(Version, Vec<u8>)>,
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

impl WordcraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        // The craft UI runtime WordCraft's interface needs, with no native windows: Margin owns the
        // window. The clipboard is the system's: WordCraft's paste reads the installed clipboard,
        // and the runtime's own (egui's) can't read. The system reader keeps the default.
        let lang = wordcraft_ui_egui::i18n::Lang::from_pref("");
        let spec = InstallSpec::new(ShellInfo::current(), Arc::new(NoWindows))
            .app_id("wordcraft")
            .clipboard(Clipboard::new(system_clipboard()));
        if let Err(error) = embed::install(ctx, spec, &wordcraft_ui_egui::ui_fonts(lang)) {
            log::error!("the craft runtime did not install: {error:?}");
        }
        let mut session = Session::new(wordcraft_engine::doc::Document::new());
        session.system_region = wordcraft_ui_egui::i18n::system_region();
        // The default host with Margin's file panels (`files.rs`) and in-memory settings, so
        // nothing in the person's own WordCraft settings changes.
        let files: Arc<dyn craft::host::Files> = Arc::new(CraftFiles::new(files));
        let mut app = WordApp::new(session, Services::default()).with_files(files);
        app.embedded = true;
        app.autosave = false;
        app.ui.start_screen = false;
        let app = Rc::new(RefCell::new(app));
        Self {
            mcp: McpHost::new(app.clone(), ctx.clone()),
            app,
            ctx: ctx.clone(),
            name: String::new(),
            broken: false,
            opened_at: None,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
        }
    }

    /// Replace whatever is open with `bytes` as the only document.
    fn replace_with(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.encoded = None;
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("WordCraft is busy".into());
        };
        // A file the "+" menu made with no bytes is a new, blank document of the Normal template.
        let doc = if bytes.is_empty() {
            Ok(app.session.normal_document())
        } else {
            wordcraft_engine::io::open_bytes(&self.name, bytes)
        };
        self.ctx.request_repaint();
        match doc {
            Ok(doc) => {
                app.session.set_document(doc);
                app.session.path = Some(self.name.clone().into());
                app.session.dirty = false;
                app.ui.backstage = false;
                self.broken = false;
                self.opened_at = serde_json::to_string(&app.session.sel).ok();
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

    /// The name the document encodes under: the open file's when WordCraft writes its format,
    /// else the same stem as `.docx`, which Margin writes next to it.
    fn save_name(&self) -> String {
        let ext = extension(&self.name);
        if WRITES.contains(&ext.as_str()) {
            self.name.clone()
        } else {
            let stem = self
                .name
                .rsplit_once('.')
                .map_or(self.name.as_str(), |(s, _)| s);
            format!("{stem}.docx")
        }
    }

    /// The document's bytes and the version they encode. Comment text still being typed is
    /// written into the document first, as WordCraft's own Save does.
    fn encode_doc(&mut self) -> Result<(Vec<u8>, Version), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "WordCraft is busy".to_string())?;
        if let Err(why) = app.flush_drafts() {
            log::warn!("a comment draft was not written: {why}");
        }
        let rev = version(&app);
        if let Some((at, bytes)) = &self.encoded
            && *at == rev
        {
            return Ok((bytes.clone(), rev));
        }
        let session = &app.session;
        let password = session
            .password
            .as_ref()
            .map(wordcraft_engine::Password::as_str);
        let opts = wordcraft_engine::cmd::file::export_options(session, &json!({}));
        let name = self.save_name();
        let bytes = wordcraft_engine::io::save_bytes_with(&name, &session.doc, password, &opts)
            .map_err(|e| format!("couldn't encode {name}: {e}"))?;
        drop(app);
        self.encoded = Some((rev, bytes.clone()));
        Ok((bytes, rev))
    }
}

impl Editor for WordcraftEditor {
    /// WordCraft's paste reads the installed `SystemClipboard` (rich text, pictures), not egui's
    /// paste event.
    fn reads_clipboard(&self) -> bool {
        true
    }

    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Document.docx".to_string()
        } else {
            file.name.clone()
        };
        self.replace_with(&bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a document without unsaved edits, or one whose edits it undoes, so
        // replacing it loses nothing. A `saved` for the old document is not coming.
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
                .is_ok_and(|app| app.has_unsaved_changes())
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, rev) = self.encode_doc()?;
        self.sent.push_back(rev);
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(rev) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        // Edits made since the save stay unsaved: only the document as sent counts as saved.
        if saved
            && let Ok(mut app) = self.app.try_borrow_mut()
            && version(&app) == rev
        {
            app.session.dirty = false;
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_doc().map(|(bytes, _)| bytes)
    }

    /// The document as it is in memory, unsaved edits included, as Review > Show Markup shows it.
    /// The job holds a `Document` clone and the options only. It never touches the app, so the
    /// dirty flag, the undo stack and the revision stay as they were, comment drafts are not
    /// flushed into the document, and nothing asks Margin to save.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        if !crate::export::knows(format) {
            return Some(Err(format!("WordCraft cannot export to {format}")));
        }
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            )));
        }
        let app = match self.app.try_borrow() {
            Ok(app) => app,
            Err(_) => return Some(Err("WordCraft is busy".to_string())),
        };
        let doc = app.session.doc.clone();
        let opts = crate::export::options(&app.session);
        let stem = std::path::Path::new(&self.name)
            .file_stem()
            .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned());
        let format = format.to_string();
        Some(Ok(Box::new(move || {
            crate::export::export(doc, &stem, &format, opts)
        })))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        match self.export_job(format) {
            Some(job) => job?(),
            None => Err(format!("WordCraft cannot export to {format}")),
        }
    }

    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let mut app = self.app.try_borrow_mut().ok()?;
        if let Some(opened) = &self.opened_at {
            if serde_json::to_string(&app.session.sel).ok().as_ref() == Some(opened) {
                return None;
            }
            self.opened_at = None;
        }
        selection(&mut app, ctx)
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.ui.theme = match mode {
                ThemeMode::Dark => Appearance::Dark,
                ThemeMode::Light => Appearance::Light,
            };
        }
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, _raw: &mut egui::RawInput) {
        // What the desktop app's shell does before each frame: hand the runtime's output to the
        // app and the app's input to the coming passes, then the app's own per-frame logic.
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        embed::before_input(ctx, |out| app.frame_input(out));
        app.logic(ctx);
        embed::logic(ctx, || embed::CloseDecision::Hold);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            app.ui(ui);
        }
    }
}

/// Which document and which revision of it: the cache key for encodings and what a save marks
/// saved. The revision alone is per document.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Version {
    document: u64,
    rev: u64,
}

fn version(app: &WordApp) -> Version {
    Version {
        document: app.session.document_id(),
        rev: app.session.rev(),
    }
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The selection as Margin's chip and outline.
///
/// The address is WordCraft's own `select.range` parameters, `{"anchor": Pos, "focus": Pos}`: the
/// agent restores the selection with `execute select.range <address>`, after which `type_text`
/// replaces it and formatting commands act on it. The label names the paragraph the selection is
/// in, `Paragraph 4`, or a heading's own text.
fn selection(app: &mut WordApp, ctx: &egui::Context) -> Option<Selection> {
    if !app.has_document() {
        return None;
    }
    let sel = app.session.sel.clone();
    let address = serde_json::to_string(&sel).ok()?;
    let body = |p: &wordcraft_doc::Pos| {
        (p.story == wordcraft_doc::StoryRef::Body)
            .then(|| p.path.0.first().copied().unwrap_or(0) as usize)
    };
    let (first, last) = match (body(&sel.anchor), body(&sel.focus)) {
        (Some(a), Some(f)) => (a.min(f), a.max(f)),
        _ => {
            let label = "A note, header or footer".to_string();
            return Some(Selection {
                address,
                kind: "text".into(),
                label,
                text: None,
                rect: None,
                view_rect: None,
            });
        }
    };
    let doc = &app.session.doc;
    let block_label = |i: usize| -> String {
        let block = doc.block(wordcraft_doc::StoryRef::Body, &wordcraft_doc::Path::top(i));
        if block.is_some_and(|b| b.as_para().is_none()) {
            let tables = doc
                .body
                .iter()
                .take(i + 1)
                .filter(|b| b.as_para().is_none());
            return format!("Table {}", tables.count());
        }
        let para = block.and_then(wordcraft_doc::Block::as_para);
        // A heading (outline levels 1 to 9) or the title goes by its own text.
        let heading = para.and_then(|p| {
            let outline = doc
                .styles
                .resolve_para(&p.props)
                .outline_level
                .is_some_and(|level| level < 9);
            let title = p.props.style.as_deref().is_some_and(|s| s == "Title");
            (outline || title).then(|| p.plain_text())
        });
        match heading.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            Some(text) => shorten(text, LABEL_TEXT),
            None => format!("Paragraph {}", i + 1),
        }
    };
    let label = if first == last {
        block_label(first)
    } else {
        format!("Paragraphs {} to {}", first + 1, last + 1)
    };
    let collapsed = sel.anchor == sel.focus;
    let caret_para = doc
        .block(
            wordcraft_doc::StoryRef::Body,
            &wordcraft_doc::Path::top(first),
        )
        .and_then(wordcraft_doc::Block::as_para)
        .filter(|_| collapsed);
    let text = match caret_para {
        Some(para) => Some(para.plain_text()),
        None if collapsed => None,
        None => Some(app.session.selected_text()),
    };
    // The outline: the selected text, or with a caret in a paragraph the whole paragraph.
    // Offsets are in bytes.
    let (from, to) = match caret_para {
        Some(para) => (
            wordcraft_doc::Pos::body(first, 0),
            wordcraft_doc::Pos::body(first, para.len()),
        ),
        None => (sel.anchor.clone(), sel.focus.clone()),
    };
    let layout = app.session.layout();
    let rects = layout.selection_rects(&app.session.doc, &from, &to, 0);
    let mut page_union: Option<(usize, egui::Rect)> = None;
    let mut view: Option<egui::Rect> = None;
    for (page, r) in &rects {
        let rect = egui::Rect::from_min_max(egui::pos2(r.x, r.y), egui::pos2(r.x + r.w, r.y + r.h));
        if page_union.is_none() {
            page_union = Some((*page, rect));
        } else if let Some((p, u)) = &mut page_union
            && *p == *page
        {
            *u = u.union(rect);
        }
        if let Some(shown) = app.page_rect_on_screen(*page, rect) {
            view = Some(view.map_or(shown, |v| v.union(shown)));
        }
    }
    let zoom = ctx.zoom_factor();
    let canvas = app.canvas_rect_on_screen();
    let view_rect = view
        .map(|v| v.intersect(canvas))
        .filter(|v| v.is_positive())
        .map(|v| Rect {
            x: v.min.x * zoom,
            y: v.min.y * zoom,
            width: v.width() * zoom,
            height: v.height() * zoom,
        });
    let rect = page_union.map(|(_, u)| DocRect {
        x: f64::from(u.min.x),
        y: f64::from(u.min.y),
        width: f64::from(u.width()),
        height: f64::from(u.height()),
    });
    Some(Selection {
        address,
        kind: if collapsed { "paragraph" } else { "text" }.into(),
        label,
        text,
        rect,
        view_rect,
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
#[path = "editor_export_tests.rs"]
mod export_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(shorten("Introduction", 40), "Introduction");
        assert_eq!(shorten("Intro\nmore", 40), "Intro…");
        assert_eq!(shorten("abcdefgh", 4), "abcd…");
    }

    #[test]
    fn formats_it_cannot_write_save_as_docx() {
        assert_eq!(extension("Report.RTF"), "rtf");
        assert!(WRITES.contains(&"odt"));
        assert!(!WRITES.contains(&"doc"));
    }
}
