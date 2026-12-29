//! Export options and exports into a file Margin names: the JPEG quality, `begin_export` against
//! the bytes path, cancel, failure and the document staying as it is.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::editor_tests::{active_doc, decode, editor, export_of, layered_psd, png_bytes, run};
use super::*;

const QUALITY_ERROR: &str = "JPEG quality must be a whole number from 1 to 100.";

/// A fresh folder for one test.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "photocraft-file-export-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A PNG of noise, so JPEG quality changes the size.
fn noisy_png(w: u32, h: u32) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let img = image::RgbaImage::from_fn(w, h, |_, _| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let b = state.to_be_bytes();
        image::Rgba([b[0], b[1], b[2], 255])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn request(id: u64, format: &str, options: Value, file: PathBuf) -> ExportRequest {
    ExportRequest {
        id,
        format: format.into(),
        options,
        target: file.with_file_name("target"),
        file,
    }
}

/// Polls export `id` until it is not running.
fn finish(editor: &mut PhotocraftEditor, id: u64) -> ExportStatus {
    let start = Instant::now();
    loop {
        match editor.poll_export(id) {
            ExportStatus::Running(_) => {
                assert!(
                    start.elapsed() < Duration::from_secs(60),
                    "the export hangs"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            done => return done,
        }
    }
}

/// Exports through `begin_export` and returns the file's bytes and warnings.
fn to_file(
    editor: &mut PhotocraftEditor,
    dir: &std::path::Path,
    id: u64,
    format: &str,
    options: Value,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let file = dir.join(format!("{id}.part"));
    editor
        .begin_export(request(id, format, options, file.clone()))
        .expect("PhotoCraft writes into files")?;
    match finish(editor, id) {
        ExportStatus::Written(warnings) => Ok((std::fs::read(&file).unwrap(), warnings)),
        ExportStatus::Failed(error) => {
            assert!(!file.exists(), "a failed export leaves no file");
            Err(error)
        }
        ExportStatus::Running(_) => unreachable!(),
    }
}

#[test]
fn the_manifest_default_quality_is_photocrafts_own() {
    let manifest: Value =
        serde_json::from_str(include_str!("../../margin-extension.json")).unwrap();
    let formats = &manifest["contributes"]["fileEditors"][0]["exports"];
    let jpeg = formats
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["id"] == "jpeg")
        .unwrap();
    let quality = &jpeg["options"][0];
    assert_eq!(quality["id"], "quality");
    assert_eq!(quality["type"], "integer");
    assert_eq!(quality["min"], 1);
    assert_eq!(quality["max"], 100);
    assert_eq!(
        quality["default"],
        ExportOptions::default().encode.jpeg_quality
    );
}

#[test]
fn a_lower_jpeg_quality_gives_a_smaller_file_of_the_same_size() {
    let mut editor = editor("noise.png", &noisy_png(200, 150));
    let dir = folder("quality");
    let (low, _) = to_file(&mut editor, &dir, 1, "jpeg", json!({"quality": 30})).unwrap();
    let (high, _) = to_file(&mut editor, &dir, 2, "jpeg", json!({"quality": 95})).unwrap();
    assert!(low.starts_with(&[0xff, 0xd8, 0xff]) && high.starts_with(&[0xff, 0xd8, 0xff]));
    for bytes in [&low, &high] {
        let got = decode(bytes);
        assert_eq!((got.width(), got.height()), (200, 150));
    }
    assert!(low.len() < high.len(), "{} vs {}", low.len(), high.len());
    // The bytes path gives the same bytes.
    let job = editor
        .export_job_with("jpeg", &json!({"quality": 30}))
        .unwrap()
        .unwrap();
    assert_eq!(job().unwrap().bytes, low);
}

#[test]
fn without_a_quality_the_jpeg_is_what_photocraft_exports_by_default() {
    let mut editor = editor("noise.png", &noisy_png(64, 48));
    let doc = active_doc(&editor);
    let want = photocraft_io::export(&doc, "x.jpg", &ExportOptions::default())
        .unwrap()
        .bytes;
    let dir = folder("default");
    for options in [json!({}), Value::Null, json!({"quality": null})] {
        let (got, _) = to_file(&mut editor, &dir, 1, "jpeg", options.clone()).unwrap();
        assert_eq!(got, want);
        let job = editor.export_job_with("jpeg", &options).unwrap().unwrap();
        assert_eq!(job().unwrap().bytes, want);
    }
}

#[test]
fn a_quality_outside_1_to_100_or_not_whole_is_refused_before_anything_is_written() {
    let mut editor = editor("noise.png", &noisy_png(32, 32));
    let dir = folder("refused");
    for quality in [
        json!(0),
        json!(101),
        json!(-5),
        json!(70.5),
        json!("high"),
        json!(true),
        json!(300),
    ] {
        let options = json!({ "quality": quality });
        let file = dir.join("x.part");
        let error = editor
            .begin_export(request(9, "jpeg", options.clone(), file.clone()))
            .unwrap()
            .unwrap_err();
        assert_eq!(error, QUALITY_ERROR, "{quality}");
        assert!(!file.exists());
        let error = editor
            .export_job_with("jpeg", &options)
            .unwrap()
            .err()
            .unwrap();
        assert_eq!(error, QUALITY_ERROR, "{quality}");
        assert_eq!(
            editor.export_with("jpeg", &options).unwrap_err(),
            QUALITY_ERROR
        );
        assert_eq!(
            editor.poll_export(9),
            ExportStatus::Failed("PhotoCraft has no export 9".into())
        );
    }
    // Other formats have no quality: Margin never sends one, and the editor ignores it.
    assert!(to_file(&mut editor, &dir, 3, "png", json!({"quality": 0})).is_ok());
    // The ends are allowed.
    for quality in [1, 100] {
        assert!(to_file(&mut editor, &dir, 4, "jpeg", json!({"quality": quality})).is_ok());
    }
    assert!(std::fs::read_dir(&dir).unwrap().all(|e| {
        let name = e.unwrap().file_name();
        name.to_string_lossy().ends_with(".part")
    }));
}

#[test]
fn png_jpeg_and_psd_into_a_file_are_the_bytes_of_the_bytes_path() {
    let mut editor = editor("layers.psd", &layered_psd());
    let dir = folder("same");
    for (id, format) in [(1, "png"), (2, "jpeg"), (3, "psd")] {
        let (bytes, warnings) = to_file(&mut editor, &dir, id, format, json!({})).unwrap();
        let want = export_of(&mut editor, format).unwrap();
        assert_eq!(bytes, want.bytes, "{format}");
        assert_eq!(warnings, want.warnings, "{format}");
    }
}

#[test]
fn an_unknown_format_or_a_broken_document_is_refused_at_once() {
    let mut editor = editor("a.png", &png_bytes(20, 20));
    let file = folder("refuse-format").join("x.part");
    let error = editor
        .begin_export(request(1, "webp", json!({}), file.clone()))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("cannot export"), "{error}");
    assert!(!file.exists());
    let ctx = egui::Context::default();
    let mut broken = PhotocraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let info = FileInfo {
        name: "bad.png".into(),
        ..FileInfo::default()
    };
    assert!(broken.open(&info, b"not a picture".to_vec()).is_err());
    let error = broken
        .begin_export(request(1, "png", json!({}), file))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("nothing to export"), "{error}");
}

