//! The editor on a small committed clip (`fixtures/small.mp4`, made by `fixtures/make_small.sh`).
//! The tests drive it as Margin does (`open`, `save`, `save_answered`, `reload`, `mcp`) and as
//! an agent does (`tools/call`).

use std::path::{Path, PathBuf};

use filmcraft_os_codecs::SystemCodecs;
use margin_editor::{Editor, FileInfo, MarginFiles};
use serde_json::{Value, json};

use crate::editor::{FilmcraftEditor, project_path_for};

/// The crate's folder. `cargo test` sets it for the test process, and a test binary built on one
/// machine and run on another is given it by the caller, because the folder it was built in is not
/// there.
fn manifest_dir() -> PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")), PathBuf::from)
}

/// The clip, copied into a fresh folder so a test can look for what is written beside it.
fn clip(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("filmcraft-editor-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("clip.mp4");
    std::fs::copy(manifest_dir().join("../fixtures/small.mp4"), &path).unwrap();
    (dir, path)
}

/// What the system's codecs can do on this machine.
///
/// The clip the tests open is H.264 with AAC sound. Where the machine has the codecs, the tests
/// decode it. Where it lacks one (a Windows without Media Foundation or without the decoder), the
/// editor must say so in the sentence the user reads, and the test checks that sentence instead.
/// `FILMCRAFT_EXPECT_MF=1` (Windows) or `FILMCRAFT_EXPECT_GST=1` (Linux) turns a missing codec into
/// a failure: the test machine is meant to have them. `FILMCRAFT_EXPECT_GST=0` makes a found codec
/// a failure. Nothing is skipped.
/// The tests that export H.264 take this lock, because the encoder-order tests below put fake
/// encoders in front of the real ones while they hold it.
fn export_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn machine() -> SystemCodecs {
    static REPORTED: std::sync::Once = std::sync::Once::new();
    let codecs = filmcraft_os_codecs::system_codecs();
    REPORTED.call_once(|| {
        let framework = if codecs.framework == filmcraft_os_codecs::Framework::GStreamer {
            "GStreamer"
        } else {
            "Media Foundation"
        };
        println!("{framework} on this machine: {}", codecs.describe());
    });
    codecs
}

/// Whether this run says the machine must have the codecs: `FILMCRAFT_EXPECT_GST=1` on Linux,
/// `FILMCRAFT_EXPECT_MF` anywhere else.
fn codecs_required() -> bool {
    #[cfg(target_os = "linux")]
    {
        filmcraft_os_codecs::Expect::from_env() == filmcraft_os_codecs::Expect::Present
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::var_os("FILMCRAFT_EXPECT_MF").is_some()
    }
}

/// Opens the committed clip. `true` when it opened. `false` when this machine has no decoder for
/// it and the editor said so in the right words, which the rest of the test then has nothing to
/// run on.
fn opens(editor: &mut FilmcraftEditor, path: &Path) -> bool {
    let codecs = machine();
    #[cfg(target_os = "linux")]
    filmcraft_os_codecs::Expect::from_env()
        .check(codecs.h264_decoder || codecs.hw_h264, "H.264 decoder")
        .unwrap();
    let Err(why) = editor.open(&info(path), Vec::new()) else {
        return true;
    };
    let expected = crate::formats::missing("H.264", &codecs).map(|why| {
        crate::formats::cannot_open(&crate::formats::Unsupported {
            clip: "clip.mp4".into(),
            stream: crate::formats::Stream::Video,
            format: "H.264",
            why,
        })
    });
    let expected = expected.unwrap_or_default();
    assert!(
        !expected.is_empty(),
        "clip.mp4 did not open although this machine has an H.264 decoder: {why}"
    );
    assert!(why.contains(&expected), "{why}");
    assert!(
        !codecs_required(),
        "FILMCRAFT_EXPECT_MF or FILMCRAFT_EXPECT_GST=1 is set and this machine cannot decode the clip: {why}"
    );
    false
}

fn editor() -> FilmcraftEditor {
    let ctx = egui::Context::default();
    FilmcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()))
}

fn info(path: &Path) -> FileInfo {
    FileInfo {
        name: path.file_name().unwrap().to_string_lossy().into_owned(),
        path: Some(path.to_string_lossy().into_owned()),
        read_only: false,
    }
}

/// One MCP `tools/call`: its text, and whether it failed.
fn call(editor: &mut FilmcraftEditor, tool: &str, arguments: Value) -> (String, bool) {
    let reply = editor
        .mcp(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        }))
        .unwrap();
    let result = &reply["result"];
    (
        result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        result["isError"].as_bool().unwrap(),
    )
}

