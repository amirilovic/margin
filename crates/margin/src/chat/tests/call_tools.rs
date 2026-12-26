//! `margin tools` and `margin call` on text tabs, against the fake agent, through the same request
//! channel the socket server uses.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext};
use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::{
    Fixture, NOTES, chat, editor_text, init, open_window, send, stop, wait_for, wait_idle,
};
use crate::chat::control::run_waiter;
use crate::control::ControlRequest;
use crate::workspace::MarginWindow;

fn attach(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| view.update(cx, |this, cx| this.attach_control(rx, window, cx)));
    tx
}

/// One request through the channel, and the final answer: the window's own, or the one a job
/// gives the connection thread.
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
    wait_for(cx, "the call to answer", |_| job.is_finished());
    job.join().unwrap()
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

fn err(reply: Reply) -> margin_control::ControlError {
    match reply {
        Reply::Err(err) => err,
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
}

fn input(file: &Path, rest: Value) -> Value {
    let mut full = json!({"file": file.to_string_lossy()});
    for (key, value) in rest.as_object().unwrap() {
        full[key] = value.clone();
    }
    full
}

fn call_input(file: &Path, tool: &str, arguments: Value) -> Value {
    input(file, json!({"tool": tool, "input": arguments}))
}

/// Whether `list` says the tab has unsaved changes.
fn dirty(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext) -> bool {
    let tabs = ok(run(tx, cx, "list", json!({}), false));
    tabs["tabs"][0]["dirty"] == true
}

#[gpui::test]
fn tools_lists_what_the_agent_gets_and_one_tool_with_its_schema(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.txt", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);

    let listed = ok(run(&tx, cx, "tools", input(&file, json!({})), false));
    assert_eq!(listed["opened"], false);
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "read_document",
            "replace_text",
            "insert_text",
            "get_selection"
        ]
    );
    let read_only: Vec<bool> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["read_only"].as_bool().unwrap())
        .collect();
    assert_eq!(read_only, [true, false, false, true]);
    // The same list the file's agent gets.
    let agent_tools = chat(&view, cx)
        .read_with(cx, |chat, _| chat.document_tools())
        .unwrap()
        .visible_tools();
    assert_eq!(listed["tools"].as_array().unwrap().len(), agent_tools.len());

    let one = ok(run(
        &tx,
        cx,
        "tools",
        input(&file, json!({"name": "replace_text"})),
        false,
    ));
    assert_eq!(one["tool"]["name"], "replace_text");
    assert_eq!(one["tool"]["read_only"], false);
    assert_eq!(
        one["tool"]["input_schema"]["required"],
        json!(["old_text", "new_text"])
    );
    assert!(one.get("tools").is_none());
    let missing = err(run(
        &tx,
        cx,
        "tools",
        input(&file, json!({"name": "save_document"})),
        false,
    ));
    assert_eq!(missing.code.as_str(), "unknown_tool");
}

#[gpui::test]
fn a_call_changes_the_tab_unsaved_and_one_undo_takes_it_back_not_the_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    // A turn first, so ⌘Z has a turn to undo.
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let after_turn = editor_text(&view, cx);
    assert_ne!(after_turn, NOTES);
    assert!(!dirty(&tx, cx));
    let on_disk = std::fs::read(&file).unwrap();

    let result = ok(run(
        &tx,
        cx,
        "call",
        call_input(
            &file,
            "replace_text",
            json!({"old_text": "Body text here.", "new_text": "Changed by a call."}),
        ),
        false,
    ));
    assert_eq!(result["tool"], "replace_text");
    assert_eq!(result["read_only"], false);
    assert_eq!(result["dry_run"], false);
    assert!(result["result"].as_str().unwrap().contains("Replaced 1"));
    let edited = editor_text(&view, cx);
    assert_eq!(
        edited,
        after_turn.replace("Body text here.", "Changed by a call.")
    );
    assert!(dirty(&tx, cx));
    assert_eq!(std::fs::read(&file).unwrap(), on_disk);

    // ⌘Z is the editor's own undo: it takes the call back and leaves the turn alone.
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(editor_text(&view, cx), after_turn);
    assert_eq!(std::fs::read(&file).unwrap(), on_disk);
}

