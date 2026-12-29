//! The editor against real VectorCraft documents: the edits and saves of an SVG and of a
//! `.vectorcraft` file, the MCP route, the refusals of embedded mode, and `tools.json` against the
//! refusal list.

use super::*;

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><rect x="10" y="10" width="80" height="80" fill="#ff0000"/><rect x="110" y="10" width="80" height="80" fill="#0000ff"/></svg>"##;

fn editor(name: &str, bytes: &[u8]) -> VectorcraftEditor {
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: name.into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes.to_vec()).unwrap();
    editor
}

fn run(editor: &VectorcraftEditor, id: &str, params: Value) -> Result<Value, String> {
    editor.app.borrow_mut().run(id, params)
}

/// The id of the path whose bounds end left of `x`, so the red square on the left.
fn object_left_of(editor: &VectorcraftEditor, x: f64) -> u64 {
    let app = editor.app.borrow();
    let state = app.session.active().unwrap();
    let mut found = None;
    state.doc.walk(|node| {
        let on_left = state
            .doc
            .bounds_of(&[node.id], true)
            .is_some_and(|b| b.x1 < x);
        if node.path_data().is_some() && on_left {
            found = Some(node.id.0);
        }
    });
    found.unwrap()
}

fn select(editor: &VectorcraftEditor, id: u64) {
    run(editor, "select.set", json!({"ids": [id]})).unwrap();
}

/// The drawing as VectorCraft's own renderer draws it, as RGBA.
fn render(bytes: &[u8], name: &str) -> image::RgbaImage {
    let mut session = open_session(name, bytes).unwrap();
    let doc = session.active_mut().unwrap().doc.clone();
    let png = vectorcraft_engine::cmd::fileio::encode(&doc, "png", &json!({})).unwrap();
    image::load_from_memory(&png).unwrap().to_rgba8()
}

#[test]
fn an_svg_opened_and_saved_without_an_edit_is_the_same_bytes() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    assert!(!editor.is_dirty());
    assert_eq!(editor.encode().unwrap(), SVG.as_bytes());
    assert_eq!(editor.save().unwrap(), SVG.as_bytes());
    editor.save_answered(true);
    assert!(!editor.is_dirty());
    // A selection or a view change is no edit either.
    let left = object_left_of(&editor, 100.0);
    select(&editor, left);
    assert!(!editor.is_dirty());
    assert_eq!(editor.encode().unwrap(), SVG.as_bytes());
}

#[test]
fn moving_and_recolouring_a_shape_saves_an_svg_with_the_change() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let left = object_left_of(&editor, 100.0);
    select(&editor, left);
    run(&editor, "object.move", json!({"dx": 0, "dy": 5})).unwrap();
    run(&editor, "paint.setFill", json!({"color": "#00ff00"})).unwrap();
    assert!(editor.is_dirty());
    let bytes = editor.save().unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("<svg"), "{text}");
    assert!(text.to_lowercase().contains("#00ff00"), "{text}");
    assert_ne!(bytes, SVG.as_bytes());
    editor.save_answered(true);
    assert!(!editor.is_dirty(), "Margin's tab is clean after the save");
    // Saving again writes the same bytes: nothing changed.
    assert_eq!(editor.encode().unwrap(), bytes);
    // A refused save leaves the tab dirty.
    let again = {
        select(&editor, left);
        run(&editor, "object.move", json!({"dx": 3, "dy": 0})).unwrap();
        editor.save().unwrap()
    };
    assert_ne!(again, bytes);
    editor.save_answered(false);
    assert!(editor.is_dirty());
}

#[test]
fn an_edited_svg_still_renders_and_the_untouched_half_is_unchanged() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let left = object_left_of(&editor, 100.0);
    select(&editor, left);
    run(&editor, "paint.setFill", json!({"color": "#00ff00"})).unwrap();
    let saved = editor.save().unwrap();
    let before = render(SVG.as_bytes(), "art.svg");
    let after = render(&saved, "art.svg");
    assert_eq!(before.dimensions(), after.dimensions());
    let (width, height) = before.dimensions();
    let mut changed_left = 0;
    for y in 0..height {
        for x in 0..width {
            let same = before.get_pixel(x, y) == after.get_pixel(x, y);
            if x >= width / 2 {
                assert!(same, "pixel {x},{y} on the untouched side changed");
            } else if !same {
                changed_left += 1;
            }
        }
    }
    assert!(
        changed_left > 100,
        "the recoloured square changed on screen"
    );
}