fn run(editor: &mut FilmcraftEditor, id: &str, params: Value) -> (String, bool) {
    call(editor, "command_run", json!({"id": id, "params": params}))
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
fn a_video_opens_by_path_and_is_clean() {
    let (dir, path) = clip("open");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    assert!(!editor.is_dirty());
    let (text, failed) = call(&mut editor, "sequence_inspect", json!({}));
    assert!(!failed, "{text}");
    assert!(text.contains("\"items\""), "{text}");
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn an_edit_is_saved_as_project_bytes_and_the_video_is_not_touched() {
    let (dir, path) = clip("save");
    let before = std::fs::read(&path).unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let (text, failed) = run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    assert!(!failed, "{text}");
    assert!(editor.is_dirty());
    let bytes = editor.save().unwrap();
    assert!(bytes.len() < 64 * 1024, "{} bytes", bytes.len());
    assert!(String::from_utf8_lossy(&bytes).contains("clip.mp4"));
    editor.save_answered(true);
    assert!(!editor.is_dirty());
    // FilmCraft wrote nothing itself: Margin writes the project.
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(
        project_path_for(path.to_str().unwrap()),
        dir.join("clip.fcproj").to_string_lossy()
    );
}

#[test]
fn one_undo_makes_an_edited_tab_clean_again() {
    let (_dir, path) = clip("undo");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let (text, failed) = run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    assert!(!failed, "{text}");
    assert!(editor.is_dirty());
    let (text, failed) = run(&mut editor, "edit.undo", json!({}));
    assert!(!failed, "{text}");
    assert!(!editor.is_dirty());
}

#[test]
fn an_undo_after_a_save_is_a_change_to_save() {
    let (_dir, path) = clip("undo-saved");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    editor.save().unwrap();
    editor.save_answered(true);
    assert!(!editor.is_dirty());
    run(&mut editor, "edit.undo", json!({}));
    assert!(editor.is_dirty());
}

#[test]
fn a_refused_save_leaves_the_tab_dirty() {
    let (_dir, path) = clip("refused");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    editor.save().unwrap();
    editor.save_answered(false);
    assert!(editor.is_dirty());
}

#[test]
fn the_saved_project_opens_from_its_bytes() {
    let (dir, path) = clip("reopen");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    let bytes = editor.save().unwrap();
    editor.save_answered(true);
    let (before, _) = call(&mut editor, "sequence_inspect", json!({}));
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();
    let mut second = self::editor();
    second.open(&info(&project), bytes.clone()).unwrap();
    assert!(!second.is_dirty());
    let (after, failed) = call(&mut second, "sequence_inspect", json!({}));
    assert!(!failed, "{after}");
    // The selection is the tab's, not the project's.
    let tracks = |text: &str| {
        let value: Value = serde_json::from_str(text).unwrap();
        (value["video"].clone(), value["audio"].clone())
    };
    assert_eq!(tracks(&before), tracks(&after));
    // Saving it again gives the same project.
    assert_eq!(second.encode().unwrap(), bytes);
}

#[test]
fn a_project_whose_source_moved_still_opens() {
    let (dir, path) = clip("missing");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let bytes = editor.save().unwrap();
    editor.save_answered(true);
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut second = self::editor();
    second.open(&info(&project), bytes).unwrap();
    assert!(!second.is_dirty());
    let (text, failed) = call(&mut second, "project_inspect", json!({}));
    assert!(!failed, "{text}");
    assert!(text.contains("clip.mp4"), "{text}");
}

#[test]
fn a_video_that_does_not_exist_does_not_open_and_is_not_saved() {
    let (dir, path) = clip("gone");
    std::fs::remove_file(&path).unwrap();
    let mut editor = editor();
    let why = editor.open(&info(&path), Vec::new()).unwrap_err();
    assert!(why.contains("clip.mp4"), "{why}");
    assert!(!editor.is_dirty());
    assert!(editor.save().unwrap_err().contains("did not open"));
    assert!(files_in(&dir).is_empty());
}

#[test]
fn the_agent_cannot_open_save_or_name_a_file() {
    let (dir, path) = clip("refusals");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    for (id, params) in [
        ("file.open", json!({"path": "/tmp/other.fcproj"})),
        ("file.saveAs", json!({"path": "/tmp/other.fcproj"})),
        ("file.newProject", json!({})),
        ("file.import", json!({"paths": ["/tmp/other.mp4"]})),
        ("app.quit", json!({})),
        ("window.panel.MediaBrowser", json!({})),
        ("prefs.set", json!({})),
    ] {
        let (text, failed) = run(&mut editor, id, params);
        assert!(failed, "{id}: {text}");
        assert!(
            text.contains(id) || text.contains("not available"),
            "{id}: {text}"
        );
    }
    for tool in ["media_import", "ui_control", "ui_screenshot"] {
        let (text, failed) = call(&mut editor, tool, json!({}));
        assert!(failed && text.contains("not available"), "{tool}: {text}");
    }
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert!(!editor.is_dirty());
}

/// One frame as Margin's host runs it: the editor sees the input first, then the pass draws.
fn pass(editor: &mut FilmcraftEditor, mut raw: egui::RawInput) {
    let ctx = editor.ctx.clone();
    editor.before_input(&ctx, &mut raw);
    ctx.run_ui(raw, |ui| editor.ui(ui)).textures_delta.clear();
}

/// Blocked ids that have a default key binding. Each also has a menu entry in the full app.
const KEYED_BLOCKED: [&str; 4] = ["file.open", "file.saveAs", "file.newProject", "app.quit"];

#[test]
fn a_blocked_command_through_a_menu_is_refused_and_changes_nothing() {
    let (dir, path) = clip("menu-route");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let ctx = editor.ctx.clone();
    for id in KEYED_BLOCKED {
        let refusal =
            filmcraft_ui_egui::menus::invoke(&mut editor.app, &ctx, id, json!({})).expect_err(id);
        assert!(refusal.contains(id), "{id}: {refusal}");
    }
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert!(!editor.is_dirty());
}

#[test]
fn a_blocked_command_through_a_key_binding_is_refused_and_changes_nothing() {
    let (dir, path) = clip("key-route");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    // The first passes load the fonts, and a key pressed before that is not read.
    for _ in 0..3 {
        pass(&mut editor, egui::RawInput::default());
    }
    let mut pressed = 0;
    for id in KEYED_BLOCKED {
        let Some(keys) = editor.app.session.shortcuts.primary(id) else {
            continue;
        };
        let (modifiers, key) =
            filmcraft_ui_egui::menus::parse_shortcut(&keys).expect("a binding that parses");
        editor.app.ui.status.clear();
        let raw = egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        pass(&mut editor, raw);
        let status = editor.app.ui.status.clone();
        assert!(status.contains(id), "{id} on {keys}: {status:?}");
        pressed += 1;
    }
    assert!(pressed >= 2, "only {pressed} of the blocked ids have a key");
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert!(!editor.is_dirty());
}

#[test]
fn the_agent_lists_only_commands_it_may_run() {
    let (_dir, path) = clip("list");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let (text, failed) = call(&mut editor, "command_list", json!({}));
    assert!(!failed, "{text}");
    let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(rows.len() > 100, "{} commands", rows.len());
    let ids: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    assert!(ids.contains(&"timeline.razor"));
    for blocked in [
        "file.open",
        "file.saveAs",
        "app.quit",
        "mode.import",
        "sequence.renderInToOut",
        "project.ingestSettings",
    ] {
        assert!(!ids.contains(&blocked), "{blocked}");
    }
}

#[test]
fn every_command_is_decided_and_the_blocked_ones_say_why() {
    use filmcraft_ui_egui::embedded::{blocked, decided, refusal};
    let mut ids: Vec<String> = filmcraft_engine::command_specs()
        .iter()
        .map(|spec| spec.id.to_string())
        .collect();
    ids.extend(
        filmcraft_ui_egui::menus::external_commands()
            .iter()
            .map(|command| command.id.to_string()),
    );
    let undecided: Vec<&String> = ids.iter().filter(|id| !decided(id)).collect();
    assert!(
        undecided.is_empty(),
        "commands in neither the blocked nor the allowed list: {undecided:?}"
    );
    for id in [
        "file.newProject",
        "file.openDemoProject",
        "file.open",
        "file.save",
        "file.saveAs",
        "file.close",
        "file.revert",
        "file.recover",
        "file.projectManager",
        "media.createProxies",
        "sequence.renderEffectsInToOut",
        "sequence.renderInToOut",
        "sequence.renderSelection",
        "project.ingestSettings",
        "file.exportEdl",
        "mode.import",
        "app.quit",
        "app.about",
        "app.checkForUpdates",
        "app.settings.general",
        "prefs.set",
        "help.discord",
        "window.workspace.saveAs",
        "window.toggleFullScreen",
        "window.panel.Project",
        "window.panel.MediaBrowser",
        "window.panel.Libraries",
        "window.panel.ProjectNotes",
        "window.panel.Events",
        "script.run",
        "tts.generate",
    ] {
        if ids.iter().any(|known| known == id) {
            assert!(blocked(id), "{id} must be blocked");
            assert!(refusal(id).contains(id));
        }
    }
    for id in [
        "timeline.razor",
        "edit.undo",
        "file.newSequence",
        "file.exportMedia",
        "export.quick",
        "export.queue.add",
        "media.relink",
        "window.panel.Timeline",
        "window.panel.Program",
    ] {
        if ids.iter().any(|known| known == id) {
            assert!(!blocked(id), "{id} must be allowed");
        }
    }
}

/// How many of the jobs `jobs.list` gives have not finished.
fn running_jobs(jobs: &Value) -> usize {
    jobs.as_array().map_or(0, |all| {
        all.iter()
            .filter(|job| job["finished"].as_bool() != Some(true))
            .count()
    })
}

/// Waits until no export job is running, up to `seconds`.
fn wait_for_jobs(editor: &mut FilmcraftEditor, seconds: u64) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        let jobs = editor.app.session.execute("jobs.list", json!({})).unwrap();
        if running_jobs(&jobs) == 0 || std::time::Instant::now() > end {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The Export screen offers the clip's own folder and name, so the path it hands the session can be
/// the video itself. The export refuses it and the video stays as it was.
#[test]
fn an_export_onto_the_clip_itself_is_refused_and_the_clip_stays() {
    let _lock = export_lock();
    let (dir, path) = clip("export-onto-source");
    let before = std::fs::read(&path).unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    for target in [path.clone(), dir.join(".").join("clip.mp4")] {
        let why = editor
            .app
            .session
            .execute(
                "file.exportMedia",
                json!({"path": target, "format": "h264", "wait": true}),
            )
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(why.contains("write over"), "{why}");
    }
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(files_in(&dir), vec!["clip.mp4".to_string()]);
    assert!(!editor.is_dirty());
}

/// The Progress panel is hidden in a tab, so a job that fails has to say why in the status line.
#[test]
fn a_failed_export_says_why_in_the_status_line_once() {
    let _lock = export_lock();
    let (dir, path) = clip("export-status");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    // A job that fails after it started: the encoder declines the setting.
    editor
        .app
        .session
        .execute(
            "file.exportMedia",
            json!({"path": dir.join("declined.mp4"), "format": "h264", "bitrateMode": "crf", "wait": false}),
        )
        .unwrap();
    wait_for_jobs(&mut editor, 20);
    editor.app.embedded_prepare();
    let status = editor.app.ui.status.clone();
    assert!(
        status.contains("failed") && status.contains("declined"),
        "{status}"
    );
    assert!(!dir.join("declined.mp4").exists());
    // The same status is not set again for the same job.
    editor.app.ui.status.clear();
    editor.app.embedded_prepare();
    assert_eq!(editor.app.ui.status, "");
}

/// The export runs the way the Export screen runs it once Margin's Save panel has answered: the
/// session's own command, with the chosen path. An agent cannot start it.
#[test]
fn an_export_writes_an_mp4_beside_the_clip_and_a_cancelled_one_leaves_nothing() {
    let _lock = export_lock();
    let (dir, path) = clip("export");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let (text, failed) = run(
        &mut editor,
        "file.exportMedia",
        json!({"path": dir.join("agent.mp4")}),
    );
    assert!(failed && text.contains("not available"), "{text}");
    // A finished export.
    let done = dir.join("done.mp4");
    editor
        .app
        .session
        .execute(
            "file.exportMedia",
            json!({"path": done, "format": "h264", "wait": true}),
        )
        .unwrap();
    assert!(done.metadata().unwrap().len() > 1000);
    assert!(!editor.is_dirty());
    // A cancelled one: start it, cancel it at once, and look for the target and for leftovers.
    let cancelled = dir.join("cancelled.mp4");
    let started = editor
        .app
        .session
        .execute(
            "file.exportMedia",
            json!({"path": cancelled, "format": "h264", "scale": 24.0}),
        )
        .unwrap();
    let job = started["job"].as_u64().expect("the export names its job");
    // Wait for the file to appear: the export is under way, so the cancel stops it mid-file.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !cancelled.exists() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(cancelled.exists(), "the export never started");
    let running = editor.app.session.execute("jobs.list", json!({})).unwrap();
    assert_eq!(
        running_jobs(&running),
        1,
        "the export ended before it was cancelled: {running}"
    );
    editor
        .app
        .session
        .execute("jobs.cancel", json!({"job": job}))
        .unwrap();
    wait_for_jobs(&mut editor, 30);
    assert!(!cancelled.exists(), "{:?}", files_in(&dir));
    assert_eq!(files_in(&dir), ["clip.mp4", "done.mp4"]);
}

#[test]
fn a_missing_source_is_named_and_relinking_it_changes_what_the_next_save_stores() {
    let (dir, path) = clip("relink");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let bytes = editor.save().unwrap();
    editor.save_answered(true);
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();
    // The video moves to another folder while the project stays.
    let moved = dir.join("moved");
    std::fs::create_dir(&moved).unwrap();
    std::fs::rename(&path, moved.join("clip.mp4")).unwrap();
    let mut second = self::editor();
    second.open(&info(&project), bytes).unwrap();
    let missing = second
        .app
        .session
        .execute("media.findMissing", json!({}))
        .unwrap();
    let list = missing["missing"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{missing}");
    // (the path as text, not as JSON: JSON writes a Windows path's backslashes twice)
    let text = list[0]["path"].as_str().unwrap().to_string();
    assert!(text.contains("clip.mp4"), "{text}");
    assert!(text.contains(dir.to_str().unwrap()), "{text}");
    assert!(!second.is_dirty());
    // Margin's Open panel answered with the new place: the same command the Link Media dialog runs.
    let item = list[0]["item"].as_u64().unwrap();
    second
        .app
        .session
        .execute(
            "media.relink",
            json!({"item": item, "path": moved.join("clip.mp4")}),
        )
        .unwrap();
    assert!(second.is_dirty());
    let saved = String::from_utf8(second.save().unwrap()).unwrap();
    second.save_answered(true);
    assert!(!second.is_dirty());
    assert!(saved.contains("moved/clip.mp4"), "{saved}");
    let again = second
        .app
        .session
        .execute("media.findMissing", json!({}))
        .unwrap();
    assert!(again["missing"].as_array().unwrap().is_empty(), "{again}");
}

/// A copy of a fixture from `fixtures/formats/` in a fresh folder, or `None` when the fixture is
/// one `make_fixtures.sh` makes and the repo does not hold.
fn format_clip(name: &str) -> Option<(PathBuf, PathBuf)> {
    let src = manifest_dir().join("../fixtures/formats").join(name);
    if !src.exists() {
        return None;
    }
    // Two tests may copy the same fixture at once, so each copy gets its own folder.
    static COPIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let copy = COPIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "filmcraft-format-{name}-{}-{copy}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::copy(&src, &path).unwrap();
    Some((dir, path))
}

/// Draws a few frames, so the notice bar and the fonts are in.
fn draw(editor: &mut FilmcraftEditor, frames: usize) {
    for _ in 0..frames {
        pass(editor, egui::RawInput::default());
    }
}

/// A video in a format the build cannot decode opens as a sentence, never as an empty editor.
fn assert_does_not_open(name: &str, format: &str) {
    let Some((dir, path)) = format_clip(name) else {
        return;
    };
    let before = std::fs::read(&path).unwrap();
    let mut editor = editor();
    let why = editor.open(&info(&path), Vec::new()).unwrap_err();
    assert!(why.contains(name), "{why}");
    assert!(
        why.contains(&format!(
            "Its video is {format}, which the FilmCraft extension does not support."
        )),
        "{why}"
    );
    assert!(editor.broken.is_some());
    draw(&mut editor, 3);
    assert!(!editor.is_dirty());
    let refused = editor.save().unwrap_err();
    assert!(refused.contains("did not open"), "{refused}");
    assert_eq!(files_in(&dir), [name]);
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_prores_video_does_not_open_and_says_so() {
    assert_does_not_open("prores-422.mov", "ProRes");
}

#[test]
fn a_dnxhr_video_does_not_open_and_says_so() {
    assert_does_not_open("dnxhr-lb.mov", "DNxHR");
}

/// Only where `make_fixtures.sh` has made the file: it is 5 MB and not committed.
#[test]
fn a_dnxhd_video_does_not_open_and_says_so() {
    assert_does_not_open("dnxhd.mov", "DNxHD");
}

#[test]
fn e_ac_3_sound_opens_with_a_notice_that_stays() {
    let (dir, path) = format_clip("eac3.mp4").unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    assert!(editor.broken.is_none());
    assert!(!editor.is_dirty());
    draw(&mut editor, 3);
    let sentence = "The sound in eac3.mp4 is E-AC-3, which the FilmCraft extension does not support. The clip plays and exports without sound.";
    assert_eq!(editor.notices.1, [sentence]);
    // An edit and more frames leave it as it was.
    let (text, failed) = run(&mut editor, "timeline.razor", json!({"seconds": 0.5}));
    assert!(!failed, "{text}");
    draw(&mut editor, 3);
    assert_eq!(editor.notices.1, [sentence]);
    // The picture is there: the playhead frame is a PNG.
    let (_, failed) = call(&mut editor, "render_preview", json!({}));
    assert!(!failed);
    assert_eq!(files_in(&dir), ["eac3.mp4"]);
}

#[test]
fn ac_3_sound_opens_without_a_notice() {
    let (_dir, path) = format_clip("ac3.mp4").unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    draw(&mut editor, 3);
    assert!(editor.notices.1.is_empty(), "{:?}", editor.notices.1);
    assert!(editor.broken.is_none());
}

#[test]
fn an_mpeg_2_video_opens_and_shows_its_first_frame() {
    let (_dir, path) = format_clip("mpeg2.mov").unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    draw(&mut editor, 3);
    assert!(editor.notices.1.is_empty(), "{:?}", editor.notices.1);
    let reply = editor
        .mcp(json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "render_preview", "arguments": {}},
        }))
        .unwrap();
    let image = reply["result"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["type"] == "image")
        .expect("the reply holds an image");
    let png = base64_decode(image["data"].as_str().unwrap());
    let decoded = decode_png(&png);
    // testsrc2 is colourful: a frame that was not decoded is one flat colour.
    let first = &decoded[..3];
    assert!(
        decoded.chunks(3).any(|px| px != first),
        "the first frame is one flat colour"
    );
}

fn base64_decode(text: &str) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .unwrap()
}

/// The RGB bytes of a PNG.
fn decode_png(bytes: &[u8]) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut buffer = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buffer).unwrap();
    let channels = info.color_type.samples();
    buffer[..info.buffer_size()]
        .chunks(channels)
        .flat_map(|px| px[..3].to_vec())
        .collect()
}

