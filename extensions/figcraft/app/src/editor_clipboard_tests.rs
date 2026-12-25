//! Copy and paste through the system pasteboard, with a `MemoryPasteboard` in its place. The
//! events are the ones margin-editor sends for Cmd+C and Cmd+V: the copy or paste event first,
//! then the key press.

use std::sync::Arc;

use egui::{Event, Key, Modifiers, Pos2, RawInput, Rect, vec2};
use figcraft_engine::{Session, textedit};
use figcraft_ui_egui::Services as _;
use margin_editor::clipboard::{Image, MemoryPasteboard, Pasteboard};
use margin_editor::{Editor, FileInfo, MarginFiles};
use serde_json::json;

use super::*;

const CMD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::COMMAND
} else {
    Modifiers::COMMAND.plus(Modifiers::CTRL)
};

struct Win {
    ctx: egui::Context,
    editor: FigcraftEditor,
    board: MemoryPasteboard,
    time: f64,
}

fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

impl Win {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let board = MemoryPasteboard::new();
        let mut editor = FigcraftEditor::with_pasteboard(
            &ctx,
            MarginFiles::new(ctx.clone()),
            Box::new(board.clone()),
        );
        let mut session = Session::empty();
        session
            .execute("file.newBoard", &json!({"name": "Board"}))
            .unwrap();
        let bytes = FileSnapshot::of(session.ds().unwrap()).encode().unwrap();
        let file = FileInfo {
            name: "plan.figcraft".into(),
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
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.editor.before_input(&self.ctx, &mut raw);
        let editor = &mut self.editor;
        let mut output = self.ctx.run_ui(raw, |ui| editor.ui(ui));
        output.textures_delta.clear();
    }

    /// Cmd+V as margin-editor sends it: the paste event for what it read, then the key.
    fn cmd_v(&mut self) {
        let mut events = Vec::new();
        if let Some(text) = self.board.read_text().filter(|t| !t.is_empty()) {
            events.push(Event::Paste(text));
        } else if let Some(image) = self.board.read_image() {
            events.push(Event::PasteImage(Arc::new(image.to_color_image())));
        }
        events.push(key(Key::V, true, CMD));
        self.frame(vec![Event::ModifiersChanged(CMD)]);
        self.frame(events);
        self.frame(vec![key(Key::V, false, CMD)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    }

    /// A copy chord as margin-editor sends it: the copy event, then the key.
    fn copy_chord(&mut self, letter: Key, modifiers: Modifiers) {
        self.frame(vec![Event::ModifiersChanged(modifiers)]);
        self.frame(vec![key(letter, true, modifiers), Event::Copy]);
        self.frame(vec![key(letter, false, modifiers)]);
        self.frame(vec![Event::ModifiersChanged(Modifiers::NONE)]);
    }

    fn app(&self) -> std::cell::RefMut<'_, FigApp> {
        self.editor.app.borrow_mut()
    }

    fn run(&self, command: &str) {
        let mut app = self.app();
        figcraft_ui_egui::menus::invoke(&mut app, command);
    }

    fn toast(&self) -> String {
        self.app()
            .ui
            .toast
            .as_ref()
            .map(|t| t.0.clone())
            .unwrap_or_default()
    }

    fn clear_toast(&self) {
        self.app().ui.toast = None;
    }

    /// Makes a layer from `command`, selects it and returns its id.
    fn make(&self, command: &str, params: serde_json::Value) -> u64 {
        let mut app = self.app();
        let made = app.session.execute(command, &params).unwrap();
        let id = made["id"].as_u64().unwrap();
        app.session
            .execute("select.set", &json!({"ids": [id]}))
            .unwrap();
        id
    }

    fn kinds(&self) -> Vec<&'static str> {
        let app = self.app();
        let doc = app.session.doc().unwrap();
        let mut kinds: Vec<&'static str> = doc
            .nodes()
            .map(|n| n.kind.type_name())
            .filter(|k| !matches!(*k, "DOCUMENT" | "CANVAS" | "PAGE"))
            .collect();
        kinds.sort_unstable();
        kinds
    }

