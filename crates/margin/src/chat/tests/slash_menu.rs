//! The `/` menu above the composer, against the fake agent. Keys go to the window, so the
//! composer's own Enter, Tab, arrows and Escape are part of what is tested.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::{
    Fixture, NOTES, Timing, chat, click, focus_composer, init, open_window, send, switch_to,
    wait_for, wait_idle,
};
use crate::chat::{ChatItem, ChatPanel};

const LIST: &str = r#"[
    {"name": "review", "description": "Review the text", "hint": "what to review"},
    {"name": "init", "description": "Set up the project"},
    {"name": "Preview", "description": "Show a preview"}
]"#;

fn fixture() -> Fixture {
    Fixture::with_env(&[("MARGIN_FAKE_AGENT_COMMANDS", LIST)])
}

/// A window whose chat already ran one turn, so the agent has reported its commands.
fn started(f: &Fixture, cx: &mut TestAppContext) -> (Entity<ChatPanel>, VisualTestContext) {
    let (chat, mut cx) = fresh(f, cx);
    send(&chat, "echo hi", &mut cx);
    wait_idle(&chat, &mut cx);
    wait_for(&mut cx, "the commands", |cx| {
        chat.read_with(cx, |chat, _| chat.commands().is_some())
    });
    (chat, cx)
}

/// A window with a new chat whose agent has not started, and the composer focused.
fn fresh(f: &Fixture, cx: &mut TestAppContext) -> (Entity<ChatPanel>, VisualTestContext) {
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    focus_composer(&chat, cx);
    (chat, cx.clone())
}

/// Empties the composer, which is the same on every platform, unlike a select-all key.
fn clear(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("", window, cx)));
}

fn names(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| chat.slash_names())
}

fn open(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> bool {
    chat.read_with(cx, |chat, _| chat.slash_open())
}

fn selected(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<usize> {
    chat.read_with(cx, |chat, _| chat.slash_selected())
}

fn text(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string())
}

fn caret_at_end(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> bool {
    chat.read_with(cx, |chat, cx| {
        let composer = chat.composer().read(cx);
        composer.cursor() == composer.value().len()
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

#[gpui::test]
fn a_slash_in_an_empty_composer_lists_every_command_in_order(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(open(&chat, cx));
    assert_eq!(names(&chat, cx), ["review", "init", "Preview"]);
    assert_eq!(selected(&chat, cx), Some(0));
    assert!(!chat.read_with(cx, |chat, _| chat.slash_loading()));
}

#[gpui::test]
fn typing_filters_closes_on_no_match_and_backspace_opens_again(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/ r e");
    // Names that start with it first, then the ones that contain it, ignoring case.
    assert_eq!(names(&chat, cx), ["review", "Preview"]);
    cx.simulate_keystrokes("x");
    assert!(!open(&chat, cx), "nothing matches `/rex`");
    assert_eq!(text(&chat, cx), "/rex");
    cx.simulate_keystrokes("backspace");
    assert_eq!(names(&chat, cx), ["review", "Preview"]);
    cx.simulate_keystrokes("v i");
    assert_eq!(names(&chat, cx), ["review", "Preview"]);
    cx.simulate_keystrokes("n");
    assert!(!open(&chat, cx));
}

#[gpui::test]
fn enter_and_tab_put_the_command_in_the_composer_and_send_nothing(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    let before = user_rows(&chat, cx);
    for key in ["enter", "tab"] {
        cx.simulate_keystrokes("/ i n i");
        assert_eq!(names(&chat, cx), ["init"]);
        cx.simulate_keystrokes(key);
        assert_eq!(text(&chat, cx), "/init ");
        assert!(caret_at_end(&chat, cx));
        assert!(!open(&chat, cx));
        assert_eq!(user_rows(&chat, cx), before, "{key} sent nothing");
        clear(&chat, cx);
        assert_eq!(text(&chat, cx), "");
    }
}

#[gpui::test]
fn up_and_down_move_the_selection_and_wrap(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    cx.simulate_keystrokes("up");
    assert_eq!(
        selected(&chat, cx),
        Some(2),
        "Up from the first row wraps to the last"
    );
    cx.simulate_keystrokes("down");
    assert_eq!(selected(&chat, cx), Some(0));
    cx.simulate_keystrokes("down down");
    assert_eq!(selected(&chat, cx), Some(2));
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&chat, cx), "/Preview ");
    assert_eq!(text(&chat, cx).len(), "/Preview ".len());
}

#[gpui::test]
fn a_click_on_a_row_chooses_it(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    click(cx, "slash-row-1".into());
    assert_eq!(text(&chat, cx), "/init ");
    assert!(!open(&chat, cx));
    assert!(caret_at_end(&chat, cx));
    assert_eq!(user_rows(&chat, cx).len(), 1, "only the first message");
}

#[gpui::test]
fn escape_closes_the_menu_keeps_the_text_and_does_not_stop_a_turn(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    send(&chat, "slow please", cx);
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.canceller.is_some())
    });
    focus_composer(&chat, cx);
    cx.simulate_keystrokes("/");
    assert!(open(&chat, cx));
    cx.simulate_keystrokes("escape");
    assert!(!open(&chat, cx));
    assert_eq!(text(&chat, cx), "/");
    assert!(
        chat.read_with(cx, |chat, _| chat.is_running()),
        "the turn goes on"
    );
    // Typing on opens it again.
    cx.simulate_keystrokes("r");
    assert!(open(&chat, cx));
    // A second Esc, with the menu closed, stops the turn.
    cx.simulate_keystrokes("escape escape");
    wait_idle(&chat, cx);
}

