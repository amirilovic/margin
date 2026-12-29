//! The editor against real PhotoCraft documents: saving a layered PSD, a cropped and adjusted PNG
//! and JPEG, the flat-format rule, the MCP route and its undo, the refusals of embedded mode, the
//! command registry, `tools.json` against the refusal list and the selection chip.

use super::*;

/// A PNG of `w` by `h` pixels with a horizontal ramp.
pub(super) fn png_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |x, _| {
        let v = (x * 255 / w.max(1)) as u8;
        image::Rgba([v, 100, 255 - v, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A JPEG of `w` by `h` pixels with a horizontal ramp.
pub(super) fn jpeg_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, _| {
        let v = (x * 255 / w.max(1)) as u8;
        image::Rgb([v, 100, 255 - v])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// A PSD with a background, a pixel layer, a text layer and an adjustment layer.
pub(super) fn layered_psd() -> Vec<u8> {
    let mut session = Session::new();
    session
        .execute("file.new", json!({"width": 480, "height": 320}))
        .unwrap();
    session
        .execute("layer.new.layer", json!({"name": "Ink"}))
        .unwrap();
    session
        .execute(
            "type.create",
            json!({"x": 40, "y": 200, "text": "Hi", "size": 120}),
        )
        .unwrap();
    session
        .execute("layer.newAdjustmentLayer.invert", json!({}))
        .unwrap();
    let doc = session.active().unwrap().doc.clone();
    photocraft_io::export(&doc, "layers.psd", &ExportOptions::default())
        .unwrap()
        .bytes
}

pub(super) fn editor(name: &str, bytes: &[u8]) -> PhotocraftEditor {
    let ctx = egui::Context::default();
    let mut editor = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: name.into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes.to_vec()).unwrap();
    editor
}

pub(super) fn run(editor: &PhotocraftEditor, id: &str, params: Value) -> Result<Value, String> {
    editor.app.borrow_mut().run(id, params)
}

fn layer_count(editor: &PhotocraftEditor) -> usize {
    editor
        .app
        .borrow()
        .session
        .active()
        .unwrap()
        .doc
        .layers
        .len()
}

#[test]
fn a_layered_psd_keeps_its_layers_and_a_hidden_one_after_a_save() {
    let psd = layered_psd();
    let mut editor = editor("layers.psd", &psd);
    let layers = layer_count(&editor);
    assert!(layers >= 4, "{layers} layers");
    assert!(!editor.is_dirty());
    // Hide the pixel layer, then save.
    let ink = editor
        .app
        .borrow()
        .session
        .active()
        .unwrap()
        .doc
        .layers
        .iter()
        .find(|l| l.name == "Ink")
        .map(|l| l.id.0)
        .unwrap();
    run(&editor, "layer.hideLayers", json!({"layer": ink})).unwrap();
    assert!(editor.is_dirty());
    let saved = editor.save().unwrap();
    editor.save_answered(true);
    assert!(!editor.is_dirty());
    assert!(photocraft_io::is_psd(&saved));
    let back = photocraft_io::import("layers.psd", &saved)
        .unwrap()
        .document;
    assert_eq!(back.layers.len(), layers);
    let ink = back.layers.iter().find(|l| l.name == "Ink").unwrap();
    assert!(!ink.visible, "the hidden layer stays hidden");
}

#[test]
fn an_image_opened_and_saved_without_an_edit_is_the_same_bytes() {
    for (name, bytes) in [
        ("a.png", png_bytes(40, 30)),
        ("a.jpg", jpeg_bytes(40, 30)),
        ("a.psd", layered_psd()),
    ] {
        let mut editor = editor(name, &bytes);
        assert!(!editor.is_dirty(), "{name}");
        assert_eq!(editor.encode().unwrap(), bytes, "{name} encode");
        assert_eq!(editor.save().unwrap(), bytes, "{name} save");
        editor.save_answered(true);
        assert!(!editor.is_dirty(), "{name}");
        // A selection is no edit.
        run(
            &editor,
            "select.rect",
            json!({"x": 2, "y": 2, "width": 10, "height": 10}),
        )
        .unwrap();
        assert!(!editor.is_dirty(), "{name} after a selection");
        assert_eq!(editor.save().unwrap(), bytes, "{name} after a selection");
    }
}

pub(super) fn decode(bytes: &[u8]) -> image::RgbaImage {
    image::load_from_memory(bytes).unwrap().to_rgba8()
}

#[test]
fn a_cropped_and_adjusted_png_and_jpeg_save_in_their_own_format() {
    for (name, bytes, format) in [
        ("a.png", png_bytes(80, 60), image::ImageFormat::Png),
        ("a.jpg", jpeg_bytes(80, 60), image::ImageFormat::Jpeg),
    ] {
        let before = decode(&bytes);
        let mut editor = editor(name, &bytes);
        run(
            &editor,
            "image.crop",
            json!({"x": 10, "y": 5, "width": 50, "height": 40}),
        )
        .unwrap();
        run(
            &editor,
            "image.adjustments.brightnessContrast",
            json!({"brightness": 60}),
        )
        .unwrap();
        assert!(editor.is_dirty(), "{name}");
        let saved = editor.save().unwrap();
        assert_eq!(image::guess_format(&saved).unwrap(), format, "{name}");
        let after = decode(&saved);
        assert_eq!(after.dimensions(), (50, 40), "{name}");
        let source = before.get_pixel(10 + 25, 5 + 20);
        let changed = after.get_pixel(25, 20);
        assert_ne!(source, changed, "{name}: the adjustment changed pixels");
    }
}

#[test]
fn a_flat_file_with_added_layers_is_refused_until_it_is_flattened() {
    for (name, bytes) in [("a.png", png_bytes(40, 30)), ("a.jpg", jpeg_bytes(40, 30))] {
        let mut editor = editor(name, &bytes);
        run(&editor, "layer.new.layer", json!({"name": "Extra"})).unwrap();
        let error = editor.save().unwrap_err();
        assert!(error.contains("2 layers"), "{error}");
        assert!(error.contains("Flatten and save"), "{error}");
        assert!(error.contains(".psd"), "{error}");
        assert!(editor.sent.is_empty(), "nothing was handed to Margin");
        assert!(
            editor.app.borrow().framework_dialog_open(),
            "the tab shows PhotoCraft's alert"
        );
        // Flatten and Save: one undo step, then a save request.
        run(&editor, "layer.flattenImage", json!({})).unwrap();
        assert_eq!(layer_count(&editor), 1);
        let saved = editor.save().unwrap();
        assert_eq!(decode(&saved).dimensions(), (40, 30));
        run(&editor, "edit.undo", json!({})).unwrap();
        assert_eq!(layer_count(&editor), 2, "flatten is one undo step");
    }
}

fn call(editor: &mut PhotocraftEditor, name: &str, args: Value) -> Value {
    editor
        .mcp(json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": name, "arguments": args}}))
        .unwrap()
}

fn is_error(reply: &Value) -> bool {
    reply.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
        || reply.get("error").is_some()
}

#[test]
fn a_tool_call_changes_the_session_and_one_undo_step_reverts_it() {
    let bytes = png_bytes(40, 30);
    let mut editor = editor("a.png", &bytes);
    let reply = call(&mut editor, "doc_inspect", json!({"doc": "d1"}));
    assert!(!is_error(&reply), "{reply}");
    let reply = call(
        &mut editor,
        "command_run",
        json!({"id": "image.adjustments.brightnessContrast", "params": {"brightness": 60}}),
    );
    assert!(!is_error(&reply), "{reply}");
    assert!(editor.is_dirty(), "the change is in the tab's own session");
    let inspected = call(&mut editor, "doc_inspect", json!({}));
    assert!(
        inspected.to_string().to_lowercase().contains("brightness"),
        "the history names the change: {inspected}"
    );
    assert_ne!(editor.encode().unwrap(), bytes);
    let reply = call(&mut editor, "command_run", json!({"id": "edit.undo"}));
    assert!(!is_error(&reply), "{reply}");
    assert!(!editor.is_dirty(), "one undo step reverts the call");
    assert_eq!(editor.encode().unwrap(), bytes);
}

/// Every command the app must refuse, by id.
const REFUSED: &[&str] = &[
    "file.new",
    "file.open",
    "file.save",
    "file.saveAs",
    "file.saveACopy",
    "file.close",
    "file.closeAll",
    "file.print",
    "window.nextDocument",
    "window.previousDocument",
    "window.arrange.tile",
    "app.home",
];

#[test]
fn commands_that_open_create_close_save_or_switch_documents_are_refused_by_every_route() {
    let bytes = png_bytes(40, 30);
    let mut editor = editor("a.png", &bytes);
    for id in REFUSED {
        assert!(run(&editor, id, json!({})).is_err(), "{id} through the app");
        let reply = call(&mut editor, "command_run", json!({"id": id}));
        assert!(is_error(&reply), "{id} through command_run: {reply}");
        let reply = call(
            &mut editor,
            "command_batch",
            json!({"steps": [{"id": id, "params": {}}]}),
        );
        assert!(
            is_error(&reply)
                || reply.to_string().contains("not available")
                || reply
                    .to_string()
                    .contains(&margin_editor::commands::export_refusal()),
            "{id} through command_batch: {reply}"
        );
    }
    assert_eq!(editor.app.borrow().session.documents().len(), 1);
    for tool in crate::mcp::NOT_FOR_AGENTS {
        assert!(
            is_error(&call(&mut editor, tool, json!({"path": "/tmp/x"}))),
            "{tool}"
        );
    }
    // A call that names a file is refused under any command.
    let reply = call(
        &mut editor,
        "command_run",
        json!({"id": "file.placeEmbedded", "params": {"path": "/etc/hosts"}}),
    );
    assert!(is_error(&reply), "{reply}");
    // So is a batch of messages.
    let batch = editor
        .mcp(json!([{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}]))
        .unwrap();
    assert!(batch.get("error").is_some());
}

#[test]
fn a_shortcut_or_the_palette_cannot_reach_a_blocked_command() {
    // Menus, shortcuts and the command palette fire a command by id through the app's own entry.
    let bytes = png_bytes(40, 30);
    let editor = editor("a.png", &bytes);
    for id in REFUSED {
        let result = editor
            .app
            .borrow_mut()
            .run_command_by_id_for_tests(id, json!({}));
        assert!(result.is_err(), "{id}");
    }
    assert_eq!(editor.app.borrow().session.documents().len(), 1);
}

#[derive(Debug)]
struct Dropped(std::path::PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn dropped_files_never_reach_photocraft() {
    let bytes = png_bytes(40, 30);
    let mut editor = editor("a.png", &bytes);
    let ctx = editor.ctx.clone();
    let mut raw = egui::RawInput::default();
    raw.dropped_files
        .push(std::sync::Arc::new(Dropped("/tmp/x.png".into())));
    raw.hovered_files.push(egui::HoveredFile {
        path: Some("/tmp/x.png".into()),
        mime: String::new(),
    });
    editor.before_input(&ctx, &mut raw);
    assert!(raw.dropped_files.is_empty());
    assert!(raw.hovered_files.is_empty());
}

#[test]
fn every_file_window_and_app_command_of_the_registry_is_classified() {
    // A command PhotoCraft adds in a later release that opens, makes or saves documents must be
    // looked at: this lists what the embedded switch lets through under these prefixes.
    let bytes = png_bytes(40, 30);
    let editor = editor("a.png", &bytes);
    let rows = run(&editor, "command.list", json!({})).unwrap();
    let rows = rows
        .as_array()
        .cloned()
        .or_else(|| rows["commands"].as_array().cloned())
        .unwrap();
    assert!(rows.len() > 500, "{} commands", rows.len());
    let mut allowed: Vec<String> = rows
        .iter()
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .filter(|id| {
            [
                "file.",
                "window.",
                "app.",
                "workspace.",
                "plugin.",
                "script.",
                "recovery.",
                "help.",
                "prefs.",
                "actions.",
            ]
            .iter()
            .any(|p| id.starts_with(p))
        })
        .filter(|id| !photocraft_ui_egui::embedded::blocked(id))
        .collect();
    allowed.sort();
    eprintln!("allowed: {allowed:?}");
    // What stays allowed on purpose: panels and toggles of this window, the document's own info,
    // Place through Margin's panels, scripts and automations that edit this document, and the
    // actions palette (its file picks are refused by purpose).
    const ON_PURPOSE: &[&str] = &[
        "file.fileInfo",
        "file.placeEmbedded",
        "file.automate.",
        "file.scripts.",
        "window.panel.",
        "window.toggle.",
        "window.togglePanels",
        "prefs.get",
        "prefs.set",
        "prefs.reset",
        "prefs.resetWarningDialogs",
        "actions.",
        "help.about",
    ];
    let unclassified: Vec<&String> = allowed
        .iter()
        .filter(|id| !ON_PURPOSE.iter().any(|ok| id.starts_with(ok)))
        .collect();
    assert!(
        unclassified.is_empty(),
        "allowed in embedded mode but not on the list of commands kept on purpose: {unclassified:?}"
    );
}

#[test]
fn tools_json_marks_every_tool_that_reaches_a_file_as_not_for_agents() {
    let list: Value = serde_json::from_str(include_str!("../../tools.json")).unwrap();
    let tools = list["tools"].as_array().unwrap();
    assert!(
        !tools.is_empty(),
        "tools.json is empty: run the tools-json bin"
    );
    for name in crate::mcp::NOT_FOR_AGENTS {
        let tool = tools.iter().find(|t| t["name"] == *name);
        assert_eq!(tool.map(|t| &t["agent"]), Some(&json!(false)), "{name}");
    }
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        if tool["agent"] == json!(false) {
            assert!(crate::mcp::NOT_FOR_AGENTS.contains(&name), "{name}");
        } else {
            let props = tool
                .pointer("/inputSchema/properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for key in ["path", "paths", "folder", "directory", "file", "files"] {
                assert!(!props.contains_key(key), "{name} takes `{key}`");
            }
        }
    }
    assert_eq!(tools.len(), crate::mcp::tools().len());
}

#[test]
fn the_chip_reads_selection_or_canvas_with_an_address_that_restores_it() {
    let bytes = png_bytes(80, 60);
    let mut editor = editor("a.png", &bytes);
    let ctx = egui::Context::default();
    let chip = editor.selection(&ctx).unwrap();
    assert_eq!(chip.label, "Canvas 80 × 60");
    assert_eq!(chip.kind, "canvas");
    run(
        &editor,
        "select.rect",
        json!({"x": 10, "y": 8, "width": 30, "height": 20}),
    )
    .unwrap();
    let chip = editor.selection(&ctx).unwrap();
    assert_eq!(chip.label, "Selection 30 × 20");
    assert_eq!(
        serde_json::from_str::<Value>(&chip.address).unwrap(),
        json!({"x": 10, "y": 8, "width": 30, "height": 20})
    );
    let rect = chip.rect.unwrap();
    assert_eq!((rect.x, rect.width), (10.0, 30.0));
    // The address restores the selection.
    run(&editor, "select.deselect", json!({})).unwrap();
    assert_eq!(editor.selection(&ctx).unwrap().label, "Canvas 80 × 60");
    let address: Value = serde_json::from_str(&chip.address).unwrap();
    run(&editor, "select.rect", address).unwrap();
    assert_eq!(editor.selection(&ctx).unwrap().label, "Selection 30 × 20");
}

#[test]
fn a_file_that_does_not_open_is_never_saved() {
    let ctx = egui::Context::default();
    let mut editor = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "bad.png".into(),
        ..FileInfo::default()
    };
    assert!(editor.open(&file, b"not a picture".to_vec()).is_err());
    assert!(editor.save().is_err());
    assert!(editor.encode().is_err());
}

#[test]
fn the_theme_margin_gave_before_the_file_opened_is_the_pictures_theme() {
    let ctx = egui::Context::default();
    let mut editor = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    editor.set_theme(ThemeMode::Dark);
    let file = FileInfo {
        name: "a.png".into(),
        ..FileInfo::default()
    };
    editor.open(&file, png_bytes(8, 8)).unwrap();
    let mode = |editor: &PhotocraftEditor| {
        editor
            .app
            .borrow()
            .session
            .prefs()
            .interface
            .appearance_mode
    };
    assert_eq!(mode(&editor), AppearanceMode::Dark);
    editor.set_theme(ThemeMode::Light);
    assert_eq!(mode(&editor), AppearanceMode::Light);
    editor.reload(png_bytes(8, 8));
    assert_eq!(mode(&editor), AppearanceMode::Light);
}

/// Writes `layered.psd` to the folder named by `MARGIN_WRITE_FIXTURES`: the layered fixture of
/// `fixtures/make_fixtures.py`. Run by hand.
#[test]
#[ignore = "writes a fixture file"]
fn write_fixtures() {
    let Some(dir) = std::env::var_os("MARGIN_WRITE_FIXTURES") else {
        return;
    };
    std::fs::write(
        std::path::Path::new(&dir).join("layered.psd"),
        layered_psd(),
    )
    .unwrap();
}

/// The blank image Margin's New file menu creates: 1920 by 1080, one white layer "Background".
fn new_image_psd() -> Vec<u8> {
    let mut session = Session::new();
    session
        .execute(
            "file.new",
            json!({"width": 1920, "height": 1080, "background": "white", "name": "Untitled"}),
        )
        .unwrap();
    let doc = session.active().unwrap().doc.clone();
    photocraft_io::export(&doc, "Untitled.psd", &ExportOptions::default())
        .unwrap()
        .bytes
}

/// Writes `templates/image.psd` to the folder named by `MARGIN_WRITE_FIXTURES`. Run by hand.
#[test]
#[ignore = "writes the New file template"]
fn write_new_image_template() {
    let Some(dir) = std::env::var_os("MARGIN_WRITE_FIXTURES") else {
        return;
    };
    std::fs::write(
        std::path::Path::new(&dir).join("image.psd"),
        new_image_psd(),
    )
    .unwrap();
}

#[test]
fn the_new_file_template_opens_as_a_blank_white_canvas() {
    let template = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../templates/image.psd"
    ))
    .unwrap();
    let mut editor = editor("Untitled.psd", &template);
    assert!(!editor.is_dirty());
    assert_eq!(layer_count(&editor), 1);
    {
        let app = editor.app.borrow();
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(doc.layers[0].name, "Background");
        assert_eq!((doc.size.width, doc.size.height), (1920, 1080));
    }
    let png = photocraft_io::export(
        &editor.app.borrow().session.active().unwrap().doc.clone(),
        "Untitled.png",
        &ExportOptions::default(),
    )
    .unwrap()
    .bytes;
    let img = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (1920, 1080));
    assert!(img.pixels().all(|p| p.0 == [255, 255, 255, 255]));
    assert_eq!(editor.save().unwrap(), template);
}

