//! The chat's export tools on a tab of the test extension: the fake agent calls
//! `export_document` and the file comes out with the unsaved text. Needs the Mach check-in of the
//! real `margin-test-editor` process, so it runs on macOS only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, agent_text, chat, find_bin, init, open_window, send, wait_for, wait_idle};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::load_extension;

fn test_editor() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        if find_bin("margin-test-editor").is_none() {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let status = std::process::Command::new(cargo)
                .args(["build", "-p", "margin-test-editor"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(status.success(), "building margin-test-editor failed");
        }
        find_bin("margin-test-editor").expect("margin-test-editor was built")
    })
}

/// The test extension, copied next to the document with its binary where the manifest says.
fn install(folder: &Path) -> crate::extensions::manifest::FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../margin-test-editor/extension");
    let extension = folder.join("extensions/xtest");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(test_editor(), extension.join("bin/margin-test-editor")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

#[gpui::test]
fn the_agent_exports_unsaved_text_and_the_tab_stays_dirty_and_unsaved(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path());
    cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
    let file = f.file("note.xtest", "first\n");
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    wait_for(cx, "the editor to start", |_| {
        link.get()
            .is_some_and(|(process, _)| process.has_capability("export"))
    });
    // Unsaved text, as the person would have typed it.
    let (process, doc) = link.get().unwrap();
    let reply = process
        .mcp(
            &doc,
            json!({"jsonrpc":"2.0","id":0,"method":"tools/call",
                "params":{"name":"append_text","arguments":{"text":"unsaved #warn Too wide.\n"}}}),
            Duration::from_secs(10),
        )
        .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    wait_for(cx, "the tab to be dirty", |cx| {
        view.read_with(cx, |this, cx| this.tab_dirty(0, cx))
    });
    let chat = chat(&view, cx);
    let before = chat
        .read_with(cx, |chat, cx| chat.history_entries(cx))
        .len();

    send(&chat, "probe", cx);
    wait_idle(&chat, cx);
    let listed = agent_text(&chat, cx);
    assert!(
        listed.contains("export_formats") && listed.contains("export_document"),
        "{listed}"
    );

    send(&chat, "export page to out.html", cx);
    wait_idle(&chat, cx);
    let said = agent_text(&chat, cx);
    assert!(said.contains("Exported."), "{said}");
    let out = f.dir.path().join("out.html");
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(written.contains("first\nunsaved"), "{written}");
    assert!(written.contains("Content-Security-Policy"), "{written}");
    assert!(said.contains("out.html"), "{said}");
    assert!(said.contains("\"warnings\""), "{said}");

    // Margin saved nothing and recorded nothing: the file is as the person opened it and the tab
    // still has unsaved changes.
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");
    assert!(view.read_with(cx, |this, cx| this.tab_dirty(0, cx)));
    let after = chat
        .read_with(cx, |chat, cx| chat.history_entries(cx))
        .len();
    assert_eq!(after, before);

    // A second export to the same file fails and says how to replace it.
    send(&chat, "export page to out.html", cx);
    wait_idle(&chat, cx);
    let said = agent_text(&chat, cx);
    assert!(said.contains("file_exists"), "{said}");
    assert!(said.contains("overwrite: true"), "{said}");
}

/// The real FigCraft extension, when its binary is built (`cargo build -p figcraft-margin` in
/// `extensions/figcraft`, which puts it in the root target folder). The test is skipped without it.
fn figcraft_binary() -> Option<PathBuf> {
    find_bin("figcraft-margin")
}

