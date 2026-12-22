//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
//! host's own window, tabs and file handling. [`PdfCraftApp::embedded`] turns it on. The window
//! then has no title bar (Home, the document tabs, the theme and Preferences buttons), no menu bar
//! and no Save or Print button, and the AI assistant's tools are not listed. Every command that
//! creates, opens, closes, saves, prints, exports or switches documents or windows is disabled and
//! refused, from the menus, the panels, the palette, shortcuts and automation alike, and no other
//! file opens once the host's has.
//!
//! The host drives the app with [`PdfCraftApp::host_before_input`], [`PdfCraftApp::host_logic`]
//! and [`PdfCraftApp::host_ui`], the parts of `eframe::App` that need no native window, and owns
//! the file through the other `host_*` methods.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pdfcraft_engine::DocId;
use serde_json::{Value, json};

use crate::PdfCraftApp;

/// `file.*` commands that keep working: they read the open document only.
const FILE_ALLOWED: &[&str] = &["file.properties", "file.word_count"];

/// Prefixes of commands that make, export or print other files, or reach the app's help pages.
const BLOCKED_PREFIXES: &[&str] = &["create.", "export.", "print.", "help."];

/// Other commands that leave the document, open another one or a window, or reach the app's own
/// settings, theme or updates.
const BLOCKED: &[&str] = &[
    "app.quit",
    "app.preferences",
    "app.theme",
    "view.theme",
    "view.theme.system",
    "view.theme.light",
    "view.theme.dark",
    "view.next_tab",
    "view.previous_tab",
    "view.split",
    "view.full_screen",
    "view.full_screen_with_menu_bar",
    "window.document",
    // These write other files or read a list of them.
    "page.combine",
    "page.extract",
    "page.split",
    "comment.export",
    "form.export_data",
    "measure.export",
    // Makes a new document of the comments and shows it in place of the host's.
    "comment.summarize",
    "doc.compare",
    "actions.wizard",
    "actions.distribution",
    "actions.optimize_scans",
    "ocr.recognize_batch",
];

/// Tool groups an embedded app does not list: the AI assistant, which the host's agent replaces,
/// and the groups whose every command makes, combines, compares or exports other files.
const HIDDEN_GROUPS: &[&str] = &["ai", "create", "combine", "export", "compare", "actions"];

/// Set once an embedded app is made: a process is either embedded or not, and code with no app at
/// hand (the tool lists) reads it here.
static EMBEDDED: AtomicBool = AtomicBool::new(false);

/// Whether embedded mode refuses command `id`.
pub fn blocked(id: &str) -> bool {
    if id.starts_with("file.") {
        return !FILE_ALLOWED.contains(&id);
    }
    BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p)) || BLOCKED.contains(&id)
}

/// Whether this process runs an embedded app, for code with no app at hand.
pub fn active() -> bool {
    EMBEDDED.load(Ordering::Relaxed)
}

/// Whether tool group `id` is left out of the lists, in an embedded app.
pub fn hides_group(id: &str) -> bool {
    EMBEDDED.load(Ordering::Relaxed) && HIDDEN_GROUPS.contains(&id)
}

/// The refusal for a blocked command.
pub(crate) fn refusal(id: &str) -> String {
    format!("{id} is not available here: the host owns the file and its window")
}

/// What is selected in the document, for a host's chat: a comment, a text selection or pages
/// picked in the sidebar.
#[derive(Clone, Debug, PartialEq)]
pub struct HostSelection {
    /// What the agent tools take to find it again: `{"page", "index"}` for a comment (1-based, as
    /// `comment_list` numbers them), `{"page", "find"}` for text, `{"pages"}` for pages.
    pub address: Value,
    /// `comment`, `text` or `pages`.
    pub kind: &'static str,
    /// `Page 3 · Highlight`, `Page 3 · "first words…"` or `Page 3`.
    pub label: String,
    /// The selected text, or a comment's own text.
    pub text: Option<String>,
    /// Its first page (0-based) and its rectangle there in page points, top-left origin.
    pub page_rect: Option<(usize, egui::Rect)>,
    /// Its bounds on screen in the last pass, in egui points.
    pub view_rect: Option<egui::Rect>,
}

/// The longest selected text a chip label shows.
const LABEL_TEXT: usize = 32;