/// Times opening the file named by `MARGIN_MEASURE_FILE` and drawing its first two frames, five
/// times in this process (the first is cold, the rest warm). Run by hand with `--release`.
#[test]
#[ignore = "a measurement"]
fn measure_open() {
    let Some(path) = std::env::var_os("MARGIN_MEASURE_FILE") else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let bytes = std::fs::read(&path).unwrap();
    let name = path.file_name().unwrap().to_string_lossy().to_string();
    for run in 0..5 {
        let start = std::time::Instant::now();
        let ctx = egui::Context::default();
        let mut editor = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
        let file = FileInfo {
            name: name.clone(),
            ..FileInfo::default()
        };
        editor.open(&file, bytes.clone()).unwrap();
        let opened = start.elapsed();
        for _ in 0..2 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200.0, 800.0),
                )),
                ..egui::RawInput::default()
            };
            editor.before_input(&ctx, &mut raw);
            let _ = ctx.run_ui(raw, |ui| editor.ui(ui));
        }
        eprintln!(
            "MEASURE {name} run {run}: open {:.0} ms, first frames done {:.0} ms",
            opened.as_secs_f64() * 1e3,
            start.elapsed().as_secs_f64() * 1e3
        );
    }
}

pub(super) fn export_of(editor: &mut PhotocraftEditor, format: &str) -> Result<Exported, String> {
    editor.export_job(format).expect("an export job")?()
}

