//! Text editors that register from their manifests: a made-up format opens in the core's text
//! editor with the view its extension gives, nothing is built in, and what today's Margin saved
//! still works.

#![allow(clippy::panic)]

use gpui::TestAppContext;
use serde_json::json;

use super::*;
use crate::editors::TextKind;
use crate::editors::blocks::zoom_canvas::{MAX_ZOOM, MIN_ZOOM, View};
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
        assert!(e.blocks_view().is_some(), "the blocks view");
        assert!(e.page().is_none());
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
    // The test platform has no system web view, so the page is attached but cannot show. On
    // Linux the Rendered mode stays selectable to show the card that says why, and the tab opens
    // in Source; elsewhere there is no mode to choose.
    let mode = if cfg!(target_os = "linux") {
        Some(ViewMode::Source)
    } else {
        None
    };
    editor.read_with(cx, |e, _| {
        assert!(e.page().is_some(), "the page view");
        assert!(e.blocks_view().is_none());
        assert_eq!(e.rendered_label(), Some("Web doc"));
        assert_eq!(e.view_mode(), mode);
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
            assert!(editor.blocks_view().is_none() && editor.page().is_none());
            assert_eq!(editor.view_mode(), None);
        }
        assert!(matches!(this.tabs[2].editor, TabEditor::Unsupported));
    });
    // With no rendered mode anywhere, the item reads "Show Source".
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert_eq!(state.source_label, None);
    assert!(!state.source_shown);
}

/// FilmCraft is a separate install. Without it a video opens in Margin's media preview, as it
/// always did. A FilmCraft project is JSON, so it opens in the text editor like any other text
/// file; no editor card is shown for it.
#[gpui::test]
fn without_filmcraft_a_video_opens_in_the_media_preview_and_a_project_as_text(
    cx: &mut TestAppContext,
) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&crate::extensions::BUNDLED_FIXTURES, cx));
    let f = Fixture::new();
    let clip = f.file("clip.mp4", b"\0\0\0\x18ftypmp42");
    let project = f.file(
        "clip.fcproj",
        br#"{"format":"filmcraft.project","schema_version":18,"project":{}}"#,
    );
    let (view, cx, _tx) = open(cx, &f.home, vec![clip, project]);
    view.read_with(cx, |this, cx| {
        assert_eq!(
            this.tab_editor_kind(0, cx).as_deref(),
            Some("preview video")
        );
        assert_eq!(this.tab_editor_kind(1, cx).as_deref(), Some("text"));
    });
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

// Figure editors: the `glyph` fixture's editor names a figure module, and the core draws the
// whole text through it. The fixture's module is the fake of `component::figure`, which draws
// a box holding the text, fails a source with "error" in it and runs past the deadline on one
// with "slow".

fn figure_of(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> Entity<crate::editors::FigureView> {
    active_editor(view, cx)
        .read_with(cx, |e, _| e.figure_view().cloned())
        .unwrap()
}

/// Runs the app until `done` holds. Drawing happens on background threads.
fn wait_figure(
    what: &str,
    cx: &mut VisualTestContext,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn drawn(figure: &Entity<crate::editors::FigureView>, cx: &mut VisualTestContext) -> bool {
    figure.read_with(cx, |f, cx| f.is_drawn(cx))
}

const FLOW: &[u8] = b"flowchart LR\n  A --> B\n";

fn open_glyph<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
    name: &str,
    content: &[u8],
) -> (Entity<MarginWindow>, &'a mut VisualTestContext, PathBuf) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&["glyph"], cx));
    let path = f.file(name, content);
    let (view, cx, _tx) = open(cx, &f.home, vec![path.clone()]);
    (view, cx, path)
}

#[gpui::test]
fn a_figure_editor_opens_drawn_and_switches_to_source_and_back(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.glyph", FLOW);
    let editor = active_editor(&view, cx);
    editor.read_with(cx, |e, _| {
        assert!(e.figure_view().is_some());
        assert!(e.blocks_view().is_none() && e.page().is_none());
        assert_eq!(e.view_mode(), Some(ViewMode::Rendered));
        assert_eq!(e.rendered_label(), Some("Glyph"));
        // Its source is code, as the manifest says.
        assert_eq!(e.kind(), TextKind::Plain);
    });
    assert_eq!(editor_ids(&view, cx), ["glyph.editor"]);
    let figure = figure_of(&view, cx);
    wait_figure("the first drawing", cx, |cx| drawn(&figure, cx));
    assert!(figure.read_with(cx, |f, _| f.canvas().is_some()));
    // The View menu names the format, from the manifest.
    let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
    assert_eq!(state.source_label.as_deref(), Some("Glyph"));
    assert!(!state.source_shown);
    dispatch(ToggleSource, cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.view_mode()),
        Some(ViewMode::Source)
    );
    dispatch(ToggleSource, cx);
    assert_eq!(
        editor.read_with(cx, |e, _| e.view_mode()),
        Some(ViewMode::Rendered)
    );
    // Its badge comes from the manifest.
    let table = cx.update(|_, cx| ExtensionHost::file_types(cx));
    assert_eq!(table.group(Path::new("a.glyph")).label(), "Glyphs");
}

