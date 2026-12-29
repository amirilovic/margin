//! File > Export: VectorCraft's own Export As screen, the PNG options, and the marks on the
//! commands Margin blocks for the agent.

use craft::automation::control::{ControlRequest, Reply};
use margin_editor::commands::export_refusal;
use serde_json::{Value, json};

use super::*;

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200" viewBox="0 0 320 200"><rect x="10" y="10" width="80" height="80" fill="#ff0000"/></svg>"##;

fn editor() -> VectorcraftEditor {
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "art.svg".into(),
        ..FileInfo::default()
    };
    editor.open(&file, SVG.as_bytes().to_vec()).unwrap();
    editor
}

/// Draws one frame, as Margin does for the tab.
fn frame(editor: &mut VectorcraftEditor) {
    let ctx = editor.ctx.clone();
    let mut input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 700.0),
        )),
        ..egui::RawInput::default()
    };
    editor.before_input(&ctx, &mut input);
    let mut output = ctx.run_ui(input, |ui| editor.ui(ui));
    output.textures_delta.clear();
}

/// The `key` of every dialog the app has open, the top one last.
fn dialogs(editor: &VectorcraftEditor) -> Vec<String> {
    let mut app = editor.app.borrow_mut();
    let (request, _reply) = ControlRequest::new("ui.inspect", json!({}));
    match vectorcraft_ui_egui::control::handle(&mut app, &editor.ctx, &request) {
        Reply::Done(reply) => reply["result"]["dialogs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|d| d["key"].as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    }
}

fn png_size(bytes: &[u8]) -> (u32, u32, bool) {
    let image = image::load_from_memory(bytes).unwrap().to_rgba8();
    let any_clear = image.pixels().any(|p| p.0[3] < 255);
    (image.width(), image.height(), any_clear)
}

#[test]
fn file_export_opens_the_export_as_screen_and_changes_nothing() {
    let mut editor = editor();
    let before = editor.encode().unwrap();
    frame(&mut editor);
    assert!(dialogs(&editor).is_empty());
    editor.show_export();
    frame(&mut editor);
    assert_eq!(dialogs(&editor), ["exportAs"]);
    assert!(!editor.is_dirty());
    assert_eq!(editor.encode().unwrap(), before);
    let app = editor.app.borrow();
    assert_eq!(app.session.documents().len(), 1);
}

#[test]
fn a_busy_app_shows_no_export_screen() {
    let mut editor = editor();
    let app = editor.app.clone();
    {
        let _held = app.borrow_mut();
        editor.show_export();
    }
    frame(&mut editor);
    assert!(dialogs(&editor).is_empty());
}

#[test]
fn the_manifest_and_main_declare_the_export_screen() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let editor = &manifest["contributes"]["fileEditors"][0];
    assert_eq!(editor["exportScreen"], true);
    assert!(include_str!("main.rs").contains(".with_export_screen()"));
}

#[test]
fn the_manifest_declares_the_png_options_and_no_others() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let exports = manifest["contributes"]["fileEditors"][0]["exports"]
        .as_array()
        .unwrap();
    for export in exports {
        match export["id"].as_str().unwrap() {
            "png" => assert_eq!(
                export["options"],
                json!([
                    {"id": "scale", "label": "Scale", "description": "Pixels per point, from 0.01 to 64.", "type": "number", "default": 1, "min": 0.01, "max": 64},
                    {"id": "background", "label": "Background", "description": "Transparent, or filled with white.", "type": "choice", "choices": ["transparent", "white"], "default": "transparent"}
                ])
            ),
            other => assert!(export.get("options").is_none(), "{other}"),
        }
    }
}

#[test]
fn png_scale_and_background_reach_the_encoder() {
    let mut editor = editor();
    let plain = editor.export("png").unwrap();
    assert_eq!(
        png_size(&plain.bytes),
        (320, 200, true),
        "1x and transparent"
    );
    let options = json!({"scale": 4, "background": "transparent"});
    let scaled = editor.export_with("png", &options).unwrap();
    assert_eq!(png_size(&scaled.bytes), (1280, 800, true));
    let options = json!({"scale": 4, "background": "white"});
    let white = editor.export_with("png", &options).unwrap();
    assert_eq!(png_size(&white.bytes), (1280, 800, false), "no clear pixel");
    let job = editor.export_job_with("png", &options).unwrap().unwrap();
    assert_eq!(png_size(&job().unwrap().bytes), (1280, 800, false));
}

