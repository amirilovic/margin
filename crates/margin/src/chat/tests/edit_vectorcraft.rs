//! The chat's tools on an SVG open in the real VectorCraft extension: an agent change shows in
//! the tab's document and one undo step reverts it, and the tools that reach a file are refused.
//! The test is skipped, with a printed line, when `vectorcraft-margin` is not built
//! (`cargo build -p vectorcraft-margin` in `extensions/vectorcraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::agent::ExtensionTools;
use crate::extensions::manifest::{FileEditor, load_extension};
use margin_agent::tools::EditorTools;

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><rect x="10" y="10" width="80" height="80" fill="#ff0000"/></svg>"##;

/// VectorCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/vectorcraft");
    let extension = folder.join("extensions/vectorcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/vectorcraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

#[gpui::test]
fn an_agent_change_is_in_the_document_and_one_undo_reverts_it(cx: &mut TestAppContext) {
    let Some(binary) = find_bin("vectorcraft-margin") else {
        eprintln!("skipped: vectorcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    let file = f.dir.path().join("art.svg");
    std::fs::write(&file, SVG).unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    // An SVG opens in Preview with no editor process. Edit starts VectorCraft.
    assert!(view.read_with(cx, |this, _| this.is_previewing(0)));
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.show_surface_preview(0, false, window, cx)
        })
    });
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    wait_for(cx, "the editor to start", |_| link.get().is_some());
    let list = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/vectorcraft/tools.json"),
    )
    .unwrap();
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let listed = list["tools"].as_array().cloned().unwrap();
    let tools = ExtensionTools::new(listed, link);
    // The layers and the dirty flag of the inspection: selection and history entries differ.
    let inspect = |tools: &ExtensionTools| -> serde_json::Value {
        let text = tools.call("inspect_document", json!({})).unwrap();
        let value: serde_json::Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        json!({"layers": value["layers"], "dirty": value["dirty"]})
    };
    let before = inspect(&tools);
    assert_eq!(before["dirty"], json!(false));
    let selected = tools
        .call("run_command", json!({"command": "select.all"}))
        .unwrap();
    assert!(!selected.to_string().is_empty());
    tools
        .call(
            "run_command",
            json!({"command": "paint.setFill", "params": {"color": "#00ff00"}}),
        )
        .unwrap();
    let after = inspect(&tools);
    assert_eq!(after["dirty"], json!(true));
    assert_ne!(
        before["layers"], after["layers"],
        "the change is in the document"
    );
    tools.call("undo", json!({})).unwrap();
    let undone = inspect(&tools);
    assert_eq!(
        before["layers"], undone["layers"],
        "one undo step reverts the change"
    );
    assert_eq!(undone["dirty"], json!(false));
    // Tools that open, save or export a file are refused for the agent, and the file on disk
    // is not touched.
    for name in ["open_file", "save_file", "export"] {
        let error = tools
            .call(name, json!({"path": "/tmp/margin-never-written.svg"}))
            .unwrap_err();
        assert!(!error.to_string().is_empty(), "{name}");
    }
    assert!(!Path::new("/tmp/margin-never-written.svg").exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), SVG);
}
