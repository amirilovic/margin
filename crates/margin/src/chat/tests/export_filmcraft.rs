//! The chat's `export_document` and `export_formats` tools on an MP4 open in the real FilmCraft
//! extension: the video goes through Margin's export service into a temporary file FilmCraft
//! renders, and Margin checks the target. The tests are skipped, with a printed line, when
//! `filmcraft-margin` is not built (`cargo build -p filmcraft-margin` in `extensions/filmcraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::ExtensionView;
use crate::extensions::manifest::{ExportOptionKind, FileEditor, load_extension};
use margin_agent::tools::EditorTools;

/// FilmCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft");
    let extension = folder.join("extensions/filmcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/filmcraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_manifest_has_the_export_screen_and_one_format_with_a_captions_option() {
    let f = Fixture::new();
    let stand_in = f.dir.path().join("stand-in");
    std::fs::write(&stand_in, b"").unwrap();
    let editor = install(f.dir.path(), &stand_in);
    assert!(editor.export_screen);
    assert_eq!(editor.exports.len(), 1);
    let mp4 = &editor.exports[0];
    assert_eq!(
        (
            mp4.id.as_str(),
            mp4.label.as_str(),
            mp4.extension.as_str(),
            mp4.media_type.as_str()
        ),
        ("mp4", "H.264 (MP4)", "mp4", "video/mp4")
    );
    assert_eq!(mp4.options.len(), 1);
    assert_eq!(mp4.options[0].id, "captions");
    assert_eq!(mp4.options[0].kind, ExportOptionKind::Boolean);
    assert_eq!(mp4.options[0].default, json!(false));
}

