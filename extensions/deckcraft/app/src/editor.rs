//! DeckCraft as a Margin editor: one [`SlideApp`] per open presentation, drawn by `margin-editor`.
//!
//! Ported from Band's DeckCraft extension (`band-extensions/extensions/deckcraft/app/src/editor.rs`)
//! to DeckCraft v0.20.0 and to `margin_editor::Editor`. The changes: the app is native and
//! headless (`framework::install_headless`) in its embedded editor mode (one presentation, no app
//! chrome, see `vendor/PATCHES.md`), every presentation gets its own app and egui context, `encode`
//! gives Margin history snapshots, the selection carries its rectangle in view points, and the
//! compact layout and HTML preview of Band's web build are gone.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use deckcraft_engine::cmd::base64_encode;
use deckcraft_engine::model::{PhType, Presentation, Shape};
use deckcraft_ui_egui::{Services, SlideApp};
use margin_editor::clipboard::{Image, Pasteboard};
use margin_editor::{DocRect, Editor, FileInfo, MarginFiles, Rect, Selection, ThemeMode};
use serde_json::{Value, json};

use crate::files::Picks;
use crate::mcp::McpHost;

/// The longest shape text shown in a selection label.
const LABEL_TEXT: usize = 40;

pub struct DeckcraftEditor {
    app: Rc<RefCell<SlideApp>>,
    /// Pictures, audio and video picked with Margin's panels, on their way to DeckCraft.
    picks: Picks,
    ctx: egui::Context,
    mcp: McpHost,
    /// The name Margin gave the file, which tells DeckCraft the format.
    name: String,
    /// The `uid` of the presentation Margin's file is open as. `None` until `open` succeeds.
    uid: Option<u64>,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// Margin refused the last save, so the file stays dirty even if DeckCraft marked it saved.
    failed: bool,
    /// The presentation as of each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Arc<Presentation>>,
    /// The last encoding, kept while the presentation is the same, so a snapshot of an unchanged
    /// presentation gives the same bytes. Right after `open` or `reload` it is the bytes opened.
    encoded: Option<(Arc<Presentation>, Vec<u8>)>,
}

impl DeckcraftEditor {
    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        Self::with_pasteboard(ctx, files, margin_editor::clipboard::system())
    }

    /// An editor whose paste reads `pasteboard`.
    pub fn with_pasteboard(
        ctx: &egui::Context,
        files: MarginFiles,
        pasteboard: Box<dyn Pasteboard>,
    ) -> Self {
        let picks = Picks::new(files);
        // The UI runtime DeckCraft's egui UI is hosted by. Margin owns the window, so there is none.
        deckcraft_ui_egui::framework::install_headless(ctx);
        let mut app = SlideApp::new(
            deckcraft_engine::Session::default(),
            services(&picks, pasteboard),
        );
        app.set_embedded(true);
        let app = Rc::new(RefCell::new(app));
        let mcp = McpHost::new(app.clone(), ctx.clone());
        Self {
            app,
            picks,
            ctx: ctx.clone(),
            mcp,
            name: String::new(),
            uid: None,
            broken: false,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
        }
    }

    /// Close the open presentation and open `bytes` as the only one.
    fn replace_with(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.encoded = None;
        let Ok(mut app) = self.app.try_borrow_mut() else {
            self.broken = true;
            return Err("DeckCraft is busy".into());
        };
        while !app.session.documents().is_empty() {
            app.session.close_document(0);
        }
        self.uid = None;
        // Through the session: the embedded app refuses `file.openBytes` from its own commands.
        let opened = app
            .session
            .execute(
                "file.openBytes",
                &json!({"name": self.name, "data": base64_encode(bytes)}),
            )
            .map(|_| app.session.active().map(|d| d.uid))
            .map_err(|e| e.to_string());
        self.ctx.request_repaint();
        match opened {
            Ok(Some(uid)) => {
                self.uid = Some(uid);
                self.broken = false;
                // Until it changes, the presentation is these bytes. DeckCraft's own encoding of
                // an unchanged file differs from the file, so without this an undo to the opened
                // state, or a snapshot of it, would not give the file's bytes back.
                self.encoded = app
                    .session
                    .active()
                    .map(|d| (d.doc.clone(), bytes.to_vec()));
                Ok(())
            }
            Ok(None) => {
                self.broken = true;
                Err(format!("{} did not open", self.name))
            }
            Err(why) => {
                log::error!("couldn't open {}: {why}", self.name);
                app.notify(why.clone());
                self.broken = true;
                Err(why)
            }
        }
    }

    /// The `.pptx` bytes of the open presentation, and the presentation they encode.
    fn encode_pptx(&mut self) -> Result<(Vec<u8>, Arc<Presentation>), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let doc = self
            .with_doc(|d| d.doc.clone())
            .ok_or_else(|| format!("{} is not open", self.name))?;
        if let Some((cached, bytes)) = &self.encoded
            && Arc::ptr_eq(cached, &doc)
        {
            return Ok((bytes.clone(), doc));
        }
        let bytes = deckcraft_engine::cmd::file::save_bytes(&doc, "pptx")
            .map_err(|e| format!("couldn't encode {}: {e}", self.name))?;
        self.encoded = Some((doc.clone(), bytes.clone()));
        Ok((bytes, doc))
    }

    fn with_doc<T>(&self, f: impl FnOnce(&deckcraft_engine::DocState) -> T) -> Option<T> {
        let uid = self.uid?;
        let app = self.app.try_borrow().ok()?;
        app.session.documents().iter().find(|d| d.uid == uid).map(f)
    }
}

