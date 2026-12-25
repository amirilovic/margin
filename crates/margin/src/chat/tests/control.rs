//! `margin send`, `wait`, `stop` and `chat` against the fake agent, through the same request
//! channel the socket server uses.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{Entity, TestAppContext, VisualTestContext};
use margin_agent::chat_store::{ChatStore, TranscriptItem};
use margin_agent::policy::canonical;
use margin_control::Reply;
use margin_control::transport::{Peer, prepare};

/// An absolute path on this system that does not exist.
fn absent(name: &str) -> String {
    std::env::temp_dir()
        .join("margin-test-absent")
        .join(name)
        .to_string_lossy()
        .into_owned()
}
use serde_json::{Value, json};

use super::{
    Fixture, NOTES, agent_text, chat, init, open_window, saved_record, send, wait_for, wait_idle,
};
use crate::chat::control::{Waiter, run_waiter};
use crate::chat::{ChatItem, ChatPanel};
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

/// One request through the channel: the window's answer and the waiter it handed over.
fn request(
    tx: &UnboundedSender<ControlRequest>,
    cx: &mut VisualTestContext,
    command: &str,
    input: Value,
    extra: Value,
) -> (Reply, Option<Waiter>) {
    let mut line = json!({
        "v": 1, "command": command, "input": input,
        "client": {"sender": "claude"},
    });
    if let (Some(target), Some(extra)) = (line.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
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

/// A waiter running on its own thread, as the connection thread runs it.
struct Running {
    handle: JoinHandle<Reply>,
    lines: Arc<Mutex<Vec<Value>>>,
}

fn spawn_waiter(waiter: Waiter) -> Running {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = lines.clone();
    let handle = std::thread::spawn(move || {
        run_waiter(waiter, &mut |line| {
            sink.lock().unwrap().push(line);
            true
        })
    });
    Running { handle, lines }
}

/// Pumps the window until the waiter ends.
fn join(running: Running, cx: &mut VisualTestContext) -> (Reply, Vec<Value>) {
    wait_for(cx, "the waiter to end", |_| running.handle.is_finished());
    let reply = running.handle.join().unwrap();
    let lines = running.lines.lock().unwrap().clone();
    (reply, lines)
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn tab_names(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |this, _| this.tab_names_for_test())
}

fn active_name(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |this, _| this.active_name_for_test())
}

fn chat_of(
    view: &Entity<MarginWindow>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Entity<ChatPanel> {
    view.read_with(cx, |this, _| this.chat_of(path)).unwrap()
}

fn user_senders(
    chat: &Entity<ChatPanel>,
    cx: &mut VisualTestContext,
) -> Vec<(String, Option<String>)> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                ChatItem::User { text, sender, .. } => Some((text.clone(), sender.clone())),
                _ => None,
            })
            .collect()
    })
}

fn wait_session(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.turn_snapshot().state != "connecting")
            && chat.read_with(cx, |chat, _| chat.has_session_for_test())
    });
}

#[gpui::test]
fn send_wait_opens_a_background_tab_shows_the_sender_and_returns_the_result(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let a = f.file("a.md", "alpha\n");
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![a]);
    let tx = attach(&view, cx);
    assert_eq!(tab_names(&view, cx), ["a.md"]);

    let (reply, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "echo Shorten the intro", "wait": true}),
        json!({}),
    );
    let first = ok(reply);
    assert_eq!(first["delivery"], "started");
    assert_eq!(first["opened"], true);
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    let result = ok(reply);
    assert_eq!(result["state"], "done");
    assert!(
        result["text"]
            .as_str()
            .unwrap()
            .contains("You sent: echo Shorten the intro"),
        "{result}"
    );
    assert_eq!(result["changed"], false);
    assert_eq!(result["path"], path_str(&notes));

    // The tab opened behind the one in front, and the message shows its sender.
    assert_eq!(tab_names(&view, cx), ["a.md", "notes.md"]);
    assert_eq!(active_name(&view, cx), "a.md");
    let chat = chat_of(&view, &notes, cx);
    assert_eq!(
        user_senders(&chat, cx),
        [(
            "echo Shorten the intro".to_string(),
            Some("claude".to_string())
        )]
    );
    // The stored transcript has it too.
    let record = saved_record(&f, &notes);
    let saved: Vec<Option<String>> = record
        .current()
        .unwrap()
        .items
        .iter()
        .filter_map(|item| match item {
            TranscriptItem::User { sender, .. } => Some(sender.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(saved, [Some("claude".to_string())]);

    // A message typed in the window has no sender.
    send(&chat, "echo typed", cx);
    wait_idle(&chat, cx);
    assert_eq!(user_senders(&chat, cx)[1], ("echo typed".to_string(), None));
}

#[gpui::test]
fn a_turn_that_edits_reports_that_the_file_changed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let (reply, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "edit please", "wait": true}),
        json!({}),
    );
    assert_eq!(ok(reply)["opened"], false);
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    let result = ok(reply);
    assert_eq!(result["state"], "done");
    assert_eq!(result["changed"], true);
}

