//! Pictures pasted with Cmd+V, through a `MemoryPasteboard`. The events are the ones
//! margin-editor sends: the paste event for what it read, then the key press.

use std::sync::Arc;

use deckcraft_engine::model::ShapeKind;
use egui::{Event, Key, Modifiers, Pos2, RawInput, Rect, vec2};
use margin_editor::clipboard::{Image, MemoryPasteboard, Pasteboard};
use margin_editor::{Editor, FileInfo, MarginFiles};

use super::*;

const CMD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::COMMAND
} else {
    Modifiers::COMMAND.plus(Modifiers::CTRL)
};

struct Win {
    ctx: egui::Context,
    editor: DeckcraftEditor,
    board: MemoryPasteboard,
    time: f64,
}

fn key(pressed: bool) -> Event {
    Event::Key {
        key: Key::V,
        physical_key: Some(Key::V),
        pressed,
        repeat: false,
        modifiers: CMD,
    }
}

impl Win {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let board = MemoryPasteboard::new();
        let mut editor = DeckcraftEditor::with_pasteboard(
            &ctx,
            MarginFiles::new(ctx.clone()),
            Box::new(board.clone()),
        );
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../templates/presentation.pptx"),
        )
        .unwrap();
        let file = FileInfo {
            name: "deck.pptx".into(),
            ..FileInfo::default()
        };
        editor.open(&file, bytes).unwrap();
        let mut win = Self {
            ctx,
            editor,
            board,
            time: 0.0,
        };
        for _ in 0..3 {
            win.frame(vec![]);
        }
        win
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 1.0 / 60.0;
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200.0, 800.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.editor.before_input(&self.ctx, &mut raw);
        let editor = &mut self.editor;
        let mut output = self.ctx.run_ui(raw, |ui| editor.ui(ui));
        output.textures_delta.clear();
    }

    /// Cmd+V as margin-editor sends it, then the release.
    fn cmd_v(&mut self) {
        let mut events = Vec::new();
        if let Some(text) = self.board.read_text().filter(|t| !t.is_empty()) {
            events.push(Event::Paste(text));
        } else if let Some(image) = self.board.read_image() {
            events.push(Event::PasteImage(Arc::new(image.to_color_image())));
        }
        events.push(key(true));
        self.frame(events);
        self.frame(vec![key(false)]);
        self.frame(vec![]);
    }

    fn pictures(&self) -> usize {
        let app = self.editor.app.borrow();
        let doc = app.session.active().unwrap();
        doc.doc
            .slides
            .iter()
            .flat_map(|slide| &slide.shapes)
            .filter(|s| matches!(s.kind, ShapeKind::Picture { .. }))
            .count()
    }
}

fn picture() -> Image {
    Image {
        width: 3,
        height: 2,
        rgba: vec![200; 3 * 2 * 4],
    }
}

#[test]
fn a_picture_on_the_pasteboard_is_inserted_once() {
    let mut win = Win::new();
    let before = win.pictures();
    win.board.write_image(&picture()).unwrap();
    win.cmd_v();
    assert_eq!(win.pictures(), before + 1);
}

#[test]
fn the_pasteboard_picture_reaches_deckcraft_as_png_bytes() {
    let board = MemoryPasteboard::new();
    board.write_image(&picture()).unwrap();
    let mut services = services(
        &Picks::new(MarginFiles::new(egui::Context::default())),
        Box::new(board),
    );
    let read = services.clipboard_image.as_mut().unwrap();
    let bytes = read().unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn no_picture_on_the_pasteboard_gives_deckcraft_none() {
    let mut services = services(
        &Picks::new(MarginFiles::new(egui::Context::default())),
        Box::new(MemoryPasteboard::new()),
    );
    let read = services.clipboard_image.as_mut().unwrap();
    assert!(read().is_none());
}
