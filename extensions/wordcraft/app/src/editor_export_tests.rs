//! PDF, HTML and Markdown exports through `WordcraftEditor::export` and `export_job`.

use hayro_interpret::font::Glyph;
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache,
    InterpreterSettings, Paint, PathDrawMode, SoftMask, interpret_page,
};
use margin_editor::{Editor, Exported, FileInfo};
use wordcraft_doc::{Document, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

use super::*;

/// What the PDF reader found on one page.
#[derive(Default)]
struct PdfPage {
    text: String,
    images: usize,
    paths: usize,
}

#[derive(Default)]
struct Reader {
    page: PdfPage,
}

impl Device<'_> for Reader {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'_>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &kurbo::BezPath, _: kurbo::Affine, _: &Paint<'_>, _: &PathDrawMode) {
        self.page.paths += 1;
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode) {}
    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'_>,
        _: kurbo::Affine,
        _: kurbo::Affine,
        _: &Paint<'_>,
        mode: &GlyphDrawMode,
    ) {
        if matches!(mode, GlyphDrawMode::Stroke(_)) {
            return;
        }
        match glyph.as_unicode() {
            Some(BfString::Char(c)) => self.page.text.push(c),
            Some(BfString::String(s)) => self.page.text.push_str(&s),
            None => {}
        }
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: kurbo::Affine) {
        self.page.images += 1;
    }
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// Every page of `bytes` as hayro's interpreter reads it. The text is each glyph's `ToUnicode`
/// character with the spaces taken out, so a phrase is found whatever the font spaced it as.
fn read_pdf(bytes: &[u8]) -> Vec<PdfPage> {
    let pdf = Pdf::new(bytes.to_vec()).unwrap();
    let cache = InterpreterCache::new();
    pdf.pages()
        .iter()
        .map(|page| {
            let mut ctx = Context::new(
                kurbo::Affine::IDENTITY,
                kurbo::Rect::new(0.0, 0.0, 1.0, 1.0),
                &cache,
                pdf.xref(),
                InterpreterSettings::default(),
            );
            let mut reader = Reader::default();
            interpret_page(page, &mut ctx, &mut reader);
            let mut page = reader.page;
            page.text.retain(|c| !c.is_whitespace());
            page
        })
        .collect()
}

fn pdf_text(pages: &[PdfPage]) -> String {
    pages.iter().map(|p| p.text.as_str()).collect()
}

/// Typed text, each `\n` an Enter key press.
fn type_in(s: &mut Session, text: &str) {
    s.run(
        "text.insert",
        &json!({"text": text, "raw": true, "paragraphs": true}),
    )
    .unwrap();
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap()
}

fn to_end(s: &mut Session) {
    let path = s.doc.para_paths(StoryRef::Body).pop().unwrap();
    let off = s.doc.para(StoryRef::Body, &path).unwrap().len();
    s.sel = Selection::caret(Pos {
        story: StoryRef::Body,
        path,
        off,
    });
}

fn to_start(s: &mut Session) {
    s.sel = Selection::caret(s.doc.start_of(StoryRef::Body));
}

