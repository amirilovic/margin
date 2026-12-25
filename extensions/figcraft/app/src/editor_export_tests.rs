//! PNG, SVG, PDF and HTML exports through `FigcraftEditor::export` and `export_job`.

use figcraft_engine::Session;
use figcraft_engine::cmd::file::export_area;
use margin_editor::{Editor, FileInfo, MarginFiles};
use serde_json::{Value, json};

use super::*;

/// A session on a new board (`board`) or design file, and the editor opened on its bytes.
struct Fixture {
    editor: FigcraftEditor,
}

impl Fixture {
    fn new(board: bool) -> Self {
        let mut session = Session::empty();
        if board {
            session
                .execute("file.newBoard", &json!({"name": "Board"}))
                .unwrap();
        } else {
            session
                .execute("file.new", &json!({"name": "Design"}))
                .unwrap();
        }
        let bytes = FileSnapshot::of(session.ds().unwrap()).encode().unwrap();
        let ctx = egui::Context::default();
        let mut editor = FigcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
        let file = FileInfo {
            name: "plan.figcraft".into(),
            ..FileInfo::default()
        };
        editor.open(&file, bytes).unwrap();
        Self { editor }
    }

    fn run(&self, command: &str, params: Value) -> Value {
        let mut app = self.editor.app.borrow_mut();
        app.session.execute(command, &params).unwrap()
    }

    fn make(&self, command: &str, params: Value) -> u64 {
        self.run(command, params)["id"].as_u64().unwrap()
    }

    fn sticky(&self, text: &str, x: f64) -> u64 {
        self.make("board.sticky", json!({"x": x, "y": 0, "text": text}))
    }

    fn select(&self, ids: &[u64]) {
        self.run("select.set", json!({ "ids": ids }));
    }

    fn export(&mut self, format: &str) -> margin_editor::Exported {
        self.editor.export(format).unwrap()
    }

    /// The area of `ids` as an export covers it.
    fn area(&self, ids: &[u64]) -> (f64, f64) {
        let app = self.editor.app.borrow();
        let doc = &app.session.ds().unwrap().doc;
        let ids: Vec<_> = ids.iter().map(|i| figcraft_doc::NodeId(*i)).collect();
        let area = export_area(doc, &ids, &figcraft_doc::ExportSetting::default()).unwrap();
        (area.width(), area.height())
    }

    fn page_children(&self) -> Vec<u64> {
        let app = self.editor.app.borrow();
        let ds = app.session.ds().unwrap();
        let page = app.session.page().unwrap();
        ds.doc
            .node(page)
            .unwrap()
            .children
            .iter()
            .map(|i| i.0)
            .collect()
    }
}

fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let word = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
    (word(16), word(20))
}

fn svg(exported: &margin_editor::Exported) -> String {
    String::from_utf8(exported.bytes.clone()).unwrap()
}

fn paths(svg: &str) -> usize {
    svg.matches("<path").count()
}

/// The `width` attribute of the SVG's root element.
fn svg_width(svg: &str) -> f64 {
    let at = svg.find("width=\"").unwrap() + 7;
    svg[at..].split('"').next().unwrap().parse().unwrap()
}

fn pdf_pages(bytes: &[u8]) -> usize {
    let text = String::from_utf8_lossy(bytes);
    text.matches("/Type /Page\n").count()
        + text.matches("/Type /Page ").count()
        + text.matches("/Type/Page/").count()
        + text.matches("/Type /Page>").count()
        + text.matches("/Type/Page>").count()
}

#[test]
fn the_manifest_lists_png_svg_pdf_and_html_in_that_order() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let editor = &manifest["contributes"]["fileEditors"][0];
    let exports: Vec<(&str, &str, &str, &str)> = editor["exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["id"].as_str().unwrap(),
                e["label"].as_str().unwrap(),
                e["extension"].as_str().unwrap(),
                e["mediaType"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        exports,
        vec![
            ("png", "PNG image", "png", "image/png"),
            ("svg", "SVG", "svg", "image/svg+xml"),
            ("pdf", "PDF", "pdf", "application/pdf"),
            ("html", "Web page", "html", "text/html"),
        ]
    );
    let cargo = include_str!("../../Cargo.toml");
    let version = manifest["version"].as_str().unwrap();
    assert!(cargo.contains(&format!("version = \"{version}\"")));
}