#[test]
fn a_file_that_cannot_be_written_is_a_failed_export_and_nothing_is_left() {
    let mut editor = editor("a.png", &png_bytes(20, 20));
    let dir = folder("no-folder");
    let file = dir.join("missing").join("x.part");
    editor
        .begin_export(request(1, "png", json!({}), file.clone()))
        .unwrap()
        .unwrap();
    let status = finish(&mut editor, 1);
    let ExportStatus::Failed(error) = status else {
        unreachable!("expected a failure, got {status:?}");
    };
    assert!(error.contains("couldn't write"), "{error}");
    assert!(!file.exists());
    // Reported once: the entry is gone.
    assert!(matches!(editor.poll_export(1), ExportStatus::Failed(m) if m.contains("no export")));
}

#[test]
fn an_encode_that_fails_is_a_failed_export() {
    let dir = folder("encode-fails");
    let file = dir.join("x.part");
    let running =
        export::Running::start(file.clone(), Box::new(|| Err("encoder broke".into()))).unwrap();
    let start = Instant::now();
    let outcome = loop {
        if let Some(outcome) = running.finished() {
            break outcome;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(outcome, Err("encoder broke".into()));
    assert!(!file.exists());
}

#[test]
fn a_cancelled_export_never_reports_written_and_leaves_no_file() {
    let dir = folder("cancel");
    let file = dir.join("x.part");
    let (held, release) = mpsc::channel::<()>();
    let running = export::Running::start(
        file.clone(),
        Box::new(move || {
            let _ = release.recv();
            Ok((vec![1, 2, 3], Vec::new()))
        }),
    )
    .unwrap();
    assert!(running.finished().is_none());
    running.cancel();
    drop(held);
    // The worker ends with the cancel sentence, and `file` was never left behind.
    let start = Instant::now();
    let outcome = loop {
        if let Some(outcome) = running.finished() {
            break outcome;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(outcome.is_err());
    assert!(!file.exists());

    // Through the editor: after `cancel_export` a poll never says Written.
    let mut editor = editor("a.png", &noisy_png(300, 300));
    editor
        .begin_export(request(5, "psd", json!({}), dir.join("y.part")))
        .unwrap()
        .unwrap();
    editor.cancel_export(5);
    assert!(matches!(editor.poll_export(5), ExportStatus::Failed(_)));
    std::thread::sleep(Duration::from_millis(500));
    assert!(matches!(editor.poll_export(5), ExportStatus::Failed(_)));
    assert!(!dir.join("y.part").exists());
}

/// What an editor holds that an export must not touch.
fn state(editor: &PhotocraftEditor) -> (bool, u64, Vec<u8>, bool, bool, usize) {
    (
        editor.is_dirty(),
        editor.app.borrow().session.active().unwrap().revision,
        editor.bytes.clone(),
        editor.clean.is_some(),
        editor.encoded.is_some(),
        editor.sent.len(),
    )
}

#[test]
fn an_export_into_a_file_changes_nothing_in_the_editor() {
    let mut editor = editor("layers.psd", &layered_psd());
    run(&editor, "layer.new.layer", json!({"name": "Fill"})).unwrap();
    run(
        &editor,
        "edit.fill",
        json!({"contents": "color", "color": "#00ff00"}),
    )
    .unwrap();
    assert!(editor.is_dirty());
    let saved_before = editor.save().unwrap();
    editor.sent.clear();
    let before = state(&editor);
    let doc_before = active_doc(&editor);
    let dir = folder("unchanged");
    for (id, format) in [(1, "png"), (2, "jpeg"), (3, "psd")] {
        to_file(&mut editor, &dir, id, format, json!({"quality": 50})).unwrap();
    }
    assert_eq!(state(&editor), before);
    assert!(Arc::ptr_eq(&doc_before, &active_doc(&editor)));
    assert_eq!(editor.save().unwrap(), saved_before);
}

#[test]
fn a_psd_over_64_mib_is_written_with_the_bytes_photocraft_exports() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let img = image::RgbImage::from_fn(4500, 4500, |_, _| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let b = state.to_be_bytes();
        image::Rgb([b[0], b[1], b[2]])
    });
    let mut jpeg = std::io::Cursor::new(Vec::new());
    img.write_to(&mut jpeg, image::ImageFormat::Jpeg).unwrap();
    let mut editor = editor("big.jpg", &jpeg.into_inner());
    let doc = active_doc(&editor);
    let want = photocraft_io::export(&doc, "x.psd", &ExportOptions::default())
        .unwrap()
        .bytes;
    assert!(want.len() > 64 << 20, "the PSD is {} bytes", want.len());
    let dir = folder("big-psd");
    let (got, _) = to_file(&mut editor, &dir, 1, "psd", json!({})).unwrap();
    assert!(got == want, "the file differs from photocraft_io::export");
}
