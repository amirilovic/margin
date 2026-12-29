//! PNG, PDF and SVG exports through `VectorcraftEditor::export` and `export_job`.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio::encode_with_notes;

use super::*;

const FORMATS: [&str; 3] = ["png", "pdf", "svg"];

/// An artboard of 200 by 100 points with a red and a blue square, and a document setup that says
/// a white background.
const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100"><rect x="10" y="10" width="80" height="80" fill="#ff0000"/><rect x="110" y="10" width="80" height="80" fill="#0000ff"/></svg>"##;

fn editor(name: &str, bytes: &[u8]) -> VectorcraftEditor {
    let ctx = egui::Context::default();
    let mut editor = VectorcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: name.into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes.to_vec()).unwrap();
    editor
}

fn run(editor: &VectorcraftEditor, id: &str, params: Value) -> Value {
    editor.app.borrow_mut().run(id, params).unwrap()
}

fn doc(editor: &VectorcraftEditor) -> Arc<Document> {
    editor.app.borrow().session.active().unwrap().doc.clone()
}

/// A `.vectorcraft` file of two artboards: the red square on the first, a green one only on the
/// second.
fn two_artboards() -> Vec<u8> {
    let mut editor = editor("art.svg", SVG.as_bytes());
    run(
        &editor,
        "artboard.new",
        json!({"x": 300, "y": 0, "width": 120, "height": 90}),
    );
    run(
        &editor,
        "shape.rectangle",
        json!({"x": 310, "y": 10, "width": 40, "height": 40}),
    );
    run(&editor, "paint.setFill", json!({"color": "#00ff00"}));
    editor.name = "art.vectorcraft".into();
    editor.encode_doc().unwrap().0
}

fn png(exported: &margin_editor::Exported) -> image::RgbaImage {
    image::load_from_memory(&exported.bytes).unwrap().to_rgba8()
}

fn pages(exported: &margin_editor::Exported) -> usize {
    let pdf = hayro_syntax::Pdf::new(Arc::new(exported.bytes.clone())).unwrap();
    pdf.pages().len()
}

fn text(exported: &margin_editor::Exported) -> String {
    String::from_utf8(exported.bytes.clone()).unwrap()
}

#[test]
fn the_png_is_the_first_artboard_at_1x_with_nothing_behind_the_art() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let exported = editor.export("png").unwrap();
    assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
    let image = png(&exported);
    assert_eq!((image.width(), image.height()), (200, 100));
    assert_eq!(image.get_pixel(50, 50).0, [255, 0, 0, 255]);
    assert_eq!(image.get_pixel(150, 50).0, [0, 0, 255, 255]);
    assert_eq!(image.get_pixel(100, 50).0[3], 0, "no art, no background");
    // VectorCraft's own render of the artboard.
    let (bytes, _) = encode_with_notes(
        &doc(&editor),
        "png",
        &json!({"artboard": 0, "scale": 1, "background": "transparent"}),
    )
    .unwrap();
    assert_eq!(exported.bytes, bytes);
}

#[test]
fn a_white_background_in_the_document_setup_is_not_exported() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    run(
        &editor,
        "document.setup",
        json!({"backgroundContents": "white"}),
    );
    let image = png(&editor.export("png").unwrap());
    assert_eq!(image.get_pixel(100, 50).0[3], 0);
}

#[test]
fn the_formats_are_the_manifests_in_order_and_an_unknown_one_fails() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let ids: Vec<&str> = manifest["contributes"]["fileEditors"][0]["exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, FORMATS);
    let mut editor = editor("art.svg", SVG.as_bytes());
    assert!(editor.export("html").is_err());
    assert!(editor.export_job("html").unwrap().is_err());
    assert!(editor.export("").is_err());
}

#[test]
fn a_drawing_that_did_not_open_exports_nothing() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    assert!(
        editor
            .open(
                &FileInfo {
                    name: "bad.svg".into(),
                    ..FileInfo::default()
                },
                b"not a drawing".to_vec()
            )
            .is_err()
    );
    assert!(editor.broken);
    for format in FORMATS {
        let error = editor.export(format).unwrap_err();
        assert!(error.contains("did not open"), "{error}");
        assert!(editor.export_job(format).unwrap().is_err());
    }
}

#[test]
fn an_export_has_the_unsaved_edit_and_changes_nothing() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let left = {
        let app = editor.app.borrow();
        let state = app.session.active().unwrap();
        let mut found = None;
        state.doc.walk(|node| {
            let on_left = state
                .doc
                .bounds_of(&[node.id], true)
                .is_some_and(|b| b.x1 < 100.0);
            if node.path_data().is_some() && on_left {
                found = Some(node.id.0);
            }
        });
        found.unwrap()
    };
    run(&editor, "select.set", json!({"ids": [left]}));
    run(&editor, "paint.setFill", json!({"color": "#00ff00"}));
    assert!(editor.is_dirty());
    let history = editor.app.borrow().session.active().unwrap().history.step();
    for format in FORMATS {
        let exported = editor.export(format).unwrap();
        match format {
            "png" => assert_eq!(png(&exported).get_pixel(50, 50).0, [0, 255, 0, 255]),
            "svg" => assert!(text(&exported).to_lowercase().contains("#00ff00")),
            _ => assert_eq!(pages(&exported), 1),
        }
        assert!(editor.is_dirty(), "{format}");
        let now = editor.app.borrow().session.active().unwrap().history.step();
        assert_eq!(now, history, "{format}");
    }
    // The saved file is still the one the edit has not reached: an export is no save.
    assert!(editor.sent.is_empty());
}