#[test]
fn a_project_with_a_prores_clip_opens_names_it_and_saves_both_clips() {
    let (dir, path) = clip("two-clips");
    let (_prores_dir, prores) = format_clip("prores-422.mov").unwrap();
    let prores_in_dir = dir.join("prores-422.mov");
    std::fs::copy(&prores, &prores_in_dir).unwrap();
    // The project, made as an older build of the extension could: the video, then the second clip.
    let mut maker = editor();
    if !opens(&mut maker, &path) {
        return;
    }
    let imported = maker
        .app
        .session
        .execute(
            "file.import",
            json!({"paths": [prores_in_dir.to_string_lossy()]}),
        )
        .unwrap();
    assert!(imported["items"].as_array().is_some_and(|i| i.len() == 1));
    let bytes = maker.save().unwrap();
    maker.save_answered(true);
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();

    let mut editor = editor();
    editor.open(&info(&project), bytes).unwrap();
    assert!(editor.broken.is_none());
    draw(&mut editor, 3);
    assert_eq!(
        editor.notices.1,
        [
            "The video in prores-422.mov is ProRes, which the FilmCraft extension does not support. The clip stays in the project and cannot be played."
        ]
    );
    // The H.264 clip is on the timeline and draws.
    let (text, failed) = call(&mut editor, "render_preview", json!({}));
    assert!(!failed, "{text}");
    assert!(!editor.is_dirty());
    let (text, failed) = run(&mut editor, "timeline.razor", json!({"seconds": 0.5}));
    assert!(!failed, "{text}");
    let saved = editor.save().unwrap();
    let text = String::from_utf8_lossy(&saved);
    assert!(text.contains("clip.mp4"), "the H.264 clip is gone");
    assert!(text.contains("prores-422.mov"), "the ProRes clip is gone");
}