    fn count(&self, kind: &str) -> usize {
        self.kinds().iter().filter(|k| **k == kind).count()
    }
}

fn tiny_picture() -> Image {
    Image {
        width: 2,
        height: 2,
        rgba: vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 128,
        ],
    }
}

#[test]
fn copy_as_png_puts_the_frames_straight_pixels_on_the_pasteboard_once() {
    let mut win = Win::new();
    let frame = win.make(
        "frame.create",
        json!({"x": 0, "y": 0, "width": 8, "height": 6}),
    );
    win.app()
        .session
        .execute("fill.set", &json!({"ids": [frame], "color": "#ff000080"}))
        .unwrap();
    win.copy_chord(Key::C, Modifiers::SHIFT | CMD);
    assert_eq!(win.toast(), "Copied as PNG");
    assert_eq!(win.board.writes(), 1, "one write");
    let image = win.board.read_image().expect("a picture on the pasteboard");
    assert!(image.is_valid());
    let pixel = &image.rgba[..4];
    assert_eq!(
        &pixel[..3],
        &[255, 0, 0],
        "straight colour, not premultiplied"
    );
    assert!(
        (126..=130).contains(&pixel[3]),
        "alpha stays at half: {}",
        pixel[3]
    );
    win.clear_toast();
    win.run("edit.copyAsPng");
    assert_eq!(win.toast(), "Copied as PNG");
    assert_eq!(win.board.writes(), 2);
    let _ = &mut win;
}

#[test]
fn the_text_copy_commands_put_their_text_on_the_pasteboard() {
    let win = Win::new();
    win.make(
        "shape.rectangle",
        json!({"x": 0, "y": 0, "width": 40, "height": 20}),
    );
    for (command, needle) in [
        ("edit.copyAsSvg", "<svg"),
        ("edit.copyAsCss", "width"),
        ("edit.copyAsSwiftUi", "Rectangle"),
        ("edit.copyAsCompose", "Box"),
        ("edit.copyLink", "figcraft://"),
    ] {
        win.clear_toast();
        win.run(command);
        let text = win.board.read_text().unwrap_or_default();
        assert!(
            text.contains(needle),
            "{command} put {text:?} on the pasteboard"
        );
        assert!(!win.toast().is_empty(), "{command} said nothing");
        assert_ne!(win.toast(), "Couldn't copy to the clipboard.");
    }
}

#[test]
fn a_pasteboard_that_refuses_the_write_is_told_to_the_user() {
    let win = Win::new();
    win.make(
        "shape.rectangle",
        json!({"x": 0, "y": 0, "width": 40, "height": 20}),
    );
    win.board.set_fail_writes(true);
    for command in [
        "edit.copyAsSvg",
        "edit.copyAsCss",
        "edit.copyAsSwiftUi",
        "edit.copyAsCompose",
        "edit.copyAsPng",
        "edit.copyAsText",
        "edit.copyLink",
    ] {
        win.clear_toast();
        win.run(command);
        assert_eq!(win.toast(), "Couldn't copy to the clipboard.", "{command}");
    }
    assert_eq!(win.board.writes(), 0);
    win.board.set_fail_writes(false);
    win.clear_toast();
    win.run("edit.copyLink");
    assert_eq!(win.toast(), "Link copied");
}

#[test]
fn a_picture_on_the_pasteboard_is_placed_once() {
    let mut win = Win::new();
    win.board.write_image(&tiny_picture()).unwrap();
    win.cmd_v();
    assert_eq!(win.count("RECTANGLE"), 1, "{:?}", win.kinds());
    assert_eq!(win.kinds().len(), 1, "{:?}", win.kinds());
}

#[test]
fn a_copied_picture_file_is_placed_in_place_of_its_name() {
    let mut win = Win::new();
    let path = std::env::temp_dir().join(format!("margin-clip-{}.png", std::process::id()));
    // A 1x1 PNG.
    let png = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
        .unwrap();
    std::fs::write(&path, &png).unwrap();
    win.board
        .put_files(vec![path.clone()], Some("margin-clip.png"));
    win.cmd_v();
    let _ = std::fs::remove_file(&path);
    assert_eq!(win.kinds().len(), 1, "{:?}", win.kinds());
    assert_eq!(win.count("TEXT"), 0, "the name is not pasted as text");
}

