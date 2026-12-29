//! File > Export on an image: PhotoCraft's own Export As screen opens in the tab, asks Margin's
//! Save panel for the file, and writes through Margin's file service. The screen is driven
//! through the control requests PhotoCraft's own dialog tests use, with a file service that
//! records each pick and answers when the test says so.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use craft::host::{
    FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, WriteIntent,
};
use photocraft_ui_egui::control::{self, ControlRequest, Reply};

use super::*;

/// Margin's file service, scripted: it records each pick, answers it when told, and writes real
/// files.
#[derive(Default)]
struct Scripted {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    picks: Vec<PickRequest>,
    waiting: Vec<(u64, PickRequest)>,
    answers: HashMap<u64, Picked>,
    written: Vec<PathBuf>,
}

impl Scripted {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Answers the oldest pick that waits.
    fn answer(&self, picked: Picked) {
        let mut state = self.state();
        let (id, _) = state.waiting.remove(0);
        state.answers.insert(id, picked);
    }

    fn picks(&self) -> Vec<PickRequest> {
        self.state().picks.clone()
    }

    fn written(&self) -> Vec<PathBuf> {
        self.state().written.clone()
    }
}

impl Files for Scripted {
    fn pick(&self, request: PickRequest) -> PickId {
        let mut state = self.state();
        state.next += 1;
        let id = state.next;
        state.picks.push(request.clone());
        state.waiting.push((id, request));
        PickId(id)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        self.state().answers.remove(&id.0)
    }

    fn forget(&self, id: PickId) {
        self.state().waiting.retain(|(waiting, _)| *waiting != id.0);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        let state = self.state();
        let (_, request) = state.waiting.first()?;
        Some(PendingPick {
            request: request.clone(),
            sheet: true,
        })
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        std::fs::read(path).map_err(|e| FileError::Other(e.to_string()))
    }

    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        std::fs::write(path, bytes).map_err(|e| FileError::Other(e.to_string()))?;
        self.state().written.push(path.to_path_buf());
        Ok(false)
    }

    fn last_folder(&self, _purpose: &str) -> Option<PathBuf> {
        None
    }

    fn save(&self, request: PickRequest, _bytes: Vec<u8>) -> PickId {
        self.pick(request)
    }

    fn can_pick(&self) -> bool {
        true
    }

    fn browser_saves(&self) -> bool {
        false
    }
}

/// A folder of its own for one test, removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("photocraft-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An editor over `bytes` as file `path`, with the scripted service.
fn open(path: &Path, bytes: &[u8]) -> (PhotocraftEditor, Arc<Scripted>) {
    let ctx = egui::Context::default();
    let files = Arc::new(Scripted::default());
    let mut editor = PhotocraftEditor::with_files(&ctx, files.clone());
    let file = FileInfo {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        path: Some(path.to_string_lossy().into_owned()),
        ..FileInfo::default()
    };
    editor.open(&file, bytes.to_vec()).unwrap();
    (editor, files)
}