#[test]
fn a_vectorcraft_file_opens_in_edit_and_saves_as_vectorcraft() {
    let session = open_session("art.svg", SVG.as_bytes()).unwrap();
    let doc = session.active().unwrap().doc.clone();
    let native = vectorcraft_engine::cmd::fileio::encode(&doc, "vectorcraft", &json!({})).unwrap();
    let mut editor = editor("drawing.vectorcraft", &native);
    assert!(!editor.broken);
    assert_eq!(editor.save().unwrap(), native);
    editor.save_answered(true);
    let left = object_left_of(&editor, 100.0);
    select(&editor, left);
    run(&editor, "paint.setFill", json!({"color": "#00ff00"})).unwrap();
    let saved = editor.save().unwrap();
    assert_ne!(saved, native);
    // The bytes are VectorCraft's own format, not an SVG: they open as `.vectorcraft`.
    assert!(
        !String::from_utf8_lossy(&saved)
            .trim_start()
            .starts_with("<svg")
    );
    assert!(open_session("drawing.vectorcraft", &saved).is_ok());
    assert_eq!(save_format("drawing.vectorcraft"), "vectorcraft");
}

#[test]
fn a_file_that_does_not_open_is_never_saved() {
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "bad.svg".into(),
        ..FileInfo::default()
    };
    assert!(editor.open(&file, b"not an svg at all".to_vec()).is_err());
    assert!(editor.save().is_err());
    assert!(editor.encode().is_err());
}

fn call(editor: &mut VectorcraftEditor, name: &str, args: Value) -> Value {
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
    let mut editor = editor("art.svg", SVG.as_bytes());
    let left = object_left_of(&editor, 100.0);
    let reply = call(
        &mut editor,
        "run_command",
        json!({"command": "select.set", "params": {"ids": [left]}, "doc": "d1"}),
    );
    assert!(!is_error(&reply), "{reply}");
    let reply = call(
        &mut editor,
        "run_command",
        json!({"command": "paint.setFill", "params": {"color": "#00ff00"}}),
    );
    assert!(!is_error(&reply), "{reply}");
    assert!(editor.is_dirty(), "the change is in the tab's own session");
    let changed = editor.encode().unwrap();
    assert!(
        String::from_utf8(changed)
            .unwrap()
            .to_lowercase()
            .contains("#00ff00")
    );
    let reply = call(&mut editor, "run_command", json!({"command": "edit.undo"}));
    assert!(!is_error(&reply), "{reply}");
    assert!(!editor.is_dirty(), "one undo step reverts the call");
    assert_eq!(editor.encode().unwrap(), SVG.as_bytes());
}

#[test]
fn commands_that_open_create_close_or_switch_documents_are_refused_by_every_route() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    for id in [
        "file.new",
        "file.open",
        "file.save",
        "file.saveAs",
        "file.close",
        "file.closeAll",
        "document.open",
        "document.activate",
        "window.newWindow",
        "window.nextDocument",
        "app.home",
    ] {
        assert!(run(&editor, id, json!({})).is_err(), "{id} through the app");
        for tool in ["run_command", "invoke_menu"] {
            let reply = call(&mut editor, tool, json!({"command": id}));
            assert!(is_error(&reply), "{id} through {tool}: {reply}");
        }
        let reply = call(
            &mut editor,
            "command_batch",
            json!({"steps": [{"id": id, "params": {}}]}),
        );
        assert!(
            is_error(&reply) || reply.to_string().contains("not available"),
            "{id} through command_batch: {reply}"
        );
    }
    assert_eq!(editor.app.borrow().session.documents().len(), 1);
    for tool in NOT_FOR_AGENTS_TOOLS {
        assert!(
            is_error(&call(&mut editor, tool, json!({"path": "/tmp/x"}))),
            "{tool}"
        );
    }
    // A call that names a file is refused under any command.
    let reply = call(
        &mut editor,
        "run_command",
        json!({"command": "file.place", "params": {"path": "/etc/hosts"}}),
    );
    assert!(is_error(&reply), "{reply}");
    // So is a batch of messages.
    let batch = editor
        .mcp(json!([{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}]))
        .unwrap();
    assert!(batch.get("error").is_some());
    assert_eq!(editor.app.borrow().session.documents().len(), 1);
}

