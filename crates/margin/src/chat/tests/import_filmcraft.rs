//! The chat's `import_files` tool on a FilmCraft project open in the real extension: Margin
//! checks the path, hands it to FilmCraft's `media_import`, and the photo shows in the project.
//! The test is skipped, with a printed line, when `filmcraft-margin` is not built
//! (`cargo build -p filmcraft-margin` in `extensions/filmcraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::agent::ExtensionTools;
use crate::extensions::manifest::{FileEditor, load_extension};
use margin_agent::DataDir;
use margin_agent::tools::EditorTools;

/// FilmCraft's manifest and tool list with `binary` copied under a temporary folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft");
    let extension = folder.join("extensions/filmcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    let bin = format!("bin/filmcraft-margin{}", std::env::consts::EXE_SUFFIX);
    std::fs::copy(binary, extension.join(bin)).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

/// Runs the tool on a thread of its own and keeps the window running meanwhile, as the app does.
fn call(
    tools: &Arc<dyn EditorTools>,
    cx: &mut VisualTestContext,
    name: &'static str,
    args: Value,
) -> Result<Value, String> {
    let tools = tools.clone();
    let job = std::thread::spawn(move || tools.call(name, args).map_err(|e| e.to_string()));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !job.is_finished() {
        assert!(std::time::Instant::now() < deadline, "{name} did not end");
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    job.join().unwrap()
}

#[test]
fn the_manifest_names_media_import_as_the_import_tool() {
    let f = Fixture::new();
    let stand_in = f.dir.path().join("stand-in");
    std::fs::write(&stand_in, b"").unwrap();
    let editor = install(f.dir.path(), &stand_in);
    let imports = editor.imports.expect("FilmCraft declares imports");
    assert_eq!(imports.tool, "media_import");
    assert!(imports.into.is_some_and(|into| into.contains("bin")));
    // The tool is the editor's own, and the agent never sees it.
    let tools = editor
        .tools
        .iter()
        .find(|tool| tool["name"] == "media_import")
        .expect("media_import is listed");
    assert_eq!(tools["agent"], false);
}

#[gpui::test]
fn import_files_puts_a_photo_beside_the_project_into_it(cx: &mut TestAppContext) {
    let Some(binary) = find_bin("filmcraft-margin") else {
        eprintln!("skipped: filmcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    let work = f.dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let extension = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/filmcraft");
    let project = work.join("clip.fcproj");
    std::fs::copy(extension.join("templates/project.fcproj"), &project).unwrap();
    let photo = work.join("photo.jpg");
    std::fs::copy(extension.join("fixtures/small.jpg"), &photo).unwrap();
    let before = std::fs::read(&photo).unwrap();
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![project.clone()]);
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    wait_for(cx, "the editor to start", |_| link.get().is_some());
    let tools: Arc<dyn EditorTools> = Arc::new(ExtensionTools::new(editor.tools.clone(), link));
    let tools = crate::extensions::import::wrap(
        tools,
        &editor,
        &project,
        &Arc::new(AtomicBool::new(false)),
        &DataDir::new(f.home.clone()),
        None,
    );
    let mut answer = Err(String::new());
    for _ in 0..50 {
        // The editor needs a moment to open the project.
        answer = call(&tools, cx, "import_files", json!({"paths": ["photo.jpg"]}));
        if answer.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let answer = answer.unwrap();
    let text = answer
        .as_str()
        .map_or_else(|| answer.to_string(), str::to_string);
    let answer: Value = serde_json::from_str(&text).unwrap_or(answer);
    assert_eq!(answer["items"].as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer["failed"], json!([]), "{answer}");
    assert_eq!(answer["items"][0]["name"], "photo.jpg", "{answer}");
    let inspected = call(&tools, cx, "project_inspect", json!({})).unwrap();
    let inspected = inspected
        .as_str()
        .map_or_else(|| inspected.to_string(), str::to_string);
    assert!(inspected.contains("photo.jpg"), "{inspected}");
    assert_eq!(std::fs::read(&photo).unwrap(), before);
}