#[test]
fn the_export_screen_lists_no_prores_dnx_or_mxf_output() {
    use filmcraft_export::{Format, available};
    let offered: Vec<Format> = Format::ALL.into_iter().filter(|f| f.compiled()).collect();
    for removed in [
        Format::ProRes,
        Format::DnxHr,
        Format::MxfOp1a,
        Format::MxfOpAtom,
    ] {
        assert!(!offered.contains(&removed), "{removed:?} is offered");
        assert!(!available(removed), "{removed:?} is available");
    }
    for label in offered.iter().map(|f| f.label()) {
        for word in ["ProRes", "DNx", "MXF", "MPEG-2"] {
            assert!(!label.contains(word), "{label} is offered");
        }
    }
    // H.264 is listed where both system encoders exist, and only there (the format gate).
    let codecs = machine();
    assert_eq!(
        offered.contains(&Format::H264),
        codecs.h264_encoder && codecs.aac_encoder,
        "H.264 export against {}",
        codecs.describe()
    );
    // What stays is there.
    for kept in [Format::Apv, Format::Mjpeg, Format::PngSequence, Format::Wav] {
        assert!(offered.contains(&kept), "{kept:?} is gone");
    }
    // No built-in preset hides a removed format behind its name.
    let presets = filmcraft_export::builtin_presets();
    let shown: Vec<_> = presets
        .iter()
        .filter(|p| p.settings.format.compiled())
        .collect();
    assert!(shown.len() < presets.len() && !shown.is_empty());
    assert!(shown.iter().all(|p| offered.contains(&p.settings.format)));
}

