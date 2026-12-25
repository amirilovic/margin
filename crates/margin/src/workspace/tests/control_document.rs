//! `margin screenshot` through the control connection's request channel. The window's own frame
//! needs a real window server, so the checks here are the ones that happen before and after the
//! picture: which tabs can be taken, what a dry run leaves alone, where a picture may go, and the
//! extension editor's last frame, which the test extension draws.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::Duration;

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::export::{Open, open_xtest};
use super::*;
use crate::control::ControlRequest;

fn attach(o: &Open, cx: &mut VisualTestContext) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| {
        o.view
            .update(cx, |this, cx| this.attach_control(rx, window, cx))
    });
    tx
}

/// Sends `command` with `cwd` set to the fixture's folder and returns the answer. The picture is
/// written on the background executor, so this pumps the window until the answer comes.
fn call(
    o: &Open,
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    command: &str,
    input: Value,
    dry_run: bool,
) -> Reply {
    let line = json!({
        "v": 1, "command": command, "input": input, "dry_run": dry_run,
        "cwd": o.f.dir.path().to_string_lossy(),
    });
    let prepared = match prepare(&line.to_string()) {
        Ok(prepared) => prepared,
        Err(err) => return Reply::Err(err),
    };
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, _waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(ControlRequest {
        prepared,
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if let Ok(answered) = answer.try_recv() {
            return answered;
        }
        assert!(std::time::Instant::now() < deadline, "no answer");
        std::thread::sleep(Duration::from_millis(5));
        // The test clock stands still, and a picture of a tab that never showed waits on a timer.
        cx.executor().advance_clock(Duration::from_millis(5));
    }
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

fn error(reply: Reply) -> margin_control::ControlError {
    match reply {
        Reply::Err(err) => err,
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
}

fn shot(file: &Path, out: &str, focus: bool) -> Value {
    json!({"file": file.to_string_lossy(), "out": out, "focus": focus})
}

fn active(o: &Open, cx: &mut VisualTestContext) -> Option<String> {
    o.view
        .read_with(cx, |this, _| this.active.map(|ix| this.tabs[ix].name()))
}

/// The window with the extension tab behind and `other.md` in front.
fn behind(
    cx: &mut TestAppContext,
) -> (
    Open,
    &mut VisualTestContext,
    UnboundedSender<ControlRequest>,
    std::path::PathBuf,
) {
    let (o, cx) = open_xtest(cx, "hello");
    let tx = attach(&o, cx);
    let other = o.f.file("other.md", b"# other\n");
    let opened = call(
        &o,
        &tx,
        cx,
        "open",
        json!({"file": other.to_string_lossy(), "focus": true}),
        false,
    );
    ok(opened);
    assert_eq!(active(&o, cx).as_deref(), Some("other.md"));
    (o, cx, tx, other)
}

#[gpui::test]
fn an_extension_tab_behind_that_has_drawn_nothing_says_so(cx: &mut TestAppContext) {
    // The test window lays nothing out, so the editor has no frame, and it is not starting
    // either, so waiting would not help. The frame itself is checked against the built app.
    let (o, cx, tx, _other) = behind(cx);
    let err = error(call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&o.file, "frame.png", false),
        false,
    ));
    assert_eq!(err.code.as_str(), "not_supported");
    let hint = err.to_value()["hint"].as_str().unwrap().to_string();
    assert!(hint.contains("--focus"), "{hint}");
    assert!(!hint.contains("wait for it to start"), "{hint}");
    assert_eq!(active(&o, cx).as_deref(), Some("other.md"));
    assert!(!o.f.dir.path().join("frame.png").exists());
}

#[gpui::test]
fn the_commands_that_read_a_never_shown_extension_tab_answer_within_five_seconds(
    cx: &mut TestAppContext,
) {
    let (o, cx) = open_xtest(cx, "front");
    let tx = attach(&o, cx);
    let file = o.f.file("back.xtest", b"never shown");
    cx.update(|window, cx| {
        o.view.update(cx, |this, cx| {
            let ix = this.open_file_tab(&file, false, window, cx).unwrap();
            this.settle_background_tab(ix, cx);
        })
    });
    cx.run_until_parked();
    let started = std::time::Instant::now();
    let read = ok(call(
        &o,
        &tx,
        cx,
        "read",
        json!({"file": file.to_string_lossy()}),
        false,
    ));
    assert_eq!(read["text"], "never shown");
    let selection = ok(call(
        &o,
        &tx,
        cx,
        "selection",
        json!({"file": file.to_string_lossy()}),
        false,
    ));
    assert!(selection["selection"].is_null(), "{selection}");
    let shot_reply = call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&file, "back.png", false),
        false,
    );
    // The test editor draws no frames, so the picture itself is checked against the built app.
    // Here the editor started behind the front tab and the hint says so.
    match shot_reply {
        Reply::Ok(_) => assert!(o.f.dir.path().join("back.png").exists()),
        Reply::Err(err) => {
            let hint = err.to_value()["hint"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert!(hint.contains("started its editor behind"), "{hint}");
            assert!(hint.contains("--focus"), "{hint}");
            assert!(!hint.contains("wait for it to start"), "{hint}");
        }
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(active(&o, cx).as_deref(), Some("note.xtest"));
}

#[gpui::test]
fn a_built_in_tab_behind_needs_focus_and_stays_where_it_is(cx: &mut TestAppContext) {
    let (o, cx, tx, other) = behind(cx);
    // Bring the extension tab to the front: `other.md` is a built-in tab behind now.
    ok(call(
        &o,
        &tx,
        cx,
        "open",
        json!({"file": o.file.to_string_lossy(), "focus": true}),
        false,
    ));
    assert_eq!(active(&o, cx).as_deref(), Some("note.xtest"));
    let err = error(call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&other, "md.png", false),
        false,
    ));
    assert_eq!(err.code.as_str(), "not_supported");
    assert!(err.to_value()["hint"].as_str().unwrap().contains("--focus"));
    assert_eq!(active(&o, cx).as_deref(), Some("note.xtest"));
    assert!(!o.f.dir.path().join("md.png").exists());
}

