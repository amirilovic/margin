//! `margin export` through the control connection's request channel, against the test extension,
//! a real editor process that opens `.xtest` files. It needs the Mach check-in, so it runs on
//! macOS.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::export::{Open, open_xtest, open_xtest_with};
use super::*;
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;

/// Sends one request and returns the final answer: the window's own, or the connection thread's
/// when the window handed over a job.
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
    let deadline = Instant::now() + Duration::from_secs(30);
    while !job.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the export did not end within 30 s; give the request a short `timeout` so it fails with its own message"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    job.join().unwrap()
}

fn request(file: &Path, input: Value, dry_run: bool) -> Value {
    let mut full = json!({"file": file.to_string_lossy()});
    for (key, value) in input.as_object().unwrap() {
        full[key] = value.clone();
    }
    json!({"v": 1, "command": "export", "input": full, "dry_run": dry_run})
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

fn attach(o: &Open, cx: &mut VisualTestContext) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| {
        o.view
            .update(cx, |this, cx| this.attach_control(rx, window, cx))
    });
    tx
}

fn tab_names(o: &Open, cx: &mut VisualTestContext) -> Vec<String> {
    o.view
        .read_with(cx, |this, _| this.tabs.iter().map(|t| t.name()).collect())
}

#[gpui::test]
fn list_gives_the_formats_in_manifest_order_and_opens_nothing(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "hello");
    let tx = attach(&o, cx);
    let other = o.f.file("other.xtest", b"x");
    for file in [&o.file, &other] {
        let result = ok(call(&tx, cx, request(file, json!({"list": true}), false)));
        assert_eq!(
            result["formats"],
            json!([
                {"id": "text", "label": "Plain text", "extension": "txt", "media_type": "text/plain"},
                {"id": "page", "label": "Web page", "extension": "html", "media_type": "text/html"},
            ])
        );
        assert_eq!(result["opened"], false);
    }
    assert_eq!(tab_names(&o, cx), ["note.xtest"]);
}

#[gpui::test]
fn export_writes_the_file_next_to_the_document_with_its_warnings(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "hi\n#warn The font Zapfino is missing.\n");
    let tx = attach(&o, cx);
    let result = ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "page"}), false),
    ));
    let out = o.f.dir.path().join("note.html");
    assert_eq!(result["path"], o.file.to_string_lossy().as_ref());
    assert_eq!(result["format"], "page");
    assert_eq!(result["out"], out.to_string_lossy().as_ref());
    assert_eq!(result["warnings"], json!(["The font Zapfino is missing."]));
    assert_eq!(result["opened"], false);
    assert_eq!(result["dry_run"], false);
    let written = std::fs::read(&out).unwrap();
    assert_eq!(result["bytes"], written.len());
    let size = crate::extensions::catalog::human_size(written.len() as u64);
    assert!(String::from_utf8(written).unwrap().contains("hi"));
    assert_eq!(
        result["message"],
        format!(
            "Exported note.xtest as Web page to {} ({size}).",
            out.display()
        )
    );
}

#[gpui::test]
fn export_uses_unsaved_changes_and_leaves_the_tab_dirty(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "saved");
    let tx = attach(&o, cx);
    o.append(" and unsaved", cx);
    let out = o.f.dir.path().join("note.txt");
    ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text"}), false),
    ));
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("and unsaved")
    );
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), "saved");
    assert!(o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));
}

#[gpui::test]
fn a_file_without_a_tab_opens_behind_the_front_one(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "front");
    let tx = attach(&o, cx);
    let other = o.f.file("other.xtest", b"second");
    let result = ok(call(
        &tx,
        cx,
        request(&other, json!({"format": "text", "timeout": 20}), false),
    ));
    assert_eq!(result["opened"], true);
    assert_eq!(
        std::fs::read_to_string(o.f.dir.path().join("other.txt")).unwrap(),
        "second"
    );
    assert_eq!(tab_names(&o, cx), ["note.xtest", "other.xtest"]);
    assert_eq!(o.view.read_with(cx, |this, _| this.active), Some(0));
}

#[gpui::test]
fn an_existing_target_needs_force(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "new text");
    let tx = attach(&o, cx);
    let out = o.f.file("note.txt", b"old");
    let err = error(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text"}), false),
    ));
    assert_eq!(err.code.as_str(), "file_exists");
    assert_eq!(err.code.exit_code(), 4);
    assert!(!err.message.is_empty() && err.hint.is_some());
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "old");
    ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text", "overwrite": true}), false),
    ));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "new text");
}