fn png_bytes() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(40, 30, |x, _| image::Rgba([(x * 6) as u8, 100, 200, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// One control request to the open app, which must answer at once.
fn control_call(editor: &PhotocraftEditor, method: &str, params: Value) -> Value {
    let (request, _reply) = ControlRequest::new(method, params);
    let mut app = editor.app.borrow_mut();
    let Reply::Done(reply) = control::handle(&mut app, &editor.ctx, &request) else {
        unreachable!("{method} answers at once")
    };
    reply
}

/// The open dialog, by the name the control requests give the topmost one.
fn dialog_id() -> Value {
    json!("top")
}

fn status(editor: &PhotocraftEditor) -> (String, bool) {
    let app = editor.app.borrow();
    (app.ui.status.clone(), app.ui.status_error)
}

fn history_len(editor: &PhotocraftEditor) -> usize {
    let app = editor.app.borrow();
    app.session.active().unwrap().history.entries().len()
}

fn brighten(editor: &PhotocraftEditor) {
    editor
        .app
        .borrow_mut()
        .run(
            "image.adjustments.brightnessContrast",
            json!({"brightness": 80}),
        )
        .unwrap();
}

/// Presses Export in the open screen and answers the Save panel with `picked`, then lets the
/// screen take the answer.
fn export_through_screen(editor: &mut PhotocraftEditor, files: &Scripted, picked: Picked) {
    let id = dialog_id();
    control_call(editor, "ui.dialog.confirm", json!({"dialog": id}));
    files.answer(picked);
    // Each frame continues the action that asked, once the file service has the answer.
    editor.app.borrow_mut().poll_file_dialog();
    if editor.app.borrow().framework_dialog_open() {
        control_call(editor, "ui.dialog.confirm", json!({"dialog": id}));
    }
}

#[test]
fn file_export_opens_export_as_and_writes_nothing() {
    let dir = Folder::new("opens");
    let own = dir.file("a.png");
    std::fs::write(&own, png_bytes()).unwrap();
    let (mut editor, files) = open(&own, &png_bytes());
    assert!(!editor.app.borrow().framework_dialog_open());
    editor.show_export();
    assert!(
        editor.app.borrow().framework_dialog_open(),
        "Export As is up"
    );
    assert!(
        files.picks().is_empty(),
        "the screen asks nothing until Export is pressed"
    );
    assert!(files.written().is_empty());
    assert!(!editor.is_dirty());
    assert_eq!(std::fs::read(&own).unwrap(), png_bytes());
}

#[test]
fn cancelling_the_save_panel_writes_nothing() {
    let dir = Folder::new("cancel");
    let own = dir.file("a.png");
    std::fs::write(&own, png_bytes()).unwrap();
    let (mut editor, files) = open(&own, &png_bytes());
    editor.show_export();
    export_through_screen(&mut editor, &files, Picked::Cancelled);
    assert!(files.written().is_empty());
    let names: Vec<_> = std::fs::read_dir(&dir.0).unwrap().collect();
    assert_eq!(names.len(), 1, "only the open file is there");
    assert_eq!(std::fs::read(&own).unwrap(), png_bytes());
}

#[test]
fn export_asks_margins_save_panel_and_writes_the_edits_without_changing_the_document() {
    let dir = Folder::new("edits");
    let own = dir.file("sky.png");
    std::fs::write(&own, png_bytes()).unwrap();
    let (mut editor, files) = open(&own, &png_bytes());
    brighten(&editor);
    assert!(editor.is_dirty());
    let steps = history_len(&editor);
    editor.show_export();
    let target = dir.file("out.png");
    export_through_screen(
        &mut editor,
        &files,
        Picked::Saved {
            path: target.clone(),
            file_type: None,
        },
    );
    let picks = files.picks();
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].kind, PickKind::Save);
    assert_eq!(picks[0].purpose, "export");
    let suggested = picks[0].file_name.clone().unwrap_or_default();
    assert!(
        suggested.starts_with("sky") && suggested.to_lowercase().ends_with(".png"),
        "{suggested}"
    );
    assert_eq!(files.written(), vec![target.clone()]);
    let written = image::load_from_memory(&std::fs::read(&target).unwrap())
        .unwrap()
        .to_rgba8();
    let original = image::load_from_memory(&png_bytes()).unwrap().to_rgba8();
    assert_eq!(written.dimensions(), original.dimensions());
    assert_ne!(
        written.get_pixel(5, 5),
        original.get_pixel(5, 5),
        "the edit is in the file"
    );
    assert!(editor.is_dirty(), "the document stays dirty");
    assert_eq!(history_len(&editor), steps, "and has the same undo steps");
    assert_eq!(
        std::fs::read(&own).unwrap(),
        png_bytes(),
        "the open file is untouched"
    );
}

#[test]
fn the_open_files_own_path_is_never_written() {
    let dir = Folder::new("own");
    let own = dir.file("a.png");
    std::fs::write(&own, png_bytes()).unwrap();
    let (mut editor, files) = open(&own, &png_bytes());
    brighten(&editor);
    editor.show_export();
    export_through_screen(
        &mut editor,
        &files,
        Picked::Saved {
            path: own.clone(),
            file_type: None,
        },
    );
    assert!(files.written().is_empty());
    assert_eq!(std::fs::read(&own).unwrap(), png_bytes());
    let (text, error) = status(&editor);
    assert!(error, "{text}");
    assert!(
        text.contains("a.png is the file open in this tab"),
        "{text}"
    );
    assert!(editor.is_dirty());
}

#[test]
fn a_write_to_the_open_file_is_refused_even_without_a_pick() {
    let dir = Folder::new("direct");
    let own = dir.file("a.png");
    std::fs::write(&own, png_bytes()).unwrap();
    let (editor, files) = open(&own, &png_bytes());
    let error = editor
        .files
        .write(&own, b"x", WriteIntent::SaveAs)
        .unwrap_err();
    assert!(
        error.to_string().contains("is the file open in this tab"),
        "{error}"
    );
    assert!(files.written().is_empty());
    editor
        .files
        .write(&dir.file("b.png"), b"x", WriteIntent::SaveAs)
        .unwrap();
    assert_eq!(files.written(), vec![dir.file("b.png")]);
}

#[test]
fn export_as_opens_from_the_command_palette_and_from_layer_export_as() {
    let dir = Folder::new("palette");
    let own = dir.file("a.png");
    let (editor, _files) = open(&own, &png_bytes());
    for id in ["file.export.exportAs", "layer.exportAs"] {
        {
            let mut app = editor.app.borrow_mut();
            assert!(!app.framework_dialog_open(), "{id} starts closed");
            app.run_command_by_id_for_tests(id, json!({})).unwrap();
            assert!(app.framework_dialog_open(), "{id} opens Export As");
        }
        let id = dialog_id();
        control_call(&editor, "ui.dialog.cancel", json!({"dialog": id}));
        assert!(!editor.app.borrow().framework_dialog_open());
    }
}

#[test]
fn the_agent_cannot_open_export_as_or_play_it() {
    let dir = Folder::new("agent");
    let (mut editor, _files) = open(&dir.file("a.png"), &png_bytes());
    for id in ["file.export.exportAs", "layer.exportAs"] {
        let reply = editor
            .mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "command_run", "arguments": {"id": id}}}))
            .unwrap();
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        assert_eq!(text, margin_editor::commands::export_refusal());
        let reply = editor
            .mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "command_batch", "arguments": {"steps": [{"id": id, "params": {}}]}}}))
            .unwrap();
        assert!(
            reply
                .to_string()
                .contains(&margin_editor::commands::export_refusal()),
            "{reply}"
        );
        assert!(
            authorize_step(id, &json!({})).is_err(),
            "{id} in a played action"
        );
        assert!(!editor.app.borrow().framework_dialog_open(), "{id}");
    }
    assert!(authorize_step("edit.undo", &json!({})).is_ok());
}