#[gpui::test]
fn a_busy_agent_with_steering_takes_the_message_into_the_turn(cx: &mut TestAppContext) {
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    wait_for(cx, "the first text", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.items()
                .iter()
                .any(|i| matches!(i, ChatItem::Agent { .. }))
        })
    });
    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "also mention cheese"}),
        json!({}),
    );
    assert_eq!(ok(reply)["delivery"], "steered");
    wait_idle(&chat, cx);
    assert_eq!(
        user_senders(&chat, cx),
        [
            ("slow please".to_string(), None),
            (
                "also mention cheese".to_string(),
                Some("claude".to_string())
            ),
        ]
    );
    assert!(agent_text(&chat, cx).contains("Steered: also mention cheese"));
    // The steered row is stored with its sender.
    let record = saved_record(&f, &notes);
    let senders: Vec<Option<String>> = record
        .current()
        .unwrap()
        .items
        .iter()
        .filter_map(|item| match item {
            TranscriptItem::User { sender, .. } => Some(sender.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(senders, [None, Some("claude".to_string())]);
}

#[gpui::test]
fn a_busy_agent_without_steering_queues_the_message(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "echo second one"}),
        json!({}),
    );
    assert_eq!(ok(reply)["delivery"], "queued");
    let queued: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.queued().iter().map(|m| m.text.clone()).collect()
    });
    assert_eq!(queued, ["echo second one"]);
    // It runs as its own turn afterwards, still marked with its sender.
    wait_for(cx, "the queued turn", |cx| {
        chat.read_with(cx, |chat, _| !chat.is_running() && chat.queued().is_empty())
            && agent_text(&chat, cx).contains("second one")
    });
    assert_eq!(
        user_senders(&chat, cx)[1],
        ("echo second one".to_string(), Some("claude".to_string()))
    );
}

#[gpui::test]
fn wait_ends_on_a_permission_request_with_its_id_title_and_kind(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "permission please"}),
        json!({}),
    );
    ok(reply);
    let (reply, waiter) = request(
        &tx,
        cx,
        "wait",
        json!({"file": path_str(&notes), "timeout": 30}),
        json!({}),
    );
    ok(reply);
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    let result = ok(reply);
    assert_eq!(result["state"], "needs_approval");
    let id = result["request"]["id"].as_str().unwrap();
    assert!(
        id.starts_with('r') && id[1..].parse::<u64>().is_ok(),
        "{id}"
    );
    assert_eq!(result["request"]["title"], "Run rm -rf build");
    assert_eq!(result["request"]["kind"], "execute");
    assert_eq!(margin_control::commands::chat::exit_code_for(&result), 7);
    // `list` and `chat` agree with it.
    let rows = ok(request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&notes), "last": 5}),
        json!({}),
    )
    .0);
    assert_eq!(rows["state"], "needs_approval");
    let permission = rows["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "permission")
        .unwrap();
    assert_eq!(permission["id"], id);
    assert_eq!(permission["status"], "pending");

    let row = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .position(|i| matches!(i, ChatItem::Permission { .. }))
    });
    chat.update(cx, |chat, cx| {
        chat.answer_permission(row.unwrap(), true, cx)
    });
    wait_idle(&chat, cx);
    // Waiting on the idle chat now returns at once.
    let (reply, waiter) = request(
        &tx,
        cx,
        "wait",
        json!({"file": path_str(&notes)}),
        json!({}),
    );
    ok(reply);
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    assert_eq!(ok(reply)["state"], "idle");
}