#[test]
fn text_on_the_pasteboard_arrives_once() {
    let mut win = Win::new();
    win.board.write_text("hello world").unwrap();
    win.cmd_v();
    assert_eq!(win.count("TEXT"), 1, "{:?}", win.kinds());
    assert_eq!(win.kinds().len(), 1, "{:?}", win.kinds());
}

#[test]
fn svg_text_on_the_pasteboard_arrives_once() {
    let mut win = Win::new();
    win.board
        .write_text(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="30" height="20" fill="#00f"/></svg>"##,
        )
        .unwrap();
    win.cmd_v();
    assert_eq!(win.count("FRAME"), 1, "{:?}", win.kinds());
}

#[test]
fn layers_copied_in_figcraft_paste_as_the_same_layers() {
    let mut win = Win::new();
    win.make(
        "shape.ellipse",
        json!({"x": 0, "y": 0, "width": 40, "height": 20}),
    );
    win.copy_chord(Key::C, CMD);
    assert!(
        win.board.read_text().is_some(),
        "the mirror text is on the pasteboard"
    );
    win.app()
        .session
        .execute("select.none", &json!({}))
        .unwrap();
    win.cmd_v();
    assert_eq!(win.count("ELLIPSE"), 2, "{:?}", win.kinds());
    assert_eq!(win.kinds().len(), 2, "{:?}", win.kinds());
}

#[test]
fn dictated_text_in_a_text_layer_is_inserted_without_another_read() {
    let mut win = Win::new();
    let text = win.make("text.create", json!({"x": 0, "y": 0, "text": "ab"}));
    textedit::begin(
        &mut win.app().session,
        figcraft_doc::NodeId(text),
        Some(1),
        false,
    )
    .unwrap();
    win.frame(vec![]);
    let reads = win.board.reads();
    win.frame(vec![
        Event::ModifiersChanged(CMD),
        Event::Paste("dictated".into()),
        key(Key::V, true, CMD),
        key(Key::V, false, CMD),
    ]);
    assert_eq!(win.board.reads(), reads, "the pasteboard is not read again");
    let app = win.app();
    let node = app
        .session
        .doc()
        .unwrap()
        .node(figcraft_doc::NodeId(text))
        .unwrap();
    let characters = node.kind.text().unwrap().characters.clone();
    assert_eq!(characters.matches("dictated").count(), 1, "{characters:?}");
}

#[test]
fn the_services_answer_from_the_pasteboard() {
    let board = MemoryPasteboard::new();
    let ctx = egui::Context::default();
    let mut services = MarginServices::new(
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        MarginFiles::new(ctx),
        Box::new(board.clone()),
    );
    board.write_image(&tiny_picture()).unwrap();
    assert_eq!(
        services.clipboard_get_image(),
        Some((2, 2, tiny_picture().rgba))
    );
    board.put_files(vec!["/a/b.PNG".into()], Some("b.PNG"));
    assert_eq!(
        services.clipboard_image_file(),
        Some(std::path::PathBuf::from("/a/b.PNG"))
    );
    assert_eq!(services.clipboard_get_text().as_deref(), Some("b.PNG"));
    board.put_files(vec!["/a/b.pdf".into()], None);
    assert_eq!(services.clipboard_image_file(), None);
    board.put_files(vec!["/a/b.png".into(), "/a/c.png".into()], None);
    assert_eq!(services.clipboard_image_file(), None);
    board.put_html("<b>x</b>");
    assert_eq!(services.clipboard_get_html().as_deref(), Some("<b>x</b>"));
    board.set_fail_writes(true);
    services.clipboard_set_text("no");
    assert!(services.clipboard_write_failed().is_some());
    assert!(services.clipboard_write_failed().is_none(), "taken once");
}