fn paragraph(s: &mut Session, style: &str, text: &str) {
    run(s, "para.style", json!({ "style": style }));
    type_in(s, text);
    type_in(s, "\n");
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A PNG: WordCraft's own page image of a document that says "Picture".
fn png() -> Vec<u8> {
    let mut s = Session::new(Document::new());
    type_in(&mut s, "Picture");
    let opts = wordcraft_engine::cmd::file::export_options(&s, &json!({}));
    wordcraft_engine::io::save_bytes_opts("picture.png", &s.doc, &opts).unwrap()
}

const LINK: &str = "https://example.com/fixture";

/// The fixture document: a header and a footer with a PAGE field, three pages split by page
/// breaks, headings at levels 1 and 2, a bulleted and a numbered list, a table, a link and a
/// picture. Made with the engine's commands.
fn fixture() -> Session {
    let mut s = Session::new(Document::new());
    let doc = s.normal_document();
    s.set_document(doc);
    run(&mut s, "insert.header", json!({"text": "Fixture header"}));
    to_start(&mut s);
    run(&mut s, "insert.footer", json!({"text": " Fixture footer"}));
    run(&mut s, "insert.pageField", json!({}));
    to_start(&mut s);

    paragraph(&mut s, "Heading 1", "Chapter One");
    paragraph(&mut s, "Normal", "The opening paragraph.");
    run(&mut s, "para.bullets", json!({}));
    type_in(&mut s, "Apple\nBanana\n");
    run(&mut s, "para.bullets", json!({"off": true}));
    run(&mut s, "para.numbering", json!({}));
    type_in(&mut s, "First\nSecond\n");
    run(&mut s, "para.numbering", json!({"off": true}));
    paragraph(&mut s, "Heading 2", "Section 1.1");
    run(&mut s, "para.style", json!({"style": "Normal"}));
    type_in(&mut s, "See ");
    run(
        &mut s,
        "insert.link",
        json!({"url": LINK, "text": "the fixture site"}),
    );
    type_in(&mut s, " for more.\n");
    run(
        &mut s,
        "insert.picture",
        json!({"data": base64(&png()), "width": 120, "alt": "A picture"}),
    );
    type_in(&mut s, "\n");

    let table = run(&mut s, "insert.table", json!({"rows": 2, "cols": 2}));
    let table = table["table"][0].as_u64().unwrap() as u32;
    for (row, cells) in [["Name", "Qty"], ["Pear", "3"]].iter().enumerate() {
        for (col, text) in cells.iter().enumerate() {
            let at = Pos {
                story: StoryRef::Body,
                path: wordcraft_doc::Path(vec![table, row as u32, col as u32, 0]),
                off: 0,
            };
            s.doc
                .insert_text(&at, text, &wordcraft_doc::CharProps::default())
                .unwrap();
        }
    }
    to_end(&mut s);
    run(&mut s, "insert.pageBreak", json!({}));
    paragraph(&mut s, "Normal", "Second page text.");
    run(&mut s, "insert.pageBreak", json!({}));
    type_in(&mut s, "Third page text.");
    s
}

/// A document with one tracked insertion, one tracked deletion and one comment.
fn reviewed() -> Session {
    let mut s = Session::new(Document::new());
    let doc = s.normal_document();
    s.set_document(doc);
    type_in(&mut s, "Keep this. GONEWORDS stays out. ");
    run(&mut s, "review.trackChanges", json!({"value": true}));
    let at = |off| Pos::body(0, off);
    let start = "Keep this. ".len();
    s.sel = Selection {
        anchor: at(start),
        focus: at(start + "GONEWORDS".len()),
    };
    run(&mut s, "text.delete", json!({}));
    to_end(&mut s);
    type_in(&mut s, "NEWWORDS arrive.");
    s.sel = Selection {
        anchor: at(0),
        focus: at(4),
    };
    run(&mut s, "review.newComment", json!({"text": "COMMENTNOTE"}));
    run(&mut s, "review.trackChanges", json!({"value": false}));
    s
}

/// An editor open on `session`'s document as a saved `.docx`, then edited without saving.
fn editor_on(session: &Session) -> WordcraftEditor {
    let opts = wordcraft_engine::cmd::file::export_options(session, &json!({}));
    let bytes = wordcraft_engine::io::save_bytes_opts("fixture.docx", &session.doc, &opts).unwrap();
    let ctx = egui::Context::default();
    let mut editor = WordcraftEditor::new(&ctx, margin_editor::MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "fixture.docx".into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes).unwrap();
    editor
}

/// What an export must leave alone: the dirty flag, the undo stack and the revision.
fn state(editor: &WordcraftEditor) -> (bool, usize, u64) {
    let app = editor.app.borrow();
    (
        app.session.dirty,
        app.session.undo_depth(),
        app.session.rev(),
    )
}

fn unsaved_edit(editor: &mut WordcraftEditor) {
    let mut app = editor.app.borrow_mut();
    to_start(&mut app.session);
    type_in(&mut app.session, "UNSAVEDEDIT ");
}

fn markup(editor: &WordcraftEditor, on: bool) {
    editor.app.borrow_mut().session.view.show_markup = on;
}

fn text_of(exported: &Exported) -> String {
    String::from_utf8(exported.bytes.clone()).unwrap()
}

#[test]
fn the_manifest_lists_pdf_html_and_markdown_in_that_order() {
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
            ("pdf", "PDF", "pdf", "application/pdf"),
            ("html", "Web page", "html", "text/html"),
            ("md", "Markdown", "md", "text/markdown"),
        ]
    );
    let cargo = include_str!("../../Cargo.toml");
    let version = manifest["version"].as_str().unwrap();
    assert_eq!(version, "0.22.3");
    assert!(cargo.contains(&format!("version = \"{version}\"")));
}