#[gpui::test]
fn stop_ends_a_running_wait_with_stopped(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    let (reply, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "slow please", "wait": true}),
        json!({}),
    );
    ok(reply);
    let running = spawn_waiter(waiter.unwrap());
    // The agent resets a stop that arrives before its turn starts: wait for the turn's first row.
    wait_for(cx, "the turn to start", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.items()
                .iter()
                .any(|i| matches!(i, ChatItem::Thought { .. }))
        })
    });
    let (reply, _) = request(
        &tx,
        cx,
        "stop",
        json!({"file": path_str(&notes)}),
        json!({}),
    );
    let stopped = ok(reply);
    assert_eq!(stopped["stopped"], true);
    let (reply, _) = join(running, cx);
    let result = ok(reply);
    assert_eq!(result["state"], "stopped");
    assert_eq!(margin_control::commands::chat::exit_code_for(&result), 6);
    // Stopping an idle chat does nothing and says so.
    let (reply, _) = request(
        &tx,
        cx,
        "stop",
        json!({"file": path_str(&notes)}),
        json!({}),
    );
    assert_eq!(ok(reply)["stopped"], false);
}

#[gpui::test]
fn a_failed_turn_ends_the_wait_with_failed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let (_, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "explode now", "wait": true}),
        json!({}),
    );
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    let result = ok(reply);
    assert_eq!(result["state"], "failed");
    assert_eq!(margin_control::commands::chat::exit_code_for(&result), 6);
}

#[gpui::test]
fn chat_returns_the_last_items_of_an_open_tab_and_of_a_saved_chat(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let other = f.file("other.md", "other\n");
    // A saved chat of a file that has no tab.
    let mut record = margin_agent::chat_store::ChatRecord::new(&canonical(&other));
    record.agent = Some("fake".into());
    for n in 0..30 {
        record.chat_mut("fake").items.push(TranscriptItem::Agent {
            text: format!("saved {n}"),
        });
    }
    ChatStore::new(&margin_agent::DataDir::new(&f.home))
        .save(&record)
        .unwrap();
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    chat.update(cx, |chat, cx| {
        for n in 0..30 {
            chat.push_notice(format!("note {n}"), cx);
        }
    });

    let result = ok(request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&notes), "last": 10}),
        json!({}),
    )
    .0);
    assert_eq!(result["source"], "tab");
    assert_eq!(result["truncated"], true);
    assert_eq!(result["total_items"], 30);
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), 10);
    assert_eq!(items[0]["index"], 20);
    assert_eq!(items[0]["kind"], "notice");
    assert_eq!(items[0]["text"], "note 20");
    assert_eq!(items[9]["text"], "note 29");

    let tabs_before = tab_names(&view, cx);
    let saved = ok(request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&other), "last": 10}),
        json!({}),
    )
    .0);
    // The saved chat is read off the window's thread: give it a moment.
    assert_eq!(saved["source"], "disk");
    assert_eq!(saved["truncated"], true);
    assert_eq!(saved["total_items"], 30);
    assert_eq!(saved["agent"], "fake");
    assert_eq!(saved["items"][0]["text"], "saved 20");
    assert_eq!(saved["items"][9]["kind"], "agent");
    assert_eq!(tab_names(&view, cx), tabs_before, "nothing opened");

    // A chat with fewer rows than `last` is not truncated.
    let all = ok(request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&other), "last": 100}),
        json!({}),
    )
    .0);
    assert_eq!(all["truncated"], false);
    assert_eq!(all["items"].as_array().unwrap().len(), 30);
    // `chat` of a file with no chat at all is empty.
    let nothing = f.file("none.md", "x\n");
    let empty = ok(request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&nothing)}),
        json!({}),
    )
    .0);
    assert_eq!(empty["total_items"], 0);
}

