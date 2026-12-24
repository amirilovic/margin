//! Work the agent does without a prompt open, against the fake agent's `later` keyword.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gpui::{Entity, TestAppContext, VisualTestContext};
use margin_agent::chat_store::TranscriptItem;

use super::{
    Fixture, NOTES, agent_text, chat, edited_entry, editor_text, init, open_window, rows,
    saved_record, send, stop, wait_for, wait_idle,
};
use crate::chat::{ChatItem, ChatPanel, PermissionState};

const DONE: &str = "Background work done.";

fn has_tool(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> bool {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .any(|i| matches!(i, ChatItem::Tool { .. }))
    })
}

/// Waits for the agent's own turn to start and end.
fn wait_own_turn(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the agent's own work", |cx| {
        agent_text(chat, cx).contains(DONE)
    });
    wait_idle(chat, cx);
}

fn notices(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> usize {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter(|i| matches!(i, ChatItem::Notice { text } if text == "Stopped."))
            .count()
    })
}

fn pending(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<usize> {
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

#[gpui::test]
fn work_after_the_prompt_shows_with_dots_and_is_saved_before_the_next_message(
    cx: &mut TestAppContext,
) {
    let f = Fixture::with_later_gate();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "later please", cx);
    wait_idle(&chat, cx);
    assert!(!chat.read_with(cx, |chat, _| chat.working_dots_visible()));
    f.release_later();

    // The agent's text and tool call arrive with no prompt open, and the dots show.
    wait_for(cx, "the tool call", |cx| has_tool(&chat, cx));
    assert!(chat.read_with(cx, |chat, _| chat.is_running()));
    assert!(chat.read_with(cx, |chat, _| chat.working_dots_visible()));
    assert!(agent_text(&chat, cx).contains(DONE));
    // They go once the agent has been quiet.
    wait_idle(&chat, cx);
    assert!(!chat.read_with(cx, |chat, _| chat.working_dots_visible()));

    // The next question goes below the old output, and its answer is a message of its own.
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    let order = rows(&chat, cx);
    assert_eq!(
        order,
        [
            "user: later please".to_string(),
            format!("agent: Working on it in the background.{DONE}"),
            "user: echo hi".to_string(),
            "agent: You sent: echo hi".to_string(),
        ]
    );
    let saved: Vec<String> = saved_record(&f, &md)
        .current()
        .unwrap()
        .items
        .iter()
        .filter_map(|i| match i {
            TranscriptItem::User { text, .. } => Some(format!("user: {text}")),
            TranscriptItem::Agent { text } => Some(format!("agent: {text}")),
            TranscriptItem::ToolCall { title, .. } => Some(format!("tool: {title}")),
            _ => None,
        })
        .collect();
    assert_eq!(
        saved,
        [
            "user: later please".to_string(),
            format!("agent: Working on it in the background.{DONE}"),
            "tool: Background command".to_string(),
            "user: echo hi".to_string(),
            "agent: You sent: echo hi".to_string(),
        ]
    );

    // A new window restores the same order.
    cx.update(|window, _| window.remove_window());
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat_of(&view, cx);
    assert_eq!(rows(&chat, cx), order);
    let tool_at = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .position(|i| matches!(i, ChatItem::Tool { .. }))
    });
    let user_at = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rposition(|i| matches!(i, ChatItem::User { .. }))
    });
    assert!(tool_at.unwrap() < user_at.unwrap());
}

fn chat_of(
    view: &Entity<crate::workspace::MarginWindow>,
    cx: &mut VisualTestContext,
) -> Entity<ChatPanel> {
    chat(view, cx)
}

#[gpui::test]
fn the_agents_own_edit_is_its_own_history_entry_saved_once_and_undone(cx: &mut TestAppContext) {
    let f = Fixture::with_later_gate();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "later edit please", cx);
    wait_idle(&chat, cx);
    assert!(edited_entry(&chat, cx).is_none());
    f.release_later();
    wait_for(cx, "the edit", |cx| {
        editor_text(&view, cx).contains("## Summary")
    });
    wait_for(cx, "the Edited card", |cx| {
        edited_entry(&chat, cx).is_some()
    });
    wait_own_turn(&chat, cx);

    let text = editor_text(&view, cx);
    assert_eq!(std::fs::read_to_string(&md).unwrap(), text);
    let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].summary, "The agent's own turn");

    assert!(cx.update(|_, cx| chat.update(cx, |chat, cx| chat.undo_last_turn(cx))));
    wait_for(cx, "the undo", |cx| editor_text(&view, cx) == NOTES);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
}

#[gpui::test]
fn a_permission_asked_in_an_own_turn_survives_the_end_of_that_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "later permission please", cx);
    wait_for(cx, "the permission card", |cx| pending(&chat, cx).is_some());
    // The own turn goes quiet while the card waits. The card stays and still works.
    wait_idle(&chat, cx);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    cx.run_until_parked();
    let row = pending(&chat, cx).expect("the card is still pending");
    chat.update(cx, |chat, cx| chat.answer_permission(row, true, cx));
    wait_for(cx, "the answer", |cx| {
        agent_text(&chat, cx).contains("Permission answer: allow.")
    });
    wait_idle(&chat, cx);
}

#[gpui::test]
fn stop_cancels_the_own_turn_once(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "later slow please", cx);
    wait_for(cx, "the own turn", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.is_running()
                && chat
                    .items()
                    .iter()
                    .any(|i| matches!(i, ChatItem::Thought { .. }))
        })
    });
    stop(&chat, cx);
    wait_idle(&chat, cx);
    assert_eq!(notices(&chat, cx), 1);
    // The agent stopped, so it does not start another turn.
    std::thread::sleep(std::time::Duration::from_millis(1500));
    cx.run_until_parked();
    assert!(!chat.read_with(cx, |chat, _| chat.is_running()));
    assert_eq!(notices(&chat, cx), 1);
}

#[gpui::test]
fn a_message_sent_in_an_own_turn_waits_and_goes_out_as_its_own_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "later please", cx);
    wait_for(cx, "the own turn", |cx| {
        chat.read_with(cx, |chat, _| chat.is_running()) && agent_text(&chat, cx).contains(DONE)
    });
    send(&chat, "echo queued", cx);
    wait_for(cx, "the answer", |cx| {
        agent_text(&chat, cx).contains("You sent: echo queued")
    });
    wait_idle(&chat, cx);
    let order = rows(&chat, cx);
    assert_eq!(order.len(), 4, "{order:?}");
    assert_eq!(order[2], "user: echo queued");
    assert_eq!(order[3], "agent: You sent: echo queued");
}

#[gpui::test]
fn a_message_sent_in_an_own_turn_is_steered_when_the_agent_takes_steering(cx: &mut TestAppContext) {
    let f = Fixture::with_steering("on");
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "later please", cx);
    wait_for(cx, "the own turn", |cx| {
        chat.read_with(cx, |chat, _| chat.is_running()) && agent_text(&chat, cx).contains(DONE)
    });
    send(&chat, "echo steered", cx);
    wait_for(cx, "the answer", |cx| {
        agent_text(&chat, cx).contains("You sent: echo steered")
    });
    wait_idle(&chat, cx);
    let order = rows(&chat, cx);
    let last_user = order.iter().rposition(|r| r.starts_with("user:")).unwrap();
    assert_eq!(order[last_user], "user: echo steered");
    assert!(order[last_user + 1].contains("You sent: echo steered"));
}
