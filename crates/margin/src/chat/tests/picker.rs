//! The agent and model picker above the composer, against the fake agent with 15 models.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use gpui::{Entity, TestAppContext, VisualTestContext};

use super::{Fixture, NOTES, chat, current_agent, init, open_window, send, wait_for, wait_idle};
use crate::chat::{ChatPanel, PickerColumn, PickerRow};

const MODEL_NAMES: &str = "Default (recommended)|Opus 5.6|Fable 5.2|Sonnet 5.6|Haiku 5.5|Opus 5.5|Sonnet 5.5|Fable 5.1|Haiku 5.1|Opus 5.1|Fable 4.8|Haiku 4.8|Opus 4.8|Fable 4.5|Haiku 4.5";

fn fifteen() -> Fixture {
    Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS", MODEL_NAMES)])
}

/// A chat whose agent has reported its 15 models, with the picker open.
fn open_picker(f: &Fixture, cx: &mut TestAppContext) -> (Entity<ChatPanel>, VisualTestContext) {
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    (chat, cx.clone())
}

fn row(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<PickerRow> {
    chat.read_with(cx, |c, _| c.picker_row())
}

fn model(id: &str) -> Option<PickerRow> {
    Some(PickerRow::Model(id.into()))
}

fn agent(id: &str) -> Option<PickerRow> {
    Some(PickerRow::Agent(id.into()))
}

fn filter(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    chat.read_with(cx, |c, _| c.picker_filter().unwrap_or_default().to_string())
}

fn current_model(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    chat.read_with(cx, |c, _| c.models().unwrap().current.clone())
}

#[gpui::test]
fn the_picker_opens_on_the_current_model_of_fifteen(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    assert_eq!(chat.read_with(cx, |c, _| c.picker_models().len()), 15);
    assert_eq!(row(&chat, cx), model("default-recommended"));
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
}

#[gpui::test]
fn typing_filters_the_models_and_return_picks_the_first_match(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    // With the highlight in the agent list, typing still goes to the filter.
    cx.simulate_keystrokes("left");
    assert_eq!(row(&chat, cx), agent("fake"));
    cx.simulate_keystrokes("s o n");
    assert_eq!(filter(&chat, cx), "son");
    let shown: Vec<String> = chat.read_with(cx, |c, _| {
        c.picker_models().into_iter().map(|(_, n)| n).collect()
    });
    assert_eq!(shown, ["Sonnet 5.6", "Sonnet 5.5"]);
    assert_eq!(row(&chat, cx), model("sonnet-5-6"));
    cx.simulate_keystrokes("enter");
    assert!(!chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(current_model(&chat, cx), "sonnet-5-6");
}

#[gpui::test]
fn a_filter_matching_nothing_highlights_nothing(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("z z z");
    assert_eq!(chat.read_with(cx, |c, _| c.picker_models().len()), 0);
    assert_eq!(row(&chat, cx), None);
    cx.simulate_keystrokes("enter");
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(current_model(&chat, cx), "default-recommended");
}

#[gpui::test]
fn the_filter_takes_typing_with_few_models_and_edits_at_the_cursor(cx: &mut TestAppContext) {
    // The fake agent's default two models.
    let f = Fixture::new();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("s m r");
    assert_eq!(filter(&chat, cx), "smr");
    // Left and Right move the cursor, not the highlight, while the filter has text.
    cx.simulate_keystrokes("left left");
    assert_eq!(chat.read_with(cx, |c, _| c.picker_cursor()), Some(1));
    cx.simulate_keystrokes("a");
    assert_eq!(filter(&chat, cx), "samr");
    cx.simulate_keystrokes("backspace");
    assert_eq!(filter(&chat, cx), "smr");
    assert_eq!(chat.read_with(cx, |c, _| c.picker_cursor()), Some(1));
    cx.simulate_keystrokes("right right right");
    assert_eq!(chat.read_with(cx, |c, _| c.picker_cursor()), Some(3));
}

#[gpui::test]
fn picking_an_agent_switches_the_chat_and_keeps_the_picker_open(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("s o n");
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_agent("fake2", cx)));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake2"));
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(row(&chat, cx), agent("fake2"));
    assert_eq!(filter(&chat, cx), "");
    // The models on the right are the new agent's, which has not started yet.
    assert!(chat.read_with(cx, |c, _| c.models().is_none()));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.picker_models_note(cx)),
        Some("Models appear once the agent has started.")
    );
    // Once its session opens, the list replaces the message, on its current model.
    send(&chat, "echo there", cx);
    wait_idle(&chat, cx);
    assert_eq!(chat.read_with(cx, |c, cx| c.picker_models_note(cx)), None);
    assert_eq!(chat.read_with(cx, |c, _| c.picker_models().len()), 15);
    assert_eq!(chat.read_with(cx, |c, _| c.picker_row()), agent("fake2"));
    cx.simulate_keystrokes("right");
    assert_eq!(row(&chat, cx), model("default-recommended"));
    // Clicking the chat's own agent does nothing.
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_agent("fake2", cx)));
    cx.simulate_keystrokes("enter");
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake2"));
}