#[test]
fn the_selected_stickies_are_the_whole_export() {
    let mut fx = Fixture::new(true);
    let a = fx.sticky("Alpha", 0.0);
    let b = fx.sticky("Beta", 400.0);
    let c = fx.sticky("Gamma", 2000.0);
    fx.select(&[a, b]);
    let (w, h) = fx.area(&[a, b]);
    let (all_w, _) = fx.area(&[a, b, c]);
    assert!(all_w > w + 500.0);

    let png = fx.export("png");
    let (pw, ph) = png_size(&png.bytes);
    assert_eq!(
        (f64::from(pw), f64::from(ph)),
        ((w * 2.0).ceil(), (h * 2.0).ceil())
    );

    let two = svg(&fx.export("svg"));
    assert!(
        (svg_width(&two) - w).abs() < 1.0,
        "{} vs {w}",
        svg_width(&two)
    );
    fx.select(&[a]);
    let one_a = paths(&svg(&fx.export("svg")));
    fx.select(&[b]);
    let one_b = paths(&svg(&fx.export("svg")));
    fx.select(&[c]);
    let one_c = paths(&svg(&fx.export("svg")));
    assert!(one_a > 0 && one_c > 0);
    assert_eq!(
        paths(&two),
        one_a + one_b,
        "the third sticky's outlines are not in it"
    );

    fx.select(&[a, b]);
    let pdf = fx.export("pdf").bytes;
    assert!(pdf.starts_with(b"%PDF"));
    fx.select(&[a, b, c]);
    assert!(fx.export("pdf").bytes.len() != pdf.len());
}

#[test]
fn nothing_selected_exports_the_current_page_and_no_other() {
    let mut fx = Fixture::new(true);
    let a = fx.sticky("Alpha", 0.0);
    let b = fx.sticky("Beta", 400.0);
    fx.select(&[]);
    let first_page = svg(&fx.export("svg"));
    let (w, _) = fx.area(&[a, b]);
    assert!((svg_width(&first_page) - w).abs() < 1.0);
    let both = paths(&first_page);

    fx.run("page.add", json!({"name": "Second"}));
    fx.run("page.select", json!({"index": 1}));
    let d = fx.sticky("Delta", 0.0);
    fx.select(&[]);
    let (dw, _) = fx.area(&[d]);
    let second = svg(&fx.export("svg"));
    assert!(
        (svg_width(&second) - dw).abs() < 1.0,
        "{} vs {dw}",
        svg_width(&second)
    );
    assert!(paths(&second) < both);
    assert_eq!(fx.page_children(), vec![d]);

    fx.run("page.select", json!({"index": 0}));
    assert_eq!(svg(&fx.export("svg")), first_page);
}

#[test]
fn an_export_has_unsaved_edits_and_changes_nothing() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.editor.app.borrow_mut().session.docs[0].mark_saved();
    assert!(!fx.editor.is_dirty());
    fx.select(&[]);
    let before = fx.export("svg");
    assert!(!fx.editor.is_dirty(), "an export does not dirty the file");

    fx.sticky("Beta", 400.0);
    assert!(fx.editor.is_dirty());
    let after = fx.export("svg");
    assert_ne!(before.bytes, after.bytes, "the edit is in the export");
    assert!(fx.editor.is_dirty());
    assert!(!fx.editor.take_save_request());
    fx.run("edit.undo", json!({}));
    assert_eq!(
        fx.export("svg").bytes,
        before.bytes,
        "undo still undoes the edit"
    );
}

#[test]
fn svg_text_is_outlined() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.select(&[]);
    let out = svg(&fx.export("svg"));
    assert!(!out.contains("<text"));
    assert!(paths(&out) > 0);
}