impl PdfCraftApp {
    /// The app embedded in a host's window on `ctx`: the framework runtime with no native windows,
    /// the default host (file pickers answer Cancelled), no autosave, no update check, preferences
    /// kept in memory, and none of the app chrome.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn embedded(ctx: &egui::Context) -> Self {
        Self::embedded_with_files(ctx, None)
    }

    /// [`Self::embedded`] with the host's file service: the file pickers the tools ask for (a
    /// signature photo, an image, a stamp, where an exported image goes) are the host's panels.
    /// The host decides which picks it shows; the app still opens no other document.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn embedded_with_files(ctx: &egui::Context, files: Option<Arc<dyn craft::host::Files>>) -> Self {
        EMBEDDED.store(true, Ordering::Relaxed);
        let lang = crate::i18n::Lang::from_pref(crate::i18n::AUTO);
        let spec = craft::ui::InstallSpec::new(craft::host::target::ShellInfo::current(), Arc::new(craft::window::system::NoWindows)).app_id("pdfcraft");
        if let Err(error) = craft::ui::shell::embed::install(ctx, spec, &crate::fonts::ui_fonts(lang)) {
            log::error!("the craft runtime did not install: {error:?}");
        }
        let repaint = ctx.clone();
        let wake = craft::host::Wake::new(move || repaint.request_repaint());
        let clipboard = craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::SystemClipboard::new());
        let (intake, _) = craft::platform::open::FileIntake::new(wake.clone());
        // Nothing is watched: the host owns the file and sends its changes.
        let watch = craft::platform::watch::FileWatch::new(wake.clone()).inline();
        let services = crate::AppServices::new(wake, clipboard, None, None, intake, watch);
        let mut host = craft::host::Host::builder(crate::APP_INFO).i18n(crate::i18n::host_catalogs());
        if let Some(files) = files {
            host = host.files(files);
        }
        let host = host.build();
        let mut app = Self::with_host(Arc::new(host), services);
        app.embedded = true;
        app.update_check_at_start = false;
        app
    }

    /// Before each frame, with the input about to go in: eframe's `raw_input_hook`.
    pub fn host_before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.prepare_raw_input(ctx, raw);
    }

    /// Each frame's work before drawing (opens, jobs, the control channel): eframe's `logic`,
    /// without the update check. A close request is held: the host closes the document.
    pub fn host_logic(&mut self, ctx: &egui::Context) {
        self.begin_logic();
        self.guarded_frame(ctx, |app| app.logic_unguarded(ctx));
        let held = pdfcraft_engine::guard(|| craft::ui::shell::embed::logic(ctx, || craft::ui::shell::embed::CloseDecision::Hold));
        if let Err(e) = held {
            log::error!("the close path panicked: {e}");
        }
    }

    /// Draws the whole view: eframe's `ui`, without the native window's own work.
    pub fn host_ui(&mut self, ui: &mut egui::Ui) {
        self.begin_ui();
        let ctx = ui.ctx().clone();
        self.guarded_frame(&ctx, |app| app.ui_unguarded(ui));
        self.end_ui();
    }

    /// Opens the host's file, `bytes` named `name`. An encrypted file asks for its password inside
    /// the view; [`Self::host_document`] is `None` until it is given.
    pub fn host_open(&mut self, ctx: &egui::Context, name: &str, bytes: Vec<u8>) -> Result<(), String> {
        self.open_bytes(ctx, name, None, bytes)
    }

    /// The host's document, once it is open.
    pub fn host_document(&self) -> Option<DocId> {
        self.views.first().map(|v| v.id).filter(|id| self.session.get(*id).is_some())
    }

    /// Whether the password prompt for the host's file is up.
    pub fn host_asks_password(&self) -> bool {
        self.password_prompt.is_some()
    }

    /// The document's edit generation: it changes with every edit, undo, redo, save and reload.
    pub fn host_generation(&self) -> Option<u64> {
        self.host_document().and_then(|id| self.session.get(id)).map(pdfcraft_engine::Document::edit_generation)
    }

    /// Whether the document, or typing not yet in it, has unsaved changes.
    pub fn host_dirty(&self) -> bool {
        self.views.first().is_some() && self.has_unsaved_work(0)
    }

    /// The bytes a save writes: what is typed goes into the document first, and the form's save
    /// scripts run, as the app's own Save does. An incremental update of the file as opened or last
    /// saved.
    pub fn host_save_bytes(&mut self, ctx: &egui::Context) -> Result<Arc<Vec<u8>>, String> {
        let id = self.host_document().ok_or("the document is not open")?;
        // A failure is shown in the view as a notice, as the app's own Save shows it.
        self.document_bytes(ctx, id, crate::SaveTarget::InPlace, None)
            .map(|(_, bytes)| bytes)
            .ok_or_else(|| "PdfCraft could not save the document; the tab says why".to_string())
    }

    /// The bytes of the document as it is now, with no save side effects: what is typed but not
    /// applied and the save scripts are left out. An unchanged document gives the file's bytes.
    pub fn host_snapshot_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
        let id = self.host_document().ok_or("the document is not open")?;
        self.session.save_bytes(id).map_err(|e| e.to_string())
    }

    /// The host wrote `bytes` from [`Self::host_save_bytes`]: the document is saved as them.
    pub fn host_saved(&mut self, ctx: &egui::Context, bytes: Arc<Vec<u8>>) -> bool {
        let Some(id) = self.host_document() else { return false };
        self.finish_save(ctx, id, bytes, None)
    }

    /// Replaces the document with `bytes` (an undo, or the file changed on disk), keeping the view's
    /// place. A version that does not open leaves the document as it was.
    pub fn host_reload(&mut self, ctx: &egui::Context, bytes: Vec<u8>) -> Result<(), String> {
        let id = self.host_document().ok_or("the document is not open")?;
        let generation = self.host_generation();
        self.reload_view(ctx, 0, Arc::new(bytes));
        // A reload gives the document a new generation; a failure leaves it and shows a notice.
        if self.host_generation() == generation {
            return Err("the new version did not open; the tab says why".to_string());
        }
        self.session.get(id).map(|_| ()).ok_or_else(|| "the document is not open".to_string())
    }

    /// The document changed outside the view (an agent's tool call): the view drops what it drew
    /// from the old version and keeps its place.
    pub fn host_changed(&mut self, ctx: &egui::Context) {
        let Some(id) = self.host_document() else { return };
        if let Some(doc) = self.session.get(id) {
            for view in self.views.iter_mut().filter(|v| v.id == id) {
                view.document_changed(ctx, &doc.info);
            }
        }
        ctx.request_repaint();
    }

    /// Whether files dropped now have a place in the document: a dialog is up (Fill & Sign's Scan
    /// takes a photo), or the page grid shows (dropped PDFs and images go in as pages). Anywhere
    /// else a drop would open other documents, which embedded mode refuses, so the host opens them.
    pub fn host_takes_drops(&self) -> bool {
        self.modal_open() || self.active.and_then(|i| self.views.get(i)).is_some_and(|view| view.organize)
    }

    /// Light or dark, as the host's appearance.
    pub fn host_set_dark(&mut self, dark: bool) {
        let mode = if dark { craft::theme::ModeChoice::Dark } else { craft::theme::ModeChoice::Light };
        self.set_theme_preference(mode);
    }

    /// What is selected: the comment with the handles, else the text selection, else pages picked
    /// in the sidebar or the page grid. A page clicked in the Pages sidebar is the current page,
    /// while the sidebar keeps the keyboard.
    pub fn host_selection(&self, ctx: &egui::Context) -> Option<HostSelection> {
        let view = self.views.first()?;
        let doc = self.session.get(view.id)?;
        if let Some((page, index)) = view.session.comments.primary() {
            return comment_selection(view, doc, page, index);
        }
        if let Some(selection) = text_selection(view) {
            return Some(selection);
        }
        let sidebar = self.right() == Some(crate::RightPanel::Pages) && view.pages_focus_id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
        page_selection(view, sidebar)
    }
}

