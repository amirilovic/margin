//! The editor on a small committed clip (`fixtures/small.mp4`, made by `fixtures/make_small.sh`).
//! The tests drive it as Margin does (`open`, `save`, `save_answered`, `reload`, `mcp`) and as
//! an agent does (`tools/call`).

use std::path::{Path, PathBuf};

use filmcraft_os_codecs::SystemCodecs;
use margin_editor::{Editor, ExportRequest, ExportStatus, FileInfo, MarginFiles};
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
            text.contains(id)
                || text.contains("not available")
                || text == margin_editor::commands::import_refusal(),
            "{id}: {text}"
        );
    }
    for tool in ["ui_control", "ui_screenshot"] {
        let (text, failed) = call(&mut editor, tool, json!({}));
        assert!(failed && text.contains("not available"), "{tool}: {text}");
    }
    // The agent's own `file.import` is refused with the sentence that sends it to Margin's tool.
    let (text, failed) = run(&mut editor, "file.import", json!({"paths": ["/tmp/x.mp4"]}));
    assert!(failed, "{text}");
    assert_eq!(text, margin_editor::commands::import_refusal());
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
    // The commands Margin blocks stay in the list, marked as blocked and disabled.
    for blocked in [
        "file.open",
        "file.saveAs",
        "app.quit",
        "mode.import",
        "sequence.renderInToOut",
        "project.ingestSettings",
    ] {
        let row = rows.iter().find(|row| row["id"] == blocked).expect(blocked);
        assert_eq!(row["blockedBy"], "margin", "{blocked}");
        assert_eq!(row["enabled"], false, "{blocked}");
    }
    // `enabled_only` leaves them out.
    let (text, failed) = call(&mut editor, "command_list", json!({"enabled_only": true}));
    assert!(!failed, "{text}");
    let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
    assert!(rows.iter().all(|row| row.get("blockedBy").is_none()));
    assert!(rows.iter().any(|row| row["id"] == "timeline.razor"));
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
        "window.panel.MediaBrowser",
        "projectPanel.revealProject",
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
        "window.panel.Project",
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
    assert!(failed && text.contains("export_document"), "{text}");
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
        // The queue's route: add it, start it. (The agent cannot run these commands: Margin exports
        // for it.)
        let _ = editor.app.session.execute("export.queue.clear", json!({}));
        let session = &mut editor.app.session;
        session
            .execute("export.queue.add", json!({"format": format}))
            .unwrap();
        session
            .execute("export.queue.start", json!({"wait": true}))
            .unwrap();
        let text = session
            .execute("export.queue.list", json!({}))
            .unwrap()
            .to_string();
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

