//! `margin tools` and `margin call` against the test extension, a real editor process that opens
//! `.xtest` files. It needs the Mach check-in, so it runs on macOS.

#![allow(clippy::panic)]
#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::export::{Open, open_xtest_with_chat};
use super::*;
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;

/// Sends one request and returns the final answer: the window's own, or the connection thread's
/// when the window handed over a job.
fn run(
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    command: &str,
    input: Value,
    dry_run: bool,
) -> Reply {
    let line = json!({"v": 1, "command": command, "input": input, "dry_run": dry_run});
    let prepared = prepare(&line.to_string()).unwrap();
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
            "the call did not end within 30 s"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    job.join().unwrap()
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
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

fn tool_names(value: &Value) -> Vec<String> {
    value["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[gpui::test]
fn a_call_changes_the_extension_editor_and_leaves_the_file_on_disk(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest_with_chat(cx, "saved", true);
    let tx = attach(&o, cx);
    assert!(!o.view.read_with(cx, |this, cx| this.tabs[0].is_dirty(cx)));
    let result = ok(run(
        &tx,
        cx,
        "call",
        json!({
            "file": o.file.to_string_lossy(), "tool": "append_text",
            "input": {"text": " and more"}
        }),
        false,
    ));
    assert_eq!(result["tool"], "append_text");
    assert_eq!(result["read_only"], false);
    assert_eq!(result["opened"], false);
    o.wait_until(cx, |this, cx| this.tabs[0].is_dirty(cx));
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), "saved");
    // What the editor holds now, read through an export.
    let out = o.f.dir.path().join("note.txt");
    ok(run(
        &tx,
        cx,
        "export",
        json!({"file": o.file.to_string_lossy(), "format": "text", "timeout": 20}),
        false,
    ));
    assert!(
        std::fs::read_to_string(&out)
            .unwrap()
            .contains("saved and more")
    );
    assert_eq!(std::fs::read_to_string(&o.file).unwrap(), "saved");

    // A call that does not fit the schema changes nothing.
    let before = std::fs::read_to_string(&out).unwrap();
    let bad = run(
        &tx,
        cx,
        "call",
        json!({"file": o.file.to_string_lossy(), "tool": "append_text", "input": {"text": 5}}),
        false,
    );
    match bad {
        Reply::Err(err) => {
            assert_eq!(err.code.as_str(), "bad_input");
            assert!(err.message.contains("input.text"), "{}", err.message);
        }
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
    assert_eq!(std::fs::read_to_string(&out).unwrap(), before);
}

#[gpui::test]
fn a_file_without_a_tab_opens_behind_the_front_one_and_lists_its_tools(cx: &mut TestAppContext) {
    let (o, cx) = open_xtest_with_chat(cx, "front", true);
    let tx = attach(&o, cx);
    let other = o.f.file("other.xtest", b"second");
    let listed = ok(run(
        &tx,
        cx,
        "tools",
        json!({"file": other.to_string_lossy()}),
        false,
    ));
    assert_eq!(listed["opened"], true);
    assert_eq!(tab_names(&o, cx), ["note.xtest", "other.xtest"]);
    assert_eq!(o.view.read_with(cx, |this, _| this.active), Some(0));
    // The list is the one the file's agent gets.
    let agent_tools = o
        .view
        .read_with(cx, |this, cx| this.tabs[1].chat.read(cx).document_tools())
        .unwrap()
        .visible_tools();
    let expected: Vec<String> = agent_tools
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(tool_names(&listed), expected);
    // The editor's own tool comes first, and the export tools follow, as they do for the agent.
    assert_eq!(
        expected,
        ["append_text", "export_formats", "export_document"]
    );
    assert_eq!(listed["tools"][0]["read_only"], false);
    assert_eq!(listed["tools"][1]["read_only"], true);
}
