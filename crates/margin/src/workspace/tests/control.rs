//! The control connection's handlers: `open`, `list` and `read` driven through the same request
//! channel the socket server uses.

#![allow(clippy::panic)]

use std::time::Duration;

use margin_control::Reply;
use margin_control::transport::{Peer, prepare};
use serde_json::{Value, json};

use super::*;
use crate::control::ControlRequest;

fn attach(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> UnboundedSender<ControlRequest> {
    let (tx, rx) = unbounded();
    cx.update(|window, cx| view.update(cx, |this, cx| this.attach_control(rx, window, cx)));
    tx
}

/// Sends one request line through the channel and returns the window's answer.
fn call(tx: &UnboundedSender<ControlRequest>, cx: &mut VisualTestContext, request: Value) -> Reply {
    call_waiting(tx, cx, request).0
}

/// [`call`], and the waiter a command that waits or follows handed over.
fn call_waiting(
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    request: Value,
) -> (Reply, Option<crate::chat::control::Waiter>) {
    let prepared = prepare(&request.to_string()).unwrap();
    let (reply, answer) = std::sync::mpsc::channel();
    let (wait, waiter) = std::sync::mpsc::channel();
    let peer = Peer { uid: 0, pid: None };
    tx.unbounded_send(ControlRequest {
        prepared,
        peer,
        reply,
        wait,
    })
    .unwrap();
    cx.run_until_parked();
    let answered = answer.recv_timeout(Duration::from_secs(5)).unwrap();
    (answered, waiter.try_recv().ok())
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

fn open_request(path: &Path, extra: Value) -> Value {
    let mut request = json!({
        "v": 1, "command": "open",
        "input": {"file": path.to_string_lossy()},
    });
    if let (Some(target), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
    request
}

fn active_name(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |this, _| this.active.map(|ix| this.tabs[ix].name()))
}

#[gpui::test]
fn open_adds_a_tab_behind_the_one_in_front(cx: &mut TestAppContext) {
    init_with_markdown(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let b = f.file("b.md", b"beta\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a]);
    let tx = attach(&view, cx);

    let result = ok(call(&tx, cx, open_request(&b, json!({}))));
    assert_eq!(result["action"], "opened");
    assert_eq!(result["focused"], false);
    assert_eq!(result["editor"], "markdown.editor");
    assert_eq!(tab_names(&view, cx), ["a.md", "b.md"]);
    assert_eq!(active_name(&view, cx).as_deref(), Some("a.md"));

    // Opening a file that is open already changes nothing.
    let again = ok(call(&tx, cx, open_request(&b, json!({}))));
    assert_eq!(again["action"], "already_open");
    assert_eq!(tab_names(&view, cx), ["a.md", "b.md"]);
    assert_eq!(active_name(&view, cx).as_deref(), Some("a.md"));

    // `focus` brings the tab to the front.
    let focused = ok(call(
        &tx,
        cx,
        open_request(
            &b,
            json!({"input": {"file": b.to_string_lossy(), "focus": true}}),
        ),
    ));
    assert_eq!(focused["focused"], true);
    assert_eq!(active_name(&view, cx).as_deref(), Some("b.md"));
}

#[gpui::test]
fn open_with_focus_opens_a_new_tab_in_front(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let b = f.file("b.md", b"beta\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a]);
    let tx = attach(&view, cx);
    let request =
        json!({"v":1,"command":"open","input":{"file": b.to_string_lossy(), "focus": true}});
    let result = ok(call(&tx, cx, request));
    assert_eq!(result["action"], "opened");
    assert_eq!(active_name(&view, cx).as_deref(), Some("b.md"));
}

#[gpui::test]
fn open_in_an_empty_window_shows_the_new_tab(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![]);
    let tx = attach(&view, cx);
    let result = ok(call(&tx, cx, open_request(&a, json!({}))));
    assert_eq!(result["focused"], true);
    assert_eq!(active_name(&view, cx).as_deref(), Some("a.md"));
}

#[gpui::test]
fn a_dry_run_opens_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let b = f.file("b.md", b"beta\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a.clone()]);
    let tx = attach(&view, cx);
    let result = ok(call(&tx, cx, open_request(&b, json!({"dry_run": true}))));
    assert_eq!(result["action"], "would_open");
    assert_eq!(result["dry_run"], true);
    assert!(result["message"].as_str().unwrap().contains("would open"));
    assert_eq!(tab_names(&view, cx), ["a.md"]);
    let result = ok(call(&tx, cx, open_request(&a, json!({"dry_run": true}))));
    assert_eq!(result["action"], "would_use_open_tab");
    assert_eq!(tab_names(&view, cx), ["a.md"]);
}

#[gpui::test]
fn open_reports_a_missing_file_without_a_prompt_or_tab(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a]);
    let tx = attach(&view, cx);
    let missing = f.dir.path().join("missing.md");
    assert_eq!(
        err_code(call(&tx, cx, open_request(&missing, json!({})))),
        "not_found"
    );
    assert_eq!(tab_names(&view, cx), ["a.md"]);
    assert!(!cx.has_pending_prompt());
}

#[gpui::test]
fn list_shows_every_tab_with_exactly_one_active(cx: &mut TestAppContext) {
    init_with_markdown(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let b = f.file("b.md", b"beta\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a.clone(), b.clone()]);
    let tx = attach(&view, cx);
    // The last opened tab is in front. Edit it, so it is dirty.
    type_text(&view, "more ", cx);

    let result = ok(call(&tx, cx, json!({"v":1,"command":"list"})));
    let tabs = result["tabs"].as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    for tab in tabs {
        for key in [
            "path",
            "name",
            "dirty",
            "active",
            "editor",
            "agent",
            "agent_state",
        ] {
            assert!(tab.get(key).is_some(), "{key} in {tab}");
        }
    }
    assert_eq!(tabs[0]["name"], "a.md");
    assert_eq!(tabs[0]["path"], a.to_string_lossy().as_ref());
    assert_eq!(tabs[0]["dirty"], false);
    assert_eq!(tabs[1]["dirty"], true);
    assert_eq!(tabs.iter().filter(|t| t["active"] == true).count(), 1);
    assert_eq!(tabs[1]["active"], true);
    assert_eq!(tabs[0]["agent_state"], "idle");
    assert_eq!(tabs[0]["editor"], "markdown.editor");

    // `fields` keeps the named fields of the result.
    let result = call(&tx, cx, json!({"v":1,"command":"list","fields":["tabs"]}));
    assert!(ok(result)["tabs"].is_array());
}

#[gpui::test]
fn list_reports_the_registrys_editor_id_of_every_kind_of_tab(cx: &mut TestAppContext) {
    init(cx);
    cx.executor().allow_parking();
    cx.update(|cx| crate::extensions::init_fixtures(&crate::extensions::BUNDLED_FIXTURES, cx));
    let f = Fixture::new();
    let files = vec![
        f.file("a.md", b"alpha\n"),
        f.file("a.html", b"<p>a</p>"),
        f.file("a.rs", b"fn main() {}\n"),
        f.file("a.txt", b"plain\n"),
        f.file("a.png", b"\x89PNG\r\n\x1a\n\0\0"),
        f.file("a.bin", b"\0\x01\x02"),
    ];
    let (view, cx, _paths) = open(cx, &f.home, files);
    let tx = attach(&view, cx);
    let result = ok(call(&tx, cx, json!({"v":1,"command":"list"})));
    let editors: Vec<&str> = result["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["editor"].as_str().unwrap())
        .collect();
    assert_eq!(
        editors,
        [
            "markdown.editor",
            "html.editor",
            "code.editor",
            "plain",
            "media.viewer",
            "none"
        ]
    );
}

#[gpui::test]
fn read_returns_the_unsaved_text_of_a_tab(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"one\ntwo\nthree\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a.clone()]);
    let tx = attach(&view, cx);
    type_text(&view, "zero ", cx);
    let on_disk = std::fs::read_to_string(&a).unwrap();
    assert_eq!(on_disk, "one\ntwo\nthree\n");

    let request = json!({"v":1,"command":"read","input":{"file": a.to_string_lossy()}});
    let result = ok(call(&tx, cx, request));
    assert_eq!(result["source"], "editor");
    let text = result["text"].as_str().unwrap();
    assert!(text.contains("zero "), "{text}");
    assert_ne!(text, on_disk);
    assert_eq!(result["truncated"], false);

    let request =
        json!({"v":1,"command":"read","input":{"file": a.to_string_lossy(), "lines": "2:3"}});
    let result = ok(call(&tx, cx, request));
    assert_eq!(result["source"], "editor");
    assert_eq!(result["truncated"], true);
    assert_eq!(result["total_lines"], 3);
    assert_eq!(result["text"], "two\nthree\n");
}

#[gpui::test]
fn read_without_a_tab_reads_the_disk_and_opens_nothing(cx: &mut TestAppContext) {
    init(cx);
    let f = Fixture::new();
    let a = f.file("a.md", b"alpha\n");
    let other = f.file("other.txt", b"one\ntwo\nthree\nfour\n");
    let (view, cx, _paths) = open(cx, &f.home, vec![a]);
    let tx = attach(&view, cx);

    let request =
        json!({"v":1,"command":"read","input":{"file": other.to_string_lossy(), "lines": "2:3"}});
    let result = ok(call(&tx, cx, request));
    assert_eq!(result["source"], "disk");
    assert_eq!(result["text"], "two\nthree\n");
    assert_eq!(result["truncated"], true);
    assert_eq!(result["total_lines"], 4);
    assert_eq!(tab_names(&view, cx), ["a.md"]);

    let missing = f.dir.path().join("missing.md");
    let request = json!({"v":1,"command":"read","input":{"file": missing.to_string_lossy()}});
    assert_eq!(err_code(call(&tx, cx, request)), "not_found");

    let binary = f.file("blob.bin", &[0xff, 0xfe, 0x00, 0x80]);
    let request = json!({"v":1,"command":"read","input":{"file": binary.to_string_lossy()}});
    assert_eq!(err_code(call(&tx, cx, request)), "not_supported");
    assert_eq!(tab_names(&view, cx), ["a.md"]);
}