/// Files in the folder an export without a `path` goes to, before and after.
fn default_export_files(editor: &FilmcraftEditor) -> Vec<String> {
    let dir = filmcraft_engine::export_tools::default_export_dir(&editor.app.session);
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_export_in_a_removed_format_is_refused_by_name_and_writes_nothing() {
    let (dir, path) = clip("export-refused");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let before = default_export_files(&editor);
    for (format, label) in [
        ("prores", "Apple ProRes"),
        ("dnxhr", "Avid DNxHR"),
        ("mxf", "MXF OP1a"),
    ] {
        // The agent's route: queue it, start it.
        let (text, failed) = run(&mut editor, "export.queue.clear", json!({}));
        assert!(!failed || text.contains("export.queue"), "{text}");
        let (text, failed) = run(&mut editor, "export.queue.add", json!({"format": format}));
        assert!(!failed, "{format}: {text}");
        let (text, failed) = run(&mut editor, "export.queue.start", json!({"wait": true}));
        assert!(!failed, "{format}: {text}");
        let (text, _) = run(&mut editor, "export.queue.list", json!({}));
        assert!(
            text.contains(&format!("{label} export is not available")),
            "{format}: {text}"
        );
        assert!(text.contains("failed"), "{format}: {text}");
        // The app's route, as the Export screen takes it after Margin's Save panel.
        let refused = editor
            .app
            .session
            .execute(
                "file.exportMedia",
                json!({"path": dir.to_string_lossy(), "format": format, "wait": true}),
            )
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains(&format!("{label} export is not available")),
            "{refused}"
        );
    }
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert_eq!(default_export_files(&editor), before);
}

#[test]
fn an_h264_and_aac_export_still_works() {
    let _lock = export_lock();
    let (dir, path) = clip("export-h264");
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let done = editor
        .app
        .session
        .execute(
            "file.exportMedia",
            json!({"path": out.to_string_lossy(), "format": "h264", "wait": true}),
        )
        .unwrap();
    let written = done["path"].as_str().unwrap().to_string();
    assert!(
        std::fs::metadata(&written).is_ok_and(|m| m.len() > 1000),
        "{done}"
    );
    // ffprobe, when it is installed, reads the file back: H.264 video and AAC sound.
    if let Ok(probe) = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name",
            "-of",
            "csv=p=0",
        ])
        .arg(&written)
        .output()
    {
        let codecs = String::from_utf8_lossy(&probe.stdout).into_owned();
        assert!(
            codecs.contains("h264") && codecs.contains("aac"),
            "{codecs}"
        );
    }
    assert_decodes(&written);
}

/// ffmpeg, when it is installed, decodes every picture and every sound sample of `path` without an
/// error: a file whose `avcC` has no parameter sets passes ffprobe's codec name and fails here.
fn assert_decodes(path: &str) {
    if let Ok(run) = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i", path, "-f", "null", "-"])
        .output()
    {
        let said = String::from_utf8_lossy(&run.stderr).into_owned();
        assert!(
            run.status.success() && said.trim().is_empty(),
            "{path}: {said}"
        );
    }
}

