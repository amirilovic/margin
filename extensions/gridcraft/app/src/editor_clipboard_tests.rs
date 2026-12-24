//! Pictures pasted with Cmd+V and the ribbon's Paste, through a `MemoryPasteboard`. The events
//! are the ones margin-editor sends: the paste event for what it read, then the key press.

use std::sync::Arc;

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
    editor: GridcraftEditor,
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
        let mut editor = GridcraftEditor::with_pasteboard(
            &ctx,
            MarginFiles::new(ctx.clone()),
            Box::new(board.clone()),
        );
        let file = FileInfo {
            name: "numbers.csv".into(),
            ..FileInfo::default()
        };
        editor.open(&file, b"a,b\n1,2\n".to_vec()).unwrap();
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
        doc.wb.sheets.iter().map(|sheet| sheet.images.len()).sum()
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
fn cmd_v_with_a_picture_inserts_it_once() {
    let mut win = Win::new();
    assert_eq!(win.pictures(), 0);
    win.board.write_image(&picture()).unwrap();
    win.cmd_v();
    assert_eq!(win.pictures(), 1);
}

#[test]
fn the_ribbon_paste_inserts_the_pasteboard_picture() {
    let win = Win::new();
    win.board.write_image(&picture()).unwrap();
    win.editor.app.borrow_mut().paste_from_clipboard();
    assert_eq!(win.pictures(), 1);
}

#[test]
fn the_services_answer_from_the_pasteboard() {
    let board = MemoryPasteboard::new();
    let mut services = services(
        Rc::new(Cell::new(false)),
        &Picks::new(MarginFiles::new(egui::Context::default())),
        Rc::new(board.clone()),
    );
    let text = services.paste_text.as_mut().unwrap();
    assert_eq!(text(), None);
    board.write_text("a\tb").unwrap();
    assert_eq!(text().as_deref(), Some("a\tb"));
    board.write_image(&picture()).unwrap();
    let image = services.paste_image.as_mut().unwrap()().unwrap();
    assert_eq!((image.width(), image.height()), (3, 2));
}