#[gpui::test]
fn follow_writes_each_new_or_changed_item_as_a_line(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    let (reply, waiter) = request(
        &tx,
        cx,
        "chat",
        json!({"file": path_str(&notes), "follow": true, "timeout": 3}),
        json!({}),
    );
    ok(reply);
    let running = spawn_waiter(waiter.unwrap());
    send(&chat, "echo followed", cx);
    wait_idle(&chat, cx);
    let (reply, lines) = join(running, cx);
    assert_eq!(ok(reply)["ended"], "timeout");
    let kinds: Vec<(String, String)> = lines
        .iter()
        .filter(|l| l["type"] == "item")
        .map(|l| {
            (
                l["kind"].as_str().unwrap().to_string(),
                l["text"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(kinds.first().unwrap().0, "user");
    assert_eq!(kinds.first().unwrap().1, "echo followed");
    assert!(
        kinds
            .iter()
            .any(|(k, t)| k == "agent" && t.contains("You sent: echo followed"))
    );
    // A streamed row shows up again as it grows, with the same index.
    assert!(
        lines
            .iter()
            .all(|l| l["type"] == "item" || l["type"] == "state")
    );
    let states: Vec<&str> = lines
        .iter()
        .filter(|l| l["type"] == "state")
        .map(|l| l["state"].as_str().unwrap())
        .collect();
    assert!(states.contains(&"running"), "{states:?}");
    assert_eq!(states.last(), Some(&"idle"));
}

#[gpui::test]
fn a_dry_run_changes_no_tab_chat_queue_or_transcript(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let other = f.file("other.md", "other\n");
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    // A file without a tab: nothing opens, and the reply says what would happen.
    let (reply, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&other), "text": "hello"}),
        json!({"dry_run": true}),
    );
    let result = ok(reply);
    assert!(waiter.is_none());
    assert_eq!(result["dry_run"], true);
    assert_eq!(result["delivery"], "started");
    assert_eq!(result["opened"], true);
    assert_eq!(tab_names(&view, cx), ["notes.md"]);
    assert!(
        ChatStore::new(&margin_agent::DataDir::new(&f.home))
            .load(&canonical(&other))
            .unwrap()
            .is_none()
    );

    // A busy chat: the queue, the rows and the stored transcript stay as they are.
    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    // The chat actor saves the record on another thread, so wait for it before the "before" copy.
    wait_for(cx, "the first message to be saved", |_| {
        ChatStore::new(&margin_agent::DataDir::new(&f.home))
            .load(&canonical(&notes))
            .ok()
            .flatten()
            .and_then(|record| {
                record.current().map(|chat| {
                    chat.items.iter().any(|item| {
                        matches!(item, TranscriptItem::User { text, .. } if text == "slow please")
                    })
                })
            })
            .unwrap_or(false)
    });
    let before_rows = chat.read_with(cx, |chat, _| chat.items().len());
    let before_record = std::fs::read(
        margin_agent::DataDir::new(&f.home)
            .chats_dir()
            .read_dir()
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "json"))
            .unwrap(),
    )
    .unwrap();
    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "dry"}),
        json!({"dry_run": true}),
    );
    let result = ok(reply);
    assert_eq!(result["delivery"], "queued");
    assert_eq!(result["opened"], false);
    let (reply, _) = request(
        &tx,
        cx,
        "stop",
        json!({"file": path_str(&notes)}),
        json!({"dry_run": true}),
    );
    let result = ok(reply);
    assert_eq!(result["stopped"], true);
    assert_eq!(result["dry_run"], true);
    chat.read_with(cx, |chat, _| {
        assert!(chat.is_running(), "a dry run does not stop the turn");
        assert!(chat.queued().is_empty());
        assert_eq!(chat.items().len(), before_rows);
    });
    let after_record = std::fs::read(
        margin_agent::DataDir::new(&f.home)
            .chats_dir()
            .read_dir()
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "json"))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(before_record, after_record);
    // Stop it for real, so the test ends clean.
    let (reply, _) = request(
        &tx,
        cx,
        "stop",
        json!({"file": path_str(&notes)}),
        json!({}),
    );
    assert_eq!(ok(reply)["stopped"], true);
    wait_idle(&chat, cx);
}

#[gpui::test]
fn the_composer_and_its_attachments_are_left_alone(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let pic = f.file("note.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.set_draft("my own draft", window, cx);
            chat.attach_paths(vec![notes.clone()], cx);
        })
    });
    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "echo outside", "attach": [path_str(&pic)]}),
        json!({}),
    );
    ok(reply);
    wait_idle(&chat, cx);
    chat.read_with(cx, |chat, cx| {
        assert_eq!(chat.composer().read(cx).value().to_string(), "my own draft");
        assert_eq!(chat.attachments().len(), 1);
    });
    let attached: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .find_map(|i| match i {
                ChatItem::User { attachments, .. } => {
                    Some(attachments.iter().map(|a| a.name.clone()).collect())
                }
                _ => None,
            })
            .unwrap()
    });
    assert_eq!(attached, ["note.txt"]);
}