/// Runs the tool on a thread of its own and keeps the window running meanwhile, as the app does.
fn export(
    tools: &Arc<dyn EditorTools>,
    cx: &mut VisualTestContext,
    args: Value,
) -> Result<Value, String> {
    let tools = tools.clone();
    let job = std::thread::spawn(move || {
        tools
            .call("export_document", args)
            .map_err(|e| e.to_string())
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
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

/// What a test works with: the tab's chat tools for export and the tab's extension view.
struct Open {
    tools: Arc<dyn EditorTools>,
    ext: Entity<ExtensionView>,
    /// The folder the clip is in.
    work: PathBuf,
    file: PathBuf,
}

/// The tab with the clip open. With `start` the editor runs before the export, as after the Edit
/// button. Without it the tab shows the Preview and the export starts the editor.
fn open_clip<'a>(
    cx: &'a mut TestAppContext,
    f: &Fixture,
    editor: &FileEditor,
    start: bool,
) -> (Open, &'a mut VisualTestContext) {
    let work = f.dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let file = work.join("clip.mp4");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft/fixtures/small.mp4"),
        &file,
    )
    .unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    if start {
        // Edit starts FilmCraft in the tab.
        cx.update(|window, cx| {
            view.update(cx, |this, cx| {
                this.show_surface_preview(0, false, window, cx)
            })
        });
    }
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    if start {
        wait_for(cx, "the editor to start", |_| {
            link.get()
                .is_some_and(|(process, _)| process.has_capability("export.file"))
        });
    }
    let untitled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tools = crate::export::agent::wrap(
        Arc::new(crate::preview::agent::NoTools),
        editor,
        &link,
        &file,
        &untitled,
    );
    (
        Open {
            tools,
            ext,
            work,
            file,
        },
        cx,
    )
}

fn setup(cx: &mut TestAppContext) -> Option<(Fixture, FileEditor)> {
    let Some(binary) = find_bin("filmcraft-margin") else {
        eprintln!("skipped: filmcraft-margin is not built");
        return None;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    Some((f, editor))
}

#[gpui::test]
fn the_agent_exports_an_mp4_and_margin_checks_the_target(cx: &mut TestAppContext) {
    let Some((f, editor)) = setup(cx) else {
        return;
    };
    let (open, cx) = open_clip(cx, &f, &editor, true);
    let original = std::fs::read(&open.file).unwrap();
    let listed = open.tools.call("export_formats", json!({})).unwrap();
    assert_eq!(listed[0]["id"], "mp4", "{listed}");
    // FilmCraft renders into the temporary file and Margin moves it to the target.
    let reply = export(&open.tools, cx, json!({"format": "mp4", "path": "out.mp4"})).unwrap();
    let out = open.work.join("out.mp4");
    assert_eq!(reply["path"], out.to_string_lossy().as_ref(), "{reply}");
    assert!(reply["bytes"].as_u64().unwrap() > 1000, "{reply}");
    let video = std::fs::read(&out).unwrap();
    assert_eq!(&video[4..8], b"ftyp");
    assert_eq!(files_in(&open.work), ["clip.mp4", "out.mp4"]);
    // An existing target is refused and unchanged. The video itself is never the target.
    let error = export(&open.tools, cx, json!({"format": "mp4", "path": "out.mp4"})).unwrap_err();
    assert!(error.contains("file_exists"), "{error}");
    assert_eq!(std::fs::read(&out).unwrap(), video);
    let error = export(
        &open.tools,
        cx,
        json!({"format": "mp4", "path": "clip.mp4", "overwrite": true}),
    )
    .unwrap_err();
    assert!(error.contains("bad_path"), "{error}");
    assert_eq!(std::fs::read(&open.file).unwrap(), original);
    // The export changed nothing in the tab, and left nothing in the folder.
    assert!(!open.ext.read_with(cx, |view, _| view.is_dirty()));
    assert_eq!(files_in(&open.work), ["clip.mp4", "out.mp4"]);
}

#[gpui::test]
fn a_video_in_preview_exports_and_the_export_starts_the_editor(cx: &mut TestAppContext) {
    let Some((f, editor)) = setup(cx) else {
        return;
    };
    let (open, cx) = open_clip(cx, &f, &editor, false);
    let reply = export(
        &open.tools,
        cx,
        json!({"format": "mp4", "path": "later.mp4"}),
    )
    .unwrap();
    assert!(reply["bytes"].as_u64().unwrap() > 1000, "{reply}");
    let video = std::fs::read(open.work.join("later.mp4")).unwrap();
    assert_eq!(&video[4..8], b"ftyp");
    assert_eq!(files_in(&open.work), ["clip.mp4", "later.mp4"]);
}

/// The extension's own tools (not the chat's export wrapper) on the tab's editor, as the agent
/// calls them.
fn extension_tools(open: &Open, cx: &mut VisualTestContext) -> Arc<dyn EditorTools> {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft/tools.json");
    let list: Value = serde_json::from_slice(&std::fs::read(source).unwrap()).unwrap();
    let list = list
        .as_array()
        .cloned()
        .or_else(|| list["tools"].as_array().cloned());
    let link = open.ext.read_with(cx, |view, _| view.link());
    Arc::new(crate::extensions::agent::ExtensionTools::new(
        list.unwrap(),
        link,
    ))
}

/// Calls `name` on a thread of its own and keeps the window running meanwhile.
fn run_tool(
    tools: &Arc<dyn EditorTools>,
    cx: &mut VisualTestContext,
    name: &'static str,
    args: Value,
) -> Result<Value, String> {
    let tools = tools.clone();
    let job = std::thread::spawn(move || tools.call(name, args).map_err(|e| e.to_string()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !job.is_finished() {
        assert!(std::time::Instant::now() < deadline, "{name} did not end");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    job.join().unwrap()
}

#[gpui::test]
fn render_preview_gives_the_agent_the_title_as_a_picture(cx: &mut TestAppContext) {
    use base64::Engine as _;
    let Some((f, editor)) = setup(cx) else {
        return;
    };
    let (open, cx) = open_clip(cx, &f, &editor, true);
    let tools = extension_tools(&open, cx);
    let step = |cx: &mut VisualTestContext, id: &'static str, params: Value| {
        let reply = run_tool(
            &tools,
            cx,
            "command_run",
            json!({"id": id, "params": params}),
        );
        reply.unwrap_or_else(|e| panic!("{id}: {e}"))
    };
    step(
        cx,
        "file.newSequence",
        json!({"name": "T", "width": 640, "height": 360}),
    );
    step(cx, "graphics.newText", json!({"text": "TITLE"}));
    step(cx, "playhead.set", json!({"seconds": 0.5}));
    let result = run_tool(&tools, cx, "render_preview", json!({"max_side": 320})).unwrap();
    let blocks = result[margin_agent::tools::CONTENT_RESULT]
        .as_array()
        .unwrap_or_else(|| panic!("not an image result: {result}"));
    let images: Vec<&Value> = blocks.iter().filter(|b| b["type"] == "image").collect();
    assert_eq!(images.len(), 1, "{result}");
    assert_eq!(images[0]["mimeType"], "image/png");
    let png = base64::engine::general_purpose::STANDARD
        .decode(images[0]["data"].as_str().unwrap())
        .unwrap();
    let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
    assert!(decoded.width().max(decoded.height()) <= 320);
    let rgba = decoded.to_rgba8();
    let first = rgba.pixels().next().unwrap();
    assert!(
        rgba.pixels().any(|p| p != first),
        "the picture is one flat colour"
    );
}