pub(super) fn active_doc(editor: &PhotocraftEditor) -> Arc<Document> {
    editor.app.borrow().session.active().unwrap().doc.clone()
}

/// A document with a transparent canvas and an opaque red square in the corner, as PSD bytes.
fn transparent_psd(depth: u32) -> Vec<u8> {
    let mut session = Session::new();
    session
        .execute(
            "file.new",
            json!({"width": 40, "height": 30, "background": "transparent", "depth": depth}),
        )
        .unwrap();
    session
        .execute(
            "select.rect",
            json!({"x": 0, "y": 0, "width": 10, "height": 10}),
        )
        .unwrap();
    session
        .execute(
            "edit.fill",
            json!({"contents": "color", "color": "#ff0000"}),
        )
        .unwrap();
    let doc = session.active().unwrap().doc.clone();
    photocraft_io::export(&doc, "t.psd", &ExportOptions::default())
        .unwrap()
        .bytes
}

#[test]
fn a_layered_psd_exports_as_a_png_of_its_flattened_visible_layers() {
    let psd = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/layered.psd"
    ))
    .unwrap();
    let mut editor = editor("layered.psd", &psd);
    assert!(layer_count(&editor) > 1);
    let doc = active_doc(&editor);
    let exported = export_of(&mut editor, "png").unwrap();
    let want = photocraft_io::export(&doc, "x.png", &ExportOptions::default()).unwrap();
    let got = decode(&exported.bytes);
    assert_eq!(
        (got.width(), got.height()),
        (doc.size.width, doc.size.height)
    );
    assert_eq!(got, decode(&want.bytes));
    assert!(exported.bytes.starts_with(b"\x89PNG"));
    assert!(exported.script_hashes.is_empty());
}

