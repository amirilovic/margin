//! The agent's slash commands: the list the panel holds, and how a command message goes out.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::{
    Fixture, NOTES, chat, init, open_window, saved_record, send, switch_to, wait_for, wait_idle,
};
use crate::chat::{ChatItem, ChatPanel};

const LIST: &str = r#"[
    {"name": "review", "description": "Review the text", "hint": "what to review"},
    {"name": "init", "description": "Set up the project"}
]"#;

fn fixture() -> Fixture {
    Fixture::with_env(&[("MARGIN_FAKE_AGENT_COMMANDS", LIST)])
}

/// The names of the commands the panel holds, `None` before the agent reported any.
fn names(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<Vec<String>> {
    chat.read_with(cx, |chat, _| {
        chat.commands()
            .map(|list| list.iter().map(|c| c.name.clone()).collect())
    })
}

fn wait_names(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the commands", |cx| names(chat, cx).is_some());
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

fn last_user_row(
    chat: &Entity<ChatPanel>,
    cx: &mut VisualTestContext,
) -> (Option<String>, Option<String>, usize) {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rev()
            .find_map(|i| match i {
                ChatItem::User {
                    context,
                    quote,
                    attachments,
                    ..
                } => Some((context.clone(), quote.clone(), attachments.len())),
                _ => None,
            })
            .unwrap()
    })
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
fn the_panel_gets_the_list_the_agent_sends_after_session_new(cx: &mut TestAppContext) {
    let f = fixture();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    assert_eq!(names(&chat, cx), None);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);
    assert_eq!(names(&chat, cx), Some(vec!["review".into(), "init".into()]));
    let hint = chat.read_with(cx, |chat, _| chat.commands().unwrap()[0].hint.clone());
    assert_eq!(hint.as_deref(), Some("what to review"));
}

#[gpui::test]
fn a_reopened_chat_gets_the_list_the_agent_sends_while_it_replays(cx: &mut TestAppContext) {
    let f = fixture();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "echo hi", cx);
        wait_idle(&chat, cx);
        cx.update(|window, _| window.remove_window());
    }
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    // The list the agent reported in the first window is saved: it shows before the session.
    assert_eq!(names(&chat, cx), Some(vec!["review".into(), "init".into()]));
    assert!(chat.read_with(cx, |chat, _| chat.commands_are_saved()));
    // The chat starts its session with the first message. It resumes the saved one, and the
    // agent's list comes with the replay and replaces the saved one.
    send(&chat, "echo again", cx);
    wait_idle(&chat, cx);
    wait_for(cx, "the replayed list", |cx| {
        !chat.read_with(cx, |chat, _| chat.commands_are_saved())
    });
    assert_eq!(names(&chat, cx), Some(vec!["review".into(), "init".into()]));
}

#[gpui::test]
fn a_commands_update_starts_no_turn_and_adds_nothing_to_the_transcript(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", LIST),
        ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "300"),
    ]);
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    let rows_before = chat.read_with(cx, |chat, _| chat.items().len());
    // The list arrives about 300 ms after the session opened, with no turn running.
    wait_names(&chat, cx);
    let until = Instant::now() + Duration::from_millis(2500);
    while Instant::now() < until {
        cx.run_until_parked();
        assert!(!chat.read_with(cx, |chat, _| chat.is_running()));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.items().len()),
        rows_before
    );
    let record = saved_record(&f, &md);
    assert_eq!(record.current().unwrap().items.len(), rows_before);
}