const NOT_FOR_AGENTS_TOOLS: &[&str] = crate::mcp::NOT_FOR_AGENTS;

#[test]
fn every_file_and_window_command_of_the_engine_is_classified() {
    // A command VectorCraft adds in a later release that opens, makes or saves documents must be
    // looked at: this lists what the embedded switch lets through under these prefixes.
    let session = Session::new();
    let mut allowed: Vec<String> = session
        .commands()
        .into_iter()
        .map(|c| c.id.to_string())
        .filter(|id| {
            [
                "file.",
                "document.",
                "window.",
                "app.",
                "script.",
                "recovery.",
            ]
            .iter()
            .any(|p| id.starts_with(p))
        })
        .filter(|id| !vectorcraft_ui_egui::embedded::blocked_for_agent(id))
        .collect();
    allowed.sort();
    eprintln!("allowed: {allowed:?}");
    for id in &allowed {
        assert!(
            ![
                "open", "save", "close", "new", "export", "print", "switch", "activate", "recent"
            ]
            .iter()
            .any(|w| id.to_lowercase().contains(w))
                || [
                    "document.setup",
                    "document.switchUnits",
                    "file.info",
                    "file.place",
                    "file.documentColorMode"
                ]
                .iter()
                .any(|ok| id.starts_with(ok)),
            "{id} is allowed in embedded mode: is it a lifecycle command?"
        );
    }
}

#[test]
fn the_selection_names_the_object_and_carries_its_bounds() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let ctx = egui::Context::default();
    assert!(editor.selection(&ctx).is_none());
    let left = object_left_of(&editor, 100.0);
    select(&editor, left);
    let chip = editor.selection(&ctx).unwrap();
    assert_eq!(chip.address, json!({"ids": [left]}).to_string());
    assert!(!chip.label.is_empty());
    let rect = chip.rect.unwrap();
    assert!(
        (rect.x - 10.0).abs() < 1.0 && (rect.width - 80.0).abs() < 1.0,
        "{rect:?}"
    );
    // The address restores the selection.
    run(&editor, "select.none", json!({})).unwrap();
    let address: Value = serde_json::from_str(&chip.address).unwrap();
    run(&editor, "select.set", address).unwrap();
    assert!(editor.selection(&ctx).is_some());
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
        let props = tool
            .pointer("/inputSchema/properties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        // A `path` that is an object id (add_text flows text along one) is a number.
        let reaches_a_path = props.iter().any(|(k, schema)| {
            ["path", "paths", "folder", "directory", "file", "files"].contains(&k.as_str())
                && schema["type"] != json!("integer")
                && schema["type"] != json!("number")
        });
        if reaches_a_path {
            assert_eq!(
                tool["agent"],
                json!(false),
                "{name} takes a path but agents may call it"
            );
        }
        if tool["agent"] == json!(false) {
            assert!(crate::mcp::NOT_FOR_AGENTS.contains(&name), "{name}");
        }
    }
}

#[test]
fn the_theme_margin_gave_before_the_file_opened_is_the_drawing_s_theme() {
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    editor.set_theme(ThemeMode::Dark);
    let file = FileInfo {
        name: "art.svg".into(),
        ..FileInfo::default()
    };
    editor.open(&file, SVG.as_bytes().to_vec()).unwrap();
    assert_eq!(editor.app.borrow().session.prefs.ui_brightness, "dark");
    editor.set_theme(ThemeMode::Light);
    assert_eq!(editor.app.borrow().session.prefs.ui_brightness, "light");
    editor.reload(SVG.as_bytes().to_vec());
    assert_eq!(editor.app.borrow().session.prefs.ui_brightness, "light");
}