#[gpui::test]
fn a_dry_run_writes_and_changes_nothing(cx: &mut TestAppContext) {
    let (o, cx, tx, other) = behind(cx);
    for (file, focus) in [(&other, false), (&o.file, true)] {
        let result = ok(call(
            &o,
            &tx,
            cx,
            "screenshot",
            shot(file, "dry.png", focus),
            true,
        ));
        assert_eq!(result["dry_run"], true);
        assert!(result.get("bytes").is_none());
        assert!(!o.f.dir.path().join("dry.png").exists());
        assert_eq!(active(&o, cx).as_deref(), Some("other.md"));
    }
    // A dry run for a tab that cannot be taken says so, like the real command.
    ok(call(
        &o,
        &tx,
        cx,
        "open",
        json!({"file": o.file.to_string_lossy(), "focus": true}),
        false,
    ));
    let err = error(call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&other, "dry.png", false),
        true,
    ));
    assert_eq!(err.code.as_str(), "not_supported");
    assert_eq!(active(&o, cx).as_deref(), Some("note.xtest"));
}

#[gpui::test]
fn a_path_outside_the_current_folder_is_bad_path_and_writes_nothing(cx: &mut TestAppContext) {
    let (o, cx, tx, _other) = behind(cx);
    let outside =
        o.f.dir
            .path()
            .parent()
            .unwrap()
            .join("margin-shot-outside.png");
    let _ = std::fs::remove_file(&outside);
    for out in ["../margin-shot-outside.png", "/tmp/margin-shot-outside.png"] {
        let err = error(call(
            &o,
            &tx,
            cx,
            "screenshot",
            shot(&o.file, out, false),
            false,
        ));
        assert_eq!(err.code.as_str(), "bad_path", "{out}");
        assert_eq!(err.exit_code(), 2);
    }
    assert!(!outside.exists());
    assert!(!Path::new("/tmp/margin-shot-outside.png").exists());
    // A link inside the folder that leads out is refused too.
    let elsewhere = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(elsewhere.path(), o.f.dir.path().join("link")).unwrap();
    let err = error(call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&o.file, "link/out.png", false),
        false,
    ));
    assert_eq!(err.code.as_str(), "bad_path");
    assert!(
        std::fs::read_dir(elsewhere.path())
            .unwrap()
            .next()
            .is_none()
    );
}

#[gpui::test]
fn a_file_without_a_tab_is_not_open(cx: &mut TestAppContext) {
    let (o, cx, tx, _other) = behind(cx);
    let nowhere = o.f.file("none.md", b"x");
    let err = error(call(
        &o,
        &tx,
        cx,
        "screenshot",
        shot(&nowhere, "n.png", false),
        false,
    ));
    assert_eq!(err.code.as_str(), "not_open");
    assert!(!o.f.dir.path().join("n.png").exists());
}
