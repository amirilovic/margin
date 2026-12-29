//! `margin export` through the control connection's request channel, against the real PhotoCraft
//! extension: the formats, a PNG that is only in Preview, and a file with no tab. Skipped, with a
//! printed line, when `photocraft-margin` is not built (`cargo build -p photocraft-margin` in
//! `extensions/photocraft`). It needs the Mach check-in, so it runs on macOS.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::*;
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;
use crate::extensions::manifest::load_extension;

fn photocraft_binary() -> Option<PathBuf> {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
    let exe = std::env::current_exe().ok()?;
    std::iter::once(own.as_path())
        .chain(exe.ancestors())
        .map(|dir| dir.join("photocraft-margin"))
        .find(|candidate| candidate.is_file())
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions/photocraft/fixtures")
            .join(name),
    )
    .unwrap()
}

fn call(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext, request: Value) -> Reply {
    let prepared = prepare(&request.to_string()).unwrap();
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(ControlRequest {
        prepared,
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    cx.run_until_parked();
    let answered = answer.recv_timeout(Duration::from_secs(5)).unwrap();
    let (Reply::Ok(_), Ok(waiter)) = (&answered, waiter.try_recv()) else {
        return answered;
    };
    let job = std::thread::spawn(move || run_waiter(waiter, &mut |_| true));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !job.is_finished() {
        assert!(Instant::now() < deadline, "the export did not end in 60 s");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    job.join().unwrap()
}

fn request(file: &Path, input: Value) -> Value {
    let mut full = json!({"file": file.to_string_lossy()});
    if !input.get("list").is_some_and(|l| l == true) {
        full["timeout"] = json!(40);
    }
    for (key, value) in input.as_object().unwrap() {
        full[key] = value.clone();
    }
    json!({"v": 1, "command": "export", "input": full, "dry_run": false})
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

/// The window with the real PhotoCraft installed and `files` (name, bytes) written to the folder.
/// The files named in `open` are open as tabs.
fn window<'a>(
    cx: &'a mut TestAppContext,
    files: &[(&str, Vec<u8>)],
    open: &[&str],
) -> Option<(
    Fixture,
    Vec<PathBuf>,
    UnboundedSender<ControlRequest>,
    &'a mut VisualTestContext,
)> {
    let Some(binary) = photocraft_binary() else {
        eprintln!("skipped: photocraft-margin is not built");
        return None;
    };
    init(cx);
    cx.executor().allow_parking();
    let f = Fixture::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/photocraft");
    let extension = f.dir.path().join("extensions/photocraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(&binary, extension.join("bin/photocraft-margin")).unwrap();
    let editor = load_extension(&extension).unwrap();
    cx.update(|cx| ExtensionHost::init_with(editor, cx));
    let paths: Vec<PathBuf> = files.iter().map(|(n, b)| f.file(n, b)).collect();
    let tabs: Vec<PathBuf> = paths
        .iter()
        .filter(|p| open.iter().any(|n| p.ends_with(n)))
        .cloned()
        .collect();
    let (view, cx, _tx) = super::open(cx, &f.home, tabs);
    let (tx, rx) = unbounded();
    cx.update(|window, cx| view.update(cx, |this, cx| this.attach_control(rx, window, cx)));
    Some((f, paths, tx, cx))
}

#[gpui::test]
fn list_gives_png_jpeg_and_psd_in_order(cx: &mut TestAppContext) {
    let Some((_f, paths, tx, cx)) = window(cx, &[("photo.png", fixture("photo.png"))], &[]) else {
        return;
    };
    let result = ok(call(&tx, cx, request(&paths[0], json!({"list": true}))));
    assert_eq!(
        result["formats"],
        json!([
            {"id": "png", "label": "PNG", "extension": "png", "media_type": "image/png"},
            {"id": "jpeg", "label": "JPEG", "extension": "jpg", "media_type": "image/jpeg",
             "options": [{"id": "quality", "label": "Quality",
                 "description": "JPEG quality from 1 (smallest file) to 100 (best picture).",
                 "type": "integer", "default": 90, "min": 1.0, "max": 100.0}]},
            {"id": "psd", "label": "Photoshop (PSD), with layers", "extension": "psd",
             "media_type": "image/vnd.adobe.photoshop"},
        ])
    );
}

#[gpui::test]
fn a_psd_exports_as_a_png_of_its_size_and_a_second_export_gives_the_same_pixels(
    cx: &mut TestAppContext,
) {
    let Some((f, paths, tx, cx)) = window(cx, &[("layered.psd", fixture("layered.psd"))], &[])
    else {
        return;
    };
    // No tab is open for the file: the CLI opens one behind the others.
    let result = ok(call(&tx, cx, request(&paths[0], json!({"format": "png"}))));
    assert_eq!(result["opened"], true);
    let out = f.dir.path().join("layered.png");
    assert!(out.is_file());
    let first = ::image::open(&out).unwrap().to_rgba8();
    // The PSD header holds height then width as big-endian u32 at bytes 14 and 18.
    let psd = fixture("layered.psd");
    let height = u32::from_be_bytes(psd[14..18].try_into().unwrap());
    let width = u32::from_be_bytes(psd[18..22].try_into().unwrap());
    assert_eq!(first.dimensions(), (width, height));
    let again = f.dir.path().join("again.png");
    ok(call(
        &tx,
        cx,
        request(
            &paths[0],
            json!({"format": "png", "out": again.to_string_lossy()}),
        ),
    ));
    assert_eq!(first, ::image::open(&again).unwrap().to_rgba8());
}

#[gpui::test]
fn a_png_in_preview_exports_as_a_jpeg(cx: &mut TestAppContext) {
    let Some((f, paths, tx, cx)) =
        window(cx, &[("photo.png", fixture("photo.png"))], &["photo.png"])
    else {
        return;
    };
    let result = ok(call(&tx, cx, request(&paths[0], json!({"format": "jpeg"}))));
    assert_eq!(result["format"], "jpeg");
    let out = f.dir.path().join("photo.jpg");
    assert!(std::fs::read(&out).unwrap().starts_with(&[0xff, 0xd8]));
}

#[gpui::test]
fn an_existing_target_needs_force_and_the_images_own_file_is_refused(cx: &mut TestAppContext) {
    let Some((f, paths, tx, cx)) = window(cx, &[("photo.png", fixture("photo.png"))], &[]) else {
        return;
    };
    let taken = f.file("photo.jpg", b"keep me");
    let reply = call(&tx, cx, request(&paths[0], json!({"format": "jpeg"})));
    let Reply::Err(err) = reply else {
        panic!("expected file_exists");
    };
    assert_eq!(err.code.as_str(), "file_exists");
    assert_eq!(std::fs::read(&taken).unwrap(), b"keep me");
    let own = fixture("photo.png");
    let reply = call(
        &tx,
        cx,
        request(
            &paths[0],
            json!({"format": "png", "out": paths[0].to_string_lossy(), "overwrite": true}),
        ),
    );
    let Reply::Err(err) = reply else {
        panic!("expected bad_path");
    };
    assert_eq!(err.code.as_str(), "bad_path");
    assert_eq!(std::fs::read(&paths[0]).unwrap(), own);
}

#[gpui::test]
fn a_jpeg_quality_option_sets_the_size_and_a_value_out_of_range_is_refused(
    cx: &mut TestAppContext,
) {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let img = ::image::RgbImage::from_fn(300, 200, |_, _| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let b = state.to_be_bytes();
        ::image::Rgb([b[0], b[1], b[2]])
    });
    let mut noise = std::io::Cursor::new(Vec::new());
    img.write_to(&mut noise, ::image::ImageFormat::Png).unwrap();
    let Some((f, paths, tx, cx)) = window(cx, &[("noise.png", noise.into_inner())], &[]) else {
        return;
    };
    for (name, quality) in [("low.jpg", "30"), ("high.jpg", "95")] {
        let out = f.dir.path().join(name);
        ok(call(
            &tx,
            cx,
            request(
                &paths[0],
                json!({"format": "jpeg", "out": out.to_string_lossy(),
                       "options": {"quality": quality}}),
            ),
        ));
    }
    let low = std::fs::read(f.dir.path().join("low.jpg")).unwrap();
    let high = std::fs::read(f.dir.path().join("high.jpg")).unwrap();
    assert!(low.starts_with(&[0xff, 0xd8]));
    assert!(low.len() < high.len(), "{} vs {}", low.len(), high.len());
    for quality in ["0", "101", "70.5"] {
        let out = f.dir.path().join("bad.jpg");
        let Reply::Err(err) = call(
            &tx,
            cx,
            request(
                &paths[0],
                json!({"format": "jpeg", "out": out.to_string_lossy(),
                       "options": {"quality": quality}}),
            ),
        ) else {
            panic!("quality {quality} should be refused");
        };
        assert!(
            err.to_string().contains("1") && err.to_string().contains("100"),
            "{err}"
        );
        assert!(!out.exists());
    }
}