#[test]
fn two_artboards_are_two_pdf_pages() {
    let mut editor = editor("art.vectorcraft", &two_artboards());
    assert_eq!(doc(&editor).artboards.len(), 2);
    let exported = editor.export("pdf").unwrap();
    assert_eq!(pages(&exported), 2);
    assert!(exported.warnings.is_empty(), "{:?}", exported.warnings);
}

#[test]
fn png_and_svg_hold_the_first_artboard_and_say_what_was_left_out() {
    let mut editor = editor("art.vectorcraft", &two_artboards());
    let name = doc(&editor).artboards[0].name.clone();
    let svg = editor.export("svg").unwrap();
    assert_eq!(
        svg.warnings,
        [format!(
            "The SVG holds the first artboard, {name}. 1 other artboard was left out."
        )]
    );
    let source = text(&svg);
    assert!(source.contains("viewBox=\"0 0 200 100\""), "{source}");
    assert!(!source.to_lowercase().contains("#00ff00"), "{source}");
    let exported = editor.export("png").unwrap();
    assert_eq!(
        exported.warnings,
        [format!(
            "The PNG holds the first artboard, {name}. 1 other artboard was left out."
        )]
    );
    let image = png(&exported);
    assert_eq!((image.width(), image.height()), (200, 100));
}

#[test]
fn several_left_out_artboards_are_counted() {
    let mut editor = editor("art.vectorcraft", &two_artboards());
    run(
        &editor,
        "artboard.new",
        json!({"x": 600, "y": 0, "width": 50, "height": 50}),
    );
    let exported = editor.export("svg").unwrap();
    assert_eq!(exported.warnings.len(), 1);
    assert!(
        exported.warnings[0].ends_with("2 other artboards were left out."),
        "{:?}",
        exported.warnings
    );
}

#[test]
fn a_drawing_of_one_artboard_gets_no_such_warning() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    for format in FORMATS {
        let exported = editor.export(format).unwrap();
        assert!(
            exported.warnings.is_empty(),
            "{format}: {:?}",
            exported.warnings
        );
    }
}

fn with_missing_font() -> VectorcraftEditor {
    let editor = editor("art.svg", SVG.as_bytes());
    run(
        &editor,
        "text.create",
        json!({"x": 20, "y": 60, "text": "Hello", "font": "No Such Font Family"}),
    );
    editor
}

#[test]
fn a_font_that_is_not_installed_is_named_in_every_format() {
    let mut editor = with_missing_font();
    for format in FORMATS {
        let exported = editor.export(format).unwrap();
        assert!(
            exported
                .warnings
                .iter()
                .any(|w| w.contains("No Such Font Family")),
            "{format}: {:?}",
            exported.warnings
        );
    }
}

/// base64 of `bytes`, for an SVG's data URI.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A drawing with an embedded image whose bytes are then replaced by bytes that are no picture.
fn with_unreadable_image() -> VectorcraftEditor {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 200, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="100" viewBox="0 0 200 100"><image x="10" y="10" width="80" height="80" xlink:href="data:image/png;base64,{}"/></svg>"##,
        base64(&png)
    );
    let editor = editor("art.svg", svg.as_bytes());
    {
        let mut app = editor.app.borrow_mut();
        let state = app.session.active_mut().unwrap();
        let doc = Arc::make_mut(&mut state.doc);
        assert_eq!(doc.images.len(), 1, "the image is in the drawing");
        for blob in doc.images.values_mut() {
            blob.bytes = Arc::new(b"not a picture".to_vec());
        }
    }
    editor
}

#[test]
fn an_image_that_cannot_be_read_is_reported_in_every_format() {
    let mut editor = with_unreadable_image();
    for format in FORMATS {
        let exported = editor.export(format).unwrap();
        assert!(
            exported
                .warnings
                .iter()
                .any(|w| w.contains("image") && w.contains("couldn't be")),
            "{format}: {:?}",
            exported.warnings
        );
    }
}

#[test]
fn the_job_runs_on_another_thread_from_a_snapshot() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let job = editor.export_job("png").unwrap().unwrap();
    // The drawing changes after the snapshot and before the job runs.
    run(&editor, "select.all", json!({}));
    run(&editor, "paint.setFill", json!({"color": "#00ff00"}));
    let exported = std::thread::spawn(job).join().unwrap().unwrap();
    assert_eq!(png(&exported).get_pixel(50, 50).0, [255, 0, 0, 255]);
}

#[test]
fn a_busy_app_is_an_error_and_not_a_wait() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let app = editor.app.clone();
    let _held = app.borrow_mut();
    assert_eq!(editor.export("png").unwrap_err(), "VectorCraft is busy");
}

#[test]
fn a_drawing_with_no_artboard_gets_the_engines_answer() {
    let mut editor = editor("art.svg", SVG.as_bytes());
    let doc = doc(&editor);
    let mut empty = (*doc).clone();
    empty.artboards.clear();
    for format in FORMATS {
        let ours = crate::export::export(&empty, format, &json!({}));
        let engine = encode_with_notes(&empty, format, &crate::export::params(format));
        match engine {
            Ok((bytes, _)) => assert_eq!(ours.unwrap().bytes, bytes, "{format}"),
            Err(_) => assert!(ours.is_err(), "{format}"),
        }
    }
    assert!(editor.export("png").is_ok());
}
