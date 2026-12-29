//! The chat's `export_document` and `export_formats` tools on an image open in the real PhotoCraft
//! extension: PNG, JPEG and PSD go through Margin's export service, which checks the target. The
//! tests are skipped, with a printed line, when `photocraft-margin` is not built
//! (`cargo build -p photocraft-margin` in `extensions/photocraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::{FileEditor, load_extension};
use margin_agent::tools::EditorTools;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions/photocraft/fixtures")
            .join(name),
    )
    .unwrap()
}

/// PhotoCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/photocraft");
    let extension = folder.join("extensions/photocraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/photocraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

#[test]
fn the_manifest_lists_png_jpeg_and_psd_in_order() {
    let f = Fixture::new();
    let stand_in = f.dir.path().join("stand-in");
    std::fs::write(&stand_in, b"").unwrap();
    let editor = install(f.dir.path(), &stand_in);
    let formats: Vec<(&str, &str, &str, &str)> = editor
        .exports
        .iter()
        .map(|e| {
            (
                e.id.as_str(),
                e.label.as_str(),
                e.extension.as_str(),
                e.media_type.as_str(),
            )
        })
        .collect();
    assert_eq!(
        formats,
        [
            ("png", "PNG", "png", "image/png"),
            ("jpeg", "JPEG", "jpg", "image/jpeg"),
            (
                "psd",
                "Photoshop (PSD), with layers",
                "psd",
                "image/vnd.adobe.photoshop"
            ),
        ]
    );
}

struct Open {
    tools: Arc<dyn EditorTools>,
}

/// The window with `file` open and the chat's export tools for it. With `start`, the test waits
/// for the editor; without it the export has to start the editor behind the Preview.
fn open_image<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
    editor: &FileEditor,
    file: &Path,
    start: bool,
) -> (Open, &'a mut VisualTestContext) {
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.to_path_buf()]);
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    if start {
        wait_for(cx, "the editor to start", |_| {
            link.get()
                .is_some_and(|(process, _)| process.has_capability("export"))
        });
    }
    let untitled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tools = crate::export::agent::wrap(
        Arc::new(crate::preview::agent::NoTools),
        editor,
        &link,
        file,
        &untitled,
    );
    (Open { tools }, cx)
}

fn setup(cx: &mut TestAppContext) -> Option<(Fixture, FileEditor, PathBuf)> {
    let Some(binary) = find_bin("photocraft-margin") else {
        eprintln!("skipped: photocraft-margin is not built");
        return None;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    Some((f, editor, binary))
}

/// Runs the tool on a thread of its own and keeps the window running meanwhile, as the app does:
/// an editor behind a Preview starts when the tool asks for it.
fn export(open: &Open, cx: &mut VisualTestContext, args: Value) -> Result<Value, String> {
    let tools = open.tools.clone();
    let job = std::thread::spawn(move || {
        tools
            .call("export_document", args)
            .map_err(|e| e.to_string())
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while !job.is_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "the export did not end"
        );
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    job.join().unwrap()
}

#[gpui::test]
fn a_layered_psd_exports_as_a_png_of_the_flattened_layers(cx: &mut TestAppContext) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("layered.psd");
    let original = fixture("layered.psd");
    std::fs::write(&file, &original).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, true);
    let reply = export(&open, cx, json!({"format": "png", "path": "flat.png"})).unwrap();
    let out = f.dir.path().join("flat.png");
    assert_eq!(reply["path"], out.to_string_lossy().as_ref());
    let png = ::image::open(&out).unwrap().to_rgba8();
    let doc = photocraft_size(&original);
    assert_eq!((png.width(), png.height()), doc);
    // The file and the document are not changed.
    assert_eq!(std::fs::read(&file).unwrap(), original);
    // PSD and JPEG go through the same service.
    export(&open, cx, json!({"format": "psd", "path": "copy.psd"})).unwrap();
    assert!(
        std::fs::read(f.dir.path().join("copy.psd"))
            .unwrap()
            .starts_with(b"8BPS")
    );
    export(&open, cx, json!({"format": "jpeg", "path": "copy.jpg"})).unwrap();
    assert!(
        std::fs::read(f.dir.path().join("copy.jpg"))
            .unwrap()
            .starts_with(&[0xff, 0xd8])
    );
}

