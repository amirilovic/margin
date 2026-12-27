//! The chat's tools on a PNG open in the real PhotoCraft extension: an agent change shows in the
//! tab's document and one undo step reverts it, and the tools that reach a file are refused.
//! The test is skipped, with a printed line, when `photocraft-margin` is not built
//! (`cargo build -p photocraft-margin` in `extensions/photocraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::agent::ExtensionTools;
use crate::extensions::manifest::{FileEditor, load_extension};
use margin_agent::tools::EditorTools;

/// A small PNG: a horizontal ramp, written with the `image` crate.
fn png() -> Vec<u8> {
    let img = ::image::RgbaImage::from_fn(64, 48, |x, _| {
        let v = (x * 255 / 64) as u8;
        ::image::Rgba([v, 100, 255 - v, 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, ::image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// PhotoCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/photocraft");
    let extension = folder.join("extensions/photocraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/photocraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

#[gpui::test]
fn an_agent_change_is_in_the_document_and_one_undo_reverts_it(cx: &mut TestAppContext) {
    let Some(binary) = find_bin("photocraft-margin") else {
        eprintln!("skipped: photocraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    let file = f.dir.path().join("art.png");
    let original = png();
    std::fs::write(&file, &original).unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    // A PNG opens in Preview with no editor process. Edit starts PhotoCraft.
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
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/photocraft/tools.json"),
    )
    .unwrap();
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let listed = list["tools"].as_array().cloned().unwrap();
    let tools = ExtensionTools::new(listed, link);
    let inspect = |tools: &ExtensionTools| -> serde_json::Value {
        let text = tools.call("doc_inspect", json!({})).unwrap();
        serde_json::from_str(text.as_str().unwrap()).unwrap()
    };
    let before = inspect(&tools);
    tools
        .call(
            "command_run",
            json!({"id": "image.adjustments.brightnessContrast", "params": {"brightness": 60}}),
        )
        .unwrap();
    let after = inspect(&tools);
    assert_ne!(before, after, "the change is in the document");
    tools
        .call("command_run", json!({"id": "edit.undo"}))
        .unwrap();
    let undone = inspect(&tools);
    // Undo gives the history and layers back. The revision counter and the redo flag differ.
    assert_eq!(after["history"].as_array().map(Vec::len), Some(2));
    assert_eq!(before["history"], undone["history"]);
    assert_eq!(before["layers"], undone["layers"]);
    assert_eq!(undone["canRedo"], json!(true));
    // Tools that open, save or export a file are refused for the agent, and the file on disk
    // is not touched.
    for name in ["doc_open", "doc_save", "doc_export"] {
        let error = tools
            .call(name, json!({"path": "/tmp/margin-never-written.png"}))
            .unwrap_err();
        assert!(!error.to_string().is_empty(), "{name}");
    }
    assert!(!Path::new("/tmp/margin-never-written.png").exists());
    assert_eq!(std::fs::read(&file).unwrap(), original);
}
