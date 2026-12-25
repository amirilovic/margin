//! `margin selection`, `history` and `undo` against the fake agent, through the same request
//! channel the socket server uses.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{Entity, TestAppContext, VisualTestContext};
use margin_agent::history::{Author, EntryKind, History};
use margin_agent::policy::canonical;
use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::{Fixture, NOTES, chat, editor_text, init, open_window, send, wait_for, wait_idle};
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

/// One request through the channel. The history answers from another thread, so this pumps the
/// window until the answer comes.
fn call(
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    command: &str,
    input: Value,
    dry_run: bool,
) -> Reply {
    let line = json!({"v": 1, "command": command, "input": input, "dry_run": dry_run});
    let prepared = prepare(&line.to_string()).unwrap();
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, _waiter) = std::sync::mpsc::channel();
    tx.unbounded_send(ControlRequest {
        prepared,
        peer: Peer { uid: 0, pid: None },
        reply,
        wait,
    })
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        cx.run_until_parked();
        if let Ok(answered) = answer.try_recv() {
            return answered;
        }
        assert!(Instant::now() < deadline, "no answer to {command}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ok(reply: Reply) -> Value {
    match reply {
        Reply::Ok(value) => value,
        Reply::Err(err) => panic!("{err}"),
    }
}

fn err_code(reply: Reply) -> String {
    match reply {
        Reply::Err(err) => err.code.as_str().to_string(),
        Reply::Ok(value) => panic!("expected an error, got {value}"),
    }
}

fn file(path: &Path) -> Value {
    json!({"file": path.to_string_lossy()})
}

fn file_step(path: &Path, step: &str) -> Value {
    json!({"file": path.to_string_lossy(), "step": step})
}

#[gpui::test]
fn selection_gives_the_range_the_lines_and_the_text_of_the_chip(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\nfive\n");
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let tx = attach(&view, cx);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();

    // No selection: the field is there and null.
    let none = ok(call(&tx, cx, "selection", file(&md), false));
    assert_eq!(none["selection"], Value::Null);
    assert!(none.as_object().unwrap().contains_key("selection"));

    // Lines 3 to 5 of the file: "three\nfour\nfive\n".
    cx.update(|_, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.set_selected_range(8..24, cx));
    });
    cx.run_until_parked();
    let result = ok(call(&tx, cx, "selection", file(&md), false));
    let selection = &result["selection"];
    assert_eq!(selection["label"], "Lines 3\u{2013}5");
    assert_eq!(selection["range"], json!({"start": 8, "end": 24}));
    assert_eq!(selection["first_line"], 3);
    assert_eq!(selection["last_line"], 5);
    assert_eq!(selection["text"], "three\nfour\nfive\n");
    // It is the chip the chat shows.
    let chip = chat(&view, cx).read_with(cx, |chat, _| chat.selection_chip().cloned());
    assert_eq!(chip.map(|c| c.label), Some("Lines 3\u{2013}5".to_string()));

    // A chip the person removed is not a selection for the agent either.
    chat(&view, cx).update(cx, |chat, cx| chat.dismiss_selection(cx));
    let dismissed = ok(call(&tx, cx, "selection", file(&md), false));
    assert_eq!(dismissed["selection"], Value::Null);

    // A file without a tab has no selection to ask about.
    let other = f.file("other.md", "x\n");
    assert_eq!(
        err_code(call(&tx, cx, "selection", file(&other), false)),
        "not_open"
    );
}

