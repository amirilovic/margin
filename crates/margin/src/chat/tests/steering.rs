//! Messages sent while a turn runs: steered into the turn, or queued, against the fake agent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::{
    Fixture, NOTES, agent_text, chat, click, focus_composer, init, open_window, send, stop,
    wait_for, wait_idle,
};
use crate::chat::{ChatItem, ChatPanel, ChatPanelEvent, PermissionState};

fn queued(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| {
        chat.queued().iter().map(|m| m.text.clone()).collect()
    })
}

fn user_rows(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                ChatItem::User { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

fn agent_replies(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                ChatItem::Agent { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Waits until the chat's session is open, so a message sent now can be steered.
fn wait_session(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.steerer.is_some())
    });
}

fn pending_permission(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<usize> {
    chat.read_with(cx, |chat, _| {
        chat.items().iter().position(|i| {
            matches!(
                i,
                ChatItem::Permission {
                    state: PermissionState::Pending(_),
                    ..
                }
            )
        })
    })
}

/// How many times `needle` is in the fake agent's memory of the session, asked with `recall`.
fn times_agent_saw(needle: &str, chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> usize {
    let before = agent_replies(chat, cx).len();
    send(chat, "recall", cx);
    wait_for(cx, "the reply to recall", |cx| {
        let replies = agent_replies(chat, cx);
        replies.len() > before
            && replies
                .last()
                .is_some_and(|last| last.starts_with("Earlier in this session"))
    });
    wait_idle(chat, cx);
    let replies = agent_replies(chat, cx);
    let last = replies.last().cloned().unwrap_or_default();
    assert!(last.starts_with("Earlier in this session"), "{last}");
    last.matches(needle).count()
}

#[gpui::test]
fn a_message_sent_during_a_turn_is_steered_into_it(cx: &mut TestAppContext) {
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let ended = Rc::new(Cell::new(0));
    let count = ended.clone();
    let _subscription = cx.update(|_, cx| {
        cx.subscribe(&chat, move |_, event: &ChatPanelEvent, _| {
            if matches!(event, ChatPanelEvent::TurnEnded) {
                count.set(count.get() + 1);
            }
        })
    });

    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    wait_for(cx, "the first text", |cx| {
        !agent_replies(&chat, cx).is_empty()
    });
    send(&chat, "also mention cheese", cx);
    assert_eq!(queued(&chat, cx), ["also mention cheese"]);
    wait_idle(&chat, cx);

    // It left the queue, and shows once as a user row after the text that came before it.
    assert!(queued(&chat, cx).is_empty());
    assert_eq!(user_rows(&chat, cx), ["slow please", "also mention cheese"]);
    let order: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|item| match item {
                ChatItem::User { text, .. } => Some(format!("user: {text}")),
                ChatItem::Agent { text } => Some(format!("agent: {text}")),
                _ => None,
            })
            .collect()
    });
    assert_eq!(
        order,
        [
            "user: slow please",
            "agent: Working on it. ",
            "user: also mention cheese",
            "agent: Done waiting. Steered: also mention cheese",
        ]
    );
    assert_eq!(ended.get(), 1, "the turn ends once");
    // One turn, so the fake agent got the message through steering and nothing else.
    assert_eq!(times_agent_saw("also mention cheese", &chat, cx), 1);
}

#[gpui::test]
fn without_steering_messages_queue_in_order_and_each_runs_as_its_own_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    send(&chat, "echo one", cx);
    send(&chat, "echo two", cx);
    assert_eq!(queued(&chat, cx), ["echo one", "echo two"]);
    // The composer is free again, and the rows are in the queue above it.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("queued-row-0").is_some());
    assert!(cx.debug_bounds("queued-row-1").is_some());
    assert!(cx.debug_bounds("queued-edit-0").is_some());
    assert!(
        user_rows(&chat, cx).len() == 1,
        "queued messages are not in the transcript yet"
    );

    wait_for(cx, "both queued turns", |cx| {
        chat.read_with(cx, |chat, _| !chat.is_running()) && queued(&chat, cx).is_empty() && {
            agent_replies(&chat, cx)
                .iter()
                .any(|r| r.contains("echo two"))
        }
    });
    wait_idle(&chat, cx);
    assert_eq!(
        user_rows(&chat, cx),
        ["tools please", "echo one", "echo two"]
    );
    let replies = agent_replies(&chat, cx);
    let one = replies
        .iter()
        .position(|r| r.contains("You sent: echo one"));
    let two = replies
        .iter()
        .position(|r| r.contains("You sent: echo two"));
    assert!(one.is_some() && two.is_some() && one < two, "{replies:?}");
}

