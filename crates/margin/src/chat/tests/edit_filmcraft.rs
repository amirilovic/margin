//! The chat's tools on an MP4 open in the real FilmCraft extension. The video opens in Preview
//! and Edit starts FilmCraft in the same tab with the same chat. An agent edit shows in the
//! project, one undo takes it back and leaves the tab clean, the tools that reach a file are
//! refused, and the video on disk is never changed or copied into the chat's history.
//! The test is skipped, with a printed line, when `filmcraft-margin` is not built
//! (`cargo build -p filmcraft-margin` in `extensions/filmcraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::agent::ExtensionTools;
use crate::extensions::manifest::{FileEditor, load_extension};
use margin_agent::tools::EditorTools;

/// FilmCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft");
    let extension = folder.join("extensions/filmcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/filmcraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[gpui::test]
fn a_video_edits_in_the_same_tab_and_one_undo_leaves_it_clean(cx: &mut TestAppContext) {
    let Some(binary) = find_bin("filmcraft-margin") else {
        eprintln!("skipped: filmcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    assert!(editor.opens_by_path(Path::new("clip.mp4")));
    assert!(!editor.opens_by_path(Path::new("clip.fcproj")));
    let work = f.dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let file = work.join("clip.mp4");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft/fixtures/small.mp4"),
        &file,
    )
    .unwrap();
    let original = std::fs::read(&file).unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    // The video opens in Preview with no editor process, and the tab has its chat.
    assert!(view.read_with(cx, |this, _| this.is_previewing(0)));
    let chat = view.read_with(cx, |this, _| this.active_chat()).unwrap();
    // Edit starts FilmCraft in the same tab, with the same chat.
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
    assert!(!view.read_with(cx, |this, _| this.is_previewing(0)));
    let same = view.read_with(cx, |this, _| this.active_chat()).unwrap();
    assert_eq!(chat.entity_id(), same.entity_id(), "the chat is the tab's");
    let list = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft/tools.json"),
    )
    .unwrap();
    let list: serde_json::Value = serde_json::from_str(&list).unwrap();
    let listed = list["tools"].as_array().cloned().unwrap();
    let tools = ExtensionTools::new(listed, link);
    let inspect = |tools: &ExtensionTools| -> serde_json::Value {
        let text = tools.call("sequence_inspect", json!({})).unwrap();
        serde_json::from_str(text.as_str().unwrap()).unwrap()
    };
    // The editor needs a moment to open the clip.
    wait_for(cx, "the clip to open", |_| {
        tools
            .call("sequence_inspect", json!({}))
            .is_ok_and(|text| text.as_str().is_some_and(|t| t.contains("\"video\"")))
    });
    let before = inspect(&tools);
    assert!(!ext.read_with(cx, |view, _| view.is_dirty()));
    tools
        .call(
            "command_run",
            json!({"id": "timeline.razor", "params": {"seconds": 1.0}}),
        )
        .unwrap();
    let after = inspect(&tools);
    assert_ne!(before, after, "the change is in the project");
    wait_for(cx, "the tab to show the change", |cx| {
        ext.read_with(cx, |view, _| view.is_dirty())
    });
    tools
        .call("command_run", json!({"id": "edit.undo"}))
        .unwrap();
    assert_eq!(before["video"], inspect(&tools)["video"]);
    wait_for(cx, "the tab to be clean again", |cx| {
        !ext.read_with(cx, |view, _| view.is_dirty())
    });
    // `media_import` is Margin's own: `tools.json` marks it `"agent": false`, so the agent's
    // filter refuses it, and this unfiltered handle may call it (`import_filmcraft.rs`).
    // Tools and commands that reach a file are refused for the agent, and nothing is written.
    for (tool, args) in [
        (
            "command_run",
            json!({"id": "file.import", "params": {"paths": ["/tmp/margin-never-imported.mp4"]}}),
        ),
        ("ui_control", json!({"method": "app.quit"})),
        (
            "command_run",
            json!({"id": "file.open", "params": {"path": "/tmp/margin-never.fcproj"}}),
        ),
        (
            "command_run",
            json!({"id": "file.saveAs", "params": {"path": "/tmp/margin-never.fcproj"}}),
        ),
        (
            "command_run",
            json!({"id": "file.exportMedia", "params": {"path": "/tmp/margin-never.mp4"}}),
        ),
    ] {
        let error = tools.call(tool, args).unwrap_err();
        assert!(!error.to_string().is_empty(), "{tool}");
    }
    assert!(!Path::new("/tmp/margin-never.fcproj").exists());
    assert!(!Path::new("/tmp/margin-never.mp4").exists());
    assert_eq!(std::fs::read(&file).unwrap(), original);
    assert_eq!(files_in(&work), ["clip.mp4"]);
}