#[gpui::test]
fn a_running_reply_keeps_the_agent_but_takes_a_model(cx: &mut TestAppContext) {
    let f = fifteen();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    send(&chat, "slow please", cx);
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |c, _| c.is_running() && c.canceller.is_some())
    });
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_agent("fake2", cx)));
    cx.simulate_keystrokes("enter");
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake"));
    assert!(chat.read_with(cx, |c, _| c.picker_open()));

    // A model can be picked; a Models update from the running turn does not undo it.
    let before = chat.read_with(cx, |c, _| c.models().unwrap().clone());
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_model("opus-5-6", cx)));
    cx.simulate_keystrokes("enter");
    assert!(!chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(current_model(&chat, cx), "opus-5-6");
    chat.update(cx, |c, cx| {
        c.apply_event(
            margin_agent::SessionEvent::Models {
                models: Some(before.clone()),
            },
            cx,
        )
    });
    assert_eq!(current_model(&chat, cx), "opus-5-6");
    wait_idle(&chat, cx);
    // The actor applied it after the prompt ended, and says so.
    wait_for(cx, "the model to be applied", |cx| {
        chat.read_with(cx, |c, _| c.picked_model.is_none())
    });
    assert_eq!(current_model(&chat, cx), "opus-5-6");
}

#[gpui::test]
fn left_and_right_switch_lists_and_remember_the_model(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("down down");
    assert_eq!(row(&chat, cx), model("fable-5-2"));
    cx.simulate_keystrokes("left");
    assert_eq!(row(&chat, cx), agent("fake"));
    cx.simulate_keystrokes("right");
    assert_eq!(row(&chat, cx), model("fable-5-2"));
    // Nowhere further to go.
    cx.simulate_keystrokes("right");
    assert_eq!(row(&chat, cx), model("fable-5-2"));
}

#[gpui::test]
fn up_and_down_stay_in_a_list_and_the_last_row_leads_to_settings(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("up");
    assert_eq!(row(&chat, cx), model("default-recommended"));
    for _ in 0..14 {
        cx.simulate_keystrokes("down");
    }
    assert_eq!(row(&chat, cx), model("haiku-4-5"));
    cx.simulate_keystrokes("down");
    assert_eq!(row(&chat, cx), Some(PickerRow::Settings));
    cx.simulate_keystrokes("up");
    assert_eq!(row(&chat, cx), model("haiku-4-5"));

    // The same from the agent list: Up from settings goes back to that list's last row.
    cx.simulate_keystrokes("left");
    let last = cx
        .update(|_, cx| chat.read(cx).picker_agents(cx))
        .last()
        .map(|(id, _)| id.clone())
        .unwrap();
    for _ in 0..40 {
        if row(&chat, cx) == Some(PickerRow::Settings) {
            break;
        }
        cx.simulate_keystrokes("down");
    }
    assert_eq!(row(&chat, cx), Some(PickerRow::Settings));
    cx.simulate_keystrokes("up");
    assert_eq!(row(&chat, cx), agent(&last));
    assert_eq!(
        chat.read_with(cx, |c, _| c.picker.as_ref().map(|p| p.column)),
        Some(PickerColumn::Agents)
    );
}

#[gpui::test]
fn escape_clears_the_filter_then_closes(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.simulate_keystrokes("s o n");
    assert_eq!(filter(&chat, cx), "son");
    cx.simulate_keystrokes("escape");
    assert_eq!(filter(&chat, cx), "");
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(chat.read_with(cx, |c, _| c.picker_models().len()), 15);
    cx.simulate_keystrokes("escape");
    assert!(!chat.read_with(cx, |c, _| c.picker_open()));
}

#[gpui::test]
fn an_agent_without_a_model_choice_says_so(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS", "none")]);
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.picker_models_note(cx)),
        Some("Models appear once the agent has started.")
    );
    // Typing does nothing without a list.
    cx.simulate_keystrokes("a");
    assert_eq!(filter(&chat, cx), "");
    cx.update(|window, cx| chat.update(cx, |c, cx| c.close_picker(window, cx)));
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.picker_models_note(cx)),
        Some("This agent has no model choice.")
    );
    assert_eq!(row(&chat, cx), agent("fake"));
}

/// Key to frame in the picker's filter, on a 15 model agent. Run on a release build:
///   cargo test --release -p margin --lib picker_filter_key_to_frame -- --ignored --nocapture
#[gpui::test]
#[ignore]
fn picker_filter_key_to_frame(cx: &mut TestAppContext) {
    let f = fifteen();
    let (chat, mut cx) = open_picker(&f, cx);
    let cx = &mut cx;
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let script = "sonnet opus fable haiku ";
    let mut times = Vec::new();
    for ch in script.chars().cycle().take(400) {
        let key_at = std::time::Instant::now();
        // Esc now and then keeps the filter short, as a person's does.
        if times.len() % 8 == 7 {
            cx.simulate_keystrokes("escape");
        } else {
            cx.simulate_input(&ch.to_string());
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        times.push(key_at.elapsed().as_secs_f64() * 1000.);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| times[(((times.len() - 1) as f64) * q).round() as usize];
    eprintln!(
        "picker filter key to frame, ms: n {} p50 {:.2} p95 {:.2} max {:.2}",
        times.len(),
        at(0.5),
        at(0.95),
        times[times.len() - 1]
    );
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
    assert!(at(0.95) <= 25.0, "p95 {:.2} ms is over 25 ms", at(0.95));
}
