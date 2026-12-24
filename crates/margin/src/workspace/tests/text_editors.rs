//! Text editors that register from their manifests: a made-up format opens in the core's text
//! editor with the view its extension gives, nothing is built in, and what today's Margin saved
//! still works.

#![allow(clippy::panic)]

use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::editors::TextKind;
use crate::session::Session;

fn active_editor(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Entity<TextEditor> {
    view.read_with(cx, |this, _| this.active_text_editor())
        .unwrap()
}

fn editor_ids(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |this, _| {
        this.tabs.iter().map(|t| t.editor_id.to_string()).collect()
    })
}

#[gpui::test]
fn a_component_editor_for_a_made_up_format_opens_in_the_text_editor_with_blocks(
    cx: &mut TestAppContext,
) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&["zine"], cx));
    let f = Fixture::new();
    let issue = f.file("issue.zine", b"# One\n\nTwo.\n");
    let (view, cx, _tx) = open(cx, &f.home, vec![issue]);
    let editor = active_editor(&view, cx);
    editor.read_with(cx, |e, _| {
        assert!(e.markdown_view().is_some(), "the blocks view");
        assert!(e.html().is_none());
        assert_eq!(e.view_mode(), Some(ViewMode::Rendered));
        assert_eq!(e.rendered_label(), Some("Zine"));
        // The fixture asks for no `textStyle`, so the source is code.
        assert_eq!(e.kind(), TextKind::Plain);
    });
    assert_eq!(editor_ids(&view, cx), ["zine.editor"]);
    // The View menu names the format, from the manifest.
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert_eq!(state.source_label.as_deref(), Some("Zine"));
    assert!(!state.source_shown);
    // Its badge and category come from the manifest too.
    let table = cx.update(|_, cx| ExtensionHost::file_types(cx));
    assert_eq!(table.group(Path::new("issue.zine")).label(), "Zines");
}

#[gpui::test]
fn a_web_editor_for_a_made_up_format_opens_in_the_text_editor_with_its_page(
    cx: &mut TestAppContext,
) {
    init(cx);
    cx.update(|cx| crate::extensions::init_fixtures(&["webdoc"], cx));
    let f = Fixture::new();
    let doc = f.file("guide.webdoc", b"<p>hi</p>");
    let (view, cx, _tx) = open(cx, &f.home, vec![doc]);
    let editor = active_editor(&view, cx);
    // The test platform has no system web view, so the page is attached but cannot show.
    editor.read_with(cx, |e, _| {
        assert!(e.html().is_some(), "the page view");
        assert!(e.markdown_view().is_none());
        assert_eq!(e.rendered_label(), Some("Web doc"));
        assert_eq!(e.view_mode(), None);
    });
    assert_eq!(editor_ids(&view, cx), ["webdoc.editor"]);
}

#[gpui::test]
fn with_no_extension_loaded_markdown_is_plain_text_and_binary_has_no_editor(
    cx: &mut TestAppContext,
) {
    init(cx);
    let f = Fixture::new();
    let md = f.file("notes.md", b"# Notes\n");
    let page = f.file("index.html", b"<p>hi</p>");
    let bin = f.file("blob.bin", b"\0\x01\x02\x03");
    let (view, cx, _tx) = open(cx, &f.home, vec![md, page, bin]);
    assert_eq!(editor_ids(&view, cx), ["plain", "plain", "none"]);
    view.read_with(cx, |this, cx| {
        for tab in &this.tabs[..2] {
            let TabEditor::Text(editor) = &tab.editor else {
                panic!("a text editor");
            };
            let editor = editor.read(cx);
            assert_eq!(editor.kind(), TextKind::Plain);
            assert!(editor.markdown_view().is_none() && editor.html().is_none());
            assert_eq!(editor.view_mode(), None);
        }
        assert!(matches!(this.tabs[2].editor, TabEditor::Unsupported));
    });
    // With no rendered mode anywhere, the item reads "Show Source".
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert_eq!(state.source_label, None);
    assert!(!state.source_shown);
}