#[test]
fn the_same_board_exports_to_the_same_bytes() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.select(&[]);
    for format in ["png", "svg", "pdf"] {
        let job = fx.editor.export_job(format).unwrap().unwrap();
        let once = job().unwrap();
        assert_eq!(once.bytes, fx.export(format).bytes, "{format}");
        assert_eq!(once.warnings, fx.export(format).warnings, "{format}");
    }
}

#[test]
fn a_very_wide_board_is_cut_to_the_size_limit_with_one_warning() {
    let mut fx = Fixture::new(true);
    fx.make(
        "board.shape",
        json!({"x": 0, "y": 0, "width": 9000, "height": 100}),
    );
    fx.select(&[]);
    let png = fx.export("png");
    let (w, _) = png_size(&png.bytes);
    assert!(w <= 16_384 && w > 16_000, "{w}");
    assert_eq!(png.warnings.len(), 1, "{:?}", png.warnings);
    assert!(png.warnings[0].contains("1.82x"), "{}", png.warnings[0]);
    assert!(fx.export("svg").warnings.is_empty());
}

#[test]
fn each_frame_of_a_design_page_is_a_pdf_page_and_a_board_page_is_one() {
    let mut fx = Fixture::new(false);
    for x in [0, 500, 1000] {
        fx.make(
            "frame.create",
            json!({"x": x, "y": 0, "width": 400, "height": 300}),
        );
    }
    fx.select(&[]);
    assert_eq!(pdf_pages(&fx.export("pdf").bytes), 3);

    let mut board = Fixture::new(true);
    board.sticky("Alpha", 0.0);
    board.sticky("Beta", 400.0);
    board.make(
        "board.shape",
        json!({"x": 0, "y": 500, "width": 100, "height": 100}),
    );
    board.select(&[]);
    let b = board.export("pdf").bytes;
    assert_eq!(pdf_pages(&b), 1);
}

#[test]
fn a_font_the_mac_lacks_is_named_in_every_format() {
    let mut fx = Fixture::new(true);
    fx.make(
        "text.create",
        json!({"text": "Hello", "x": 0, "y": 0, "props": {"fontFamily": "Margin Missing Font Test"}}),
    );
    fx.select(&[]);
    for format in ["png", "svg", "pdf"] {
        let warnings = fx.export(format).warnings;
        assert_eq!(warnings.len(), 1, "{format}: {warnings:?}");
        assert!(warnings[0].contains("Margin Missing Font Test"), "{format}");
    }
}

#[test]
fn nothing_visible_is_nothing_to_export() {
    let mut fx = Fixture::new(true);
    assert_eq!(fx.editor.export("png").unwrap_err(), "nothing to export");
    let a = fx.sticky("Alpha", 0.0);
    fx.run(
        "object.toggleVisible",
        json!({"ids": [a], "visible": false}),
    );
    fx.select(&[a]);
    for format in ["png", "svg", "pdf"] {
        assert_eq!(
            fx.editor.export(format).unwrap_err(),
            "nothing to export",
            "{format}"
        );
    }
}

#[test]
fn another_format_is_refused() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    assert!(fx.editor.export("docx").is_err());
}

fn html(exported: &margin_editor::Exported) -> String {
    String::from_utf8(exported.bytes.clone()).unwrap()
}

/// The `<template>` tags of an HTML export, as their opening tags.
fn templates(html: &str) -> Vec<&str> {
    html.match_indices("<template ")
        .map(|(at, _)| &html[at..at + html[at..].find('>').unwrap()])
        .collect()
}

impl Fixture {
    fn selected(&self) -> Vec<u64> {
        let app = self.editor.app.borrow();
        let mut ids: Vec<u64> = app
            .session
            .ds()
            .unwrap()
            .selection
            .iter()
            .map(|i| i.0)
            .collect();
        ids.sort();
        ids
    }