#[test]
fn s1_the_pdf_has_wordcrafts_pages_header_footer_table_and_picture() {
    let mut editor = editor_on(&fixture());
    unsaved_edit(&mut editor);
    markup(&editor, false);
    let before = state(&editor);
    let expected = editor
        .app
        .borrow()
        .session
        .export_layout_with(false)
        .pages
        .len();
    assert!(expected >= 3, "the fixture has {expected} pages");

    let exported = editor.export("pdf").unwrap();
    assert_eq!(state(&editor), before, "the export changed the session");
    assert!(before.0, "the edit is unsaved");
    assert!(exported.bytes.starts_with(b"%PDF"));

    let pages = read_pdf(&exported.bytes);
    assert_eq!(pages.len(), expected);
    for (i, page) in pages.iter().enumerate() {
        assert!(page.text.contains("Fixtureheader"), "page {}", i + 1);
        assert!(page.text.contains("Fixturefooter"), "page {}", i + 1);
        assert!(
            page.text.contains(&format!("Fixtureheader{}", i + 1))
                || page.text.contains(&format!("Fixturefooter{}", i + 1)),
            "page {} has its number next to the header or footer text: {}",
            i + 1,
            page.text
        );
    }
    let all = pdf_text(&pages);
    assert!(all.contains("UNSAVEDEDIT"), "unsaved edits are in the PDF");
    assert!(all.contains("Name") && all.contains("Pear"), "the table");
    assert!(
        pages.iter().map(|p| p.images).sum::<usize>() >= 1,
        "the picture"
    );
    assert!(
        pages.iter().map(|p| p.paths).sum::<usize>() >= 1,
        "the table lines"
    );
    assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
}

/// A document with a picture 450 pt wide and a table of 8 columns, wider than a phone.
fn wide() -> Session {
    let mut s = fixture();
    to_start(&mut s);
    run(
        &mut s,
        "insert.picture",
        json!({"data": base64(&png()), "width": 450, "alt": "A wide picture"}),
    );
    type_in(&mut s, "\n");
    run(&mut s, "insert.table", json!({"rows": 2, "cols": 8}));
    s
}

#[test]
fn s4_the_web_page_has_a_small_screen_style_after_its_own() {
    let mut editor = editor_on(&wide());
    let html = text_of(&editor.export("html").unwrap());
    if let Ok(path) = std::env::var("WORDCRAFT_WIDE_HTML_OUT") {
        std::fs::write(path, &html).unwrap();
    }
    let head = &html[..html.find("</head>").unwrap()];
    let own = head.find("<style").unwrap();
    let small = head
        .rfind("<style>img{max-width:100%;height:auto}")
        .unwrap();
    assert!(
        small > own,
        "the small-screen style follows the page's own: {head}"
    );
    for rule in [
        "@media(max-width:48em){table{display:block;max-width:100%;overflow-x:auto}}",
        "pre{overflow-x:auto}",
        "body{overflow-wrap:break-word}",
    ] {
        assert!(head[small..].contains(rule), "{rule}");
    }
    assert_eq!(html.matches("img{max-width:100%").count(), 1);
    let img = html.find("<img ").unwrap();
    let tag = &html[img..img + html[img..].find('>').unwrap()];
    assert!(
        tag.contains("width=") && tag.contains("height="),
        "{tag:.300}"
    );
    assert!(tag.contains("600"), "450 pt is 600 px: {tag:.300}");
    assert_eq!(html.matches("<table").count(), 2);
}

#[test]
fn s2_the_web_page_has_the_structure_and_fetches_nothing() {
    let mut editor = editor_on(&fixture());
    unsaved_edit(&mut editor);
    let before = state(&editor);
    let exported = editor.export("html").unwrap();
    assert_eq!(state(&editor), before);
    let html = text_of(&exported);
    for needle in [
        "<h1",
        "<h2",
        "<ul",
        "<ol",
        "<table",
        "UNSAVEDEDIT",
        "Chapter One",
    ] {
        assert!(html.contains(needle), "{needle} in {html}");
    }
    assert!(html.contains(&format!("<a href=\"{LINK}\"")), "{html}");
    assert!(html.contains("<img src=\"data:"), "{html}");
    let lower = html.to_ascii_lowercase();
    assert!(!lower.contains("<script"));
    assert!(!lower.contains("<link"));
    assert!(!lower.contains("@import"));
    assert!(!lower.contains("content-security-policy"));
    for part in lower.split("url(").skip(1) {
        let target = part.trim_start_matches(['"', '\'', ' ']);
        assert!(
            target.starts_with("data:") || target.starts_with('#'),
            "a url() that is not inline: {target:.60}"
        );
    }
    for attr in ["src=\"", "src='"] {
        for part in lower.split(attr).skip(1) {
            assert!(!part.starts_with("http"), "a fetched src: {part:.60}");
        }
    }
    for part in lower.split(" on").skip(1) {
        let name: String = part
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        let after = &part[name.len()..];
        assert!(!after.starts_with('='), "an on{name} handler");
    }
}

