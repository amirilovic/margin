//! Saved model and command lists, and starting the agent in the background, against the fake
//! agent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use margin_agent::agent_lists::AgentLists;
use margin_agent::events::{AgentCommand, ModelOption, ModelSelector};
use margin_agent::mcp::ShimCommand;

use super::{
    Fixture, NOTES, Timing, agent_bins, agent_text, chat, focus_composer, init, open_window, send,
    switch_to, wait_for, wait_idle,
};
use crate::agents::AgentHub;
use crate::chat::{ChatItem, ChatPanel};

const COMMANDS: &str = r#"[
    {"name": "review", "description": "Review the text", "hint": "what to review"},
    {"name": "init", "description": "Set up the project"}
]"#;

fn selector(current: &str, ids: &[&str]) -> ModelSelector {
    ModelSelector {
        config_id: "model".into(),
        current: current.into(),
        options: ids
            .iter()
            .map(|id| ModelOption {
                id: (*id).into(),
                name: id[..1].to_uppercase() + &id[1..],
                description: None,
            })
            .collect(),
    }
}

fn command(name: &str) -> AgentCommand {
    AgentCommand {
        name: name.into(),
        description: format!("Run {name}"),
        hint: None,
    }
}

/// Saves lists for `fake` in the fixture's data folder, as an earlier run of Margin would.
fn save_lists(f: &Fixture, edit: impl FnOnce(&mut AgentLists)) {
    let data = margin_agent::DataDir::new(&f.home);
    let mut lists = AgentLists::load(&data);
    edit(&mut lists);
    lists.save(&data).unwrap();
}

fn saved(f: &Fixture) -> AgentLists {
    AgentLists::load(&margin_agent::DataDir::new(&f.home))
}

/// How many agent processes started, from the fake agent's start log.
fn starts(log: &Path) -> usize {
    std::fs::read_to_string(log).map_or(0, |text| text.lines().count())
}

fn start_log() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("starts.log");
    let text = log.to_str().unwrap().to_string();
    (dir, text)
}

fn open_chat(
    f: &Fixture,
    name: &str,
    cx: &mut TestAppContext,
    fresh_hub: bool,
) -> (Entity<ChatPanel>, VisualTestContext) {
    if fresh_hub {
        init(cx, &f.home);
    }
    let md = f.file(name, NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    focus_composer(&chat, cx);
    (chat, cx.clone())
}

fn model_ids(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |c, _| {
        c.picker_models().into_iter().map(|m| m.0).collect()
    })
}

fn current_model(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |c, _| c.models().map(|m| m.current.clone()))
}

fn open_picker(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
}

fn note(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |c, cx| c.picker_models_note(cx))
}

fn notices(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |c, _| {
        c.items()
            .iter()
            .filter_map(|i| match i {
                ChatItem::Notice { text } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn saved_models_show_at_once_after_a_restart_and_start_no_agent(cx: &mut TestAppContext) {
    let (_log_dir, log) = start_log();
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_START_LOG", &log)]);
    let log = Path::new(&log);
    let (first, mut cx1) = open_chat(&f, "one.md", cx, true);
    send(&first, "echo hi", &mut cx1);
    wait_idle(&first, &mut cx1);
    let offered = model_ids(&first, &mut cx1);
    assert!(!offered.is_empty());
    assert_eq!(starts(log), 1);
    assert_eq!(
        saved(&f).models("fake").unwrap().unwrap().options.len(),
        offered.len()
    );

    // Margin restarts: a new hub on the same data folder.
    let (_, cli) = agent_bins();
    let shim = ShimCommand::new(cli.clone(), vec!["mcp-shim".into()]);
    cx.update(|cx| AgentHub::new(&f.home, shim).unwrap().install(cx));
    cx.update(|cx| {
        let hub = AgentHub::global(cx).unwrap();
        assert!(
            hub.models_for("fake").is_some(),
            "the hub read the saved list"
        );
    });
    let (second, mut cx2) = open_chat(&f, "two.md", cx, false);
    open_picker(&second, &mut cx2);
    assert_eq!(model_ids(&second, &mut cx2), offered);
    assert_eq!(note(&second, &mut cx2), None);
    std::thread::sleep(Duration::from_millis(500));
    cx2.run_until_parked();
    assert_eq!(starts(log), 1, "no agent started for the menu");
}

#[gpui::test]
fn choosing_an_agent_without_a_saved_list_shows_loading_and_then_the_models(
    cx: &mut TestAppContext,
) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_MODELS", "Alpha|Beta"),
        ("MARGIN_FAKE_AGENT_START_DELAY_MS", "700"),
    ]);
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    open_picker(&chat, cx);
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_agent("fake2", cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.apply_picker(window, cx)));
    assert_eq!(note(&chat, cx).as_deref(), Some("Loading models\u{2026}"));
    wait_for(cx, "the models", |cx| note(&chat, cx).is_none());
    assert_eq!(model_ids(&chat, cx), ["alpha", "beta"]);
}

