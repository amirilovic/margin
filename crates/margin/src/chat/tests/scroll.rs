//! Following the end of the transcript and the Jump to end button, against the fake agent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gpui::{Entity, Pixels, TestAppContext, VisualTestContext, point, px};

use super::{
    Fixture, NOTES, chat, click, init, open_window, save_long_chats, send, stop, wait_for,
    wait_idle,
};
use crate::chat::{ChatItem, ChatPanel, PermissionState};

/// One wheel step over the transcript. A positive `dy` moves toward the top.
fn wheel(cx: &mut VisualTestContext, dy: f32) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx.debug_bounds("chat-transcript").expect("a transcript");
    cx.simulate_event(gpui::ScrollEvent {
        position: bounds.center(),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..Default::default()
    });
    cx.run_until_parked();
}

fn offset(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> (Pixels, Pixels) {
    cx.run_until_parked();
    chat.read_with(cx, |chat, _| {
        (chat.scroll.offset().y, chat.scroll.max_offset().y)
    })
}

fn assert_at_end(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext, what: &str) {
    let (offset, max) = offset(chat, cx);
    assert!(max > px(0.), "{what}: the chat scrolls");
    assert_eq!(offset, -max, "{what}: at the end");
}

/// Waits until the turn shows its first agent text.
fn wait_for_agent_text(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the first text", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.items()
                .last()
                .is_some_and(|i| matches!(i, ChatItem::Agent { .. } | ChatItem::Tool { .. }))
        })
    });
}

fn jump_button(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds("chat-jump-to-end").is_some()
}

/// A long saved chat that is open and at its end. Each test does its own wheel steps.
fn open_long_chat(cx: &mut TestAppContext) -> (Fixture, Entity<ChatPanel>, &mut VisualTestContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    save_long_chats(&f, &md, "fake");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    assert_at_end(&chat, cx, "a saved chat opens");
    (f, chat, cx)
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

#[gpui::test]
fn a_reader_scrolled_up_keeps_the_place_while_messages_arrive(cx: &mut TestAppContext) {
    let (_f, chat, cx) = open_long_chat(cx);
    assert!(!jump_button(cx), "no button at the end");

    // The turn is quiet while it waits for the answer, so the wheel step lands cleanly.
    send(&chat, "permission please", cx);
    wait_for(cx, "the permission row", |cx| {
        pending_permission(&chat, cx).is_some()
    });
    wheel(cx, 300.);
    let (held, max) = offset(&chat, cx);
    assert_ne!(held, -max, "scrolled up");
    assert!(jump_button(cx), "the button shows while scrolled up");

    // The answer, the agent's text and the end of the turn arrive.
    let row = pending_permission(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.answer_permission(row, true, cx));
    wait_idle(&chat, cx);
    assert_eq!(offset(&chat, cx).0, held, "the text did not move");

    // A notice arrives.
    chat.update(cx, |chat, cx| chat.push_notice("moved".into(), cx));
    assert_eq!(offset(&chat, cx).0, held, "a notice does not move it");
    assert!(jump_button(cx));

    // Tool calls and an edit arrive during a turn that is already scrolled up.
    send(&chat, "tools please", cx);
    wait_for_agent_text(&chat, cx);
    wheel(cx, 300.);
    let (held, _) = offset(&chat, cx);
    wait_idle(&chat, cx);
    assert_eq!(
        offset(&chat, cx).0,
        held,
        "tool calls and edits do not move it"
    );
}

#[gpui::test]
fn the_button_jumps_to_the_end_and_following_resumes(cx: &mut TestAppContext) {
    let (_f, chat, cx) = open_long_chat(cx);
    send(&chat, "slow please", cx);
    wait_for_agent_text(&chat, cx);
    assert_at_end(&chat, cx, "a turn at the end follows");
    wheel(cx, 400.);
    assert!(jump_button(cx));
    let (held, max) = offset(&chat, cx);
    assert_ne!(held, -max);

    click(cx, "chat-jump-to-end".into());
    assert_at_end(&chat, cx, "after the click");
    assert!(!jump_button(cx), "the button hides");
    wait_idle(&chat, cx);
    assert_at_end(&chat, cx, "after more text arrived");
}

#[gpui::test]
fn sending_scrolled_up_goes_to_the_end(cx: &mut TestAppContext) {
    let (_f, chat, cx) = open_long_chat(cx);
    wheel(cx, 400.);
    assert!(jump_button(cx));
    send(&chat, "slow please", cx);
    assert_at_end(&chat, cx, "after sending");
    assert!(!jump_button(cx));
    stop(&chat, cx);
    wait_idle(&chat, cx);
}

#[gpui::test]
fn scrolling_back_to_the_end_by_hand_follows_again(cx: &mut TestAppContext) {
    let (_f, chat, cx) = open_long_chat(cx);
    wheel(cx, 100.);
    assert!(jump_button(cx));
    wheel(cx, -5000.);
    assert_at_end(&chat, cx, "scrolled down");
    assert!(!jump_button(cx), "the button hides at the end");
    chat.update(cx, |chat, cx| chat.push_notice("later".into(), cx));
    assert_at_end(&chat, cx, "a notice is followed");
}

#[gpui::test]
fn a_model_pick_does_not_move_a_reader(cx: &mut TestAppContext) {
    let (_f, chat, cx) = open_long_chat(cx);
    wheel(cx, 300.);
    let (before, _) = offset(&chat, cx);
    chat.update(cx, |chat, cx| chat.pick_model("fake-model", cx));
    assert_eq!(offset(&chat, cx).0, before);
}