#[test]
fn an_option_the_format_does_not_declare_is_an_error() {
    let mut editor = editor();
    for (format, options) in [
        ("png", json!({"dpi": 2})),
        ("pdf", json!({"scale": 2})),
        ("svg", json!({"background": "white"})),
    ] {
        assert!(editor.export_with(format, &options).is_err(), "{format}");
        assert!(editor.export_job_with(format, &options).unwrap().is_err());
    }
    assert!(editor.export_with("pdf", &json!({})).is_ok());
}

fn call(editor: &mut VectorcraftEditor, name: &str, args: Value) -> Value {
    editor
        .mcp(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": name, "arguments": args}}))
        .unwrap()
}

fn text(reply: &Value) -> String {
    reply
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn is_error(reply: &Value) -> bool {
    reply.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
}

fn row<'a>(rows: &'a [Value], id: &str) -> Option<&'a Value> {
    rows.iter().find(|r| r["id"] == id)
}

const BLOCKED_EXPORTS: [&str; 3] = ["document.export", "file.exportAs", "file.export.png"];
const BLOCKED_OTHERS: [&str; 2] = ["file.open", "file.save"];

fn check_rows(rows: &[Value], enabled_only: bool) {
    for id in BLOCKED_EXPORTS {
        match row(rows, id) {
            Some(r) => {
                assert!(!enabled_only, "{id} should be dropped");
                assert_eq!(r["enabled"], false, "{id}");
                assert_eq!(r["blockedBy"], "margin", "{id}");
                assert_eq!(r["instead"], "export_document", "{id}");
            }
            None => assert!(enabled_only, "{id} is missing"),
        }
    }
    for id in BLOCKED_OTHERS {
        match row(rows, id) {
            Some(r) => {
                assert!(!enabled_only, "{id} should be dropped");
                assert_eq!(r["enabled"], false, "{id}");
                assert_eq!(r["blockedBy"], "margin", "{id}");
                assert!(r.get("instead").is_none(), "{id}");
            }
            None => assert!(enabled_only, "{id} is missing"),
        }
    }
    assert!(row(rows, "edit.undo").is_some() || enabled_only);
}

#[test]
fn command_list_marks_or_drops_the_commands_margin_blocks() {
    let mut editor = editor();
    for enabled_only in [false, true] {
        let reply = call(
            &mut editor,
            "command_list",
            json!({"enabled_only": enabled_only}),
        );
        assert!(!is_error(&reply), "{reply}");
        let rows: Vec<Value> = serde_json::from_str(&text(&reply)).unwrap();
        check_rows(&rows, enabled_only);
    }
}

#[test]
fn list_commands_marks_or_drops_them_and_counts_what_is_left() {
    let mut editor = editor();
    for enabled_only in [false, true] {
        let reply = call(
            &mut editor,
            "list_commands",
            json!({"enabledOnly": enabled_only}),
        );
        assert!(!is_error(&reply), "{reply}");
        let body: Value = serde_json::from_str(&text(&reply)).unwrap();
        let rows = body["commands"].as_array().unwrap();
        assert_eq!(body["count"], rows.len());
        check_rows(rows, enabled_only);
    }
}

#[test]
fn a_blocked_command_that_is_listed_as_enabled_is_never_plain() {
    let mut editor = editor();
    let reply = call(&mut editor, "command_list", json!({}));
    let rows: Vec<Value> = serde_json::from_str(&text(&reply)).unwrap();
    for r in &rows {
        let id = r["id"].as_str().unwrap();
        if vectorcraft_ui_egui::embedded::blocked_for_agent(id) {
            assert_eq!(r["blockedBy"], "margin", "{id}");
            assert_eq!(r["enabled"], false, "{id}");
        }
    }
}

#[test]
fn every_blocked_export_route_gets_margins_sentence() {
    let mut editor = editor();
    let refusal = export_refusal();
    for id in [
        "document.export",
        "file.exportAs",
        "file.export.png",
        "file.export.svg",
        "file.export.pdf",
    ] {
        for tool in ["run_command", "command_run", "invoke_menu"] {
            let key = if tool == "command_run" {
                "id"
            } else {
                "command"
            };
            let reply = call(&mut editor, tool, json!({key: id, "params": {}}));
            assert!(is_error(&reply), "{tool} {id}: {reply}");
            assert!(
                text(&reply).contains(&refusal),
                "{tool} {id}: {}",
                text(&reply)
            );
        }
    }
    let reply = call(&mut editor, "export", json!({}));
    assert_eq!(text(&reply), refusal);
    assert!(is_error(&reply));
    assert_eq!(
        crate::mcp::refusal("app.export", &json!({})).unwrap(),
        refusal
    );
    assert!(!editor.is_dirty());
    assert!(
        dialogs(&editor).is_empty(),
        "no Export As screen for the agent"
    );
}