/// The selected comment: `Page 3 · Highlight`.
fn comment_selection(view: &crate::DocView, doc: &pdfcraft_engine::Document, page: usize, index: usize) -> Option<HostSelection> {
    let annot = doc.info.annotations.iter().find(|a| a.page == page && a.index == index)?;
    let info = doc.info.pages.get(page)?;
    // The comment's rectangle in view space (top-left origin), from its user-space rect.
    let [x0, y0, x1, y1] = annot.rect;
    let a = info.user_to_view(x0, y0);
    let b = info.user_to_view(x1, y1);
    let rect = egui::Rect::from_two_pos(egui::pos2(a[0], a[1]), egui::pos2(b[0], b[1]));
    Some(HostSelection {
        address: json!({ "page": page + 1, "index": index + 1 }),
        kind: "comment",
        label: format!("Page {} · {}", page + 1, comment_kind(&annot.subtype)),
        text: annot.contents.clone().filter(|c| !c.trim().is_empty()),
        page_rect: Some((page, rect)),
        view_rect: on_screen(view, page, rect),
    })
}

/// A comment's subtype as people call it: `Highlight`, `Sticky note`, `Text box`.
fn comment_kind(subtype: &str) -> String {
    match subtype {
        "Text" => "Sticky note".to_string(),
        "FreeText" => "Text box".to_string(),
        "StrikeOut" => "Strikethrough".to_string(),
        "Square" => "Rectangle".to_string(),
        "Circle" => "Oval".to_string(),
        "Ink" => "Drawing".to_string(),
        "PolyLine" => "Polyline".to_string(),
        "FileAttachment" => "Attachment".to_string(),
        other => other.to_string(),
    }
}