#[gpui::test]
fn a_chosen_command_runs_when_sent_and_its_hint_shows_until_text_follows(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/ r e v");
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&chat, cx), "/review ");
    let hint = chat.read_with(cx, |chat, cx| chat.slash_hint(cx));
    assert_eq!(hint, Some(("review".into(), "what to review".into())));
    cx.simulate_keystrokes("t e x t");
    assert_eq!(chat.read_with(cx, |chat, cx| chat.slash_hint(cx)), None);
    cx.simulate_keystrokes("enter");
    wait_idle(&chat, cx);
    assert_eq!(user_rows(&chat, cx).last().unwrap(), "/review text");
    assert!(
        agent_replies(&chat, cx)
            .iter()
            .any(|r| r.starts_with("Ran /review with \"text\"")),
        "{:?}",
        agent_replies(&chat, cx)
    );
    // Sent as it was chosen, with nothing after the name.
    cx.simulate_keystrokes("/ r e v enter enter");
    wait_idle(&chat, cx);
    assert_eq!(user_rows(&chat, cx).last().unwrap(), "/review");
    assert!(
        agent_replies(&chat, cx)
            .iter()
            .any(|r| r.starts_with("Ran /review with \"\"")),
        "{:?}",
        agent_replies(&chat, cx)
    );
}

#[gpui::test]
fn a_new_chat_shows_a_loading_row_and_the_commands_replace_it(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", LIST),
        ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "800"),
    ]);
    let (chat, mut cx) = fresh(&f, cx);
    let cx = &mut cx;
    assert!(!chat.read_with(cx, |chat, _| chat.commands().is_some()));
    cx.simulate_keystrokes("/");
    assert!(open(&chat, cx));
    assert!(chat.read_with(cx, |chat, _| chat.slash_loading()));
    assert_eq!(
        selected(&chat, cx),
        None,
        "the loading row cannot be chosen"
    );
    // The agent starts by itself, and the rows come without typing `/` again.
    wait_for(cx, "the commands", |cx| !names(&chat, cx).is_empty());
    assert_eq!(names(&chat, cx), ["review", "init", "Preview"]);
    assert!(!chat.read_with(cx, |chat, _| chat.slash_loading()));
    assert_eq!(text(&chat, cx), "/");
}

#[gpui::test]
fn enter_while_the_commands_load_sends_the_text(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", LIST),
        ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "800"),
    ]);
    let (chat, mut cx) = fresh(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(chat.read_with(cx, |chat, _| chat.slash_loading()));
    cx.simulate_keystrokes("enter");
    assert_eq!(user_rows(&chat, cx), ["/"]);
    assert!(!open(&chat, cx));
    wait_idle(&chat, cx);
}

#[gpui::test]
fn an_agent_without_commands_leaves_no_empty_list(cx: &mut TestAppContext) {
    // The loading row waits 1.5 s after the session opened, not the usual 30.
    let _timing = Timing::set(1500, 5 * 60 * 1000, 60_000);
    let f = Fixture::new();
    let (chat, mut cx) = fresh(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(chat.read_with(cx, |chat, _| chat.slash_loading()));
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |chat, _| chat.canceller.is_some())
    });
    // The wait runs from the session's opening.
    cx.executor().advance_clock(Duration::from_secs(2));
    wait_for(cx, "the loading row to close", |cx| !open(&chat, cx));
    assert_eq!(text(&chat, cx), "/");
    cx.simulate_keystrokes("enter");
    assert_eq!(user_rows(&chat, cx), ["/"]);
    wait_idle(&chat, cx);
}