#[gpui::test]
fn a_command_goes_out_as_one_text_block_and_leaves_the_composer_alone(cx: &mut TestAppContext) {
    let f = fixture();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let shot = f.file("shot.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);

    select(&view, 4..8, cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.ask_about(0, "an earlier line".into(), window, cx)
        })
    });
    send(&chat, "/review the intro", cx);
    wait_idle(&chat, cx);
    let reply = agent_replies(&chat, cx).pop().unwrap();
    assert_eq!(reply, "Ran /review with \"the intro\" in 1 blocks");
    // The transcript row has no label, quote or attachment, and the composer keeps all three.
    assert_eq!(last_user_row(&chat, cx), (None, None, 0));
    assert_eq!(chat.read_with(cx, |chat, _| chat.attachments().len()), 1);
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.quote().map(str::to_string)),
        Some("an earlier line".into())
    );
    assert!(chat.read_with(cx, |chat, _| chat.selection_chip().is_some()));

    send(&chat, "/review", cx);
    wait_idle(&chat, cx);
    let reply = agent_replies(&chat, cx).pop().unwrap();
    assert_eq!(reply, "Ran /review with \"\" in 1 blocks");
    assert_eq!(last_user_row(&chat, cx), (None, None, 0));
}

#[gpui::test]
fn text_that_is_not_a_reported_command_keeps_its_blocks(cx: &mut TestAppContext) {
    let f = fixture();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let shot = f.file("shot.txt", "attached\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);

    select(&view, 4..8, cx);
    chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    for text in ["/tmp/notes.md is wrong echo", "please /review echo"] {
        send(&chat, text, cx);
        wait_idle(&chat, cx);
        let reply = agent_replies(&chat, cx).pop().unwrap();
        assert!(reply.starts_with(&format!("You sent: {text}")), "{reply}");
        assert!(reply.contains("selected line 2 of notes.md"), "{reply}");
        assert!(reply.contains("[embedded shot.txt]"), "{reply}");
        select(&view, 4..8, cx);
        chat.update(cx, |chat, cx| chat.attach_paths(vec![shot.clone()], cx));
    }
}

#[gpui::test]
fn a_command_sent_during_a_turn_waits_in_the_queue_instead_of_steering(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", LIST),
        ("MARGIN_FAKE_AGENT_STEERING", "on"),
    ]);
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);

    send(&chat, "slow please", cx);
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.steerer.is_some())
    });
    wait_for(cx, "the first text", |cx| {
        agent_replies(&chat, cx)
            .last()
            .is_some_and(|r| r.starts_with("Working on it"))
    });
    send(&chat, "/review", cx);
    // Give a steer time to go out, were one going to.
    std::thread::sleep(Duration::from_millis(400));
    cx.run_until_parked();
    let queued: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.queued().iter().map(|m| m.text.clone()).collect()
    });
    assert_eq!(queued, ["/review"]);
    wait_for(cx, "the command's own turn", |cx| {
        agent_replies(&chat, cx)
            .iter()
            .any(|r| r == "Ran /review with \"\" in 1 blocks")
    });
    wait_idle(&chat, cx);
    let replies = agent_replies(&chat, cx);
    // The slow turn ended on its own, with nothing steered into it.
    assert!(
        replies.contains(&"Working on it. Done waiting.".to_string()),
        "{replies:?}"
    );
}

#[gpui::test]
fn switching_agent_swaps_the_list_and_a_second_update_replaces_it(cx: &mut TestAppContext) {
    const LIST2: &str = r#"[{"name": "plan", "description": "Plan it"}]"#;
    let f = Fixture::with_agent_env(
        &[],
        &[("MARGIN_FAKE_AGENT_COMMANDS", LIST)],
        &[
            ("MARGIN_FAKE_AGENT_COMMANDS", LIST2),
            ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "1200"),
        ],
    );
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);
    assert_eq!(names(&chat, cx), Some(vec!["review".into(), "init".into()]));

    switch_to(&chat, "fake2", cx);
    // Nothing of `fake`'s list stays while `fake2` has reported none.
    assert_eq!(names(&chat, cx), None);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    wait_names(&chat, cx);
    assert_eq!(names(&chat, cx), Some(vec!["plan".into()]));

    send(&chat, "new-commands", cx);
    wait_idle(&chat, cx);
    wait_for(cx, "the second list", |cx| {
        names(&chat, cx) == Some(vec!["plan".into(), "added".into()])
    });
}