#[gpui::test]
fn an_edited_queued_message_is_what_the_agent_gets_and_a_removed_one_is_not(
    cx: &mut TestAppContext,
) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    send(&chat, "draft one", cx);
    send(&chat, "removed two", cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    // Remove the second row, then take the first back into the composer.
    click(cx, "queued-remove-1".into());
    assert_eq!(queued(&chat, cx), ["draft one"]);
    click(cx, "queued-edit-0".into());
    assert!(queued(&chat, cx).is_empty());
    let draft = chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string());
    assert_eq!(draft, "draft one");
    send(&chat, "edited three", cx);
    assert_eq!(queued(&chat, cx), ["edited three"]);
    wait_for(cx, "the queue to drain", |cx| {
        queued(&chat, cx).is_empty() && !chat.read_with(cx, |chat, _| chat.is_running())
    });
    wait_idle(&chat, cx);

    send(&chat, "recall", cx);
    wait_idle(&chat, cx);
    let recalled = agent_replies(&chat, cx).pop().unwrap();
    assert!(recalled.contains("edited three"), "{recalled}");
    assert!(!recalled.contains("draft one"), "{recalled}");
    assert!(!recalled.contains("removed two"), "{recalled}");
}

#[gpui::test]
fn an_open_permission_request_holds_the_message_until_it_is_answered(cx: &mut TestAppContext) {
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    for (answer, word) in [(true, "allow"), (false, "reject")] {
        send(&chat, "permission please", cx);
        wait_for(cx, "the permission row", |cx| {
            pending_permission(&chat, cx).is_some()
        });
        let note = format!("note after {word}");
        send(&chat, &note, cx);
        // It waits, says so, and the request stays open.
        cx.run_until_parked();
        assert_eq!(queued(&chat, cx), std::slice::from_ref(&note));
        assert!(chat.read_with(cx, |chat, _| chat.queue_waits_for_permission()));
        assert!(pending_permission(&chat, cx).is_some());
        assert!(!user_rows(&chat, cx).contains(&note));

        let row = pending_permission(&chat, cx).unwrap();
        chat.update(cx, |chat, cx| chat.answer_permission(row, answer, cx));
        wait_idle(&chat, cx);
        assert!(queued(&chat, cx).is_empty());
        let replies = agent_replies(&chat, cx).pop().unwrap();
        assert!(
            replies.contains(&format!("Permission answer: {word}.")),
            "{replies}"
        );
        assert!(replies.contains(&format!("Steered: {note}")), "{replies}");
        assert!(user_rows(&chat, cx).contains(&note));
    }
}

#[gpui::test]
fn stop_puts_undelivered_messages_back_in_the_composer_and_sends_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let shot = f.file("shot.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    send(&chat, "first held", cx);
    send(&chat, "second held", cx);
    assert_eq!(queued(&chat, cx), ["first held", "second held"]);
    // Something already in the composer stays first.
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("already here", window, cx)));
    stop(&chat, cx);
    assert!(queued(&chat, cx).is_empty());
    let draft = chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string());
    assert_eq!(draft, "already here\n\nfirst held\n\nsecond held");
    let attached: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.attachments().iter().map(|a| a.name.clone()).collect()
    });
    assert_eq!(attached, ["shot.txt"]);

    wait_idle(&chat, cx);
    // Nothing was sent after the turn.
    assert_eq!(user_rows(&chat, cx), ["tools please"]);
    assert_eq!(times_agent_saw("first held", &chat, cx), 0);
}

#[gpui::test]
fn a_message_that_misses_the_end_of_the_turn_is_sent_once_as_the_next_turn(
    cx: &mut TestAppContext,
) {
    let f = Fixture::with_steering("late");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    send(&chat, "late msg", cx);
    wait_for(cx, "the message to run as its own turn", |cx| {
        !chat.read_with(cx, |chat, _| chat.is_running())
            && queued(&chat, cx).is_empty()
            && agent_replies(&chat, cx)
                .iter()
                .any(|r| r.contains("Added a summary heading"))
    });
    assert_eq!(user_rows(&chat, cx), ["slow please", "late msg"]);
    assert_eq!(times_agent_saw("late msg", &chat, cx), 1);
}