#[gpui::test]
fn failures_have_a_code_a_message_a_hint_and_leave_no_file(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "plain");
    let tx = attach(&o, cx);
    let plain = o.f.file("plain.txt", b"just text");
    let missing = o.f.dir.path().join("missing.xtest");
    let itself = o.file.to_string_lossy().into_owned();
    let no_folder =
        o.f.dir
            .path()
            .join("none/x.txt")
            .to_string_lossy()
            .into_owned();
    let cases: Vec<(&str, Value, &str, u8)> = vec![
        (
            "unknown format",
            request(&o.file, json!({"format": "pdf"}), false),
            "not_supported",
            4,
        ),
        (
            "no formats",
            request(&plain, json!({"format": "text"}), false),
            "not_supported",
            4,
        ),
        (
            "missing file",
            request(&missing, json!({"format": "text"}), false),
            "not_found",
            3,
        ),
        (
            "the file itself",
            request(
                &o.file,
                json!({"format": "text", "out": itself, "overwrite": true}),
                false,
            ),
            "bad_path",
            2,
        ),
        (
            "no folder",
            request(&o.file, json!({"format": "text", "out": no_folder}), false),
            "bad_path",
            2,
        ),
    ];
    for (what, request, code, exit) in cases {
        let err = error(call(&tx, cx, request));
        assert_eq!(err.code.as_str(), code, "{what}");
        assert_eq!(err.code.exit_code(), exit, "{what}");
        assert!(!err.message.is_empty(), "{what}");
        assert!(
            err.to_value()["hint"]
                .as_str()
                .is_some_and(|h| !h.is_empty()),
            "{what}"
        );
    }
    assert_eq!(o.names(), ["note.xtest", "plain.txt"]);
    assert_eq!(tab_names(&o, cx), ["note.xtest"]);
}

#[gpui::test]
fn an_editor_error_is_export_failed_and_a_hang_is_a_timeout(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "#fail the font is gone\n");
    let tx = attach(&o, cx);
    let err = error(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "page"}), false),
    ));
    assert_eq!(err.code.as_str(), "export_failed");
    assert_eq!(err.code.exit_code(), 4);
    assert!(err.message.contains("the font is gone"), "{}", err.message);
    assert!(err.hint.is_some());
    assert_eq!(o.names(), ["note.xtest"]);

    let hang = o.f.file("hang.xtest", b"#hang\n");
    let started = Instant::now();
    let err = error(call(
        &tx,
        cx,
        request(&hang, json!({"format": "text", "timeout": 1}), false),
    ));
    assert_eq!(err.code.as_str(), "timeout");
    assert_eq!(err.code.exit_code(), 5);
    assert!(!err.message.contains("did not start"), "{}", err.message);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!err.message.is_empty());
    assert!(
        !err.to_value()["hint"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    assert_eq!(o.names(), ["hang.xtest", "note.xtest"]);
}

#[gpui::test]
fn a_dry_run_opens_and_writes_nothing_and_says_what_would_happen(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest(cx, "front");
    let tx = attach(&o, cx);
    let other = o.f.file("other.xtest", b"second");
    let result = ok(call(
        &tx,
        cx,
        request(&other, json!({"format": "page"}), true),
    ));
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["opened"], true);
    assert_eq!(result["format"], "page");
    assert_eq!(
        result["out"],
        o.f.dir.path().join("other.html").to_string_lossy().as_ref()
    );
    assert!(
        result["message"]
            .as_str()
            .unwrap()
            .starts_with("Would export")
    );
    assert!(result.get("bytes").is_none());
    assert_eq!(tab_names(&o, cx), ["note.xtest"]);
    assert_eq!(o.names(), ["note.xtest", "other.xtest"]);

    // The same checks as a real export.
    o.f.file("note.html", b"old");
    let err = error(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "page"}), true),
    ));
    assert_eq!(err.code.as_str(), "file_exists");
}

#[gpui::test]
fn a_format_with_the_documents_extension_gets_its_id_in_the_default_name(cx: &mut TestAppContext) {
    // The format "text" has the document's own extension here.
    let (o, cx) = open_xtest_with(cx, "front", &[("text", "xtest")]);
    let tx = attach(&o, cx);
    let result = ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text"}), false),
    ));
    let out = o.f.dir.path().join("note-text.xtest");
    assert_eq!(result["out"], out.to_string_lossy().as_ref());
    assert!(out.is_file());
    // The document is unchanged.
    assert_eq!(std::fs::read(&o.file).unwrap(), b"front");
    // Other formats keep the plain default.
    let result = ok(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "page"}), false),
    ));
    assert_eq!(
        result["out"],
        o.f.dir.path().join("note.html").to_string_lossy().as_ref()
    );
    // The document's own file is still refused when named.
    let err = error(call(
        &tx,
        cx,
        request(&o.file, json!({"format": "text", "out": o.file}), false),
    ));
    assert_eq!(err.code.as_str(), "bad_path");
    assert_eq!(std::fs::read(&o.file).unwrap(), b"front");
}