#[test]
fn an_export_shows_unsaved_edits_and_changes_nothing_in_the_editor() {
    let psd = layered_psd();
    let mut editor = editor("layers.psd", &psd);
    let before = export_of(&mut editor, "png").unwrap();
    run(&editor, "layer.new.layer", json!({"name": "Fill"})).unwrap();
    run(
        &editor,
        "edit.fill",
        json!({"contents": "color", "color": "#00ff00"}),
    )
    .unwrap();
    assert!(editor.is_dirty());
    let revision = editor.app.borrow().session.active().unwrap().revision;
    let doc_before = active_doc(&editor);
    let saved_before = editor.save().unwrap();
    editor.sent.clear();
    let after = export_of(&mut editor, "png").unwrap();
    assert_ne!(
        decode(&before.bytes),
        decode(&after.bytes),
        "the edit shows"
    );
    assert!(editor.is_dirty());
    assert_eq!(
        editor.app.borrow().session.active().unwrap().revision,
        revision
    );
    assert!(Arc::ptr_eq(&doc_before, &active_doc(&editor)));
    assert!(editor.sent.is_empty());
    assert_eq!(editor.save().unwrap(), saved_before);
    // One undo step takes back the fill alone, so the history is as it was.
    run(&editor, "edit.undo", json!({})).unwrap();
    run(&editor, "edit.undo", json!({})).unwrap();
    assert!(!editor.is_dirty());
}