// The failing agent is a shell command, which Windows does not have.
#[cfg(unix)]
#[gpui::test]
fn a_connect_that_fails_shows_why_in_both_menus_and_try_again_starts_it_again(
    cx: &mut TestAppContext,
) {
    let f = fixture();
    // The agent stops a second after it starts, so the connect fails.
    let agents = serde_json::json!([{"id": "fake", "name": "Fake agent", "command": "/bin/sh", "args": ["-c", "sleep 1; exit 1"]}]);
    std::fs::write(
        f.home.join("agents.json"),
        serde_json::to_vec_pretty(&agents).unwrap(),
    )
    .unwrap();
    let (chat, mut cx) = fresh(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(chat.read_with(cx, |chat, _| chat.slash_loading()));
    wait_for(cx, "the reason", |cx| {
        chat.read_with(cx, |chat, _| chat.start_error().is_some())
    });
    // The menu stays open with the reason instead of the loading row, and the transcript has
    // nothing about it.
    assert!(open(&chat, cx));
    assert!(!chat.read_with(cx, |chat, _| chat.slash_loading()));
    let reason = chat.read_with(cx, |chat, _| chat.start_error().map(str::to_string));
    assert_eq!(reason.as_deref(), Some("Fake agent did not start."));
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));
    assert_eq!(text(&chat, cx), "/");
    // The agent menu shows the same reason, and a way to try again.
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    let note = chat.read_with(cx, |c, cx| c.picker_models_note(cx));
    assert_eq!(note.as_deref(), Some("Fake agent did not start."));
    assert!(chat.read_with(cx, |c, _| c.picker_can_retry()));
    cx.update(|_, cx| chat.update(cx, |c, cx| c.picker_retry(cx)));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.picker_models_note(cx))
            .as_deref(),
        Some("Loading models\u{2026}")
    );
    wait_for(cx, "the second failure", |cx| {
        chat.read_with(cx, |chat, _| chat.start_error().is_some())
    });
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));
}

#[gpui::test]
fn each_agent_shows_its_own_commands(cx: &mut TestAppContext) {
    const LIST2: &str = r#"[{"name": "plan", "description": "Plan it"}]"#;
    let f = Fixture::with_agent_env(
        &[],
        &[("MARGIN_FAKE_AGENT_COMMANDS", LIST)],
        &[
            ("MARGIN_FAKE_AGENT_COMMANDS", LIST2),
            ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "500"),
        ],
    );
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert_eq!(names(&chat, cx), ["review", "init", "Preview"]);
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("backspace");

    switch_to(&chat, "fake2", cx);
    focus_composer(&chat, cx);
    assert!(!open(&chat, cx), "the switch cleared the menu");
    cx.simulate_keystrokes("/");
    // Nothing of `fake`'s list shows while `fake2` has not reported its own.
    assert!(chat.read_with(cx, |chat, _| chat.slash_loading()));
    assert!(names(&chat, cx).is_empty());
    wait_for(cx, "fake2's commands", |cx| !names(&chat, cx).is_empty());
    assert_eq!(names(&chat, cx), ["plan"]);
}

#[gpui::test]
fn a_slash_that_does_not_start_the_message_opens_nothing(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    for typed in ["see /", "a/", "space-then"] {
        clear(&chat, cx);
        if typed == "space-then" {
            cx.simulate_keystrokes("space /");
        } else {
            cx.simulate_input(typed);
        }
        assert!(!open(&chat, cx), "{typed}");
    }
    clear(&chat, cx);
    cx.simulate_keystrokes("/");
    assert!(open(&chat, cx));
    // A name followed by a space closes it.
    cx.simulate_keystrokes("r e v i e w space");
    assert!(!open(&chat, cx));
}

#[gpui::test]
fn set_draft_runs_the_open_rule_without_typing(cx: &mut TestAppContext) {
    let f = fixture();
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("/in", window, cx)));
    assert_eq!(names(&chat, cx), ["init"]);
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.set_draft("see /in", window, cx)));
    assert!(!open(&chat, cx));
}

/// The selected row's bounds lie inside the list's bounds.
fn assert_selected_row_visible(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let row = selected(chat, cx).unwrap();
    let list = cx.debug_bounds("slash-list").expect("the list is drawn");
    let name: &'static str = Box::leak(format!("slash-row-{row}").into_boxed_str());
    let bounds = cx.debug_bounds(name).expect("the selected row is drawn");
    assert!(
        bounds.top() >= list.top() && bounds.bottom() <= list.bottom(),
        "row {row} at {bounds:?} is outside the list at {list:?}"
    );
}

#[gpui::test]
fn the_selected_row_stays_in_view_in_a_long_list(cx: &mut TestAppContext) {
    let many: Vec<String> = (0..30)
        .map(|i| format!(r#"{{"name": "cmd-{i:02}", "description": "Command number {i}"}}"#))
        .collect();
    let list = format!("[{}]", many.join(","));
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_COMMANDS", &list)]);
    let (chat, mut cx) = started(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert_eq!(names(&chat, cx).len(), 30);
    assert_selected_row_visible(&chat, cx);
    for step in 1..=12 {
        cx.simulate_keystrokes("down");
        assert_eq!(selected(&chat, cx), Some(step));
        assert_selected_row_visible(&chat, cx);
    }
    // Up from the first row wraps to the last, which scrolls to the end.
    for _ in 0..12 {
        cx.simulate_keystrokes("up");
        assert_selected_row_visible(&chat, cx);
    }
    assert_eq!(selected(&chat, cx), Some(0));
    cx.simulate_keystrokes("up");
    assert_eq!(selected(&chat, cx), Some(29));
    assert_selected_row_visible(&chat, cx);
    cx.simulate_keystrokes("down");
    assert_eq!(selected(&chat, cx), Some(0));
    assert_selected_row_visible(&chat, cx);
}