#[gpui::test]
fn a_refused_message_goes_back_to_the_front_and_all_run_in_order_after_the_turn(
    cx: &mut TestAppContext,
) {
    let f = Fixture::with_steering("refuse");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    wait_session(&chat, cx);
    send(&chat, "echo m1", cx);
    send(&chat, "echo m2", cx);
    wait_for(cx, "the refusal", |cx| {
        chat.read_with(cx, |chat, _| chat.steer_failed)
    });
    assert_eq!(queued(&chat, cx), ["echo m1", "echo m2"]);
    wait_for(cx, "both queued turns", |cx| {
        !chat.read_with(cx, |chat, _| chat.is_running())
            && queued(&chat, cx).is_empty()
            && agent_replies(&chat, cx)
                .iter()
                .any(|r| r.contains("echo m2"))
    });
    assert_eq!(user_rows(&chat, cx), ["tools please", "echo m1", "echo m2"]);
    assert_eq!(times_agent_saw("echo m1", &chat, cx), 1);
}

#[gpui::test]
fn an_error_pauses_the_queue_until_resume(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "explode please", cx);
    send(&chat, "echo after", cx);
    wait_idle(&chat, cx);
    assert!(chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .any(|i| matches!(i, ChatItem::Error { .. }))
    }));
    // Nothing more was sent; the queue shows the pause.
    std::thread::sleep(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(queued(&chat, cx), ["echo after"]);
    assert!(chat.read_with(cx, |chat, _| chat.queue_paused() && !chat.is_running()));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("resume-queue").is_some());

    click(cx, "resume-queue".into());
    wait_for(cx, "the resumed turn", |cx| {
        queued(&chat, cx).is_empty()
            && !chat.read_with(cx, |chat, _| chat.is_running())
            && agent_replies(&chat, cx)
                .iter()
                .any(|r| r.contains("You sent: echo after"))
    });
    assert!(!chat.read_with(cx, |chat, _| chat.queue_paused()));
}

#[gpui::test]
fn queued_messages_come_back_in_the_composer_after_a_restart(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let shot = f.file("shot.txt", "attached\n");
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "tools please", cx);
        chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
        send(&chat, "first held", cx);
        send(&chat, "second held", cx);
        assert_eq!(queued(&chat, cx), ["first held", "second held"]);
        cx.update(|window, _| window.remove_window());
    }
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    let draft = chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string());
    assert_eq!(draft, "first held\n\nsecond held");
    let attached: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.attachments().iter().map(|a| a.name.clone()).collect()
    });
    assert_eq!(attached, ["shot.txt"]);
    assert!(queued(&chat, cx).is_empty());
    // Nothing was sent on its own.
    assert_eq!(times_agent_saw("first held", &chat, cx), 0);
}

/// Closing a window cancels its running turn. The agent stops there and says nothing more, so
/// nothing of that turn lands in the chat that reopens the same session while it connects.
#[gpui::test]
fn a_turn_cancelled_by_a_closed_window_stays_out_of_the_reopened_chat(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "tools please", cx);
        // The turn is under way: its first tool call is in the chat, two more are to come.
        wait_for(cx, "the first tool call", |cx| {
            chat.read_with(cx, |chat, _| {
                chat.items()
                    .iter()
                    .any(|i| matches!(i, ChatItem::Tool { .. }))
            })
        });
        cx.update(|window, _| window.remove_window());
    }
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    times_agent_saw("tools please", &chat, cx);
    let settled = super::rows(&chat, cx);
    // The cancelled turn would have ended 900 ms after it began.
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while std::time::Instant::now() < until {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(super::rows(&chat, cx), settled);
    assert_eq!(
        agent_replies(&chat, cx).len(),
        1,
        "{:?}",
        super::rows(&chat, cx)
    );
}