#[gpui::test]
fn an_empty_figure_file_opens_in_its_visual_view(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "empty.glyph", b"");
    let editor = active_editor(&view, cx);
    editor.read_with(cx, |e, _| {
        assert!(e.figure_view().is_some());
        assert_eq!(e.view_mode(), Some(ViewMode::Rendered));
    });
    // Blank text shows an empty canvas, not the module's "diagram is empty" card.
    cx.run_until_parked();
    let figure = figure_of(&view, cx);
    figure.read_with(cx, |f, _| {
        assert!(f.message().is_none());
        assert_eq!(f.render_count(), 0);
    });
}

#[gpui::test]
fn a_figure_that_is_not_a_module_of_the_extension_opens_as_plain_text(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.brokenglyph", b"flowchart LR\n");
    let editor = active_editor(&view, cx);
    editor.read_with(cx, |e, _| {
        assert!(e.figure_view().is_none() && e.blocks_view().is_none());
        assert_eq!(e.view_mode(), None);
    });
}

#[gpui::test]
fn the_drawing_fits_the_tab_centred_and_zooms_and_pans(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.glyph", FLOW);
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    let canvas = figure.read_with(cx, |f, _| f.canvas().cloned()).unwrap();
    wait_figure("the canvas to fit", cx, |cx| {
        cx.update(|window, _| window.refresh());
        canvas.read_with(cx, |c, _| c.view().is_some())
    });
    let fitted = canvas.read_with(cx, |c, _| c.view().unwrap());
    // The drawing fills the tab within the margin, centred, and a small one scales up.
    let (diagram, size) = canvas.read_with(cx, |c, _| c.sizes());
    assert_eq!(fitted, View::fit(diagram, size));
    assert!(fitted.zoom > 1.);
    assert!(canvas.read_with(cx, |c, _| c.is_fitted()));
    cx.update(|_, cx| canvas.update(cx, |c, cx| c.zoom_step(1.25, cx)));
    let zoomed = canvas.read_with(cx, |c, _| c.view().unwrap());
    assert_eq!(zoomed.zoom, (fitted.zoom * 1.25).min(MAX_ZOOM));
    assert!(!canvas.read_with(cx, |c, _| c.is_fitted()));
    cx.update(|_, cx| canvas.update(cx, |c, cx| c.pan(10., -5., cx)));
    let panned = canvas.read_with(cx, |c, _| c.view().unwrap());
    assert_eq!((panned.x, panned.y), (zoomed.x + 10., zoomed.y - 5.));
    // ⌘0 fits again, and ⌘+ and ⌘− zoom, as the window's actions reach the focused drawing.
    cx.update(|window, cx| {
        let focus = figure.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    dispatch(crate::menus::ActualSize, cx);
    assert_eq!(canvas.read_with(cx, |c, _| c.view().unwrap()), fitted);
    dispatch(crate::menus::ZoomIn, cx);
    let zoom_in = (fitted.zoom * 1.25).min(MAX_ZOOM);
    assert_eq!(canvas.read_with(cx, |c, _| c.view().unwrap().zoom), zoom_in);
    dispatch(crate::menus::ZoomOut, cx);
    assert_eq!(
        canvas.read_with(cx, |c, _| c.view().unwrap().zoom),
        (zoom_in * 0.8).clamp(MIN_ZOOM, MAX_ZOOM)
    );
}

#[gpui::test]
fn a_background_tab_fits_when_first_shown(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&["glyph"], cx));
    let first = f.file("a.glyph", FLOW);
    let second = f.file("b.glyph", FLOW);
    let (view, cx, _tx) = open(cx, &f.home, vec![first, second]);
    // The second file is active; the first has not been shown yet.
    assert_eq!(view.read_with(cx, |this, _| this.active), Some(1));
    view.update_in(cx, |this, window, cx| this.activate(0, window, cx));
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    let canvas = figure.read_with(cx, |f, _| f.canvas().cloned()).unwrap();
    wait_figure("the canvas to fit", cx, |cx| {
        cx.update(|window, _| window.refresh());
        canvas.read_with(cx, |c, _| c.view().is_some())
    });
    let (diagram, size) = canvas.read_with(cx, |c, _| c.sizes());
    assert!(size.0 > 0. && size.1 > 0.);
    assert_eq!(
        canvas.read_with(cx, |c, _| c.view().unwrap()),
        View::fit(diagram, size)
    );
}