    fn page_id(&self) -> u64 {
        let app = self.editor.app.borrow();
        app.session.page().unwrap().0
    }

    fn add_page(&self, name: &str) -> u64 {
        self.run("page.add", json!({ "name": name }))["id"]
            .as_u64()
            .unwrap()
    }

    fn go_to(&self, page: u64) {
        self.run("page.select", json!({ "id": page }));
    }
}

#[test]
fn html_has_one_template_per_page_and_none_for_a_divider() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    let second = fx.add_page("Second");
    fx.sticky("Beta", 0.0);
    fx.add_page("-");
    let first = fx.page_id();
    assert_eq!(first, second);
    let out = html(&fx.export("html"));
    let tags = templates(&out);
    assert_eq!(tags.len(), 2, "{tags:?}");
    assert!(tags[0].contains("data-name=\"Page 1\""));
    assert!(tags[1].contains("data-name=\"Second\""));
    assert!(!tags[0].contains("data-start"));
    assert!(tags[1].contains("data-start"), "opens on the current page");
}

#[test]
fn one_page_is_one_template() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    let out = html(&fx.export("html"));
    assert_eq!(templates(&out).len(), 1);
    assert!(out.starts_with("<!doctype html>"));
    assert!(out.contains("<head><meta charset"));
}

#[test]
fn html_names_the_script_hash_and_has_no_other_script_or_handler() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    let exported = fx.export("html");
    let out = html(&exported);
    assert_eq!(out.matches("<script").count(), 1);
    let from = out.find("<script>").unwrap() + "<script>".len();
    let to = out.find("</script>").unwrap();
    assert_eq!(
        exported.script_hashes,
        vec![margin_editor::script_hash(&out[from..to])]
    );
    for attribute in ["src=\"http", "href=\"http", "src='http", "href='http"] {
        assert!(!out.contains(attribute), "{attribute}");
    }
    assert!(!out.contains("<link"));
    for handler in [" onclick=", " onload=", " onerror="] {
        assert!(!out.contains(handler), "{handler}");
    }
}

#[test]
fn html_text_is_outlined_and_markup_in_it_is_not_markup() {
    let mut fx = Fixture::new(true);
    fx.sticky("<script>alert(1)</script> onload=x", 0.0);
    let exported = fx.export("html");
    let out = html(&exported);
    assert!(!out.contains("<text"));
    assert!(!out.contains("alert(1)"));
    assert_eq!(out.matches("<script").count(), 1);
    assert!(paths(&out) > 0);
}

#[test]
fn html_is_the_whole_file_whatever_is_selected_and_changes_nothing() {
    let mut fx = Fixture::new(true);
    let a = fx.sticky("Alpha", 0.0);
    fx.sticky("Beta", 400.0);
    let first = fx.page_id();
    fx.add_page("Second");
    fx.sticky("Gamma", 0.0);
    fx.go_to(first);
    fx.select(&[a]);
    let before = (fx.page_id(), fx.selected());
    assert_eq!(before.1, vec![a]);
    let whole = html(&fx.export("html"));
    assert_eq!(templates(&whole).len(), 2);
    assert_eq!(
        whole.matches("<svg").count(),
        2,
        "both pages, not the selection"
    );
    assert_eq!((fx.page_id(), fx.selected()), before);
    fx.select(&[]);
    assert_eq!(
        html(&fx.export("html")),
        whole,
        "the selection does not matter"
    );
}

#[test]
fn html_has_unsaved_edits_and_leaves_the_tab_dirty() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.editor.app.borrow_mut().session.docs[0].mark_saved();
    let one = html(&fx.export("html"));
    assert!(!fx.editor.is_dirty(), "an export does not dirty the file");
    fx.sticky("Beta", 400.0);
    assert!(fx.editor.is_dirty());
    let two = html(&fx.export("html"));
    assert!(paths(&two) > paths(&one), "the new sticky is in the export");
    assert!(fx.editor.is_dirty());
    assert!(!fx.editor.take_save_request());
}

