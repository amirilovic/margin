//! PDF, web page and PNG exports through `DeckcraftEditor::export` and `export_job`.

use std::io::Read;

use deckcraft_engine::Session;
use deckcraft_engine::model::{MediaClip, Shape, ShapeId, ShapeKind};
use margin_editor::{Editor, FileInfo, MarginFiles};
use serde_json::{Value, json};

use super::*;

const MISSING_FONT: &str = "Margin Missing Font Test";

/// A new deck of `slides` slides, each titled "Slide N" with the notes "Notes N".
fn deck(slides: usize) -> Session {
    let mut session = Session::new();
    session.execute("file.new", &json!({})).unwrap();
    for n in 1..slides {
        session
            .execute(
                "slide.new",
                &json!({"layout": "titleAndContent", "title": format!("Slide {}", n + 1), "body": "Point"}),
            )
            .unwrap();
    }
    for n in 0..slides {
        session
            .execute(
                "slide.notes",
                &json!({"index": n, "text": format!("Speaker words {}", n + 1)}),
            )
            .unwrap();
    }
    session
}

fn bytes_of(session: &Session) -> Vec<u8> {
    deckcraft_engine::cmd::file::save_bytes(&session.doc().unwrap().doc, "pptx").unwrap()
}

fn open(bytes: Vec<u8>) -> DeckcraftEditor {
    let ctx = egui::Context::default();
    let mut editor = DeckcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "plan.pptx".into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes).unwrap();
    editor
}

fn run(editor: &DeckcraftEditor, command: &str, params: Value) {
    editor
        .app
        .borrow_mut()
        .session
        .execute(command, &params)
        .unwrap();
}

fn slides(editor: &DeckcraftEditor) -> usize {
    editor.with_doc(|d| d.doc.slides.len()).unwrap()
}

/// A four-slide deck with slide 2 hidden.
fn four() -> DeckcraftEditor {
    let editor = open(bytes_of(&deck(4)));
    run(&editor, "slide.hide", json!({"index": 1, "hidden": true}));
    editor
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// The page boxes of a PDF, `[width, height]` each.
fn pages(pdf: &[u8]) -> Vec<[f64; 2]> {
    let text = String::from_utf8_lossy(pdf);
    let mut out = Vec::new();
    let mut rest = &text[..];
    while let Some(at) = rest.find("/MediaBox") {
        rest = &rest[at + 9..];
        let open = rest.find('[').unwrap();
        let close = rest.find(']').unwrap();
        let nums: Vec<f64> = rest[open + 1..close]
            .split_whitespace()
            .map(|n| n.parse().unwrap())
            .collect();
        out.push([nums[2] - nums[0], nums[3] - nums[1]]);
    }
    out
}

fn png_size(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
    (w, h)
}

fn zip_names(bytes: &[u8]) -> Vec<String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect()
}

#[test]
fn the_manifest_and_the_code_list_the_same_formats() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let listed = manifest["contributes"]["fileEditors"][0]["exports"]
        .as_array()
        .unwrap();
    let ids: Vec<&str> = listed.iter().map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "pdf",
            "pdf-notes",
            "pdf-hidden",
            "html",
            "html-hidden",
            "png",
            "png-all"
        ]
    );
    for id in &ids {
        assert!(crate::export::knows(id), "{id}");
    }
    use crate::export::*;
    for id in [PDF, PDF_NOTES, PDF_HIDDEN, HTML, HTML_HIDDEN, PNG, PNG_ALL] {
        assert!(ids.contains(&id), "{id} is not in the manifest");
    }
    assert!(!knows("svg"));
}

#[test]
fn a_pdf_has_a_page_per_visible_slide() {
    let mut editor = four();
    let pdf = editor.export("pdf").unwrap().bytes;
    assert_eq!(&pdf[..5], b"%PDF-");
    let boxes = pages(&pdf);
    assert_eq!(boxes.len(), 3, "{boxes:?}");
    let size = editor.with_doc(|d| d.doc.slide_size).unwrap();
    for b in &boxes {
        assert!(
            (b[0] / b[1] - size.width / size.height).abs() < 0.01,
            "{b:?}"
        );
    }
    assert_eq!(pages(&editor.export("pdf-hidden").unwrap().bytes).len(), 4);
}

#[test]
fn notes_are_only_in_the_notes_pdf() {
    let mut editor = four();
    for format in ["pdf", "pdf-hidden", "html", "html-hidden"] {
        let out = editor.export(format).unwrap();
        assert!(!contains(&out.bytes, "Speaker words"), "{format}");
    }
    let out = editor.export("pdf-notes").unwrap();
    // The PDF text is compressed, so the notes are checked by changing them:
    // only the notes pages change, and a different notes text changes them.
    let edit = |editor: &mut DeckcraftEditor, text: &str| {
        for n in 0..4 {
            run(editor, "slide.notes", json!({"index": n, "text": text}));
        }
    };
    let mut other = four();
    edit(&mut other, "Quite different notes text for this slide");
    assert_ne!(out.bytes, other.export("pdf-notes").unwrap().bytes);
    assert_eq!(
        editor.export("pdf").unwrap().bytes,
        other.export("pdf").unwrap().bytes
    );
    let boxes = pages(&out.bytes);
    assert_eq!(boxes.len(), 3);
    for b in &boxes {
        assert!(b[1] > b[0], "{b:?}");
    }
}