#[gpui::test]
fn typing_redraws_after_the_pause_and_undo_draws_the_old_text(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.glyph", FLOW);
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    let renders = figure.read_with(cx, |f, _| f.render_count());
    assert_eq!(renders, 1);
    type_text(&view, "flowchart TD\n", cx);
    // Nothing is asked for before the pause.
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), renders);
    assert!(!drawn(&figure, cx));
    cx.executor()
        .advance_clock(crate::editors::blocks::diagram::DEBOUNCE);
    wait_figure("the new drawing", cx, |cx| drawn(&figure, cx));
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), renders + 1);
    // Undo puts the old text back, and its drawing is the cached one.
    let editor = active_editor(&view, cx);
    cx.update(|window, cx| {
        // ⌘Z with the focus in the drawing reaches the source's history.
        let focus = figure.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    });
    dispatch(gpui_component::input::Undo, cx);
    assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)).as_bytes(), FLOW);
    cx.executor()
        .advance_clock(crate::editors::blocks::diagram::DEBOUNCE);
    wait_figure("the old drawing", cx, |cx| drawn(&figure, cx));
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), renders + 1);
}

#[gpui::test]
fn the_file_changing_on_disk_redraws(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.glyph", FLOW);
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    let editor = active_editor(&view, cx);
    cx.update(|window, cx| {
        editor.update(cx, |e, cx| {
            e.reload("flowchart TD\n  X --> Y\n".into(), window, cx)
        })
    });
    cx.executor()
        .advance_clock(crate::editors::blocks::diagram::DEBOUNCE);
    wait_figure("the new drawing", cx, |cx| drawn(&figure, cx));
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), 2);
}

#[gpui::test]
fn a_source_with_an_error_shows_the_message_and_never_writes(cx: &mut TestAppContext) {
    for (text, message) in [
        (
            "flowchart LR\n  error\n",
            "Parse error on line 1: flowchart LR",
        ),
        (
            "journey\n  title Day\n",
            "Margin can't draw journey diagrams.",
        ),
        (
            "flowchart LR\n  slow\n",
            "This diagram took longer than 5 seconds to draw.",
        ),
    ] {
        let f = Fixture::new();
        let (view, cx, path) = open_glyph(cx, &f, "bad.glyph", text.as_bytes());
        let figure = figure_of(&view, cx);
        wait_figure("the message", cx, |cx| {
            figure.read_with(cx, |f, _| f.message().is_some())
        });
        assert_eq!(
            figure.read_with(cx, |f, _| f.message().map(str::to_string)),
            Some(message.into())
        );
        let editor = active_editor(&view, cx);
        assert!(!editor.read_with(cx, |e, _| e.is_dirty()));
        assert_eq!(
            editor.read_with(cx, |e, _| e.view_mode()),
            Some(ViewMode::Rendered)
        );
        assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
        // Source opens the text for editing.
        dispatch(ToggleSource, cx);
        assert_eq!(
            editor.read_with(cx, |e, _| e.view_mode()),
            Some(ViewMode::Source)
        );
        assert_eq!(std::fs::read(&path).unwrap(), text.as_bytes());
    }
}

#[gpui::test]
fn opening_and_saving_without_an_edit_keeps_every_byte(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let bytes = "flowchart LR\r\n  A[Café ünï] --> B[日本]   \r\n  B --> C  ".as_bytes();
    let (view, cx, path) = open_glyph(cx, &f, "bytes.glyph", bytes);
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    assert!(!active_editor(&view, cx).read_with(cx, |e, _| e.is_dirty()));
    dispatch(Save, cx);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert!(!active_editor(&view, cx).read_with(cx, |e, _| e.is_dirty()));
}

#[gpui::test]
fn a_new_theme_draws_the_diagram_again(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let (view, cx, _) = open_glyph(cx, &f, "a.glyph", FLOW);
    let figure = figure_of(&view, cx);
    wait_figure("the drawing", cx, |cx| drawn(&figure, cx));
    assert_eq!(figure.read_with(cx, |f, _| f.render_count()), 1);
    cx.update(|window, cx| {
        theme::apply(theme::Appearance::Dark, cx);
        window.refresh();
    });
    wait_figure("the dark drawing", cx, |cx| {
        figure.read_with(cx, |f, _| f.render_count()) == 2 && drawn(&figure, cx)
    });
}