fn select(
    view: &Entity<crate::workspace::MarginWindow>,
    range: std::ops::Range<usize>,
    cx: &mut VisualTestContext,
) {
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|_, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.set_selected_range(range, cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_queued_message_keeps_its_selection_and_attachments(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let shot = f.file("shot.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "tools please", cx);
    select(&view, 4..8, cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    send(&chat, "echo queued", cx);
    // The selection and the attachment change before the message is delivered.
    select(&view, 14..18, cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![], cx));
    wait_for(cx, "the queued turn", |cx| {
        queued(&chat, cx).is_empty()
            && !chat.read_with(cx, |chat, _| chat.is_running())
            && agent_replies(&chat, cx)
                .iter()
                .any(|r| r.contains("You sent: echo queued"))
    });
    let reply = agent_replies(&chat, cx)
        .into_iter()
        .find(|r| r.contains("You sent: echo queued"))
        .unwrap();
    assert!(reply.contains("selected line 2 of notes.md"), "{reply}");
    assert!(reply.contains("[embedded shot.txt]"), "{reply}");
    assert!(!reply.contains("four"), "{reply}");
}

#[gpui::test]
fn a_steered_message_keeps_its_selection_and_attachments(cx: &mut TestAppContext) {
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let shot = f.file("shot.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);

    send(&chat, "slow please", cx);
    wait_session(&chat, cx);
    select(&view, 4..8, cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    send(&chat, "echo steered", cx);
    wait_idle(&chat, cx);
    let reply = agent_replies(&chat, cx).pop().unwrap();
    assert!(reply.contains("You sent: echo steered"), "{reply}");
    assert!(reply.contains("selected line 2 of notes.md"), "{reply}");
    assert!(reply.contains("[embedded shot.txt]"), "{reply}");
    // The user row shows the chip and the attachment it was sent with.
    let row = chat.read_with(cx, |chat, _| {
        chat.items().iter().rev().find_map(|i| match i {
            ChatItem::User {
                context,
                attachments,
                ..
            } => Some((context.clone(), attachments.len())),
            _ => None,
        })
    });
    assert_eq!(row, Some((Some("Line 2".to_string()), 1)));
}

#[gpui::test]
fn queued_messages_stay_in_their_own_tab(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let a = f.file("a.md", "# A\n\nAlpha.\n");
    let b = f.file("b.md", "# B\n\nBeta.\n");
    let (view, cx) = open_window(cx, &f.home, vec![a, b]);
    let chat_a = view.read_with(cx, |this, _| this.chat_at(0)).unwrap();
    let chat_b = view.read_with(cx, |this, _| this.chat_at(1)).unwrap();

    send(&chat_a, "tools please", cx);
    send(&chat_a, "echo for a", cx);
    assert_eq!(queued(&chat_a, cx), ["echo for a"]);
    assert!(queued(&chat_b, cx).is_empty());
    assert!(chat_b.read_with(cx, |chat, _| chat.items().is_empty() && !chat.is_running()));
    wait_for(cx, "a's queue to drain", |cx| {
        queued(&chat_a, cx).is_empty()
            && !chat_a.read_with(cx, |chat, _| chat.is_running())
            && agent_text(&chat_a, cx).contains("You sent: echo for a")
    });
    assert!(queued(&chat_b, cx).is_empty());
    assert!(chat_b.read_with(cx, |chat, _| chat.items().is_empty() && !chat.is_running()));
}

/// Key to frame in the composer while a reply streams and three messages wait in the queue.
/// Run on a release build, which is how the limit of 25 ms at the 95th percentile was set:
///   cargo test --release -p margin --lib composer_key_to_frame -- --ignored --nocapture
#[gpui::test]
#[ignore]
fn composer_key_to_frame(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", &"A line of the notes.\n".repeat(200));
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "slow please", cx);
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.canceller.is_some())
    });
    for text in ["first waiting", "second waiting", "third waiting"] {
        send(&chat, text, cx);
    }
    assert_eq!(queued(&chat, cx).len(), 3);
    focus_composer(&chat, cx);
    cx.update(|window, cx| window.draw(cx).clear(cx));

    let script = "The quick brown fox jumps over the lazy dog and keeps typing. ";
    let mut times = Vec::new();
    for (n, ch) in script.chars().cycle().take(400).enumerate() {
        // The reply grows by a word on every key, as it does while it streams.
        chat.update(cx, |chat, cx| {
            chat.apply_event(
                margin_agent::SessionEvent::AgentMessage {
                    text: format!("word{n} "),
                },
                cx,
            )
        });
        let key_at = std::time::Instant::now();
        cx.simulate_input(&ch.to_string());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        times.push(key_at.elapsed().as_secs_f64() * 1000.);
        // A person types slower than this.
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| times[(((times.len() - 1) as f64) * q).round() as usize];
    eprintln!(
        "composer key to frame, ms: n {} p50 {:.2} p95 {:.2} max {:.2}",
        times.len(),
        at(0.5),
        at(0.95),
        times[times.len() - 1]
    );
    assert!(at(0.95) <= 25.0, "p95 {:.2} ms is over 25 ms", at(0.95));
    stop(&chat, cx);
}