/// The ingest settings a saved project holds.
fn saved_ingest(bytes: &[u8]) -> Value {
    let project: Value = serde_json::from_slice(bytes).unwrap();
    project["project"]["settings"]["ingest"].clone()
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
    editor.open(&info(&project), bytes.clone()).unwrap();
    draw(&mut editor, 3);
    // The tab keeps ingest off while it is open, so an import writes nothing beside its source.
    // The file keeps its own setting.
    assert!(!editor.app.session.project.settings.ingest.enabled);
    assert!(editor.notices.1.is_empty());
    assert!(!editor.is_dirty());
    assert_eq!(
        saved_ingest(&editor.encode().unwrap()),
        json!({"enabled": true, "action": "createProxies", "destination": null, "preset": "h264_half"})
    );
    assert!(!editor.app.session.project.settings.ingest.enabled);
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

// ---------------------------------------------------------------------------------------------
// Export through Margin's shared export (#143)
// ---------------------------------------------------------------------------------------------

/// The `export` request Margin sends for `target`: a hidden file in the target's folder to write
/// into, which does not exist yet.
fn request(id: u64, dir: &Path, target: &str, options: Value) -> ExportRequest {
    ExportRequest {
        id,
        format: "mp4".into(),
        options,
        file: dir.join(format!(".{target}.margin-export-{id}")),
        target: dir.join(target),
    }
}

/// Polls the export as Margin does, about every 200 ms, until it ends.
fn finish(editor: &mut FilmcraftEditor, id: u64) -> ExportStatus {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match editor.poll_export(id) {
            ExportStatus::Running(fraction) => {
                assert!(fraction.is_none_or(|f| (0.0..=1.0).contains(&f)));
                assert!(std::time::Instant::now() < end, "the export never ended");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            ended => return ended,
        }
    }
}

/// What ffprobe says about `path`, when it is installed.
fn probe(path: &Path) -> Option<Value> {
    let out = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

fn seconds_of(probe: &Value) -> f64 {
    probe["format"]["duration"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .unwrap_or_default()
}

/// The length of the active sequence in seconds.
fn sequence_seconds(editor: &FilmcraftEditor) -> f64 {
    editor
        .app
        .session
        .active_sequence()
        .map(|q| q.duration().seconds())
        .unwrap()
}

/// A larger picture, so the export takes long enough to be seen and cancelled while it runs.
fn make_export_slow(editor: &mut FilmcraftEditor) {
    let item = editor.app.session.project.items.keys().next().unwrap().0;
    editor
        .app
        .session
        .execute(
            "file.newSequence",
            json!({"name": "big", "fromItem": item, "width": 3840, "height": 2160}),
        )
        .unwrap();
}

#[test]
fn file_export_opens_the_export_screen_and_writes_nothing() {
    let (dir, path) = clip("show-export");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    assert_eq!(editor.app.ui.mode, filmcraft_ui_egui::state::Mode::Edit);
    editor.show_export();
    assert_eq!(editor.app.ui.mode, filmcraft_ui_egui::state::Mode::Export);
    // The screen draws, and nothing ran: no job, no file, no edit.
    for _ in 0..3 {
        pass(&mut editor, egui::RawInput::default());
    }
    assert_eq!(editor.app.ui.mode, filmcraft_ui_egui::state::Mode::Export);
    assert!(editor.app.session.jobs.is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    assert!(!editor.is_dirty());
    // Asking again leaves the screen open.
    editor.show_export();
    assert_eq!(editor.app.ui.mode, filmcraft_ui_egui::state::Mode::Export);
}

#[test]
fn an_export_is_an_h264_mp4_with_sound_of_the_whole_sequence() {
    let _lock = export_lock();
    let (dir, path) = clip("margin-export");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    // In and Out marks do not shorten it: the whole sequence is exported.
    let marked = editor
        .app
        .session
        .execute("markers.markIn", json!({"seconds": 0.5}));
    assert!(marked.is_ok(), "{marked:?}");
    let dirty = editor.is_dirty();
    let asked = request(1, &dir, "out.mp4", json!({}));
    assert_eq!(editor.begin_export(asked.clone()), Some(Ok(())));
    let ended = finish(&mut editor, 1);
    assert_eq!(ended, ExportStatus::Written(Vec::new()));
    // The video is in the file Margin named, and the engine left nothing else.
    let size = std::fs::metadata(&asked.file).unwrap().len();
    assert!(size > 1000, "{size} bytes");
    assert_eq!(files_in(&dir), [".out.mp4.margin-export-1", "clip.mp4"]);
    assert!(!asked.target.exists());
    if let Some(info) = probe(&asked.file) {
        let kinds: Vec<(&str, &str)> = info["streams"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["codec_type"].as_str().unwrap(),
                    s["codec_name"].as_str().unwrap(),
                )
            })
            .collect();
        assert!(kinds.contains(&("video", "h264")), "{kinds:?}");
        assert!(kinds.contains(&("audio", "aac")), "{kinds:?}");
        let video = info["streams"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["codec_type"] == "video")
            .unwrap();
        assert_eq!(
            (video["width"].as_u64(), video["height"].as_u64()),
            (Some(160), Some(90))
        );
        assert!(
            (seconds_of(&info) - sequence_seconds(&editor)).abs() < 0.15,
            "{} s against {} s",
            seconds_of(&info),
            sequence_seconds(&editor)
        );
    }
    assert_decodes(&asked.file.to_string_lossy());
    assert_eq!(editor.is_dirty(), dirty);
    // The poll of an export that ended is not answered twice.
    assert!(matches!(editor.poll_export(1), ExportStatus::Failed(_)));
}

#[test]
fn an_export_includes_unsaved_edits_and_changes_nothing_in_the_project() {
    let _lock = export_lock();
    let (dir, path) = clip("export-edits");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    // Cut the clip at one second and delete the second half.
    let (text, failed) = run(&mut editor, "timeline.razor", json!({"seconds": 1.0}));
    assert!(!failed, "{text}");
    let (inspect, _) = call(&mut editor, "sequence_inspect", json!({}));
    let inspect: Value = serde_json::from_str(&inspect).unwrap();
    let second_half: Vec<u64> = ["video", "audio"]
        .iter()
        .flat_map(|kind| inspect[kind].as_array().cloned().unwrap_or_default())
        .flat_map(|track| track["items"].as_array().cloned().unwrap_or_default())
        .filter(|clip| clip["start"].as_i64().unwrap_or(0) > 0)
        .filter_map(|clip| clip["clip"].as_u64())
        .collect();
    assert!(!second_half.is_empty(), "{inspect}");
    let (text, failed) = run(
        &mut editor,
        "timeline.delete",
        json!({"clips": second_half}),
    );
    assert!(!failed, "{text}");
    assert!((sequence_seconds(&editor) - 1.0).abs() < 0.05);
    let (dirty, undo, project) = (
        editor.is_dirty(),
        editor.app.session.history.undo.len(),
        editor.app.session.project.clone(),
    );
    assert!(dirty);
    let asked = request(2, &dir, "edited.mp4", json!({}));
    assert_eq!(editor.begin_export(asked.clone()), Some(Ok(())));
    assert_eq!(finish(&mut editor, 2), ExportStatus::Written(Vec::new()));
    if let Some(info) = probe(&asked.file) {
        assert!(
            (seconds_of(&info) - 1.0).abs() < 0.15,
            "{} s",
            seconds_of(&info)
        );
    }
    // The tab is as it was: still unsaved, the same edits to undo, the same project.
    assert!(editor.is_dirty());
    assert_eq!(editor.app.session.history.undo.len(), undo);
    assert!(std::sync::Arc::ptr_eq(
        &editor.app.session.project,
        &project
    ));
    assert_eq!(files_in(&dir), [".edited.mp4.margin-export-2", "clip.mp4"]);
}

#[test]
fn the_strip_shows_a_running_export_and_a_cancel_leaves_no_file() {
    let _lock = export_lock();
    let (dir, path) = clip("export-cancel");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    make_export_slow(&mut editor);
    let dirty = editor.is_dirty();
    let asked = request(3, &dir, "slow.mp4", json!({}));
    assert_eq!(editor.begin_export(asked.clone()), Some(Ok(())));
    // The strip's rows are the running exports, named by the file the person asked for.
    let rows = filmcraft_ui_egui::embedded::running_exports(&editor.app);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].name, "slow.mp4");
    pass(&mut editor, egui::RawInput::default());
    // The Cancel button of the strip does this.
    filmcraft_ui_egui::embedded::cancel_export(&editor.app, rows[0].job);
    assert_eq!(
        finish(&mut editor, 3),
        ExportStatus::Failed("The export was cancelled.".into())
    );
    let job = editor
        .app
        .session
        .jobs
        .iter()
        .find(|job| job.id == rows[0].job)
        .unwrap();
    let result = job.result.lock().unwrap().clone().unwrap();
    assert_eq!(result.err().as_deref(), Some("cancelled"));
    assert!(filmcraft_ui_egui::embedded::running_exports(&editor.app).is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"], "no partial file stays");
    // A cancel says nothing in the status line.
    editor.app.ui.status.clear();
    editor.app.embedded_prepare();
    assert_eq!(editor.app.ui.status, "");
    assert_eq!(editor.is_dirty(), dirty);
}

#[test]
fn when_margin_gives_up_the_export_stops_and_leaves_no_file() {
    let _lock = export_lock();
    let (dir, path) = clip("export-give-up");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    make_export_slow(&mut editor);
    assert_eq!(
        editor.begin_export(request(4, &dir, "late.mp4", json!({}))),
        Some(Ok(()))
    );
    editor.cancel_export(4);
    wait_for_jobs(&mut editor, 60);
    assert!(filmcraft_ui_egui::embedded::running_exports(&editor.app).is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    // Nothing more is reported for it.
    assert!(matches!(editor.poll_export(4), ExportStatus::Failed(_)));
}

#[test]
fn a_cancelled_export_that_finishes_first_still_leaves_no_file() {
    let _lock = export_lock();
    let (dir, path) = clip("export-cancel-late");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    assert_eq!(
        editor.begin_export(request(6, &dir, "late.mp4", json!({}))),
        Some(Ok(()))
    );
    // Wait until the render is done, then cancel: nobody polls for it any more.
    wait_for_jobs(&mut editor, 60);
    editor.cancel_export(6);
    editor.sweep_cancelled();
    assert!(editor.cancelled.is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn a_tab_closed_during_an_export_stops_it_and_leaves_no_file() {
    let _lock = export_lock();
    let (dir, path) = clip("export-close");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    make_export_slow(&mut editor);
    assert_eq!(
        editor.begin_export(request(7, &dir, "closed.mp4", json!({}))),
        Some(Ok(()))
    );
    // The render has started writing when the tab closes.
    for _ in 0..100 {
        if files_in(&dir).len() > 1 {
            break;
        }
        pass(&mut editor, egui::RawInput::default());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(files_in(&dir).len() > 1, "the export wrote nothing yet");
    // Margin closes the document: it drops the editor and polls no more.
    drop(editor);
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn a_failed_export_says_why_and_leaves_no_file() {
    let _lock = export_lock();
    let (dir, path) = clip("export-fails");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    // The file to write into is below a file, so the export fails after it started.
    let mut asked = request(5, &dir, "fails.mp4", json!({}));
    asked.file = path.join(".fails.mp4.margin-export-5");
    assert_eq!(editor.begin_export(asked), Some(Ok(())));
    let ExportStatus::Failed(why) = finish(&mut editor, 5) else {
        panic!("the export did not fail");
    };
    assert!(
        !why.is_empty() && why != "The export was cancelled.",
        "{why}"
    );
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    // The tab's status line says which export failed and why.
    editor.app.embedded_prepare();
    let status = editor.app.ui.status.clone();
    assert!(
        status.contains("fails.mp4") && status.contains("failed"),
        "{status}"
    );
    assert!(filmcraft_ui_egui::embedded::running_exports(&editor.app).is_empty());
}

#[test]
fn the_project_file_and_its_media_are_never_the_target() {
    let _lock = export_lock();
    let (dir, path) = clip("export-target");
    let before = std::fs::read(&path).unwrap();
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    for (target, names) in [
        (path.clone(), "uses"),
        (dir.join(".").join("clip.mp4"), "uses"),
        (dir.join("sub").join("..").join("clip.mp4"), "uses"),
        (dir.join("clip.fcproj"), "project file"),
    ] {
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut asked = request(6, &dir, "unused.mp4", json!({}));
        asked.target = target.clone();
        let Some(Err(why)) = editor.begin_export(asked) else {
            panic!("{target:?} was not refused");
        };
        assert!(why.contains(names), "{why}");
        assert!(why.contains(&target.file_name().unwrap().to_string_lossy().into_owned()));
    }
    assert!(editor.app.session.jobs.is_empty(), "no job started");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    std::fs::remove_dir(dir.join("sub")).unwrap();
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

/// A caption over the whole clip.
fn add_caption(editor: &mut FilmcraftEditor) {
    let (text, failed) = run(
        editor,
        "captions.add",
        json!({"text": "BURNED IN", "seconds": 0.0, "durationSeconds": 2.0}),
    );
    assert!(!failed, "{text}");
}

/// One frame of the video at one second, as raw RGB, when ffmpeg is installed.
fn frame_at_one_second(file: &Path) -> Option<Vec<u8>> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-ss", "1.0", "-i"])
        .arg(file)
        .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[test]
fn captions_are_burned_in_only_when_asked_for_and_the_result_says_when_they_are_left_out() {
    let _lock = export_lock();
    let (dir, path) = clip("export-captions");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    if !(machine().h264_encoder && machine().aac_encoder) {
        return;
    }
    add_caption(&mut editor);
    // Without the option: no captions in the picture, and a warning.
    let plain = request(7, &dir, "plain.mp4", json!({}));
    assert_eq!(editor.begin_export(plain.clone()), Some(Ok(())));
    let ExportStatus::Written(warnings) = finish(&mut editor, 7) else {
        panic!("the export failed");
    };
    assert_eq!(warnings, [crate::export::CAPTIONS_LEFT_OUT]);
    assert!(warnings[0].contains("captions"));
    // With it: no warning, and the picture is not the one without captions.
    let burned = request(8, &dir, "burned.mp4", json!({"captions": true}));
    assert_eq!(editor.begin_export(burned.clone()), Some(Ok(())));
    assert_eq!(finish(&mut editor, 8), ExportStatus::Written(Vec::new()));
    // The option false is the same as no option.
    let off = request(9, &dir, "off.mp4", json!({"captions": false}));
    assert_eq!(editor.begin_export(off), Some(Ok(())));
    assert_eq!(
        finish(&mut editor, 9),
        ExportStatus::Written(vec![crate::export::CAPTIONS_LEFT_OUT.to_string()])
    );
    if let (Some(without), Some(with)) = (
        frame_at_one_second(&plain.file),
        frame_at_one_second(&burned.file),
    ) {
        assert_eq!(without.len(), with.len());
        let differing = without.iter().zip(&with).filter(|(a, b)| a != b).count();
        assert!(
            differing > 100,
            "{differing} bytes differ: no caption in the picture"
        );
    }
    // A sequence without captions has nothing to warn about.
    let (dir, path) = clip("export-no-captions");
    let mut editor = self::editor();
    assert!(opens(&mut editor, &path));
    let plain = request(10, &dir, "plain.mp4", json!({}));
    assert_eq!(editor.begin_export(plain), Some(Ok(())));
    assert_eq!(finish(&mut editor, 10), ExportStatus::Written(Vec::new()));
}

#[test]
fn a_project_with_no_sequence_or_an_empty_one_has_nothing_to_export() {
    let (dir, path) = clip("export-nothing");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    // An empty sequence.
    editor
        .app
        .session
        .execute("file.newSequence", json!({"name": "empty"}))
        .unwrap();
    let Some(Err(why)) = editor.begin_export(request(11, &dir, "empty.mp4", json!({}))) else {
        panic!("an empty sequence was exported");
    };
    assert!(why.contains("nothing to export"), "{why}");
    // No sequence at all.
    let mut bare = self::editor();
    bare.app
        .session
        .execute("file.newProject", json!({"name": "bare"}))
        .unwrap();
    let Some(Err(why)) = bare.begin_export(request(12, &dir, "bare.mp4", json!({}))) else {
        panic!("a project without a sequence was exported");
    };
    assert!(why.contains("nothing to export"), "{why}");
    assert!(editor.app.session.jobs.is_empty() && bare.app.session.jobs.is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn a_system_without_an_h264_encoder_says_so_and_writes_no_file() {
    let (dir, path) = clip("export-no-encoder");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    editor.codecs = without(|c| {
        c.framework = filmcraft_os_codecs::Framework::GStreamer;
        c.h264_encoder = false;
    });
    let Some(Err(why)) = editor.begin_export(request(13, &dir, "none.mp4", json!({}))) else {
        panic!("exported without an encoder");
    };
    assert_eq!(
        Some(why.clone()),
        crate::formats::export_notice(&editor.codecs)
    );
    assert!(why.contains("H.264 encoder"), "{why}");
    assert!(editor.app.session.jobs.is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
}

#[test]
fn another_format_or_a_project_that_did_not_open_is_refused() {
    let (dir, path) = clip("export-other");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let mut asked = request(14, &dir, "x.mov", json!({}));
    asked.format = "mov".into();
    let Some(Err(why)) = editor.begin_export(asked) else {
        panic!("an unknown format was exported");
    };
    assert!(why.contains("mov"), "{why}");
    let (mut broken, _path, _why) = open_with("export-broken", without(|c| c.h264_decoder = false));
    if broken.broken.is_some() {
        let Some(Err(why)) = broken.begin_export(request(15, &dir, "b.mp4", json!({}))) else {
            panic!("a file that did not open was exported");
        };
        assert!(why.contains("did not open"), "{why}");
    }
    assert!(editor.app.session.jobs.is_empty());
}

#[test]
fn the_agent_cannot_run_an_export_command_and_is_told_about_margins_export() {
    let (dir, path) = clip("export-agent");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    for id in [
        "file.exportMedia",
        "file.exportFrame",
        "mode.export",
        "export.quick",
    ] {
        let (text, failed) = run(&mut editor, id, json!({}));
        assert!(failed, "{id}: {text}");
        assert!(text.contains("export_document"), "{id}: {text}");
    }
    let (text, failed) = run(
        &mut editor,
        "file.exportMedia",
        json!({"path": dir.join("agent.mp4")}),
    );
    assert!(failed && text.contains("export_document"), "{text}");
    assert_eq!(editor.app.ui.mode, filmcraft_ui_egui::state::Mode::Edit);
    assert!(editor.app.session.jobs.is_empty());
    assert_eq!(files_in(&dir), ["clip.mp4"]);
    // The list marks them as blocked by Margin.
    let (text, failed) = call(&mut editor, "command_list", json!({"filter": "export"}));
    assert!(!failed, "{text}");
    let rows: Vec<Value> = serde_json::from_str(&text).unwrap();
    for id in [
        "file.exportMedia",
        "file.exportFrame",
        "mode.export",
        "export.quick",
    ] {
        let row = rows.iter().find(|row| row["id"] == id).expect(id);
        assert_eq!(row["blockedBy"], "margin", "{id}");
        assert_eq!(row["enabled"], false, "{id}");
        assert_eq!(row["instead"], "export_document", "{id}");
    }
}

// Imports: `media_import` for Margin's `import_files`, the Import button and a drop. The files are
// only read.

fn fixture(name: &str) -> PathBuf {
    manifest_dir().join("../fixtures").join(name)
}

/// A photo, a clip and a sound in `dir`, copied from the committed fixtures.
fn media_files(dir: &Path) -> [PathBuf; 3] {
    [
        ("small.jpg", "photo.jpg"),
        ("small.mp4", "extra.mp4"),
        ("small.mp3", "sound.mp3"),
    ]
    .map(|(from, to)| {
        let path = dir.join(to);
        std::fs::copy(fixture(from), &path).unwrap();
        path
    })
}

fn media_import(editor: &mut FilmcraftEditor, arguments: Value) -> (Value, bool) {
    let (text, failed) = call(editor, "media_import", arguments);
    (
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
        failed,
    )
}

fn item_count(editor: &FilmcraftEditor) -> usize {
    editor.app.session.project.items.len()
}

fn undo_count(editor: &FilmcraftEditor) -> usize {
    editor.app.session.history.undo.len()
}

/// The folder as a person sees it: each file's name, bytes and modification time.
fn folder_state(dir: &Path) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read(entry.path()).unwrap_or_default(),
                entry.metadata().unwrap().modified().unwrap(),
            )
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all
}

fn bin_names(editor: &FilmcraftEditor) -> Vec<String> {
    editor
        .app
        .session
        .project
        .root
        .children
        .iter()
        .filter_map(|child| match child {
            filmcraft_project::BinEntry::Bin(bin) => Some(bin.name.clone()),
            filmcraft_project::BinEntry::Item(_) => None,
        })
        .collect()
}

fn items_of_bin(editor: &FilmcraftEditor, bin: u64) -> Vec<u64> {
    editor
        .app
        .session
        .project
        .root
        .find_bin(filmcraft_project::BinId(bin))
        .unwrap()
        .children
        .iter()
        .filter_map(|child| match child {
            filmcraft_project::BinEntry::Item(id) => Some(id.0),
            filmcraft_project::BinEntry::Bin(_) => None,
        })
        .collect()
}

#[test]
fn media_import_adds_a_photo_a_clip_and_a_sound_as_one_undo_step() {
    let (dir, path) = clip("import-s1");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let paths = media_files(&dir);
    let (items_before, undo_before) = (item_count(&editor), undo_count(&editor));
    let (answer, failed) = media_import(&mut editor, json!({"paths": paths}));
    assert!(!failed, "{answer}");
    assert_eq!(answer["failed"], json!([]));
    let items = answer["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{answer}");
    for (item, path) in items.iter().zip(&paths) {
        assert_eq!(item["path"], path.to_string_lossy().as_ref());
        assert!(item["id"].is_u64(), "{item}");
        assert_eq!(
            item["name"],
            path.file_name().unwrap().to_string_lossy().as_ref()
        );
    }
    let kinds: Vec<&str> = items.iter().filter_map(|i| i["kind"].as_str()).collect();
    assert_eq!(kinds, ["Still Image", "Movie", "Audio"]);
    assert_eq!(item_count(&editor), items_before + 3);
    assert_eq!(undo_count(&editor), undo_before + 1);
    assert_eq!(editor.app.session.history.undo.last().unwrap().0, "Import");
    assert!(editor.is_dirty());
    // Each id can be placed on the sequence.
    let placed = |editor: &mut FilmcraftEditor| -> usize {
        let (text, _) = call(editor, "sequence_inspect", json!({}));
        let sequence: Value = serde_json::from_str(&text).unwrap();
        ["video", "audio"]
            .iter()
            .flat_map(|kind| sequence[kind].as_array().unwrap().clone())
            .map(|track| track["items"].as_array().unwrap().len())
            .sum()
    };
    let before = placed(&mut editor);
    for (n, item) in items.iter().enumerate() {
        let (text, failed) = run(
            &mut editor,
            "timeline.place",
            json!({"item": item["id"], "time": n as i64 * 5 * filmcraft_time::TICKS_PER_SECOND}),
        );
        assert!(!failed, "{text}");
    }
    assert!(placed(&mut editor) > before);
    // The three placements are three steps. The next undo takes the whole import back.
    for _ in 0..3 {
        let (text, failed) = run(&mut editor, "edit.undo", json!({}));
        assert!(!failed, "{text}");
    }
    assert_eq!(placed(&mut editor), before);
    assert_eq!(item_count(&editor), items_before + 3);
    let (text, failed) = run(&mut editor, "edit.undo", json!({}));
    assert!(!failed, "{text}");
    assert_eq!(item_count(&editor), items_before);
    assert_eq!(undo_count(&editor), undo_before);
    assert!(!editor.is_dirty());
}

#[test]
fn media_import_imports_what_it_can_and_names_each_path_it_cannot() {
    let (dir, path) = clip("import-s2");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let [photo, ..] = media_files(&dir);
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "not media").unwrap();
    let missing = dir.join("gone.jpg");
    let before = item_count(&editor);
    let (answer, failed) = media_import(
        &mut editor,
        json!({"paths": [missing, photo.clone(), notes.clone()]}),
    );
    assert!(!failed, "{answer}");
    assert_eq!(answer["items"].as_array().unwrap().len(), 1, "{answer}");
    assert_eq!(answer["items"][0]["path"], photo.to_string_lossy().as_ref());
    let failures = answer["failed"].as_array().unwrap();
    assert_eq!(failures.len(), 2, "{answer}");
    assert_eq!(failures[0]["path"], missing.to_string_lossy().as_ref());
    assert_eq!(failures[1]["path"], notes.to_string_lossy().as_ref());
    for failure in failures {
        let reason = failure["reason"].as_str().unwrap();
        assert!(reason.len() > 8, "{failure}");
        assert!(!reason.contains(dir.to_str().unwrap()), "{failure}");
    }
    assert_eq!(item_count(&editor), before + 1);
    // Nothing imported: the call answers, the project does not change.
    let undo = undo_count(&editor);
    let (answer, failed) = media_import(&mut editor, json!({"paths": [notes]}));
    assert!(!failed, "{answer}");
    assert_eq!(answer["items"], json!([]));
    assert_eq!(answer["failed"].as_array().unwrap().len(), 1);
    assert_eq!(undo_count(&editor), undo);
}

#[test]
fn media_import_into_a_bin_by_id_by_name_or_as_a_new_bin() {
    let (dir, path) = clip("import-s3");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let [photo, video, sound] = media_files(&dir);
    let made = editor
        .app
        .session
        .execute("file.newBin", json!({"name": "Footage"}))
        .unwrap();
    let footage = made["bin"].as_u64().unwrap();
    // By id.
    let (answer, failed) = media_import(&mut editor, json!({"paths": [photo], "into": footage}));
    assert!(!failed, "{answer}");
    let by_id = answer["items"][0]["id"].as_u64().unwrap();
    assert_eq!(items_of_bin(&editor, footage), [by_id]);
    // By name.
    let (answer, failed) = media_import(&mut editor, json!({"paths": [sound], "into": "Footage"}));
    assert!(!failed, "{answer}");
    let by_name = answer["items"][0]["id"].as_u64().unwrap();
    assert_eq!(items_of_bin(&editor, footage), [by_id, by_name]);
    assert_eq!(bin_names(&editor), ["Footage"]);
    // A name no bin has makes one new top-level bin, in the same undo step.
    let undo = undo_count(&editor);
    let (answer, failed) = media_import(&mut editor, json!({"paths": [video], "into": "B-roll"}));
    assert!(!failed, "{answer}");
    assert_eq!(bin_names(&editor), ["Footage", "B-roll"]);
    assert_eq!(undo_count(&editor), undo + 1);
    let new_item = answer["items"][0]["id"].as_u64().unwrap();
    let new_bin = editor
        .app
        .session
        .project
        .root
        .children
        .iter()
        .find_map(|child| match child {
            filmcraft_project::BinEntry::Bin(bin) if bin.name == "B-roll" => Some(bin.id.0),
            _ => None,
        })
        .unwrap();
    assert_eq!(items_of_bin(&editor, new_bin), [new_item]);
    let (text, failed) = run(&mut editor, "edit.undo", json!({}));
    assert!(!failed, "{text}");
    assert_eq!(bin_names(&editor), ["Footage"]);
    assert!(
        editor
            .app
            .session
            .project
            .item(filmcraft_project::ItemId(new_item))
            .is_none()
    );
}

#[test]
fn media_import_into_an_id_that_is_no_bin_fails_and_changes_nothing() {
    let (dir, path) = clip("import-s3-bad");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let [photo, ..] = media_files(&dir);
    let (items, undo) = (item_count(&editor), undo_count(&editor));
    let sequence = editor.app.session.state.active_sequence.unwrap().0;
    for into in [json!(987_654), json!(sequence), json!(true), json!("")] {
        let (answer, failed) = media_import(&mut editor, json!({"paths": [photo], "into": into}));
        assert!(failed, "{into}: {answer}");
        assert!(answer.as_str().unwrap().contains("`into`"), "{answer}");
        assert_eq!(item_count(&editor), items);
        assert_eq!(undo_count(&editor), undo);
        assert!(bin_names(&editor).is_empty());
    }
    for arguments in [json!({}), json!({"paths": []}), json!({"paths": [3]})] {
        let (answer, failed) = media_import(&mut editor, arguments);
        assert!(failed, "{answer}");
        assert_eq!(item_count(&editor), items);
    }
}

/// A project saved with the ingest setting Copy, opened again in a tab.
fn copying_project(name: &str) -> Option<(PathBuf, FilmcraftEditor, MarginFiles, Vec<u8>)> {
    let (dir, path) = clip(name);
    let mut maker = editor();
    if !opens(&mut maker, &path) {
        return None;
    }
    maker
        .app
        .session
        .execute(
            "project.ingestSettings",
            json!({"enabled": true, "action": "copy"}),
        )
        .unwrap();
    let bytes = maker.save().unwrap();
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();
    let ctx = egui::Context::default();
    let files = MarginFiles::new(ctx.clone());
    let mut tab = FilmcraftEditor::new(&ctx, files.clone());
    tab.open(&info(&project), bytes.clone()).unwrap();
    Some((dir, tab, files, bytes))
}

/// A file dropped on the tab, as Margin hands it over.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// `egui` pointer and key input for one frame at a screen the app lays out in.
fn frame_with(editor: &mut FilmcraftEditor, events: Vec<egui::Event>, dropped: Vec<PathBuf>) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1400.0, 900.0),
        )),
        events,
        dropped_files: dropped
            .into_iter()
            .map(|path| std::sync::Arc::new(Dropped(path)) as egui::DroppedFileHandle)
            .collect(),
        ..Default::default()
    };
    pass(editor, raw);
}

fn settle(editor: &mut FilmcraftEditor) {
    for _ in 0..4 {
        frame_with(editor, Vec::new(), Vec::new());
    }
}

/// Presses the left button at `at` and lets go in the next frame.
fn click(editor: &mut FilmcraftEditor, at: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame_with(editor, vec![egui::Event::PointerMoved(at)], Vec::new());
    frame_with(editor, vec![button(true)], Vec::new());
    frame_with(editor, vec![button(false)], Vec::new());
}

#[test]
fn the_project_has_ingest_off_in_the_tab_and_on_in_the_file() {
    let Some((_dir, mut tab, _files, bytes)) = copying_project("ingest-kept") else {
        return;
    };
    assert!(!tab.app.session.project.settings.ingest.enabled);
    assert!(!tab.is_dirty());
    assert_eq!(saved_ingest(&tab.encode().unwrap()), saved_ingest(&bytes));
    assert_eq!(saved_ingest(&bytes)["enabled"], true);
    assert!(!tab.app.session.project.settings.ingest.enabled);
    // An edit and a save keep the setting too.
    run(&mut tab, "timeline.razor", json!({"seconds": 1.0}));
    let saved = tab.save().unwrap();
    assert_eq!(saved_ingest(&saved)["enabled"], true);
    let mut third = editor();
    third.open(&info(&_dir.join("clip.fcproj")), saved).unwrap();
    assert!(!third.app.session.project.settings.ingest.enabled);
    assert!(third.ingest_kept.as_ref().is_some_and(|kept| kept.enabled));
}

#[test]
fn nothing_beside_the_source_changes_when_the_project_copies_on_import() {
    let Some((dir, mut tab, files, _bytes)) = copying_project("import-s4") else {
        return;
    };
    let [photo, video, sound] = media_files(&dir);
    let dropped = dir.join("dropped.jpg");
    std::fs::copy(fixture("small.jpg"), &dropped).unwrap();
    let picked = dir.join("picked.mp3");
    std::fs::copy(fixture("small.mp3"), &picked).unwrap();
    let before = folder_state(&dir);
    let items = item_count(&tab);

    // Through `media_import`.
    let (answer, failed) = media_import(&mut tab, json!({"paths": [photo, video, sound]}));
    assert!(!failed, "{answer}");
    assert_eq!(answer["items"].as_array().unwrap().len(), 3);
    // A drop.
    settle(&mut tab);
    frame_with(&mut tab, Vec::new(), vec![dropped]);
    settle(&mut tab);
    // A pick.
    let (id, request) = ask_for_files(&mut tab, &files);
    assert_eq!(request.kind, margin_editor::PickKind::OpenMany);
    assert!(files.answered(id, Some(vec![picked.to_string_lossy().into_owned()])));
    settle(&mut tab);
    assert!(item_count(&tab) >= items + 4, "{} items", item_count(&tab));

    assert!(
        tab.app.session.jobs.is_empty(),
        "{:?}",
        tab.app.session.jobs.len()
    );
    assert_eq!(folder_state(&dir), before);
}

/// Runs File > Import, as the button and Cmd+I do, and returns the request it sent to Margin.
fn ask_for_files(
    tab: &mut FilmcraftEditor,
    files: &MarginFiles,
) -> (u64, margin_editor::PickRequest) {
    let ctx = tab.ctx.clone();
    filmcraft_ui_egui::menus::invoke(&mut tab.app, &ctx, "file.import", json!({})).unwrap();
    for _ in 0..4 {
        if let Some(asked) = files.next_request() {
            return asked;
        }
        settle(tab);
    }
    panic!("the Import command did not ask Margin for files");
}

fn tab_with_files(name: &str) -> Option<(PathBuf, FilmcraftEditor, MarginFiles)> {
    let (dir, path) = clip(name);
    let ctx = egui::Context::default();
    let files = MarginFiles::new(ctx.clone());
    let mut tab = FilmcraftEditor::new(&ctx, files.clone());
    if !opens(&mut tab, &path) {
        return None;
    }
    Some((dir, tab, files))
}

fn centre_of(editor: &FilmcraftEditor, id: &str) -> egui::Pos2 {
    rect_of(editor, id).expect(id).center()
}

/// What Margin does when it shows the Open panel and the person picks `paths`.
fn pick(tab: &mut FilmcraftEditor, files: &MarginFiles, paths: &[&Path]) {
    let mut asked = None;
    for _ in 0..4 {
        asked = files.next_request();
        if asked.is_some() {
            break;
        }
        settle(tab);
    }
    let (id, request) = asked.expect("the tab asked Margin for files");
    assert_eq!(request.kind, margin_editor::PickKind::OpenMany);
    let media: Vec<&str> = request
        .filters
        .iter()
        .flat_map(|f| f.extensions.iter())
        .map(String::as_str)
        .collect();
    for extension in ["mp4", "mp3", "jpg"] {
        assert!(media.contains(&extension), "{extension} in {media:?}");
    }
    let paths = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    assert!(files.answered(id, Some(paths)));
    settle(tab);
}

#[test]
fn the_tab_shows_the_project_panel_and_an_import_button_that_asks_margin_for_files() {
    let Some((dir, mut tab, files)) = tab_with_files("import-s6") else {
        return;
    };
    settle(&mut tab);
    assert!(
        tab.app
            .ui
            .dock
            .contains(&filmcraft_ui_egui::dock::PanelKind::Project),
        "the Project panel is not in the layout"
    );
    assert!(
        !tab.app
            .ui
            .dock
            .contains(&filmcraft_ui_egui::dock::PanelKind::MediaBrowser)
    );
    let import = rect_of(&tab, "embedded.import").expect("an Import… button");
    let export = rect_of(&tab, "embedded.export").expect("an Export… button");
    assert!(import.max.x < export.min.x, "{import:?} {export:?}");
    assert_eq!(import.height(), export.height());
    assert_eq!(import.width(), export.width());
    let [photo, ..] = media_files(&dir);
    let before = item_count(&tab);
    let at = centre_of(&tab, "embedded.import");
    click(&mut tab, at);
    pick(&mut tab, &files, &[&photo]);
    assert_eq!(item_count(&tab), before + 1);
    let shown: Vec<String> = frame_texts(&mut tab, 1400.0)
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert!(
        shown.iter().any(|text| text.contains("photo.jpg")),
        "the Project panel does not list photo.jpg: {shown:?}"
    );
    // The panel's own items are in Margin's tab, not in the project file's folder.
    assert!(tab.is_dirty());
}

#[test]
fn cmd_i_asks_margin_for_files_and_a_cancel_imports_nothing() {
    let Some((_dir, mut tab, files)) = tab_with_files("import-s6-key") else {
        return;
    };
    for _ in 0..3 {
        settle(&mut tab);
    }
    let keys = tab
        .app
        .session
        .shortcuts
        .primary("file.import")
        .expect("a shortcut");
    let (modifiers, key) = filmcraft_ui_egui::menus::parse_shortcut(&keys).expect("it parses");
    let press = egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    };
    frame_with(&mut tab, vec![press], Vec::new());
    let before = item_count(&tab);
    let mut asked = None;
    for _ in 0..4 {
        asked = files.next_request();
        if asked.is_some() {
            break;
        }
        settle(&mut tab);
    }
    let (id, request) = asked.expect("Cmd+I asked Margin for files");
    assert_eq!(request.kind, margin_editor::PickKind::OpenMany);
    assert!(files.answered(id, None));
    settle(&mut tab);
    assert_eq!(item_count(&tab), before);
    assert!(!tab.is_dirty());
}

#[test]
fn a_dropped_media_file_is_imported_and_any_other_file_goes_back_to_margin() {
    let Some((dir, mut tab, _files)) = tab_with_files("import-s7") else {
        return;
    };
    settle(&mut tab);
    let [photo, video, sound] = media_files(&dir);
    let project = dir.join("other.fcproj");
    let notes = dir.join("notes.srt");
    let edl = dir.join("cut.edl");
    let unknown = dir.join("readme.txt");
    let all = [&photo, &video, &sound, &project, &notes, &edl, &unknown];
    let mut raw = egui::RawInput::default();
    for path in all {
        raw.dropped_files
            .push(std::sync::Arc::new(Dropped(path.clone())));
        raw.hovered_files.push(egui::HoveredFile {
            path: Some(path.clone()),
            mime: String::new(),
        });
    }
    let ctx = tab.ctx.clone();
    tab.before_input(&ctx, &mut raw);
    let kept: Vec<PathBuf> = raw
        .dropped_files
        .iter()
        .map(|f| f.path().to_path_buf())
        .collect();
    assert_eq!(kept, [photo.clone(), video.clone(), sound.clone()]);
    let hovered: Vec<PathBuf> = raw
        .hovered_files
        .iter()
        .filter_map(|f| f.path.clone())
        .collect();
    assert_eq!(hovered, kept);
    // Margin sends back what is no longer in the list: that is the project, the subtitles, the
    // edit list and the text file.
    let refused: Vec<&PathBuf> = all.into_iter().filter(|p| !kept.contains(p)).collect();
    assert_eq!(refused, [&project, &notes, &edl, &unknown]);
    // A dropped photo comes into the project.
    settle(&mut tab);
    let before = item_count(&tab);
    frame_with(&mut tab, Vec::new(), vec![photo]);
    settle(&mut tab);
    assert_eq!(item_count(&tab), before + 1);
}

#[test]
fn imported_media_is_still_there_and_online_after_a_save_and_a_reopen() {
    let (dir, path) = clip("import-s8");
    let mut editor = editor();
    if !opens(&mut editor, &path) {
        return;
    }
    let paths = media_files(&dir);
    let (answer, failed) = media_import(&mut editor, json!({"paths": paths}));
    assert!(!failed, "{answer}");
    let bytes = editor.save().unwrap();
    editor.save_answered(true);
    let project = dir.join("clip.fcproj");
    std::fs::write(&project, &bytes).unwrap();
    let mut second = self::editor();
    second.open(&info(&project), bytes).unwrap();
    assert!(second.app.session.offline.missing.is_empty());
    let status = second
        .app
        .session
        .execute("media.status", json!({}))
        .unwrap();
    let rows = status.as_array().unwrap();
    // The clip and the three imports.
    assert_eq!(rows.len(), 4, "{status}");
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy();
        let row = rows
            .iter()
            .find(|row| row["name"] == name.as_ref())
            .unwrap_or_else(|| panic!("{name} is not in the project: {status}"));
        assert_eq!(row["status"], "online", "{row}");
        assert!(
            row["path"].as_str().unwrap().ends_with(name.as_ref()),
            "{row}"
        );
        assert_eq!(
            std::fs::canonicalize(row["path"].as_str().unwrap()).unwrap(),
            std::fs::canonicalize(path).unwrap()
        );
    }
    assert!(!second.is_dirty());
}