/// The width and height a PSD header gives.
fn photocraft_size(psd: &[u8]) -> (u32, u32) {
    let height = u32::from_be_bytes(psd[14..18].try_into().unwrap());
    let width = u32::from_be_bytes(psd[18..22].try_into().unwrap());
    (width, height)
}

#[gpui::test]
fn the_formats_are_listed_in_order(cx: &mut TestAppContext) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("photo.png");
    std::fs::write(&file, fixture("photo.png")).unwrap();
    let (open, _cx) = open_image(cx, &f, &editor, &file, false);
    let listed = open.tools.call("export_formats", json!({})).unwrap();
    let ids: Vec<&str> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["png", "jpeg", "psd"], "{listed}");
}

#[gpui::test]
fn an_existing_target_and_the_images_own_file_are_refused_and_failures_leave_nothing(
    cx: &mut TestAppContext,
) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("photo.png");
    let original = fixture("photo.png");
    std::fs::write(&file, &original).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, false);
    let taken = f.dir.path().join("taken.png");
    std::fs::write(&taken, b"keep me").unwrap();
    let error = export(&open, cx, json!({"format": "png", "path": "taken.png"})).unwrap_err();
    assert!(error.contains("file_exists"), "{error}");
    assert_eq!(std::fs::read(&taken).unwrap(), b"keep me");
    export(
        &open,
        cx,
        json!({"format": "png", "path": "taken.png", "overwrite": true}),
    )
    .unwrap();
    assert_ne!(std::fs::read(&taken).unwrap(), b"keep me");
    let error = export(
        &open,
        cx,
        json!({"format": "png", "path": "photo.png", "overwrite": true}),
    )
    .unwrap_err();
    assert!(error.contains("bad_path"), "{error}");
    assert_eq!(std::fs::read(&file).unwrap(), original);
    // A folder that does not exist: nothing is written.
    let error = export(
        &open,
        cx,
        json!({"format": "jpeg", "path": "no-such-folder/out.jpg"}),
    )
    .unwrap_err();
    assert!(!error.is_empty());
    assert!(!f.dir.path().join("no-such-folder").exists());
}

#[gpui::test]
fn a_png_in_preview_exports_as_a_jpeg(cx: &mut TestAppContext) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("photo.png");
    let original = fixture("photo.png");
    std::fs::write(&file, &original).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, false);
    let reply = export(&open, cx, json!({"format": "jpeg", "path": "photo.jpg"})).unwrap();
    assert!(reply["bytes"].as_u64().unwrap() > 0, "{reply}");
    let out = f.dir.path().join("photo.jpg");
    assert!(std::fs::read(&out).unwrap().starts_with(&[0xff, 0xd8]));
    assert_eq!(std::fs::read(&file).unwrap(), original);
}

/// Noise pixels as a PNG file's bytes: neither JPEG nor PSD compression can shrink them.
fn noise_image(w: u32, h: u32, format: ::image::ImageFormat) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let img = ::image::RgbImage::from_fn(w, h, |_, _| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let b = state.to_be_bytes();
        ::image::Rgb([b[0], b[1], b[2]])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, format).unwrap();
    out.into_inner()
}