#[test]
fn commands_that_encode_prores_are_refused_and_write_nothing() {
    let (dir, path) = clip("prores-commands");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let before = default_export_files(&editor);
    for id in [
        "media.createProxies",
        "sequence.renderEffectsInToOut",
        "sequence.renderInToOut",
        "sequence.renderSelection",
        "project.ingestSettings",
    ] {
        let (text, failed) = run(&mut editor, id, json!({"enabled": true, "wait": true}));
        assert!(failed, "{id}: {text}");
        assert!(text.contains(id), "{id}: {text}");
        // The key and the menu route end in the same refusal.
        let ctx = editor.ctx.clone();
        let refusal =
            filmcraft_ui_egui::menus::invoke(&mut editor.app, &ctx, id, json!({})).expect_err(id);
        assert!(refusal.contains(id), "{id}: {refusal}");
    }
    assert!(!editor.is_dirty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert_eq!(default_export_files(&editor), before);
}

#[test]
fn a_project_that_ingests_to_prores_opens_with_ingest_off_and_says_so() {
    let (dir, path) = clip("ingest");
    let mut maker = editor();
    if !opens(&mut maker, &path) {
        return;
    }
    maker
        .app
        .session
        .execute(
            "project.ingestSettings",
            json!({"enabled": true, "action": "createProxies"}),
        )
        .unwrap();
    let bytes = maker.save().unwrap();
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();

    let mut editor = editor();
    editor.open(&info(&project), bytes).unwrap();
    draw(&mut editor, 3);
    assert!(!editor.app.session.project.settings.ingest.enabled);
    assert_eq!(editor.notices.1, [crate::formats::ingest_off()]);
    assert!(!editor.is_dirty());
}

#[test]
fn ingest_that_makes_h264_proxies_is_left_alone() {
    let (dir, path) = clip("ingest-h264");
    let mut maker = editor();
    if !opens(&mut maker, &path) {
        return;
    }
    maker
        .app
        .session
        .execute(
            "project.ingestSettings",
            json!({"enabled": true, "action": "createProxies", "preset": "h264_half"}),
        )
        .unwrap();
    let bytes = maker.save().unwrap();
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();

    let mut editor = editor();
    editor.open(&info(&project), bytes).unwrap();
    draw(&mut editor, 3);
    assert!(editor.app.session.project.settings.ingest.enabled);
    assert!(editor.notices.1.is_empty());
}

// What the editor says when the machine lacks a system codec. The probe is injected, so these run
// on every machine and the sentences are pinned word for word.

fn without(f: impl FnOnce(&mut SystemCodecs)) -> SystemCodecs {
    let mut codecs = SystemCodecs::ALL;
    f(&mut codecs);
    codecs
}

/// Opens the H.264 clip on a machine that has `codecs`, and returns the editor and the error.
fn open_with(name: &str, codecs: SystemCodecs) -> (FilmcraftEditor, PathBuf, String) {
    let (dir, path) = clip(name);
    let before = std::fs::read(&path).unwrap();
    let mut editor = editor();
    editor.codecs = codecs;
    let why = editor.open(&info(&path), Vec::new()).unwrap_err();
    assert!(why.starts_with("clip.mp4 did not open"), "{why}");
    assert!(editor.broken.is_some());
    // a video that did not open is never saved, and nothing is written beside it
    let refused = editor.save().unwrap_err();
    assert!(refused.contains("did not open"), "{refused}");
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    (editor, path, why)
}

#[test]
fn no_media_foundation_names_the_feature_pack_for_a_video() {
    let (_editor, _path, why) = open_with("no-mf", SystemCodecs::NONE);
    assert!(
        why.ends_with("Its video is H.264, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings, then open the file again."),
        "{why}"
    );
}

#[test]
fn a_machine_without_an_h264_decoder_says_so() {
    let (_editor, _path, why) = open_with("no-h264", without(|c| c.h264_decoder = false));
    assert!(
        why.ends_with("Its video is H.264, and Windows on this computer has no H.264 decoder."),
        "{why}"
    );
}

#[test]
fn a_machine_that_has_an_h264_decoder_opens_a_clip_without_hevc_or_aac() {
    // the clip is H.264: a missing HEVC or AAC decoder must not stop it from opening
    let (_dir, path) = clip("only-h264");
    let mut editor = editor();
    editor.codecs = without(|c| {
        c.hevc_decoder = false;
        c.h264_encoder = false;
        c.aac_encoder = false;
    });
    if !machine().h264_decoder {
        return;
    }
    editor.open(&info(&path), Vec::new()).unwrap();
}

#[test]
fn sound_without_media_foundation_is_a_notice_and_the_clip_plays_without_sound() {
    let found = crate::formats::Unsupported {
        clip: "talk.mp4".into(),
        stream: crate::formats::Stream::Sound,
        format: "AAC",
        why: crate::formats::Why::NoMediaFoundation,
    };
    assert_eq!(
        crate::formats::notice(&found),
        "The sound in talk.mp4 is AAC, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings. The clip plays without sound."
    );
}

#[test]
fn sound_without_an_aac_decoder_says_which_decoder_is_missing() {
    let found = crate::formats::Unsupported {
        clip: "talk.mp4".into(),
        stream: crate::formats::Stream::Sound,
        format: "AAC",
        why: crate::formats::Why::NoDecoder,
    };
    assert_eq!(
        crate::formats::notice(&found),
        "The sound in talk.mp4 is AAC, and this copy of Windows has no AAC decoder. Install the Media Feature Pack in Settings. The clip plays without sound."
    );
}

#[test]
fn hevc_without_the_extension_names_the_store_package() {
    for (codecs, expected) in [
        (
            without(|c| c.hevc_decoder = false),
            "Its video is HEVC. To play it, install HEVC Video Extensions from the Microsoft Store, then open the file again.",
        ),
        (
            SystemCodecs::NONE,
            "Its video is HEVC, and this copy of Windows has no Media Foundation to play it. Install the Media Feature Pack in Settings, then open the file again.",
        ),
    ] {
        let why = crate::formats::missing("HEVC", &codecs).unwrap();
        let found = crate::formats::Unsupported {
            clip: "a.mp4".into(),
            stream: crate::formats::Stream::Video,
            format: "HEVC",
            why,
        };
        assert_eq!(crate::formats::cannot_open(&found), expected);
    }
}

#[test]
fn a_machine_with_every_codec_adds_no_notice() {
    for format in ["H.264", "HEVC", "AAC"] {
        assert_eq!(crate::formats::missing(format, &SystemCodecs::ALL), None);
    }
}

// Encoder order and fallback. The factories below stand in for NVENC and for the Media Foundation
// encoder. Registered the way `register_hardware_decoders` registers the real ones (the system
// codecs first, so the hardware encoder is asked first), they are armed only while a test holds
// `export_lock`, so no other test sees them.

mod order {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU8, Ordering};

    use filmcraft_export::{
        EncodedPacket, EncoderFrame, ExportError, ExportSettings, Format, VideoEncoder,
        register_encoder,
    };
    use filmcraft_isobmff::{AvcConfig, SampleEntry};

    /// 0 off, 1 the hardware encoder fails, 2 the hardware encoder takes the export.
    static MODE: AtomicU8 = AtomicU8::new(0);
    static ASKED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    fn asked(who: &'static str) {
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).push(who);
    }

    struct Fake(&'static str);

    impl VideoEncoder for Fake {
        fn sample_entry(&self) -> SampleEntry {
            SampleEntry::avc(
                AvcConfig::new(vec![vec![0x67, 0x42, 0xC0, 0x1E]], vec![vec![0x68]], 4),
                64,
                64,
            )
        }
        fn timescale(&self) -> u32 {
            30
        }
        fn encode(&mut self, _: &EncoderFrame) -> filmcraft_export::Result<Vec<EncodedPacket>> {
            Err(ExportError::Encode(format!("{} encoder reached", self.0)))
        }
        fn flush(&mut self) -> filmcraft_export::Result<Vec<EncodedPacket>> {
            Ok(Vec::new())
        }
    }

    type Made = Option<filmcraft_export::Result<Box<dyn VideoEncoder>>>;

    fn hardware(
        format: Format,
        _: u32,
        _: u32,
        _: filmcraft_time::FrameRate,
        _: &ExportSettings,
    ) -> Made {
        let mode = MODE.load(Ordering::SeqCst);
        if mode == 0 || format != Format::H264 {
            return None;
        }
        asked("hardware");
        Some(if mode == 1 {
            Err(ExportError::Encode(
                "the hardware encoder failed to start".into(),
            ))
        } else {
            Ok(Box::new(Fake("hardware")))
        })
    }

    fn system(
        format: Format,
        _: u32,
        _: u32,
        _: filmcraft_time::FrameRate,
        _: &ExportSettings,
    ) -> Made {
        if MODE.load(Ordering::SeqCst) == 0 || format != Format::H264 {
            return None;
        }
        asked("system");
        Some(Ok(Box::new(Fake("system"))))
    }

    /// Exports the open clip as H.264 with `mode` armed, and returns the error and who was asked.
    fn export_with(mode: u8) -> (String, Vec<&'static str>) {
        let _lock = super::export_lock();
        // the order `register_hardware_decoders` uses: system codecs first, then the hardware
        register_encoder(system);
        register_encoder(hardware);
        let (dir, path) = super::clip(&format!("order-{mode}"));
        let mut editor = super::editor();
        if !super::opens(&mut editor, &path) {
            return (String::new(), Vec::new());
        }
        ASKED.lock().unwrap_or_else(|e| e.into_inner()).clear();
        MODE.store(mode, Ordering::SeqCst);
        let result = editor.app.session.execute(
            "file.exportMedia",
            serde_json::json!({"path": dir.join("out.mp4"), "format": "h264", "wait": true}),
        );
        MODE.store(0, Ordering::SeqCst);
        let who = ASKED.lock().unwrap_or_else(|e| e.into_inner()).clone();
        (result.err().map(|e| e.to_string()).unwrap_or_default(), who)
    }

    #[test]
    fn a_hardware_encoder_that_fails_to_start_hands_the_export_to_the_system_encoder() {
        let (why, who) = export_with(1);
        if who.is_empty() {
            return; // the clip did not open on this machine; the sentence was checked
        }
        assert_eq!(who, ["hardware", "system"]);
        assert!(why.contains("system encoder reached"), "{why}");
    }

    #[test]
    fn a_hardware_encoder_that_works_is_asked_first_and_the_system_encoder_never() {
        let (why, who) = export_with(2);
        if who.is_empty() {
            return;
        }
        assert_eq!(who, ["hardware"]);
        assert!(why.contains("hardware encoder reached"), "{why}");
    }
}