#[test]
fn a_png_with_layers_exports_as_a_psd_with_the_same_layers() {
    let mut editor = editor("a.png", &png_bytes(40, 30));
    run(&editor, "layer.new.layer", json!({"name": "Ink"})).unwrap();
    run(&editor, "layer.new.layer", json!({"name": "Hidden"})).unwrap();
    let hidden = active_doc(&editor)
        .layers
        .iter()
        .find(|l| l.name == "Hidden")
        .map(|l| l.id.0)
        .unwrap();
    run(&editor, "layer.hideLayers", json!({"layer": hidden})).unwrap();
    let doc = active_doc(&editor);
    let exported = export_of(&mut editor, "psd").unwrap();
    assert!(photocraft_io::is_psd(&exported.bytes));
    let back = photocraft_io::import("x.psd", &exported.bytes)
        .unwrap()
        .document;
    let shape = |d: &Document| -> Vec<(String, bool)> {
        d.layers
            .iter()
            .map(|l| (l.name.clone(), l.visible))
            .collect()
    };
    assert_eq!(back.layers.len(), doc.layers.len());
    assert_eq!(shape(&back), shape(&doc));
}

#[test]
fn transparent_pixels_stay_in_a_png_and_go_white_in_a_jpeg_with_one_warning() {
    let mut editor = editor("t.psd", &transparent_psd(8));
    let png = export_of(&mut editor, "png").unwrap();
    let png_img = decode(&png.bytes);
    assert_eq!(
        png_img.get_pixel(30, 20)[3],
        0,
        "transparent stays transparent"
    );
    assert_eq!(png_img.get_pixel(2, 2)[3], 255);
    assert!(png.warnings.is_empty(), "{:?}", png.warnings);
    let jpeg = export_of(&mut editor, "jpeg").unwrap();
    let jpeg_img = decode(&jpeg.bytes);
    let p = jpeg_img.get_pixel(30, 20);
    assert!(p[0] > 250 && p[1] > 250 && p[2] > 250, "white, got {p:?}");
    let about_it: Vec<&String> = jpeg
        .warnings
        .iter()
        .filter(|w| w.to_lowercase().contains("transparen"))
        .collect();
    assert_eq!(about_it.len(), 1, "{:?}", jpeg.warnings);
}

