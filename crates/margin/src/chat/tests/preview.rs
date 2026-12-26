//! An agent turn on a tab that shows the Preview of its extension editor: the turn switches the
//! tab to Edit, and one undo of the turn takes the change back in the editor and on disk. Needs
//! the Mach check-in of the real `margin-test-editor` process, so it runs on macOS only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::TestAppContext;

use super::{Fixture, agent_text, chat, find_bin, init, open_window, send, wait_for, wait_idle};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::load_extension;

const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><rect width="24" height="24" fill="red"/></svg>"#;

/// The test extension with a Preview for `.svg` files, copied into `folder`.
fn install(folder: &Path) -> crate::extensions::manifest::FileEditor {
    if find_bin("margin-test-editor").is_none() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = std::process::Command::new(cargo)
            .args(["build", "-p", "margin-test-editor"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .status()
            .unwrap();
        assert!(status.success(), "building margin-test-editor failed");
    }
    let binary: PathBuf = find_bin("margin-test-editor").expect("margin-test-editor was built");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../margin-test-editor/extension");
    let extension = folder.join("extensions/xtest");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    std::fs::copy(source.join("tools.json"), extension.join("tools.json")).unwrap();
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(source.join("margin-extension.json")).unwrap())
            .unwrap();
    manifest["contributes"]["fileEditors"][0]["selector"] = serde_json::json!(["*.svg"]);
    manifest["contributes"]["fileEditors"][0]["preview"] = serde_json::json!(true);
    manifest["contributes"]["fileTypes"] =
        serde_json::json!([{"selector": ["*.svg"], "media": "image"}]);
    std::fs::write(
        extension.join("margin-extension.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::copy(binary, extension.join("bin/margin-test-editor")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

#[gpui::test]
fn a_turn_on_a_preview_tab_switches_to_edit_and_one_undo_takes_it_back(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path());
    cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
    let file = f.file("pic.svg", SVG);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    assert!(view.read_with(cx, |this, _| this.is_previewing(0)));
    let chat = chat(&view, cx);

    send(&chat, "append text <!-- by the agent -->", cx);
    wait_idle(&chat, cx);
    let changed = format!("{SVG}<!-- by the agent -->");
    assert!(
        !view.read_with(cx, |this, _| this.is_previewing(0)),
        "the call switched the tab to Edit"
    );
    wait_for(cx, "the agent's change on disk", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| text == changed)
    });
    let link = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap()
        .read_with(cx, |v, _| v.link());
    let encoded = || {
        let (process, doc) = link.get().unwrap();
        process.encode(&doc, Duration::from_secs(10)).unwrap()
    };
    assert_eq!(encoded(), changed.as_bytes());

    // The window's file watcher may still be handling the agent's own save. A late handling of
    // it reads the file and sends the editor that text, which would land after the undo's reload
    // and put the turn's text back. Let the watcher's events pass before undoing.
    let quiet = std::time::Instant::now() + Duration::from_millis(600);
    while std::time::Instant::now() < quiet {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }

    // The Edited card's undo takes the turn back in the editor and on disk. (⌘Z in an extension
    // editor goes to the editor itself, which keeps its own undo.)
    let entry = super::edited_entry(&chat, cx).expect("the turn left an Edited entry");
    chat.update(cx, |chat, cx| chat.undo(Some(entry), cx));
    wait_for(cx, "the undo on disk", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| text == SVG)
    });
    // The editor gets the old text through the reload the undo sends it.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        let now = encoded();
        if now == SVG.as_bytes() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the editor still holds {:?}; the chat says {:?}",
            String::from_utf8_lossy(&now),
            agent_text(&chat, cx)
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