#[test]
fn an_empty_page_is_empty_in_the_html_and_warned_about() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.add_page("Blank");
    let exported = fx.export("html");
    // The sticky's font may or may not be installed, so look only at the empty-page warnings.
    let empty: Vec<_> = exported
        .warnings
        .iter()
        .filter(|w| w.contains("is empty"))
        .collect();
    assert_eq!(empty, vec!["The page Blank is empty."]);
    let out = html(&exported);
    let tags = templates(&out);
    assert_eq!(tags.len(), 2);
    let blank = out.find("data-name=\"Blank\"").unwrap();
    let rest = &out[blank..];
    let end = rest.find("</template>").unwrap();
    assert!(!rest[..end].contains("<svg"));
    assert!(out.contains("This page is empty."));
}

#[test]
fn a_file_with_nothing_on_any_page_is_nothing_to_export() {
    let mut fx = Fixture::new(true);
    assert_eq!(fx.editor.export("html").unwrap_err(), "nothing to export");
}

#[test]
fn page_names_are_escaped_in_the_html() {
    let mut fx = Fixture::new(true);
    fx.sticky("Alpha", 0.0);
    fx.add_page("A \"B\" <i>&");
    fx.sticky("Beta", 0.0);
    let out = html(&fx.export("html"));
    assert!(out.contains("data-name=\"A &quot;B&quot; &lt;i&gt;&amp;\""));
    assert!(!out.contains("<i>"));
}

#[test]
fn a_missing_font_is_named_once_in_the_html() {
    let mut fx = Fixture::new(true);
    fx.make(
        "text.create",
        json!({"text": "Hello", "x": 0, "y": 0, "props": {"fontFamily": "Margin Missing Font Test"}}),
    );
    let warnings = fx.export("html").warnings;
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Margin Missing Font Test"));
}

/// The large board of the web page export's checks: the retrospective template, 200 stickies and
/// one photo per file in `MARGIN_RICH_PHOTOS` (JPEGs, 3000 px, made with `sips`). It writes the
/// board to `MARGIN_RICH_OUT` for `margin export`, and checks that the HTML export of it takes
/// under 10 s. Run it by hand:
/// `MARGIN_RICH_PHOTOS=<dir> MARGIN_RICH_OUT=<file> cargo test rich_board -- --ignored`
#[test]
#[ignore = "needs photos in MARGIN_RICH_PHOTOS and a file name in MARGIN_RICH_OUT"]
fn rich_board_exports_in_under_ten_seconds() {
    use base64::Engine as _;
    let photos = std::env::var("MARGIN_RICH_PHOTOS").unwrap();
    let out = std::env::var("MARGIN_RICH_OUT").unwrap();
    let mut files: Vec<_> = std::fs::read_dir(photos)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg"))
        .collect();
    files.sort();
    assert!(files.len() >= 12, "12 photos needed");
    let fx = Fixture::new(true);
    fx.run(
        "board.template",
        json!({"name": "retrospective", "x": 0, "y": 0}),
    );
    for i in 0..200 {
        let (col, row) = (i % 20, i / 20);
        fx.run(
            "board.sticky",
            json!({"x": 1200 + col * 260, "y": row * 260, "text": format!("Note {i}")}),
        );
    }
    for (i, file) in files.iter().take(12).enumerate() {
        let data = base64::engine::general_purpose::STANDARD.encode(std::fs::read(file).unwrap());
        fx.run(
            "image.place",
            json!({"data": data, "x": (i % 4) * 700, "y": 2700 + (i / 4) * 500, "width": 640, "height": 440}),
        );
    }
    let bytes = {
        let app = fx.editor.app.borrow();
        FileSnapshot::of(app.session.ds().unwrap())
            .encode()
            .unwrap()
    };
    std::fs::write(out, bytes).unwrap();
    let mut fx = fx;
    let started = std::time::Instant::now();
    let exported = fx.export("html");
    let took = started.elapsed();
    eprintln!("{} bytes in {took:?}", exported.bytes.len());
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
}