/// DeckCraft's platform services inside Margin. Margin owns the file, so there are no reads or
/// writes, and a download (an export) has nowhere to go. Pictures, audio and video are picked
/// with Margin's panels and arrive through the inbox (`files.rs`). The clipboard's picture is read
/// for a paste whose text names a picture file, which is what a Finder copy puts there. One
/// display, so a slide show plays without Presenter View: DeckCraft would draw it over the slides,
/// because a tab has no second window to put it in.
fn services(picks: &Picks, pasteboard: Box<dyn Pasteboard>) -> Services {
    Services {
        clipboard_image: Some(Box::new(move || {
            pasteboard.read_image().and_then(|image| encode_png(&image))
        })),
        open_async: Some(picks.open_async()),
        inbox: Some(picks.inbox()),
        displays: Some(Box::new(|| Some(1))),
        download: Some(Box::new(|name: &str, _bytes: &[u8]| {
            log::info!("refused a download of {name}: Margin keeps only the open file");
        })),
        ..Services::default()
    }
}

/// A picture as PNG bytes, for DeckCraft's clipboard service.
fn encode_png(image: &Image) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&image.rgba).ok()?;
    writer.finish().ok()?;
    Some(bytes)
}

impl Editor for DeckcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "Presentation.pptx".to_string()
        } else {
            file.name.clone()
        };
        self.replace_with(&bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a presentation without unsaved edits, or one whose edits it undoes,
        // so closing the open one loses nothing. A `saved` for the old one is not coming.
        self.sent.clear();
        self.failed = false;
        if let Err(why) = self.replace_with(&bytes) {
            log::error!("reload failed: {why}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed || self.with_doc(|d| d.is_dirty()).unwrap_or(false)
    }

    fn take_save_request(&mut self) -> bool {
        self.app
            .try_borrow_mut()
            .is_ok_and(|mut app| app.take_save_request())
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, doc) = self.encode_pptx()?;
        self.sent.push_back(doc);
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(snapshot) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        let Some(uid) = self.uid else { return };
        if !saved {
            return;
        }
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        // Edits made since the save stay unsaved: only the presentation as sent counts as saved.
        // There is one presentation, so it is the active one.
        if let Some(doc) = app.session.active_mut()
            && doc.uid == uid
        {
            doc.saved_doc = snapshot;
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_pptx().map(|(bytes, _)| bytes)
    }

    /// The first selected shape, addressed as `slide<index>!<shape id>`: the index `go_to_slide`
    /// and `inspect_slide` take (from 0) and the id `inspect_slide` and `set_text` take. Selected
    /// text inside it is reported as `text`.
    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection> {
        let uid = self.uid?;
        let app = self.app.try_borrow().ok()?;
        if app.show.is_some() {
            return None;
        }
        let doc = app.session.documents().iter().find(|d| d.uid == uid)?;
        // Only the main slide view; a master or layout has no slide to address.
        if doc.selection.target != deckcraft_engine::Target::Slides {
            return None;
        }
        let shape = doc.selected_shapes().into_iter().next()?;
        let slide = doc.selection.slide;
        // A shape inside a group has its `xfrm` in the group's space, so only a shape placed on
        // the slide itself reports where it is.
        let top_level = doc.shapes().iter().any(|s| s.id == shape.id);
        let xfrm = shape.xfrm.as_ref().filter(|_| top_level);
        let all_text = shape.text.as_ref().map(|t| t.text()).unwrap_or_default();
        let mut label = format!("Slide {} · {}", slide + 1, shape_label(shape, &all_text));
        if doc.selection.shapes.len() > 1 {
            label.push_str(&format!(" and {} more", doc.selection.shapes.len() - 1));
        }
        let (kind, text) = match doc
            .selection
            .text
            .as_ref()
            .filter(|t| t.shape == shape.id && t.cell.is_none() && !t.notes)
        {
            Some(sel) if sel.anchor != sel.caret => (
                "text",
                selected_text(shape, sel.anchor, sel.caret).unwrap_or(all_text),
            ),
            _ => ("shape", all_text),
        };
        let rect = xfrm.map(|x| DocRect {
            x: x.x,
            y: x.y,
            width: x.w,
            height: x.h,
        });
        // egui's points are the view's points divided by DeckCraft's interface zoom.
        let zoom = ctx.zoom_factor();
        // The canvas shows the slide only in Normal view; the others keep a stale canvas rect.
        let on_canvas = app.ui.view == deckcraft_ui_egui::ViewMode::Normal;
        let view_rect = match (xfrm.filter(|_| on_canvas), app.slide_rect) {
            (Some(x), Some(slide_rect)) => {
                let scale = app.canvas_scale;
                let shown = egui::Rect::from_min_size(
                    slide_rect.min + egui::vec2(x.x as f32 * scale, x.y as f32 * scale),
                    egui::vec2(x.w as f32 * scale, x.h as f32 * scale),
                );
                let visible = app.canvas_region.is_none_or(|r| r.intersects(shown));
                visible.then(|| Rect {
                    x: shown.min.x * zoom,
                    y: shown.min.y * zoom,
                    width: shown.width() * zoom,
                    height: shown.height() * zoom,
                })
            }
            _ => None,
        };
        Some(Selection {
            address: format!("slide{slide}!{}", shape.id.0),
            kind: kind.into(),
            label,
            text: (!text.is_empty()).then_some(text),
            rect,
            view_rect,
        })
    }

    /// The snapshot is an `Arc<Presentation>`, the current slide and the file's stem; the render
    /// runs on a worker thread. The export never touches the app, so the dirty flag, the undo
    /// stack and the file stay as they were, and nothing asks Margin to save.
    fn export_job(&mut self, format: &str) -> Option<Result<margin_editor::ExportJob, String>> {
        if !crate::export::knows(format) {
            return Some(Err(format!("DeckCraft cannot export to {format}")));
        }
        if self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export",
                self.name
            )));
        }
        if self.app.try_borrow().is_err() {
            return Some(Err("DeckCraft is busy".to_string()));
        }
        let Some((doc, current)) = self.with_doc(|d| (d.doc.clone(), d.selection.slide)) else {
            return Some(Err(format!("{} is not open", self.name)));
        };
        let name = std::path::Path::new(&self.name)
            .file_stem()
            .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned());
        let format = format.to_string();
        Some(Ok(Box::new(move || {
            crate::export::export(&doc, current, &name, &format)
        })))
    }

    fn export(&mut self, format: &str) -> Result<margin_editor::Exported, String> {
        match self.export_job(format) {
            Some(job) => job?(),
            None => Err(format!("DeckCraft cannot export to {format}")),
        }
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let showing = self.app.try_borrow().is_ok_and(|app| app.show.is_some());
        let reply = self.mcp.handle(message);
        // A show takes over the screen, which is the person's call: `mcp.rs` refuses the
        // commands that start one, and a show any other call started ends here.
        if !showing
            && let Ok(mut app) = self.app.try_borrow_mut()
            && app.show.is_some()
        {
            log::warn!("an agent call started a slide show; ending it");
            if let Err(why) = app.run("show.end", json!({})) {
                log::error!("couldn't end the slide show: {why}");
            }
        }
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            let dark = mode == ThemeMode::Dark;
            if let Err(why) = app.run("view.dark", json!({"on": dark})) {
                log::error!("couldn't follow Margin's appearance: {why}");
            }
        }
        self.ctx.request_repaint();
    }

    /// Margin left presentation mode on its own (Esc twice, or the window left full screen).
    fn present_ended(&mut self) {
        if let Ok(mut app) = self.app.try_borrow_mut()
            && app.show.is_some()
            && let Err(why) = app.run("show.end", json!({}))
        {
            log::error!("couldn't end the slide show: {why}");
        }
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Margin opens dropped files as its own tabs. A file dropped here would open as a second
        // presentation or be inserted, so drops never reach DeckCraft.
        raw.dropped_files.clear();
        raw.hovered_files.clear();
        let Ok(mut app) = self.app.try_borrow_mut() else {
            return;
        };
        self.picks.poll();
        // What the desktop app's `App::raw_input_hook` does.
        app.raw_input_hook(ctx, raw);
        app.before_input(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        if let Ok(mut app) = self.app.try_borrow_mut() {
            // The desktop app's `App::logic`, then its `App::ui`.
            let ctx = ui.ctx().clone();
            let showing = app.show.is_some();
            app.logic(&ctx);
            app.ui(ui);
            // A show that ends on its own path (`show.end`, the end of an automatic show) does
            // not leave full screen itself; Margin learns from this that the presentation is over.
            if showing && app.show.is_none() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            }
        }
    }
}