/// A trimmed range goes through the editor's export path and comes out as H.264 video and AAC
/// sound of the length asked for. Where the machine has no H.264 or AAC encoder the export is
/// refused and writes nothing (`FILMCRAFT_EXPECT_MF=1` makes that a failure). When
/// `FILMCRAFT_EXPORT_DIR` is set the file is kept there, for a look with ffprobe and ffmpeg.
#[test]
fn a_trimmed_range_exports_as_h264_and_aac_of_the_length_asked_for() {
    let _lock = export_lock();
    let (dir, path) = clip("export-range");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let out = dir.join("range.mp4");
    let params = json!({
        "path": out, "format": "h264", "wait": true,
        "range": "custom", "startSeconds": 0.5, "endSeconds": 1.5,
    });
    let codecs = machine();
    if !(codecs.h264_encoder && codecs.aac_encoder) {
        let why = editor
            .app
            .session
            .execute("file.exportMedia", params)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(why.contains("H.264"), "{why}");
        assert!(
            !codecs_required(),
            "FILMCRAFT_EXPECT_MF or FILMCRAFT_EXPECT_GST=1 is set and this machine has no H.264 or AAC encoder: {why}"
        );
        assert!(!out.exists());
        assert_eq!(files_in(&dir), ["clip.mp4"]);
        return;
    }
    editor
        .app
        .session
        .execute("file.exportMedia", params)
        .unwrap();
    let bytes = std::fs::read(&out).unwrap();
    if let Some(keep) = std::env::var_os("FILMCRAFT_EXPORT_DIR") {
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::write(Path::new(&keep).join("range.mp4"), &bytes).unwrap();
    }
    let source = filmcraft_codecs::open_bytes("range.mp4", std::sync::Arc::from(bytes)).unwrap();
    let info = source.info();
    let video = info.video.as_ref().unwrap();
    assert!(video.codec.starts_with("H.264"), "{}", video.codec);
    let audio = info.audio_streams.first().unwrap();
    assert!(
        audio.codec.to_lowercase().contains("aac"),
        "{}",
        audio.codec
    );
    let seconds = info.duration.seconds();
    assert!((seconds - 1.0).abs() < 1.5 / 30.0, "{seconds} s");
    // the file decodes: ffmpeg reads all of it, and so does this machine's decoder for one picture
    assert_decodes(&out.to_string_lossy());
    let rate = video.frame_rate;
    source
        .video_frame(filmcraft_media::FrameRequest::full(
            rate.frame_duration() * 15,
        ))
        .unwrap();
    assert_eq!(files_in(&dir), ["clip.mp4", "range.mp4"]);
}

/// A range that runs to the end of the clip keeps the end of the sound. On Windows the decoder
/// holds back the last unit, so the exported sound used to end 21 ms before the picture. The
/// sound's length is read where ffprobe is installed; `FILMCRAFT_EXPORT_DIR` keeps the file.
#[test]
fn a_range_to_the_end_exports_sound_as_long_as_the_picture() {
    let _lock = export_lock();
    let (dir, path) = clip("export-to-end");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let codecs = machine();
    if !(codecs.h264_encoder && codecs.aac_encoder) {
        return;
    }
    let out = dir.join("to-end.mp4");
    editor
        .app
        .session
        .execute(
            "file.exportMedia",
            json!({
                "path": out, "format": "h264", "wait": true,
                "range": "custom", "startSeconds": 1.0, "endSeconds": 2.0,
            }),
        )
        .unwrap();
    if let Some(keep) = std::env::var_os("FILMCRAFT_EXPORT_DIR") {
        std::fs::create_dir_all(&keep).unwrap();
        std::fs::copy(&out, Path::new(&keep).join("to-end.mp4")).unwrap();
    }
    assert_decodes(&out.to_string_lossy());
    let length = |kind: &str| -> Option<f64> {
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", kind])
            .args(["-show_entries", "stream=duration", "-of", "csv=p=0"])
            .arg(&out)
            .output()
            .ok()?;
        String::from_utf8_lossy(&probe.stdout).trim().parse().ok()
    };
    if let (Some(video), Some(audio)) = (length("v:0"), length("a:0")) {
        assert!(
            audio >= video - 1e-6,
            "the sound is {audio} s, the picture {video} s"
        );
    }
}

/// The empty project Margin's New file menu creates: what FilmCraft's own new project saves as.
fn new_project_bytes() -> Vec<u8> {
    let mut editor = editor();
    editor.project_path = "/nonexistent-margin-test/Untitled.fcproj".into();
    editor.name = "Untitled.fcproj".into();
    editor.services.set_project(&editor.project_path, None);
    editor
        .app
        .session
        .execute("file.newProject", json!({ "name": "Untitled" }))
        .unwrap();
    editor.project_bytes().unwrap()
}

/// Writes `templates/project.fcproj` to the folder named by `MARGIN_WRITE_FIXTURES`. Run by hand.
#[test]
#[ignore = "writes the New file template"]
fn write_new_project_template() {
    let Some(dir) = std::env::var_os("MARGIN_WRITE_FIXTURES") else {
        return;
    };
    std::fs::write(Path::new(&dir).join("project.fcproj"), new_project_bytes()).unwrap();
}

#[test]
fn the_new_file_template_opens_as_an_empty_project() {
    let template = std::fs::read(manifest_dir().join("../templates/project.fcproj")).unwrap();
    assert_eq!(template, new_project_bytes());
    let dir = std::env::temp_dir().join(format!("filmcraft-template-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let draft = dir.join("Untitled.fcproj");
    let mut editor = editor();
    editor.open(&info(&draft), template).unwrap();
    assert!(editor.broken.is_none());
    assert!(editor.app.session.project.items.is_empty());
    assert!(!editor.changed());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every text shape of a frame with where it sits, in screen points.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &egui::epaint::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::epaint::Shape::Vec(inner) => inner.iter().for_each(|s| walk(s, out)),
            egui::epaint::Shape::Text(text) => out.push((
                text.galley.text().to_string(),
                text.galley.rect.translate(text.pos.to_vec2()),
            )),
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// Draws the editor at `screen` points wide until it settles, and returns the last frame's text.
fn frame_texts(editor: &mut FilmcraftEditor, screen: f32) -> Vec<(String, egui::Rect)> {
    let mut shapes = Vec::new();
    for _ in 0..4 {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(screen, 900.0),
            )),
            ..Default::default()
        };
        let ctx = editor.ctx.clone();
        editor.before_input(&ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| editor.ui(ui));
        out.textures_delta.clear();
        shapes = out.shapes;
    }
    texts(&shapes)
}