#[gpui::test]
fn a_jpeg_quality_changes_the_size_and_the_cli_string_gives_the_same_bytes(
    cx: &mut TestAppContext,
) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("noise.png");
    std::fs::write(&file, noise_image(300, 200, ::image::ImageFormat::Png)).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, false);
    for (name, quality) in [("low.jpg", 30), ("high.jpg", 95)] {
        export(
            &open,
            cx,
            json!({"format": "jpeg", "path": name, "options": {"quality": quality}}),
        )
        .unwrap();
    }
    let low = std::fs::read(f.dir.path().join("low.jpg")).unwrap();
    let high = std::fs::read(f.dir.path().join("high.jpg")).unwrap();
    for bytes in [&low, &high] {
        assert!(bytes.starts_with(&[0xff, 0xd8]));
        let img = ::image::load_from_memory(bytes).unwrap();
        assert_eq!((img.width(), img.height()), (300, 200));
    }
    assert!(low.len() < high.len(), "{} vs {}", low.len(), high.len());
    // `margin export --option quality=40` sends the value as a string.
    export(
        &open,
        cx,
        json!({"format": "jpeg", "path": "number.jpg", "options": {"quality": 40}}),
    )
    .unwrap();
    export(
        &open,
        cx,
        json!({"format": "jpeg", "path": "text.jpg", "options": {"quality": "40"}}),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(f.dir.path().join("number.jpg")).unwrap(),
        std::fs::read(f.dir.path().join("text.jpg")).unwrap()
    );
    // No quality gives PhotoCraft's own default, the same as asking for it.
    export(&open, cx, json!({"format": "jpeg", "path": "plain.jpg"})).unwrap();
    export(
        &open,
        cx,
        json!({"format": "jpeg", "path": "ninety.jpg", "options": {"quality": 90}}),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(f.dir.path().join("plain.jpg")).unwrap(),
        std::fs::read(f.dir.path().join("ninety.jpg")).unwrap()
    );
}

#[gpui::test]
fn a_quality_out_of_range_is_refused_with_the_range_and_nothing_is_written(
    cx: &mut TestAppContext,
) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("photo.png");
    std::fs::write(&file, fixture("photo.png")).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, false);
    for quality in [json!(0), json!(101), json!(70.5)] {
        let error = export(
            &open,
            cx,
            json!({"format": "jpeg", "path": "bad.jpg", "options": {"quality": quality}}),
        )
        .unwrap_err();
        assert!(error.contains("not_supported"), "{quality}: {error}");
        assert!(
            error.contains("1") && error.contains("100"),
            "{quality}: {error}"
        );
        assert!(!f.dir.path().join("bad.jpg").exists());
    }
    let names: Vec<String> = std::fs::read_dir(f.dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.contains("margin-export")),
        "{names:?}"
    );
}

#[gpui::test]
fn the_jpeg_format_lists_its_quality_option(cx: &mut TestAppContext) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("photo.png");
    std::fs::write(&file, fixture("photo.png")).unwrap();
    let (open, _cx) = open_image(cx, &f, &editor, &file, false);
    let listed = open.tools.call("export_formats", json!({})).unwrap();
    let rows = listed.as_array().unwrap();
    let jpeg = rows.iter().find(|r| r["id"] == "jpeg").unwrap();
    let quality = &jpeg["options"][0];
    assert_eq!(quality["id"], "quality", "{listed}");
    assert_eq!(quality["type"], "integer");
    assert_eq!(quality["default"], 90);
    assert_eq!(quality["min"], 1);
    assert_eq!(quality["max"], 100);
    assert!(
        rows.iter()
            .filter(|r| r["id"] != "jpeg")
            .all(|r| r.get("options").is_none())
    );
}

#[gpui::test]
fn a_psd_over_64_mib_exports_into_the_target_and_the_tab_keeps_answering(cx: &mut TestAppContext) {
    let Some((f, editor, _)) = setup(cx) else {
        return;
    };
    let file = f.dir.path().join("big.jpg");
    std::fs::write(&file, noise_image(5000, 5000, ::image::ImageFormat::Jpeg)).unwrap();
    let (open, cx) = open_image(cx, &f, &editor, &file, false);
    export(&open, cx, json!({"format": "psd", "path": "big.psd"})).unwrap();
    let psd = std::fs::read(f.dir.path().join("big.psd")).unwrap();
    assert!(psd.len() > 64 << 20, "the PSD is {} bytes", psd.len());
    assert!(psd.starts_with(b"8BPS"));
    let names: Vec<String> = std::fs::read_dir(f.dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| !n.contains("margin-export")),
        "{names:?}"
    );
    // The process lives and the tab answers: a small export of the same document works.
    export(
        &open,
        cx,
        json!({"format": "jpeg", "path": "small.jpg", "options": {"quality": 20}}),
    )
    .unwrap();
    assert!(
        std::fs::read(f.dir.path().join("small.jpg"))
            .unwrap()
            .starts_with(&[0xff, 0xd8])
    );
}
