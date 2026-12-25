//! The chat's export tools on a text tab of the test exporter, a component that runs in the core.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::TestAppContext;
use margin_agent::tools::EditorTools;
use margin_agent::{FileChat, MemoryDocument, TextBuffer};
use serde_json::json;

use super::{Fixture, agent_text, chat, init, open_window, send, wait_idle};
use crate::export::test_exporter::{self, Setup};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::load_extension;

fn names(tools: &dyn EditorTools) -> Vec<String> {
    tools
        .tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_export_tools_come_after_the_text_tools_and_export_the_buffers_current_text() {
    let dir = tempfile::tempdir().unwrap();
    let extension = test_exporter::install(&Setup::default());
    let editor = load_extension(&extension).unwrap().remove(0);
    let document = dir.path().join("note.xexp");
    std::fs::write(&document, "saved").unwrap();
    let buffer = Arc::new(MemoryDocument::new("saved"));
    let text_tools = FileChat::text_tools(&document, buffer.clone());
    let before = names(text_tools.as_ref());
    let source: crate::export::text::TextSource = {
        let buffer = buffer.clone();
        Arc::new(move || buffer.text())
    };
    let untitled = Arc::new(AtomicBool::new(false));
    let tools = crate::export::agent::wrap_text(
        text_tools,
        &editor,
        "note.xexp",
        &document,
        &untitled,
        source,
        crate::export::text::Themes::default(),
        None,
    );
    let after = names(tools.as_ref());
    assert_eq!(after[..before.len()], before[..], "the text tools stay");
    assert_eq!(after[before.len()..], ["export_formats", "export_document"]);

    let formats = tools.call("export_formats", json!({})).unwrap();
    let ids: Vec<&str> = formats
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids[..2], ["text", "page"]);

    // Text the person typed and has not saved is what the file holds.
    buffer.replace(5..5, " and unsaved").unwrap();
    let done = tools
        .call(
            "export_document",
            json!({"format": "text", "path": "out.out"}),
        )
        .unwrap();
    let out = dir.path().join("out.out");
    assert_eq!(done["path"], out.to_string_lossy().as_ref());
    assert_eq!(done["warnings"], json!(["a warning"]));
    let written = std::fs::read(&out).unwrap();
    assert_eq!(done["bytes"], written.len());
    let written = String::from_utf8(written).unwrap();
    assert!(written.ends_with("---\nsaved and unsaved"), "{written}");
    assert_eq!(std::fs::read_to_string(&document).unwrap(), "saved");

    // An existing file stays, and the error says how to replace it.
    let again = tools
        .call(
            "export_document",
            json!({"format": "text", "path": "out.out"}),
        )
        .unwrap_err();
    assert!(again.to_string().contains("file_exists"), "{again}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), written);

    // An untitled draft has no folder: a relative path is refused.
    untitled.store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = tools
        .call(
            "export_document",
            json!({"format": "text", "path": "x.out"}),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("bad_path"), "{refused}");
}

#[test]
fn an_editor_without_an_exporter_or_formats_gets_no_export_tools() {
    let dir = tempfile::tempdir().unwrap();
    let extension = test_exporter::install(&Setup::default());
    let mut editor = load_extension(&extension).unwrap().remove(0);
    editor.exporter = None;
    let buffer = Arc::new(MemoryDocument::new("x"));
    let text_tools = FileChat::text_tools(&dir.path().join("a.xexp"), buffer);
    let before = names(text_tools.as_ref());
    let tools = crate::export::agent::wrap_text(
        text_tools,
        &editor,
        "a.xexp",
        &dir.path().join("a.xexp"),
        &Arc::new(AtomicBool::new(false)),
        Arc::new(String::new),
        crate::export::text::Themes::default(),
        None,
    );
    assert_eq!(names(tools.as_ref()), before);
}

#[gpui::test]
fn the_agent_of_a_text_tab_exports_the_unsaved_text(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let extension = test_exporter::install(&Setup::default());
    cx.update(|cx| ExtensionHost::init_with(load_extension(&extension).unwrap(), cx));
    let file = f.file("note.xexp", "saved");
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    let state = editor.read_with(cx, |editor, _| editor.state().clone());
    cx.update(|window, cx| {
        state.update(cx, |state, cx| {
            state.insert(" and unsaved".to_string(), window, cx)
        })
    });
    cx.run_until_parked();
    let typed = super::editor_text(&view, cx);
    let chat = chat(&view, cx);

    send(&chat, "probe", cx);
    wait_idle(&chat, cx);
    let listed = agent_text(&chat, cx);
    assert!(
        listed.contains("export_formats") && listed.contains("export_document"),
        "{listed}"
    );
    assert!(listed.contains("read_document"), "{listed}");

    send(&chat, "export text to out.out", cx);
    wait_idle(&chat, cx);
    let said = agent_text(&chat, cx);
    assert!(said.contains("Exported."), "{said}");
    assert!(said.contains("\"warnings\""), "{said}");
    let written = std::fs::read_to_string(f.dir.path().join("out.out")).unwrap();
    assert!(written.ends_with(&format!("---\n{typed}")), "{written}");
    assert!(typed.contains(" and unsaved"));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "saved");
    assert!(view.read_with(cx, |this, cx| this.tab_dirty(0, cx)));
}

#[test]
fn a_printed_page_is_exported_as_a_pdf_with_the_pages_warnings() {
    crate::export::print::fake::install(crate::export::print::fake::echo);
    let dir = tempfile::tempdir().unwrap();
    let extension = test_exporter::install(&Setup {
        printed: true,
        ..Setup::default()
    });
    let editor = load_extension(&extension).unwrap().remove(0);
    let document = dir.path().join("note.xexp");
    std::fs::write(&document, "saved").unwrap();
    let buffer = Arc::new(MemoryDocument::new("<p>chat page</p>"));
    let text_tools = FileChat::text_tools(&document, buffer.clone());
    let source: crate::export::text::TextSource = {
        let buffer = buffer.clone();
        Arc::new(move || buffer.text())
    };
    let tools = crate::export::agent::wrap_text(
        text_tools,
        &editor,
        "note.xexp",
        &document,
        &Arc::new(AtomicBool::new(false)),
        source,
        crate::export::text::Themes::default(),
        None,
    );
    let done = tools
        .call(
            "export_document",
            json!({"format": "printed", "path": "out.pdf"}),
        )
        .unwrap();
    assert_eq!(done["warnings"], json!(["a printed warning"]));
    let written = std::fs::read(dir.path().join("out.pdf")).unwrap();
    assert_eq!(done["bytes"], written.len());
    assert!(written.starts_with(b"%PDF-fake\n<p>chat page</p>"));
}