#[test]
fn s3_the_markdown_has_the_text_and_warns_about_what_it_drops() {
    let mut editor = editor_on(&fixture());
    let before = state(&editor);
    let exported = editor.export("md").unwrap();
    assert_eq!(state(&editor), before);
    let md = text_of(&exported);
    assert!(md.lines().any(|l| l.starts_with("# Chapter One")), "{md}");
    assert!(md.lines().any(|l| l.starts_with("## Section 1.1")), "{md}");
    assert!(
        md.lines().any(|l| l.trim_start().starts_with("- Apple")),
        "{md}"
    );
    assert!(
        md.lines().any(|l| l.trim_start().starts_with("1. First")),
        "{md}"
    );
    assert!(md.contains(&format!("[the fixture site]({LINK})")), "{md}");
    assert!(md.contains("| Name"), "{md}");
    assert!(
        md.contains("| --- ") || md.contains("|---") || md.contains("| :--"),
        "{md}"
    );
    assert!(!md.contains("!["), "an image reference: {md}");
    assert_eq!(
        exported.warnings,
        vec![
            "1 picture was left out: Markdown keeps text only.".to_string(),
            "The header and footer were left out.".to_string(),
        ]
    );
}

#[test]
fn s4_show_markup_decides_what_the_three_formats_show() {
    let mut editor = editor_on(&reviewed());
    let before = state(&editor);

    markup(&editor, true);
    let pdf = editor.export("pdf").unwrap();
    let all = pdf_text(&read_pdf(&pdf.bytes));
    assert!(all.contains("GONEWORDS"), "the deleted text is marked");
    assert!(all.contains("NEWWORDS"));
    assert!(all.contains("COMMENTNOTE"), "the comment is shown");
    for format in ["html", "md"] {
        let exported = editor.export(format).unwrap();
        let text = text_of(&exported);
        assert!(text.contains("Keep this."), "{format}");
        assert!(text.contains("NEWWORDS"), "{format}");
        assert!(!text.contains("GONEWORDS"), "{format}: {text}");
        let comment = text.find("COMMENTNOTE");
        assert!(comment.is_some(), "{format}: {text}");
        assert!(comment > text.find("NEWWORDS"), "{format}: at the end");
        assert_eq!(
            exported.warnings,
            vec!["Tracked changes are written as the final text.".to_string()],
            "{format}"
        );
    }

    markup(&editor, false);
    let pdf = editor.export("pdf").unwrap();
    let all = pdf_text(&read_pdf(&pdf.bytes));
    assert!(!all.contains("GONEWORDS"), "the final text only");
    assert!(all.contains("NEWWORDS"));
    assert!(!all.contains("COMMENTNOTE"));
    for format in ["html", "md"] {
        let exported = editor.export(format).unwrap();
        let text = text_of(&exported);
        assert!(text.contains("NEWWORDS"), "{format}");
        assert!(!text.contains("GONEWORDS"), "{format}");
        assert!(!text.contains("COMMENTNOTE"), "{format}");
        assert!(
            exported.warnings.is_empty(),
            "{format}: {:?}",
            exported.warnings
        );
    }
    assert_eq!(state(&editor), before);
}

#[test]
fn an_unknown_format_and_a_broken_document_are_refused() {
    let mut editor = editor_on(&fixture());
    assert!(editor.export("png").is_err());
    assert!(editor.export_job("odt").is_some_and(|job| job.is_err()));
    editor.broken = true;
    let error = editor.export("pdf").unwrap_err();
    assert!(error.contains("did not open"), "{error}");
}

#[test]
fn the_job_runs_on_another_thread() {
    let mut editor = editor_on(&fixture());
    let job = editor.export_job("pdf").unwrap().unwrap();
    let exported = std::thread::spawn(job).join().unwrap().unwrap();
    assert!(exported.bytes.starts_with(b"%PDF"));
}