#[test]
fn commands_that_open_or_save_keep_their_refusal() {
    let mut editor = editor();
    for id in ["file.open", "file.save", "file.close"] {
        let reply = call(&mut editor, "run_command", json!({"command": id}));
        assert!(is_error(&reply), "{id}");
        assert!(
            text(&reply).contains("Margin owns the file"),
            "{id}: {}",
            text(&reply)
        );
        assert!(!text(&reply).contains("export_document"));
    }
    let reply = call(&mut editor, "open_file", json!({"path": "/tmp/x.svg"}));
    assert!(text(&reply).contains("not available in Margin"));
}

#[test]
fn what_the_person_may_export_the_agent_may_not() {
    for id in ["file.exportAs", "file.export.svg", "file.export.pdf"] {
        assert!(
            !vectorcraft_ui_egui::embedded::blocked(id),
            "{id} for the person"
        );
        assert!(vectorcraft_ui_egui::embedded::blocked_for_agent(id), "{id}");
        assert!(
            vectorcraft_ui_egui::embedded::blocked_call(id, &json!({})),
            "{id}"
        );
        for method in ["engine.execute", "ui.menu.invoke", "command"] {
            assert_eq!(
                crate::mcp::refusal(method, &json!({"command": id})).unwrap(),
                export_refusal(),
                "{method} {id}"
            );
        }
    }
}

#[test]
fn confirming_the_screen_asks_margins_save_panel_and_writes_nothing() {
    let mut editor = editor();
    let before = editor.encode().unwrap();
    frame(&mut editor);
    editor.show_export();
    frame(&mut editor);
    {
        let mut app = editor.app.borrow_mut();
        let (request, _reply) = ControlRequest::new("ui.dialog.confirm", json!({}));
        let _ = vectorcraft_ui_egui::control::handle(&mut app, &editor.ctx, &request);
    }
    for _ in 0..3 {
        frame(&mut editor);
    }
    let pick = editor
        .files
        .pending_pick()
        .expect("Margin's save panel is asked for");
    assert_eq!(pick.request.purpose, "export");
    assert_eq!(pick.request.kind, craft::host::PickKind::Save);
    assert!(
        pick.request
            .file_name
            .as_deref()
            .is_some_and(|n| n.ends_with(".png"))
    );
    assert!(!editor.is_dirty());
    assert_eq!(editor.encode().unwrap(), before);
}

#[test]
fn the_export_writers_create_without_replacing_and_replace_whole() {
    let ctx = egui::Context::default();
    let files: Arc<dyn craft::host::Files> =
        Arc::new(CraftFiles::new(MarginFiles::new(ctx.clone())));
    let mut services = services(&files);
    let dir = std::env::temp_dir().join(format!("vectorcraft-writers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.png");
    let name = path.to_str().unwrap();
    let exists = services.exists.clone().unwrap();
    let create = services.write_new.clone().unwrap();
    assert!(!exists(name));
    assert_eq!(create(name, b"first"), Ok(true));
    assert!(exists(name));
    assert_eq!(create(name, b"second"), Ok(false));
    assert_eq!(std::fs::read(&path).unwrap(), b"first");
    let replace = services.write.as_mut().unwrap();
    replace(name, b"third").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"third");
    let shared = services.write_shared.clone().unwrap();
    shared(name, b"fourth").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"fourth");
    // A folder that is not there fails and leaves nothing behind.
    let missing = dir.join("nope").join("out.png");
    assert!(create(missing.to_str().unwrap(), b"x").is_err());
    assert!(!dir.join("nope").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cancelling_a_running_export_leaves_no_file_at_the_target() {
    let svg = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fixtures/large.svg"
    ))
    .unwrap()
    .replacen(
        r#"width="4000" height="3000""#,
        r#"width="16000" height="12000""#,
        1,
    );
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "huge.svg".into(),
        ..FileInfo::default()
    };
    editor.open(&file, svg.into_bytes()).unwrap();
    frame(&mut editor);
    let dir = std::env::temp_dir().join(format!("vectorcraft-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("huge.png");
    let started = editor.app.borrow_mut().run(
        "file.exportAs",
        json!({"format": "png", "path": target.to_str().unwrap()}),
    );
    assert!(started.is_ok(), "{started:?}");
    // The progress dialog's Cancel runs this.
    let cancelled = vectorcraft_ui_egui::io::cancel_exports(&mut editor.app.borrow_mut());
    assert_eq!(cancelled["cancelled"], 1, "the export was still running");
    for _ in 0..200 {
        frame(&mut editor);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert!(left.is_empty(), "left behind: {left:?}");
    assert!(!editor.is_dirty());
    std::fs::remove_dir_all(&dir).unwrap();
}