#[gpui::test]
fn history_lists_the_popovers_entries_and_undo_undoes_the_agents_step(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let edited = editor_text(&view, cx);
    assert_ne!(edited, NOTES);

    // The same entries the popover reads, newest first, with what the CLI adds.
    let popover = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    let result = ok(call(&tx, cx, "history", file(&md), false));
    assert_eq!(result["source"], "tab");
    let entries = result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), popover.len());
    assert_eq!(entries[0]["id"], popover[0].id);
    assert_eq!(entries[0]["kind"], "agent");
    assert_eq!(entries[0]["agent"], "fake");
    assert_eq!(entries[0]["action"], "change");
    assert_eq!(entries[0]["summary"], popover[0].summary);
    assert_eq!(entries[0]["undone"], false);
    assert_eq!(entries[0]["can_undo"], true);
    assert!(entries[0]["when"].as_str().unwrap().ends_with('Z'));
    let id = popover[0].id.clone();

    // An unknown step changes nothing.
    assert_eq!(
        err_code(call(&tx, cx, "undo", file_step(&md, "nope"), false)),
        "unknown_step"
    );
    assert_eq!(editor_text(&view, cx), edited);

    // A dry run says what would happen and changes nothing: not the editor, the file or the
    // history.
    let dry = ok(call(&tx, cx, "undo", file(&md), true));
    assert_eq!(dry["action"], "would_undo");
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["step"], id);
    cx.run_until_parked();
    assert_eq!(editor_text(&view, cx), edited);
    assert_eq!(std::fs::read_to_string(&md).unwrap(), edited);
    assert_eq!(
        chat.read_with(cx, |chat, cx| chat.history_entries(cx))
            .len(),
        popover.len()
    );

    // Undo without a step undoes the newest agent step, as the Edited card's Undo does.
    let undone = ok(call(&tx, cx, "undo", file(&md), false));
    assert_eq!(undone["action"], "undone");
    assert_eq!(undone["step"], id);
    assert!(undone["undo_step"].is_string());
    wait_for(cx, "the editor to show the old text", |cx| {
        editor_text(&view, cx) == NOTES
    });
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    assert!(chat.read_with(cx, |chat, _| {
        format!("{:?}", chat.items()).contains("Undid")
    }));

    // The history now has the undo on top, and the step is marked undone.
    let after = ok(call(&tx, cx, "history", file(&md), false));
    let entries = after["entries"].as_array().unwrap();
    assert_eq!(entries[0]["action"], "undo");
    assert_eq!(entries[0]["can_undo"], false);
    assert_eq!(entries[1]["id"], id.as_str());
    assert_eq!(entries[1]["undone"], true);

    // Nothing is left to undo, by default or by name.
    assert_eq!(
        err_code(call(&tx, cx, "undo", file(&md), false)),
        "not_supported"
    );
    assert_eq!(
        err_code(call(&tx, cx, "undo", file_step(&md, &id), false)),
        "not_supported"
    );
}

#[gpui::test]
fn undo_by_step_id_undoes_that_step(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let id = chat.read_with(cx, |chat, cx| chat.history_entries(cx))[0]
        .id
        .clone();
    let undone = ok(call(&tx, cx, "undo", file_step(&md, &id), false));
    assert_eq!(undone["step"], id.as_str());
    wait_for(cx, "the old text", |cx| editor_text(&view, cx) == NOTES);
}

#[gpui::test]
fn undo_needs_a_tab_and_a_step_the_agent_made(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let other = f.file("other.md", "x\n");
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let tx = attach(&view, cx);
    assert_eq!(
        err_code(call(&tx, cx, "undo", file(&other), false)),
        "not_open"
    );
    // A file with no history has nothing to undo.
    assert_eq!(
        err_code(call(&tx, cx, "undo", file(&md), false)),
        "not_supported"
    );
    // A step of the person's own is not undone from outside.
    let id = {
        let hub_data =
            cx.update(|_, cx| crate::agents::AgentHub::global(cx).unwrap().data().clone());
        let mut history = History::open(&hub_data, &canonical(&md)).unwrap();
        history
            .record(
                Author::Person,
                EntryKind::Change,
                "typed",
                b"a",
                NOTES.as_bytes(),
            )
            .unwrap()
            .id
    };
    assert_eq!(
        err_code(call(&tx, cx, "undo", file_step(&md, &id), false)),
        "not_supported"
    );
}

#[gpui::test]
fn history_of_a_file_without_a_tab_reads_the_saved_history_and_opens_nothing(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let other = f.file("other.md", "after\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let tx = attach(&view, cx);
    let data = cx.update(|_, cx| crate::agents::AgentHub::global(cx).unwrap().data().clone());
    {
        let mut history = History::open(&data, &canonical(&other)).unwrap();
        history
            .record(
                Author::Agent {
                    agent: "fake".into(),
                },
                EntryKind::Change,
                "Edited: first",
                b"before\n",
                b"after\n",
            )
            .unwrap();
        history
            .record(
                Author::Person,
                EntryKind::Change,
                "typed",
                b"after\n",
                b"after!\n",
            )
            .unwrap();
    }
    let result = ok(call(&tx, cx, "history", file(&other), false));
    assert_eq!(result["source"], "saved");
    let entries = result["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["kind"], "person");
    assert_eq!(entries[0]["can_undo"], false);
    assert_eq!(entries[1]["kind"], "agent");
    assert_eq!(entries[1]["summary"], "Edited: first");
    let listed = ok(call(&tx, cx, "list", json!({}), false));
    assert_eq!(listed["tabs"].as_array().unwrap().len(), 1);

    // A file that is not there and has no history is not found.
    let gone = f.dir.path().join("gone.md");
    assert_eq!(
        err_code(call(&tx, cx, "history", file(&gone), false)),
        "not_found"
    );
    // A file with no history yet is an empty list.
    let fresh = f.file("fresh.md", "y\n");
    let empty = ok(call(&tx, cx, "history", file(&fresh), false));
    assert_eq!(empty["entries"], json!([]));
}