#[test]
fn what_the_format_cannot_hold_comes_through_as_photocrafts_own_warning() {
    let mut editor = editor("deep.psd", &transparent_psd(16));
    let doc = active_doc(&editor);
    let want = photocraft_io::export(&doc, "x.jpg", &ExportOptions::default()).unwrap();
    assert!(!want.warnings.is_empty(), "the 16-bit JPEG case warns");
    let got = export_of(&mut editor, "jpeg").unwrap();
    assert_eq!(got.warnings, want.warnings);
}

#[test]
fn a_failing_export_is_an_error_sentence_and_no_bytes() {
    let mut editor = editor("a.png", &png_bytes(40, 30));
    for format in ["webp", "pdf", ""] {
        let error = export_of(&mut editor, format).unwrap_err();
        assert!(error.contains("cannot export"), "{error}");
        assert!(editor.export(format).is_err());
    }
    let ctx = egui::Context::default();
    let mut broken = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "bad.png".into(),
        ..FileInfo::default()
    };
    assert!(broken.open(&file, b"not a picture".to_vec()).is_err());
    let error = broken.export("png").unwrap_err();
    assert!(error.contains("nothing to export"), "{error}");
    assert!(editor.export("png").is_ok());
}

#[test]
fn the_agents_command_list_marks_every_command_that_writes_a_file_as_blocked() {
    let mut editor = editor("a.png", &png_bytes(40, 30));
    // The engine's full list holds the export commands, and so does the agent's, marked.
    let all = run(&editor, "command.list", json!({})).unwrap();
    let all = all
        .as_array()
        .cloned()
        .or_else(|| all["commands"].as_array().cloned())
        .unwrap();
    let all_ids: Vec<&str> = all.iter().filter_map(|r| r["id"].as_str()).collect();
    // Export As itself is a menu command the engine does not list; the layer exports are.
    for id in ["layer.exportAs", "layer.quickExportAsPng"] {
        assert!(all_ids.contains(&id), "{id} is in the engine's list");
    }
    let reply = call(&mut editor, "command_list", json!({"compact": true}));
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let listed: Vec<Value> = serde_json::from_str(text).unwrap();
    assert!(listed.len() > 400, "{} commands", listed.len());
    for id in ["layer.exportAs", "layer.quickExportAsPng"] {
        let row = listed
            .iter()
            .find(|r| r["id"] == id)
            .expect("the command is listed");
        assert_eq!(row["enabled"], false, "{id}");
        assert_eq!(row["blockedBy"], "margin", "{id}");
        assert_eq!(row["instead"], "export_document", "{id}");
        assert_eq!(
            row["reason"],
            margin_editor::commands::export_refusal(),
            "{id}"
        );
    }
    let other = listed
        .iter()
        .find(|r| r["blockedBy"] == "margin" && r.get("instead").is_none())
        .expect("a blocked command that is not an export");
    assert_eq!(other["enabled"], false);
    assert!(
        other["reason"]
            .as_str()
            .is_some_and(|r| r.contains("Margin blocks"))
    );
    let undo = listed.iter().find(|r| r["id"] == "edit.undo").unwrap();
    assert!(undo.get("blockedBy").is_none());
    // With enabledOnly the blocked rows are gone.
    let reply = call(
        &mut editor,
        "command_list",
        json!({"compact": true, "enabled_only": true}),
    );
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    let enabled: Vec<Value> = serde_json::from_str(text).unwrap();
    assert!(
        enabled
            .iter()
            .all(|r| r.get("blockedBy").is_none() && r["enabled"] != false)
    );
    assert!(!enabled.iter().any(|r| r["id"] == "layer.exportAs"));
    assert!(!enabled.is_empty());
}

#[test]
fn an_export_command_from_the_agent_is_refused_without_a_dialog() {
    let mut editor = editor("a.png", &png_bytes(40, 30));
    for id in [
        "file.export.exportAs",
        "file.saveAs",
        "layer.exportAs",
        "layer.quickExportAsPng",
    ] {
        let reply = call(&mut editor, "command_run", json!({"id": id}));
        assert!(is_error(&reply), "{id}: {reply}");
        let text = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, margin_editor::commands::export_refusal(), "{id}");
        assert!(!editor.app.borrow().framework_dialog_open(), "{id}");
    }
    assert!(!editor.is_dirty());
}