#[gpui::test]
fn the_chat_tool_exports_a_figcraft_board_with_the_same_bytes_and_warnings_as_the_service(
    cx: &mut TestAppContext,
) {
    let Some(binary) = figcraft_binary() else {
        eprintln!("skipped: figcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/figcraft");
    let extension = f.dir.path().join("extensions/figcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(&binary, extension.join("bin/figcraft-margin")).unwrap();
    let editor = load_extension(&extension).unwrap().remove(0);
    let ids: Vec<_> = editor.exports.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["png", "svg", "pdf", "html"]);
    let board = f.dir.path().join("retro.figcraft");
    let made = std::process::Command::new(&binary)
        .args(["--new-board", "retrospective"])
        .arg(&board)
        .status()
        .unwrap();
    assert!(made.success());
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![board.clone()]);
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    wait_for(cx, "the editor to start", |_| {
        link.get()
            .is_some_and(|(process, _)| process.has_capability("export"))
    });

    // The chat's tool, and the service the menu and the CLI call.
    let untitled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tools = crate::export::agent::wrap(
        std::sync::Arc::new(crate::preview::agent::NoTools),
        &editor,
        &link,
        &board,
        &untitled,
    );
    let producer = crate::export::surface::SurfaceProducer::new(
        editor.exports.clone(),
        link.clone(),
        Some(board.clone()),
    );
    for format in ["png", "svg", "pdf", "html"] {
        let chat_out = f.dir.path().join(format!("chat.{format}"));
        let reply = tools
            .call(
                "export_document",
                json!({"format": format, "path": chat_out.file_name().unwrap().to_str().unwrap()}),
            )
            .unwrap();
        let service_out = f.dir.path().join(format!("service.{format}"));
        let done = crate::export::export(
            &producer,
            format,
            &Default::default(),
            &service_out,
            false,
            Duration::from_secs(60),
        )
        .unwrap();
        let chat_bytes = std::fs::read(&chat_out).unwrap();
        assert!(!chat_bytes.is_empty(), "{format}");
        assert_eq!(chat_bytes, std::fs::read(&service_out).unwrap(), "{format}");
        assert_eq!(reply["warnings"], json!(done.warnings), "{format}");
    }
}

#[gpui::test]
fn a_message_to_a_never_shown_tab_starts_its_editor_for_the_agent_and_the_front_tab_stays(
    cx: &mut TestAppContext,
) {
    use margin_control::transport::{Peer, prepare};

    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path());
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let front = f.file("front.xtest", "front\n");
    let back = f.file("back.xtest", "back\n");
    let (view, cx) = open_window(cx, &f.home, vec![front]);
    let (tx, rx) = futures::channel::mpsc::unbounded();
    cx.update(|window, cx| view.update(cx, |this, cx| this.attach_control(rx, window, cx)));
    let line = json!({
        "v": 1, "command": "send",
        "input": {"file": back.to_string_lossy(), "text": "export page to out.html"},
        "client": {"sender": "claude"},
    });
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, _waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(crate::control::ControlRequest {
        prepared: prepare(&line.to_string()).unwrap(),
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    cx.run_until_parked();
    let sent = answer.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(sent, margin_control::Reply::Ok(_)));

    assert_eq!(view.read_with(cx, |this, _| this.active_index()), Some(0));
    let chat = view.read_with(cx, |this, _| this.chat_of(&back)).unwrap();
    wait_idle(&chat, cx);
    wait_for(cx, "the agent's answer", |cx| {
        !agent_text(&chat, cx).is_empty()
    });
    let said = agent_text(&chat, cx);
    assert!(said.contains("Exported."), "{said}");
    let written = std::fs::read_to_string(f.dir.path().join("out.html")).unwrap();
    assert!(written.contains("back"), "{written}");
    assert_eq!(view.read_with(cx, |this, _| this.active_index()), Some(0));

    // The fake agent cannot name a tool of the editor from a message, so the editor's own tool
    // goes through the same tool stack the chat builds, after the message started the editor.
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(1))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    let tools = crate::extensions::agent::ExtensionTools::new(editor.tools.clone(), link);
    let reply =
        margin_agent::tools::EditorTools::call(&tools, "append_text", json!({"text": "more"}));
    assert!(reply.is_ok(), "{reply:?}");
    assert_eq!(view.read_with(cx, |this, _| this.active_index()), Some(0));
}