#[gpui::test]
fn a_new_list_from_the_agent_replaces_the_saved_one_and_keeps_the_picked_model(
    cx: &mut TestAppContext,
) {
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS", "Alpha|Beta|Gamma")]);
    save_lists(&f, |l| {
        l.set_models(
            "fake",
            Some(selector("alpha", &["alpha", "beta", "legacy"])),
        );
    });
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    assert_eq!(model_ids(&chat, cx), ["alpha", "beta", "legacy"]);
    open_picker(&chat, cx);
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_model("beta", cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.apply_picker(window, cx)));
    // A click in the composer starts the agent, which reports another list.
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    cx.update(|_, cx| chat.update(cx, |c, cx| c.start_in_background(cx)));
    wait_for(cx, "the new list", |cx| {
        model_ids(&chat, cx) == ["alpha", "beta", "gamma"]
    });
    assert_eq!(current_model(&chat, cx).as_deref(), Some("beta"));
    wait_for(cx, "the saved file", |_| {
        saved(&f).models("fake").unwrap().unwrap().options.len() == 3
            && saved(&f)
                .models("fake")
                .unwrap()
                .unwrap()
                .options
                .iter()
                .any(|o| o.id == "gamma")
    });
}

#[gpui::test]
fn a_model_picked_before_the_first_message_answers_it(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS", "Alpha|Beta")]);
    save_lists(&f, |l| {
        l.set_models("fake", Some(selector("alpha", &["alpha", "beta"])));
    });
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    open_picker(&chat, cx);
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_model("beta", cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.apply_picker(window, cx)));
    send(&chat, "which model are you", cx);
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("I am running as beta"));
}

#[gpui::test]
fn a_model_the_agent_no_longer_offers_gets_a_notice_and_is_not_sent(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS", "Alpha|Beta")]);
    save_lists(&f, |l| {
        l.set_models("fake", Some(selector("alpha", &["alpha", "legacy"])));
    });
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    open_picker(&chat, cx);
    cx.update(|_, cx| chat.update(cx, |c, cx| c.pick_model("legacy", cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.apply_picker(window, cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.close_picker(window, cx)));
    send(&chat, "which model are you", cx);
    wait_idle(&chat, cx);
    let notices = notices(&chat, cx);
    assert!(
        notices
            .iter()
            .any(|n| n.contains("Legacy") && n.contains("Alpha")),
        "{notices:?}"
    );
    // The fake agent refuses an unknown model: nothing was sent, so the turn has no error.
    assert!(agent_text(&chat, cx).contains("I am running as alpha"));
    assert!(!chat.read_with(cx, |c, _| {
        c.items()
            .iter()
            .any(|i| matches!(i, ChatItem::Error { .. }))
    }));
}

fn slash_names(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |c, _| c.slash_names())
}

#[gpui::test]
fn saved_commands_open_at_once_and_a_command_sent_first_runs_as_one(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", COMMANDS),
        // The session reports its list long after the message is sent.
        ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "4000"),
    ]);
    save_lists(&f, |l| {
        l.set_commands("fake", "/x", vec![command("review"), command("init")]);
    });
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(chat.read_with(cx, |c, _| c.slash_open()));
    assert!(!chat.read_with(cx, |c, _| c.slash_loading()));
    assert_eq!(slash_names(&chat, cx), ["review", "init"]);
    cx.simulate_keystrokes("enter");
    cx.simulate_keystrokes("x");
    cx.simulate_keystrokes("enter");
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(reply.contains("Ran /review"), "{reply}");
}

#[gpui::test]
fn commands_that_come_after_the_old_wait_still_fill_the_loading_row(cx: &mut TestAppContext) {
    let _timing = Timing::set(30_000, 5 * 60 * 1000, 60_000);
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_COMMANDS", COMMANDS),
        ("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS", "6000"),
    ]);
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    cx.simulate_keystrokes("/");
    assert!(chat.read_with(cx, |c, _| c.slash_loading()));
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |c, _| c.canceller.is_some())
    });
    // More than the old 5 s wait has passed since the session opened.
    cx.executor().advance_clock(Duration::from_secs(6));
    cx.run_until_parked();
    assert!(chat.read_with(cx, |c, _| c.slash_loading()));
    wait_for(cx, "the commands", |cx| !slash_names(&chat, cx).is_empty());
    assert_eq!(slash_names(&chat, cx), ["review", "init"]);
}

#[gpui::test]
fn switching_tabs_starts_no_agent(cx: &mut TestAppContext) {
    let (_log_dir, log) = start_log();
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_START_LOG", &log)]);
    init(cx, &f.home);
    let paths: Vec<_> = (0..10)
        .map(|n| f.file(&format!("tab{n}.md"), NOTES))
        .collect();
    let (view, cx) = open_window(cx, &f.home, paths);
    for round in 0..2 {
        for ix in 0..10 {
            cx.update(|window, cx| view.update(cx, |v, cx| v.activate(ix, window, cx)));
            cx.run_until_parked();
        }
        let _ = round;
    }
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(starts(Path::new(&log)), 0);
}