#[gpui::test]
fn a_session_and_choices_saved_by_the_last_version_keep_working(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&crate::extensions::BUNDLED_FIXTURES, cx));
    let f = Fixture::new();
    let md = f.file("notes.md", b"# Notes\n");
    let png = f.file("a.png", b"\x89PNG\r\n\x1a\n\0\0");
    std::fs::write(
        Session::path(&f.home),
        serde_json::to_vec(&json!({
            "tabs": [md],
            "active": 0,
            "chat_width": null,
            "markdown_source": [md],
        }))
        .unwrap(),
    )
    .unwrap();
    // Old ids (`markdown`, `html`, `preview`, `rust`) and new ones.
    std::fs::write(
        crate::settings::Settings::path(&f.home),
        serde_json::to_vec(&json!({"opens_with": {
            "md": "markdown",
            "markdown": "markdown.editor",
            "html": "html",
            "htm": "html.editor",
            "png": "preview",
            "jpg": "media.viewer",
            "rs": "rust",
        }}))
        .unwrap(),
    )
    .unwrap();
    cx.update(|cx| crate::settings::init(&f.home, cx));
    let (view, cx, _tx) = open(cx, &f.home, vec![png.clone()]);

    // The tab reopens, and the listed file opens as source.
    assert_eq!(tab_names(&view, cx), ["notes.md", "a.png"]);
    let editor = view
        .read_with(cx, |this, cx| match &this.tabs[0].editor {
            TabEditor::Text(editor) => Some(editor.clone()),
            _ => {
                let _ = cx;
                None
            }
        })
        .unwrap();
    editor.read_with(cx, |e, _| assert_eq!(e.view_mode(), Some(ViewMode::Source)));
    dispatch(ActivateTab1, cx);
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert_eq!(state.source_label.as_deref(), Some("Markdown"));
    assert!(state.source_shown);

    // Each choice picks the editor it picked before.
    let picks = |path: &str, head: &[u8], cx: &mut VisualTestContext| {
        view.read_with(cx, |this, cx| {
            this.resolve(Path::new(path), Some(head), cx).id.to_string()
        })
    };
    assert_eq!(picks("a.md", b"# x", cx), "markdown.editor");
    assert_eq!(picks("a.markdown", b"# x", cx), "markdown.editor");
    assert_eq!(picks("a.html", b"<p>", cx), "html.editor");
    assert_eq!(picks("a.htm", b"<p>", cx), "html.editor");
    assert_eq!(picks("a.png", b"\x89PNG\r\n\x1a\n\0", cx), "media.viewer");
    assert_eq!(
        picks("a.jpg", &[0xff, 0xd8, 0xff, 0xe0], cx),
        "media.viewer"
    );
    assert_eq!(picks("a.rs", b"fn main() {}", cx), "code.editor");

    // The next save writes the new name.
    view.update(cx, |this, _| this.save_session());
    let written = std::fs::read_to_string(Session::path(&f.home)).unwrap();
    assert!(written.contains("source_view"), "{written}");
    assert!(!written.contains("markdown_source"), "{written}");
}

#[gpui::test]
fn toggling_show_source_writes_source_view_for_the_file(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&["zine"], cx));
    let f = Fixture::new();
    let issue = f.file("issue.zine", b"# One\n");
    let (view, cx, _tx) = open(cx, &f.home, vec![issue.clone()]);
    assert!(Session::load(&f.home).source_view.is_empty());
    dispatch(ToggleSource, cx);
    assert_eq!(
        active_editor(&view, cx).read_with(cx, |e, _| e.view_mode()),
        Some(ViewMode::Source)
    );
    assert_eq!(Session::load(&f.home).source_view, [issue]);
    let written = std::fs::read_to_string(Session::path(&f.home)).unwrap();
    assert!(written.contains("source_view") && !written.contains("markdown_source"));
    dispatch(ToggleSource, cx);
    assert!(Session::load(&f.home).source_view.is_empty());
}