/// What a shape is called in the chip: `Title` or `Subtitle` for those placeholders, otherwise
/// its name, or for an unnamed shape its first line of text.
fn shape_label(shape: &Shape, text: &str) -> String {
    if let Some(ph) = &shape.ph {
        match ph.kind {
            PhType::Title | PhType::CtrTitle => return "Title".into(),
            PhType::SubTitle => return "Subtitle".into(),
            _ => {}
        }
    }
    if !shape.name.trim().is_empty() {
        return shape.name.trim().to_string();
    }
    let text = text.trim();
    if text.is_empty() {
        format!("Shape {}", shape.id.0)
    } else {
        shorten(text, LABEL_TEXT)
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

/// The text between two (paragraph, char) positions of a shape's text, `\n` between paragraphs.
fn selected_text(shape: &Shape, a: (usize, usize), b: (usize, usize)) -> Option<String> {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let body = shape.text.as_ref()?;
    let mut lines = Vec::new();
    for (i, paragraph) in body
        .paragraphs
        .iter()
        .enumerate()
        .take(end.0 + 1)
        .skip(start.0)
    {
        let chars: Vec<char> = paragraph.text().chars().collect();
        let from = if i == start.0 {
            start.1.min(chars.len())
        } else {
            0
        };
        let to = if i == end.0 {
            end.1.min(chars.len())
        } else {
            chars.len()
        };
        lines.push(chars[from..to.max(from)].iter().collect::<String>());
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "editor_clipboard_tests.rs"]
mod clipboard_tests;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "editor_export_tests.rs"]
mod export_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(shorten("Agenda", 40), "Agenda");
        assert_eq!(shorten("Agenda\nand more", 40), "Agenda…");
        assert_eq!(shorten("abcdefgh", 4), "abcd…");
    }
}