#[gpui::test]
fn an_idle_background_start_is_dropped_and_the_next_message_starts_it_again(
    cx: &mut TestAppContext,
) {
    let _timing = Timing::set(30_000, 1200, 300);
    let (_log_dir, log) = start_log();
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_START_LOG", &log)]);
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    cx.update(|_, cx| chat.update(cx, |c, cx| c.start_in_background(cx)));
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |c, _| c.canceller.is_some())
    });
    assert_eq!(starts(Path::new(&log)), 1);
    wait_for(cx, "the session to be dropped", |cx| {
        chat.read_with(cx, |c, _| c.canceller.is_none())
    });
    // The lists stay, and the pool lets the unused process go.
    assert!(!model_ids(&chat, cx).is_empty());
    wait_for(cx, "the process to leave the pool", |cx| {
        let pooled = cx.update(|_, cx| {
            let hub = AgentHub::global(cx).unwrap();
            hub.runtime().block_on(hub.pool().pooled())
        });
        pooled == 0
    });
    assert!(chat.read_with(cx, |c, _| c.items().is_empty()));
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("hi"));
    assert_eq!(starts(Path::new(&log)), 2);
    assert!(!chat.read_with(cx, |c, _| {
        c.items()
            .iter()
            .any(|i| matches!(i, ChatItem::Error { .. } | ChatItem::Notice { .. }))
    }));
}

// The failing agent is a shell command, which Windows does not have.
#[cfg(unix)]
#[gpui::test]
fn a_start_that_fails_says_why_and_try_again_starts_it_again(cx: &mut TestAppContext) {
    let f = Fixture::new();
    let agents = serde_json::json!([{"id": "fake", "name": "Fake agent", "command": "/bin/sh", "args": ["-c", "sleep 1; exit 1"]}]);
    std::fs::write(
        f.home.join("agents.json"),
        serde_json::to_vec_pretty(&agents).unwrap(),
    )
    .unwrap();
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    open_picker(&chat, cx);
    assert_eq!(note(&chat, cx).as_deref(), Some("Loading models\u{2026}"));
    wait_for(cx, "the reason", |cx| {
        chat.read_with(cx, |c, _| c.start_error().is_some())
    });
    assert!(
        note(&chat, cx)
            .unwrap()
            .starts_with("Fake agent did not start")
    );
    assert!(chat.read_with(cx, |c, _| c.picker_can_retry()));
    assert!(chat.read_with(cx, |c, _| c.items().is_empty()));
    cx.update(|_, cx| chat.update(cx, |c, cx| c.picker_retry(cx)));
    assert_eq!(note(&chat, cx).as_deref(), Some("Loading models\u{2026}"));
    wait_for(cx, "the second reason", |cx| {
        chat.read_with(cx, |c, _| c.start_error().is_some())
    });
}

#[gpui::test]
fn choosing_another_agent_aborts_the_start_of_the_first(cx: &mut TestAppContext) {
    let (_log_dir, log) = start_log();
    // `fake` starts slowly, `fake2` at once.
    let f = Fixture::with_agent_env(
        &[("MARGIN_FAKE_AGENT_START_LOG", &log)],
        &[("MARGIN_FAKE_AGENT_START_DELAY_MS", "5000")],
        &[],
    );
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    // `fake` is the chat's agent: a click in the composer starts it.
    cx.update(|_, cx| chat.update(cx, |c, cx| c.start_in_background(cx)));
    wait_for(cx, "the first process", |_| starts(Path::new(&log)) == 1);
    let first_pid: i32 = std::fs::read_to_string(&log)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    switch_to(&chat, "fake2", cx);
    wait_for(cx, "the second agent's session", |cx| {
        chat.read_with(cx, |c, _| c.canceller.is_some())
    });
    assert_eq!(current_agent_of(&chat, cx).as_deref(), Some("fake2"));
    // The first process is gone.
    wait_for(cx, "the first process to exit", |_| !alive(first_pid));
}

fn current_agent_of(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |c, _| c.agent().map(str::to_string))
}

#[cfg(unix)]
fn alive(pid: i32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(unix))]
fn alive(_pid: i32) -> bool {
    false
}

#[gpui::test]
fn a_models_update_after_the_session_opened_is_not_a_turn_of_the_agent(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_MODELS_UPDATE_DELAY_MS", "300")]);
    let (chat, mut cx) = open_chat(&f, "notes.md", cx, true);
    let cx = &mut cx;
    cx.update(|_, cx| chat.update(cx, |c, cx| c.start_in_background(cx)));
    wait_for(cx, "the session", |cx| {
        chat.read_with(cx, |c, _| c.canceller.is_some())
    });
    // The agent sends its models again 300 ms later. That must not show as a turn: no Stop
    // button, and the agent menu can still switch agent.
    let until = std::time::Instant::now() + Duration::from_millis(1200);
    while std::time::Instant::now() < until {
        cx.run_until_parked();
        assert!(!chat.read_with(cx, |c, _| c.is_running()));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!model_ids(&chat, cx).is_empty());
    assert!(chat.read_with(cx, |c, _| c.items().is_empty()));
}