#[gpui::test]
fn errors_name_their_codes(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let other = f.file("other.md", "other\n");
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    let code = |cx: &mut VisualTestContext, command: &str, input: Value| {
        err_code(request(&tx, cx, command, input, json!({})).0)
    };
    assert_eq!(
        code(cx, "wait", json!({"file": path_str(&other)})),
        "not_open"
    );
    assert_eq!(
        code(cx, "stop", json!({"file": path_str(&other)})),
        "not_open"
    );
    assert_eq!(
        code(
            cx,
            "chat",
            json!({"file": path_str(&other), "follow": true})
        ),
        "not_open"
    );
    assert_eq!(
        code(
            cx,
            "send",
            json!({"file": absent("missing.md"), "text": "hi"})
        ),
        "not_found"
    );
    assert_eq!(
        code(
            cx,
            "send",
            json!({"file": path_str(&notes), "text": "hi", "agent": "nobody"})
        ),
        "unknown_agent"
    );
    assert_eq!(
        code(
            cx,
            "send",
            json!({"file": path_str(&notes), "text": "hi", "attach": [absent("a.png")]})
        ),
        "not_found"
    );
    assert_eq!(
        code(
            cx,
            "chat",
            json!({"file": path_str(&other), "agent": "nobody"})
        ),
        "unknown_agent"
    );
    // Nothing was opened or sent by any of them.
    assert_eq!(tab_names(&view, cx), ["notes.md"]);
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));

    // A model the agent does not offer, once its list is known.
    let (reply, _) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "echo hi"}),
        json!({}),
    );
    ok(reply);
    wait_idle(&chat, cx);
    assert_eq!(
        code(
            cx,
            "send",
            json!({"file": path_str(&notes), "text": "hi", "model": "no-such-model"})
        ),
        "unknown_model"
    );
}

#[gpui::test]
fn agent_switches_the_chat_like_the_picker(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    let (reply, waiter) = request(
        &tx,
        cx,
        "send",
        json!({"file": path_str(&notes), "text": "echo hi", "agent": "fake2", "wait": true}),
        json!({}),
    );
    assert_eq!(ok(reply)["agent"], "fake2");
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    assert_eq!(ok(reply)["state"], "done");
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.agent().map(str::to_string))
            .as_deref(),
        Some("fake2")
    );
}

/// Sends "permission please" and waits until the chat has a pending request. Returns its id.
fn pending_request(
    tx: &UnboundedSender<ControlRequest>,
    notes: &Path,
    cx: &mut VisualTestContext,
) -> String {
    ok(request(
        tx,
        cx,
        "send",
        json!({"file": path_str(notes), "text": "permission please"}),
        json!({}),
    )
    .0);
    let (reply, waiter) = request(
        tx,
        cx,
        "wait",
        json!({"file": path_str(notes), "timeout": 30}),
        json!({}),
    );
    ok(reply);
    let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
    let result = ok(reply);
    assert_eq!(result["state"], "needs_approval");
    result["request"]["id"].as_str().unwrap().to_string()
}

fn permission_state(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<&'static str> {
    chat.read_with(cx, |chat, _| {
        chat.items().iter().rev().find_map(|item| match item {
            ChatItem::Permission { state, .. } => Some(match state {
                crate::chat::PermissionState::Pending(_) => "pending",
                crate::chat::PermissionState::Allowed => "allowed",
                crate::chat::PermissionState::Denied => "denied",
                crate::chat::PermissionState::Cancelled => "cancelled",
            }),
            _ => None,
        })
    })
}