/// The text selection: `Page 3 · "first words…"`, outlined on its first page.
fn text_selection(view: &crate::DocView) -> Option<HostSelection> {
    let selection = view.session.text.selection?;
    let text = view.selected_text()?;
    let page = *selection.pages().start();
    let texts = view.doc_texts();
    let rect = texts.app(page).and_then(|app| {
        selection.rects_on(page, app).into_iter().map(|r| app.view_rect(r)).fold(None, |acc: Option<egui::Rect>, [x0, y0, x1, y1]| {
            let r = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
            Some(acc.map_or(r, |a| a.union(r)))
        })
    });
    let words = shorten(&text, LABEL_TEXT);
    Some(HostSelection {
        address: json!({ "page": page + 1, "find": text.lines().next().unwrap_or_default().trim() }),
        kind: "text",
        label: format!("Page {} · \"{words}\"", page + 1),
        text: Some(text),
        page_rect: rect.map(|r| (page, r)),
        view_rect: rect.and_then(|r| on_screen(view, page, r)),
    })
}

/// Pages picked in the sidebar or the page grid: `Page 3`, `Pages 2, 3`.
fn page_selection(view: &crate::DocView, sidebar: bool) -> Option<HostSelection> {
    let mut pages = view.selected.items.clone();
    if pages.is_empty() && sidebar {
        pages.push(view.view.current);
    }
    if pages.is_empty() {
        return None;
    }
    pages.sort_unstable();
    pages.dedup();
    let first = *pages.first()?;
    let numbers: Vec<String> = pages.iter().map(|p| (p + 1).to_string()).collect();
    let label = match numbers.as_slice() {
        [one] => format!("Page {one}"),
        _ if pages.len() > 1 && pages.last().copied() == Some(first + pages.len() - 1) => {
            format!("Pages {} to {}", first + 1, first + pages.len())
        }
        many => format!("Pages {}", many.join(", ")),
    };
    let view_rect = view.page_xform(first).map(|xf| xf.rect);
    Some(HostSelection {
        address: json!({ "pages": pages.iter().map(|p| p + 1).collect::<Vec<_>>() }),
        kind: "pages",
        label,
        text: None,
        page_rect: None,
        view_rect,
    })
}

/// Where `rect`, in view space on `page`, showed in the last pass.
fn on_screen(view: &crate::DocView, page: usize, rect: egui::Rect) -> Option<egui::Rect> {
    let xf = view.page_xform(page)?;
    let a = xf.norm_to_screen(rect.min.x / xf.pw, rect.min.y / xf.ph);
    let b = xf.norm_to_screen(rect.max.x / xf.pw, rect.max.y / xf.ph);
    Some(egui::Rect::from_two_pos(a, b).intersect(view.viewport_rect())).filter(|r| r.is_positive())
}

/// `text` on one line, cut to `max` characters with an ellipsis.
fn shorten(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max).collect();
    format!("{}\u{2026}", cut.trim_end())
}

#[cfg(test)]
mod tests {
    #[test]
    fn blocks_document_lifecycle_but_not_editing() {
        for id in ["file.open", "file.save", "file.save_as", "file.close", "print.dialog", "export.docx", "create.blank", "page.combine", "view.split", "help.about"] {
            assert!(super::blocked(id), "{id}");
        }
        for id in ["file.properties", "edit.undo", "page.rotate", "comment.highlight", "form.clear", "view.zoom.in", "page.delete"] {
            assert!(!super::blocked(id), "{id}");
        }
    }

    #[test]
    fn labels_are_short() {
        assert_eq!(super::shorten("Hello\n  world", 32), "Hello world");
        assert_eq!(super::shorten("abcdefgh", 4), "abcd\u{2026}");
    }
}
