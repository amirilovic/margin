//! The chat's `export_document` tool and the shared export service on a tab of the real WordCraft
//! extension: the same bytes and warnings, from the document as it is in memory. Needs the
//! `wordcraft-margin` binary (`cargo build -p wordcraft-margin` in `extensions/wordcraft`, which
//! puts it in the root target folder) and skips without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::Duration;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::load_extension;

#[gpui::test]
fn the_chat_tool_exports_an_unsaved_wordcraft_document_with_the_same_bytes_and_warnings_as_the_service(
    cx: &mut TestAppContext,
) {
    let Some(binary) = find_bin("wordcraft-margin") else {
        eprintln!("skipped: wordcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/wordcraft");
    let extension = f.dir.path().join("extensions/wordcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(&binary, extension.join("bin/wordcraft-margin")).unwrap();
    let editor = load_extension(&extension).unwrap().remove(0);
    let ids: Vec<_> = editor.exports.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["pdf", "html", "md"]);
    let document = f.dir.path().join("sample.docx");
    let made = std::process::Command::new(&binary)
        .arg("--sample")
        .arg(&document)
        .status()
        .unwrap();
    assert!(made.success());
    let on_disk = std::fs::read(&document).unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![document.clone()]);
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
                "params":{"name":"type_text","arguments":{"text":"UNSAVEDWORDS "}}}),
            Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    wait_for(cx, "the tab to be dirty", |cx| {
        view.read_with(cx, |this, cx| this.tab_dirty(0, cx))
    });

    // The chat's tool, and the service the menu and the CLI call.
    let untitled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tools = crate::export::agent::wrap(
        std::sync::Arc::new(crate::preview::agent::NoTools),
        &editor,
        &link,
        &document,
        &untitled,
    );
    let producer = crate::export::surface::SurfaceProducer::new(
        editor.exports.clone(),
        link.clone(),
        Some(document.clone()),
    );
    for format in ["pdf", "html", "md"] {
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
            Duration::from_secs(120),
        )
        .unwrap();
        let chat_bytes = std::fs::read(&chat_out).unwrap();
        assert!(!chat_bytes.is_empty(), "{format}");
        assert_eq!(chat_bytes, std::fs::read(&service_out).unwrap(), "{format}");
        assert_eq!(reply["warnings"], json!(done.warnings), "{format}");
        if format != "pdf" {
            let text = String::from_utf8(chat_bytes).unwrap();
            assert!(text.contains("UNSAVEDWORDS"), "{format}: the unsaved text");
            if format == "html" {
                let policy = crate::export::page::policy_meta(&[]).unwrap();
                let viewport = crate::export::page::VIEWPORT_META;
                assert!(text.contains(&format!("{policy}{viewport}")), "{text:.600}");
                assert_eq!(text.matches("name=\"viewport\"").count(), 1);
                assert!(
                    text.contains("@media(max-width:48em)"),
                    "the small-screen style"
                );
                if let Some(path) = std::env::var_os("MARGIN_TEST_HTML_OUT") {
                    std::fs::write(path, &text).unwrap();
                }
            }
        }
    }

    // Margin saved nothing: the file is as the person opened it and the tab is still dirty.
    cx.run_until_parked();
    assert_eq!(std::fs::read(&document).unwrap(), on_disk);
    assert!(view.read_with(cx, |this, cx| this.tab_dirty(0, cx)));
}