#[gpui::test]
fn approve_and_deny_answer_the_request_like_a_click_and_the_turn_continues(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    for (command, state, answer) in [
        ("approve", "allowed", "Permission answer: allow."),
        ("deny", "denied", "Permission answer: reject."),
    ] {
        let id = pending_request(&tx, &notes, cx);
        let result = ok(request(
            &tx,
            cx,
            command,
            json!({"file": path_str(&notes), "request": id}),
            json!({}),
        )
        .0);
        assert_eq!(result["decision"], state);
        assert_eq!(result["dry_run"], false);
        assert_eq!(result["request"]["id"], id);
        assert_eq!(permission_state(&chat, cx), Some(state));
        // The turn continues, and a following wait ends `done`.
        let (reply, waiter) = request(
            &tx,
            cx,
            "wait",
            json!({"file": path_str(&notes), "timeout": 30}),
            json!({}),
        );
        ok(reply);
        let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
        let waited = ok(reply);
        assert!(
            matches!(waited["state"].as_str(), Some("done" | "idle")),
            "{waited}"
        );
        wait_idle(&chat, cx);
        assert!(agent_text(&chat, cx).contains(answer));
    }
}

#[gpui::test]
fn an_unknown_or_answered_request_is_unknown_request_and_changes_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    let id = pending_request(&tx, &notes, cx);

    let unknown = request(
        &tx,
        cx,
        "approve",
        json!({"file": path_str(&notes), "request": "r999999"}),
        json!({}),
    )
    .0;
    match &unknown {
        Reply::Err(err) => assert_eq!(err.exit_code(), 3),
        Reply::Ok(value) => panic!("{value}"),
    }
    assert_eq!(err_code(unknown), "unknown_request");
    assert_eq!(permission_state(&chat, cx), Some("pending"));

    ok(request(
        &tx,
        cx,
        "approve",
        json!({"file": path_str(&notes), "request": id}),
        json!({}),
    )
    .0);
    wait_idle(&chat, cx);
    let again = request(
        &tx,
        cx,
        "deny",
        json!({"file": path_str(&notes), "request": id}),
        json!({}),
    )
    .0;
    assert_eq!(err_code(again), "unknown_request");
    assert_eq!(permission_state(&chat, cx), Some("allowed"));
    let closed = request(
        &tx,
        cx,
        "approve",
        json!({"file": path_str(&f.home.join("nope.md")), "request": id}),
        json!({}),
    )
    .0;
    assert_eq!(err_code(closed), "not_open");
}

#[gpui::test]
fn a_dry_run_approve_or_deny_leaves_the_request_pending(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);
    let id = pending_request(&tx, &notes, cx);

    for (command, decision, word) in [("approve", "allowed", "allow"), ("deny", "denied", "deny")] {
        let result = ok(request(
            &tx,
            cx,
            command,
            json!({"file": path_str(&notes), "request": id}),
            json!({"dry_run": true}),
        )
        .0);
        assert_eq!(result["dry_run"], true);
        assert_eq!(result["decision"], decision);
        assert!(
            result["message"].as_str().unwrap().contains(word),
            "{result}"
        );
        assert_eq!(permission_state(&chat, cx), Some("pending"));
    }
    chat.read_with(cx, |chat, _| {
        assert_eq!(chat.turn_snapshot().state, "needs_approval");
    });
}

#[gpui::test]
fn wait_after_approve_or_deny_ends_done_while_the_turn_still_runs(cx: &mut TestAppContext) {
    // With steering on, the fake agent's permission turn stays open for up to 3 s after the
    // answer, so the turn is still running when `wait` starts.
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let notes = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![notes.clone()]);
    let tx = attach(&view, cx);
    let chat = chat(&view, cx);

    for command in ["approve", "deny"] {
        let id = pending_request(&tx, &notes, cx);
        ok(request(
            &tx,
            cx,
            command,
            json!({"file": path_str(&notes), "request": id}),
            json!({}),
        )
        .0);
        let (reply, waiter) = request(
            &tx,
            cx,
            "wait",
            json!({"file": path_str(&notes), "timeout": 30}),
            json!({}),
        );
        let started = ok(reply);
        assert_ne!(started["state"], "idle", "the turn ended before wait began");
        let (reply, _) = join(spawn_waiter(waiter.unwrap()), cx);
        let result = ok(reply);
        assert_eq!(result["state"], "done", "{command}: {result}");
        assert_eq!(margin_control::commands::chat::exit_code_for(&result), 0);
        wait_idle(&chat, cx);
    }
}