#[test]
fn the_web_page_is_one_script_and_a_picture_per_slide() {
    let mut editor = four();
    let out = editor.export("html").unwrap();
    let html = String::from_utf8(out.bytes).unwrap();
    assert_eq!(html.matches("<script").count(), 1);
    let start = html.find("<script>").unwrap() + 8;
    let end = html.find("</script>").unwrap();
    assert_eq!(
        out.script_hashes,
        vec![margin_editor::script_hash(&html[start..end])]
    );
    // Base64 has slashes, so look at the page without its pictures.
    let bare: String = html
        .split("base64,")
        .enumerate()
        .map(|(i, part)| {
            if i == 0 {
                part
            } else {
                part.split_once('"').map_or("", |(_, rest)| rest)
            }
        })
        .collect();
    assert!(!bare.contains("http:") && !bare.contains("https:") && !bare.contains("//"));
    let attrs = html.replace(&html[start..end], "");
    assert!(!attrs.contains(" on"), "an event attribute");
    assert_eq!(html.matches("src=\"data:image/png").count(), 3);
    let all = editor.export("html-hidden").unwrap();
    let html = String::from_utf8(all.bytes).unwrap();
    assert_eq!(html.matches("src=\"data:image/png").count(), 4);
}

#[test]
fn the_web_page_warns_about_what_it_cannot_play() {
    let mut session = deck(1);
    session.execute("slide.new", &json!({})).unwrap();
    let body = session
        .doc()
        .unwrap()
        .doc
        .slides
        .last()
        .and_then(|s| s.shapes.last())
        .map(|s| s.id.0)
        .unwrap();
    session
        .execute(
            "animation.add",
            &json!({"effect": "fade", "class": "entrance", "ids": [body]}),
        )
        .unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    session
        .execute("transition.set", &json!({"kind": "push", "duration": 1000}))
        .unwrap();
    session.execute("slide.new", &json!({})).unwrap();
    let mut editor = open(bytes_of(&session));
    assert_eq!(slides(&editor), 4);
    {
        let mut app = editor.app.borrow_mut();
        let doc = app.session.active_mut().unwrap();
        let state = std::sync::Arc::make_mut(&mut doc.doc);
        let slide = std::sync::Arc::make_mut(&mut state.slides[3]);
        slide.shapes.push(Shape {
            id: ShapeId(9000),
            kind: ShapeKind::Media(MediaClip {
                video: true,
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    let warnings: Vec<String> = editor
        .export("html")
        .unwrap()
        .warnings
        .into_iter()
        .filter(|w| !w.starts_with("The font "))
        .collect();
    assert_eq!(
        warnings,
        [
            "Slide 2 has animations. The web page shows each slide's final state.",
            "Slide 3 has a transition, which the web page leaves out.",
            "The video on slide 4 is shown as a still picture.",
        ]
    );
    let pdf = editor.export("pdf").unwrap();
    assert!(pdf.warnings.iter().all(|w| w.starts_with("The font ")));
}

#[test]
fn warnings_name_several_slides() {
    use crate::export::export;
    let mut session = deck(3);
    for i in 0..3 {
        session
            .execute("slide.hide", &json!({"index": i, "hidden": false}))
            .unwrap();
    }
    let mut doc = (*session.doc().unwrap().doc).clone();
    for i in [0usize, 1, 2] {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[i]);
        slide.transition = Some(Default::default());
        if let Some(t) = slide.transition.as_mut() {
            t.kind = "fade".into();
        }
    }
    let out = export(&doc, 0, "deck", "html").unwrap();
    // The default font may be missing on the machine that runs the test.
    let warnings: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| !w.starts_with("The font "))
        .collect();
    assert_eq!(
        warnings,
        ["Slides 1, 2 and 3 have transitions, which the web page leaves out."]
    );
}

#[test]
fn a_hidden_current_slide_exports_as_png_and_is_left_out_of_the_zip() {
    let mut editor = four();
    run(&editor, "slide.go", json!({"index": 1}));
    assert_eq!(editor.with_doc(|d| d.selection.slide), Some(1));
    let png = editor.export("png").unwrap().bytes;
    let size = editor.with_doc(|d| d.doc.slide_size).unwrap();
    let scale =
        deckcraft_engine::cmd::file::image_scale(&editor.with_doc(|d| d.doc.clone()).unwrap(), 2.0);
    let (w, h) = png_size(&png);
    assert_eq!(w, (size.width * scale).round() as u32);
    assert_eq!(h, (size.height * scale).round() as u32);
    let zip = editor.export("png-all").unwrap().bytes;
    assert_eq!(
        zip_names(&zip),
        ["Slide 1.png", "Slide 3.png", "Slide 4.png"]
    );
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let mut first = Vec::new();
    archive
        .by_index(0)
        .unwrap()
        .read_to_end(&mut first)
        .unwrap();
    assert_eq!(png_size(&first), (w, h));
}

#[test]
fn an_export_includes_unsaved_edits_and_changes_nothing() {
    let mut editor = open(bytes_of(&deck(2)));
    run(&editor, "slide.new", json!({}));
    assert!(editor.is_dirty());
    let undo = |e: &DeckcraftEditor| e.with_doc(|d| d.history.undo.len()).unwrap();
    let before = undo(&editor);
    assert!(before > 0);
    for format in [
        "pdf",
        "pdf-notes",
        "pdf-hidden",
        "html",
        "html-hidden",
        "png",
        "png-all",
    ] {
        editor.export(format).unwrap();
    }
    assert_eq!(pages(&editor.export("pdf").unwrap().bytes).len(), 3);
    assert!(editor.is_dirty());
    assert_eq!(undo(&editor), before);
    assert!(!editor.take_save_request());
}

#[test]
fn nothing_to_export_is_an_error() {
    let mut editor = open(bytes_of(&deck(2)));
    run(&editor, "slide.hide", json!({"index": 0, "hidden": true}));
    run(&editor, "slide.hide", json!({"index": 1, "hidden": true}));
    let hidden =
        "every slide is hidden, so there is nothing to export; choose a format with hidden slides";
    for format in ["pdf", "pdf-notes", "html", "png-all"] {
        assert_eq!(editor.export(format).unwrap_err(), hidden, "{format}");
    }
    for format in ["pdf-hidden", "html-hidden", "png"] {
        assert!(editor.export(format).is_ok(), "{format}");
    }
    let mut none = open(bytes_of(&deck(1)));
    {
        let mut app = none.app.borrow_mut();
        let doc = app.session.active_mut().unwrap();
        std::sync::Arc::make_mut(&mut doc.doc).slides.clear();
    }
    for format in [
        "pdf",
        "pdf-notes",
        "pdf-hidden",
        "html",
        "html-hidden",
        "png",
        "png-all",
    ] {
        assert_eq!(
            none.export(format).unwrap_err(),
            "the presentation has no slides",
            "{format}"
        );
    }
}

#[test]
fn a_bad_current_slide_is_an_error_not_slide_one() {
    let doc = (*four().with_doc(|d| d.doc.clone()).unwrap()).clone();
    assert_eq!(
        crate::export::export(&doc, 9, "deck", "png").unwrap_err(),
        "no current slide"
    );
}

#[test]
fn a_missing_font_is_one_warning_in_every_format() {
    let mut editor = open(bytes_of(&deck(2)));
    run(
        &editor,
        "insert.textBox",
        json!({"rect": [10, 10, 200, 50], "text": "Hello"}),
    );
    run(&editor, "text.exit", json!({}));
    run(&editor, "format.font", json!({"family": MISSING_FONT}));
    let want = format!("The font {MISSING_FONT} is not on this Mac, so a similar font was used.");
    for format in [
        "pdf",
        "pdf-notes",
        "pdf-hidden",
        "html",
        "html-hidden",
        "png",
        "png-all",
    ] {
        let out = editor.export(format).unwrap();
        let named: Vec<_> = out
            .warnings
            .iter()
            .filter(|w| w.contains(MISSING_FONT))
            .collect();
        assert_eq!(named, [&want], "{format}");
    }
}

#[test]
fn an_editor_that_did_not_open_cannot_export() {
    let ctx = egui::Context::default();
    let mut editor = DeckcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    assert!(editor.export("pdf").is_err());
    assert!(editor.export("svg").is_err());
}

#[test]
fn media_warnings_use_singular_and_plural_wording() {
    let mut doc = (*four().with_doc(|d| d.doc.clone()).unwrap()).clone();
    let mut add = |slide: usize, video: bool, id: u32| {
        let slide = std::sync::Arc::make_mut(&mut doc.slides[slide]);
        slide.shapes.push(Shape {
            id: ShapeId(id),
            kind: ShapeKind::Media(MediaClip {
                video,
                ..Default::default()
            }),
            ..Default::default()
        });
    };
    add(0, true, 9001);
    add(2, true, 9002);
    add(2, false, 9003);
    let out = crate::export::export(&doc, 0, "deck", "html-hidden").unwrap();
    let warnings: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| !w.starts_with("The font "))
        .collect();
    assert_eq!(
        warnings,
        [
            "The videos on slides 1 and 3 are shown as still pictures.",
            "The audio on slide 3 is left out.",
        ]
    );
}