/// The registered rect of an element of the last frame.
fn rect_of(editor: &FilmcraftEditor, id: &str) -> Option<egui::Rect> {
    editor.app.auto.find(id).map(|e| {
        egui::Rect::from_min_size(
            egui::pos2(e.rect[0], e.rect[1]),
            egui::vec2(e.rect[2], e.rect[3]),
        )
    })
}

/// Opens the clip, selects its video or its sound, and animates `animate` (`effect`, `param`) with
/// a keyframe away from the playhead, so the arrows show beside the diamonds.
fn selected(name: &str, audio: bool, animate: &[(&str, &str)]) -> Option<FilmcraftEditor> {
    let (_dir, path) = clip(name);
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return None;
    }
    let session = &mut editor.app.session;
    let sequence = session.active_sequence().unwrap();
    let id = if audio {
        sequence.audio_tracks[0].items[0].id
    } else {
        sequence.video_tracks[0].items[0].id
    };
    session
        .execute("timeline.select", json!({"clips": [id.0]}))
        .unwrap();
    for (effect, param) in animate {
        session
            .execute(
                "effects.addKeyframe",
                json!({"clip": id.0, "effect": effect, "param": param}),
            )
            .unwrap();
    }
    // the keyframes are at the start; the playhead moves off them
    session
        .execute(
            "playhead.set",
            json!({"time": filmcraft_time::TICKS_PER_SECOND / 4}),
        )
        .unwrap();
    Some(editor)
}

/// The value texts of the Properties panel in a frame: the numbers with their unit, and Pan's.
fn values(editor: &FilmcraftEditor, all: &[(String, egui::Rect)]) -> Vec<(String, egui::Rect)> {
    let panel_left = rect_of(editor, "properties.speed").unwrap().min.x;
    let panel_right = editor
        .app
        .auto
        .query("properties.")
        .iter()
        .filter(|e| e.id.ends_with(".addKeyframe"))
        .map(|e| e.rect[0] + e.rect[2])
        .fold(0.0, f32::max)
        + 20.0;
    all.iter()
        .filter(|(text, rect)| {
            let number = text.trim_end_matches(" X").trim_end_matches(" Y");
            let number = number.trim_end_matches(" %").trim_end_matches(" °");
            let number = number.trim_end_matches(" dB");
            rect.min.x >= panel_left
                && rect.max.x <= panel_right
                && !number.is_empty()
                && number
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '-')
        })
        .cloned()
        .collect()
}

/// Asserts that no value of the Properties panel meets a keyframe diamond or arrow.
fn assert_clear(editor: &FilmcraftEditor, values: &[(String, egui::Rect)], at: f32) {
    let navigators: Vec<_> = editor
        .app
        .auto
        .query("properties.")
        .into_iter()
        .filter(|e| {
            e.id.ends_with(".addKeyframe")
                || e.id.ends_with(".prevKeyframe")
                || e.id.ends_with(".nextKeyframe")
        })
        .collect();
    assert!(!navigators.is_empty(), "no navigators at {at}");
    for (text, value) in values {
        for nav in &navigators {
            let rect = egui::Rect::from_min_size(
                egui::pos2(nav.rect[0], nav.rect[1]),
                egui::vec2(nav.rect[2], nav.rect[3]),
            );
            assert!(
                !value.intersects(rect),
                "{text:?} at {value:?} is under {} at {rect:?} (screen {at})",
                nav.id
            );
        }
    }
}

#[test]
fn properties_values_stay_clear_of_the_keyframe_diamonds_in_a_narrow_panel() {
    let animate = [
        ("motion", "position"),
        ("motion", "anchor"),
        ("motion", "scale"),
        ("motion", "rotation"),
        ("opacity", "opacity"),
    ];
    let Some(mut editor) = selected("props-narrow", false, &animate) else {
        return;
    };
    // the Properties column is 28% of the screen: 504 points at the first size, 252 at the last,
    // below the 290 points a narrow dock has in the screenshots of #134
    for screen in [1800.0, 1400.0, 1100.0, 1000.0, 900.0] {
        let all = frame_texts(&mut editor, screen);
        let found = values(&editor, &all);
        assert!(
            found.iter().any(|(t, _)| t.ends_with(" X"))
                && found.iter().any(|(t, _)| t.ends_with(" Y"))
                && found.iter().any(|(t, _)| t.ends_with(" %"))
                && found.iter().any(|(t, _)| t.ends_with(" °")),
            "the values are missing at {screen}: {found:?}"
        );
        assert_clear(&editor, &found, screen);
    }
}

#[test]
fn properties_values_of_a_wide_panel_start_150_points_into_the_row_and_share_a_line() {
    let Some(mut editor) = selected("props-wide", false, &[("motion", "position")]) else {
        return;
    };
    let all = frame_texts(&mut editor, 1800.0);
    let found = values(&editor, &all);
    let label = all
        .iter()
        .find(|(t, _)| t == "Position")
        .map(|(_, r)| *r)
        .unwrap();
    let row_left = label.min.x - 18.0;
    let x = found.iter().find(|(t, _)| t.ends_with(" X")).unwrap().1;
    let y = found.iter().find(|(t, _)| t.ends_with(" Y")).unwrap().1;
    // the number is painted 2 points inside its 4 point padding
    assert!(
        (x.min.x - (row_left + 150.0 + 2.0)).abs() < 0.6,
        "{x:?} {row_left}"
    );
    assert!((x.center().y - y.center().y).abs() < 0.6, "{x:?} {y:?}");
    assert_clear(&editor, &found, 1800.0);
}

#[test]
fn properties_level_and_pan_of_a_narrow_panel_are_readable_and_clear_of_the_diamond() {
    let Some(mut editor) = selected("props-audio", true, &[("volume", "level")]) else {
        return;
    };
    for screen in [1800.0, 1100.0, 1000.0, 900.0] {
        let all = frame_texts(&mut editor, screen);
        let found = values(&editor, &all);
        assert!(
            found.iter().any(|(t, _)| t.ends_with(" dB")),
            "Level is missing at {screen}: {found:?}"
        );
        assert!(
            found.len() >= 2,
            "Level and Pan are both drawn at {screen}: {found:?}"
        );
        assert_clear(&editor, &found, screen);
    }
}