#[gpui::test]
fn a_read_only_call_answers_with_the_text_as_data(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.txt", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);
    let result = ok(run(
        &tx,
        cx,
        "call",
        call_input(
            &file,
            "read_document",
            json!({"start_line": 1, "end_line": 1}),
        ),
        false,
    ));
    assert_eq!(result["result"], "1\t# Notes\n");
    assert_eq!(result["read_only"], true);
    assert!(!dirty(&tx, cx));
}

#[gpui::test]
fn dry_run_checks_and_calls_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.txt", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);
    let valid = call_input(
        &file,
        "replace_text",
        json!({"old_text": "Body", "new_text": "Soul"}),
    );
    let result = ok(run(&tx, cx, "call", valid, true));
    assert_eq!(result["dry_run"], true);
    assert!(result.get("result").is_none());
    assert_eq!(editor_text(&view, cx), NOTES);
    assert!(!dirty(&tx, cx));

    let invalid = call_input(&file, "replace_text", json!({"old_text": "Body"}));
    let failed = err(run(&tx, cx, "call", invalid, true));
    assert_eq!(failed.code.as_str(), "bad_input");
    assert!(
        failed.message.contains("input.new_text"),
        "{}",
        failed.message
    );
    assert_eq!(editor_text(&view, cx), NOTES);
}

#[gpui::test]
fn a_bad_call_names_the_field_and_leaves_the_document_alone(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.txt", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);
    for (arguments, field) in [
        (json!({"old_text": 1, "new_text": "x"}), "input.old_text"),
        (json!({"new_text": "x"}), "input.old_text"),
        (json!({"old_text": "Body", "new_text": 2}), "input.new_text"),
    ] {
        let failed = err(run(
            &tx,
            cx,
            "call",
            call_input(&file, "replace_text", arguments.clone()),
            false,
        ));
        assert_eq!(failed.code.as_str(), "bad_input", "{arguments}");
        assert_eq!(failed.exit_code(), 2);
        assert!(failed.message.contains(field), "{}", failed.message);
    }
    let range = err(run(
        &tx,
        cx,
        "call",
        call_input(&file, "read_document", json!({"start_line": 0})),
        false,
    ));
    assert!(
        range.message.contains("input.start_line"),
        "{}",
        range.message
    );
    assert_eq!(editor_text(&view, cx), NOTES);
    assert!(!dirty(&tx, cx));

    // A tool that fails on its own terms is `tool_failed` and changes nothing.
    let missing = err(run(
        &tx,
        cx,
        "call",
        call_input(
            &file,
            "replace_text",
            json!({"old_text": "not in the file", "new_text": "x"}),
        ),
        false,
    ));
    assert_eq!(missing.code.as_str(), "tool_failed");
    assert_eq!(missing.exit_code(), 4);
    assert_eq!(editor_text(&view, cx), NOTES);

    // Unknown tools, and tools the agent does not get, are `unknown_tool` and name the tool.
    for tool in ["no_such_tool", "save_document"] {
        let unknown = err(run(
            &tx,
            cx,
            "call",
            call_input(&file, tool, json!({})),
            false,
        ));
        assert_eq!(unknown.code.as_str(), "unknown_tool", "{tool}");
        assert_eq!(unknown.exit_code(), 3);
        assert!(unknown.message.contains(tool));
    }
}

#[gpui::test]
fn a_call_that_changes_the_file_is_busy_during_a_turn_and_a_read_runs(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let file = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![file.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    send(&chat, "slow please", cx);
    // The session is open and the turn holds for up to ten seconds.
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.is_running() && chat.steerer.is_some())
    });

    let busy = err(run(
        &tx,
        cx,
        "call",
        call_input(
            &file,
            "replace_text",
            json!({"old_text": "Body", "new_text": "Soul"}),
        ),
        false,
    ));
    assert_eq!(busy.code.as_str(), "busy");
    assert_eq!(busy.exit_code(), 4);
    assert!(busy.hint.unwrap_or_default().contains("margin wait"));

    let read = ok(run(
        &tx,
        cx,
        "call",
        call_input(&file, "read_document", json!({})),
        false,
    ));
    assert!(read["result"].as_str().unwrap().contains("Body text here."));

    stop(&chat, cx);
    wait_idle(&chat, cx);
    // The refused call left no trace.
    assert_eq!(editor_text(&view, cx), NOTES);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), NOTES);
    assert!(!dirty(&tx, cx));
}
