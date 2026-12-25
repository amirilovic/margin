//! Settings starts the default agent without a document, so its model dropdown fills before any
//! chat has run it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use gpui::{Entity, TestAppContext, VisualTestContext};
use margin_agent::agent_lists::AgentLists;

use super::{Fixture, NOTES, Timing, alive, chat, init, open_window, settings_dialog, wait_for};
use crate::agents::{AgentHub, StartState};
use crate::settings::Settings;
use crate::settings_view::{Section, SettingsDialog};
use crate::workspace::MarginWindow;

fn open_settings(
    f: &Fixture,
    cx: &mut TestAppContext,
) -> (
    Entity<MarginWindow>,
    Entity<SettingsDialog>,
    VisualTestContext,
) {
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    view.update_in(cx, |this, window, cx| {
        this.open_settings(Section::Chat, window, cx)
    });
    let dialog = settings_dialog(&view, cx).unwrap();
    (view, dialog, cx.clone())
}

fn note(dialog: &Entity<SettingsDialog>, cx: &mut VisualTestContext) -> Option<(String, bool)> {
    dialog.read_with(cx, |d, cx| d.models_note(cx))
}

fn saved_models(f: &Fixture, agent: &str) -> Vec<String> {
    let lists = AgentLists::load(&margin_agent::DataDir::new(&f.home));
    lists
        .models(agent)
        .flatten()
        .map(|m| m.options.iter().map(|o| o.id.clone()).collect())
        .unwrap_or_default()
}

fn state(agent: &str, cx: &mut VisualTestContext) -> Option<StartState> {
    cx.update(|_, cx| {
        AgentHub::global(cx)
            .unwrap()
            .settings_start_state(agent)
            .cloned()
    })
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn start_log() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("starts.log");
    let text = log.to_str().unwrap().to_string();
    (dir, text)
}

fn pids(log: &str) -> Vec<i32> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect()
}

fn pooled(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| {
        let hub = AgentHub::global(cx).unwrap();
        hub.runtime().block_on(hub.pool().pooled())
    })
}

/// The session files the fake agent saved: the folder each session ran in and its prompts.
fn fake_sessions(f: &Fixture) -> Vec<(PathBuf, usize)> {
    let state = f.dir.path().join("fake-state");
    names_in(&state)
        .into_iter()
        .map(|name| {
            let raw: serde_json::Value =
                serde_json::from_slice(&std::fs::read(state.join(name)).unwrap()).unwrap();
            let cwd = PathBuf::from(raw["cwd"].as_str().unwrap());
            let turns = raw["turns"].as_array().unwrap().len();
            (cwd, turns)
        })
        .collect()
}

#[gpui::test]
fn choosing_an_agent_loads_its_models_saves_them_and_leaves_no_chat(cx: &mut TestAppContext) {
    let f = Fixture::with_env(&[
        ("MARGIN_FAKE_AGENT_MODELS", "Alpha|Beta"),
        ("MARGIN_FAKE_AGENT_START_DELAY_MS", "600"),
    ]);
    let (view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    let before = (
        names_in(&f.home.join("chats")),
        names_in(&f.home.join("history")),
    );
    assert_eq!(note(&dialog, cx).unwrap().0, "Loading models\u{2026}");

    dialog.update(cx, |d, cx| d.set_default_agent("fake2", cx));
    assert_eq!(state("fake2", cx), Some(StartState::Loading));
    assert_eq!(note(&dialog, cx).unwrap().0, "Loading models\u{2026}");
    wait_for(cx, "the models", |cx| note(&dialog, cx).is_none());
    assert_eq!(state("fake2", cx), Some(StartState::Ready));

    // The dropdown's data is the agent's list, and the person can pick from it.
    let offered = cx.update(|_, cx| {
        AgentHub::global(cx)
            .unwrap()
            .models_for("fake2")
            .map(|m| m.options.iter().map(|o| o.id.clone()).collect::<Vec<_>>())
    });
    assert_eq!(offered, Some(vec!["alpha".to_string(), "beta".to_string()]));
    dialog.update(cx, |d, cx| d.set_default_model(Some("beta".into()), cx));
    let saved = Settings::load(&f.home);
    assert_eq!(saved.default_agent.as_deref(), Some("fake2"));
    assert_eq!(saved.default_model.as_deref(), Some("beta"));

    // The agent's models are saved to the lists file.
    wait_for(cx, "the lists file", |_| {
        saved_models(&f, "fake2") == ["alpha", "beta"]
    });

    // No chat record, history entry or prompt, and the folder is Margin's own.
    assert_eq!(
        (
            names_in(&f.home.join("chats")),
            names_in(&f.home.join("history"))
        ),
        before
    );
    let sessions = fake_sessions(&f);
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    let folder = std::fs::canonicalize(f.home.join("agent-start")).unwrap();
    assert_eq!(
        std::fs::canonicalize(&sessions[0].0).unwrap(),
        folder,
        "the session runs in the data folder's agent-start"
    );
    assert_eq!(sessions[0].1, 0, "no prompt was sent");

    // A chat of that agent opened afterwards lists the models at once.
    let next = f.file("next.md", "x\n");
    view.update_in(cx, |this, window, cx| this.open_path(&next, window, cx))
        .unwrap();
    let chat = chat(&view, cx);
    assert_eq!(
        chat.read_with(cx, |c, _| c.agent().map(str::to_string))
            .as_deref(),
        Some("fake2")
    );
    let ids: Vec<String> = chat.read_with(cx, |c, _| {
        c.picker_models().into_iter().map(|m| m.0).collect()
    });
    assert_eq!(ids, ["alpha", "beta"]);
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
    let (_view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    dialog.update(cx, |d, cx| d.start_default_agent(cx));
    assert_eq!(
        note(&dialog, cx),
        Some(("Loading models\u{2026}".into(), false))
    );
    wait_for(cx, "the reason", |cx| {
        matches!(state("fake", cx), Some(StartState::Failed(_)))
    });
    let (text, retry) = note(&dialog, cx).unwrap();
    assert_eq!(text, "Fake agent did not start.");
    assert!(retry);

    // Opening the list again does not start it again; "Try again" does.
    dialog.update(cx, |d, cx| d.start_default_agent(cx));
    assert!(matches!(state("fake", cx), Some(StartState::Failed(_))));
    dialog.update(cx, |d, cx| d.retry_default_agent(cx));
    assert_eq!(state("fake", cx), Some(StartState::Loading));
    assert_eq!(
        note(&dialog, cx),
        Some(("Loading models\u{2026}".into(), false))
    );
    wait_for(cx, "the second reason", |cx| {
        matches!(state("fake", cx), Some(StartState::Failed(_)))
    });
}

#[gpui::test]
fn choosing_agent_b_before_a_started_lets_a_finish_and_the_pool_drops_it_later(
    cx: &mut TestAppContext,
) {
    let _timing = Timing::set(30_000, 1500, 300);
    let (_log_dir, log) = start_log();
    // `fake` starts slowly, `fake2` at once.
    let f = Fixture::with_agent_env(
        &[("MARGIN_FAKE_AGENT_START_LOG", &log)],
        &[("MARGIN_FAKE_AGENT_START_DELAY_MS", "3000")],
        &[],
    );
    let (_view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    dialog.update(cx, |d, cx| d.set_default_agent("fake", cx));
    wait_for(cx, "the first process", |_| pids(&log).len() == 1);
    let first = pids(&log)[0];
    dialog.update(cx, |d, cx| d.set_default_agent("fake2", cx));
    wait_for(cx, "the second agent", |cx| {
        state("fake2", cx) == Some(StartState::Ready)
    });
    assert_eq!(state("fake", cx), None);
    // The first start is not interrupted, because a download may be half way. Nobody waits for
    // it, so the pool stops it once it has started and sat unused.
    assert!(alive(first));
    let second = pids(&log)[1];
    wait_for(cx, "both processes to be reaped", |cx| {
        pooled(cx) == 0 && !alive(first) && !alive(second)
    });
}

// The download of an agent goes on when Settings moves to another agent, and coming back joins
// it instead of starting a second one.
#[gpui::test]
fn switching_away_from_a_slow_start_and_back_ends_ready_with_one_process(cx: &mut TestAppContext) {
    let (_log_dir, log) = start_log();
    let f = Fixture::with_agent_env(
        &[],
        &[],
        &[
            ("MARGIN_FAKE_AGENT_START_DELAY_MS", "1500"),
            ("MARGIN_FAKE_AGENT_START_LOG", &log),
        ],
    );
    let (_view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    dialog.update(cx, |d, cx| d.set_default_agent("fake2", cx));
    wait_for(cx, "the slow process", |_| pids(&log).len() == 1);
    dialog.update(cx, |d, cx| d.set_default_agent("fake", cx));
    wait_for(cx, "the other agent", |cx| {
        state("fake", cx) == Some(StartState::Ready)
    });
    dialog.update(cx, |d, cx| d.set_default_agent("fake2", cx));
    assert_eq!(state("fake2", cx), Some(StartState::Loading));
    wait_for(cx, "the slow agent", |cx| {
        state("fake2", cx) == Some(StartState::Ready)
    });
    assert!(note(&dialog, cx).is_none());
    assert_eq!(pids(&log).len(), 1, "the start was not repeated");
    assert!(alive(pids(&log)[0]));
}

#[gpui::test]
fn an_idle_settings_start_is_dropped_and_its_process_exits(cx: &mut TestAppContext) {
    let _timing = Timing::set(30_000, 1200, 300);
    let (_log_dir, log) = start_log();
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_START_LOG", &log)]);
    let (_view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    dialog.update(cx, |d, cx| d.start_default_agent(cx));
    wait_for(cx, "the start", |cx| {
        state("fake", cx) == Some(StartState::Ready)
    });
    let pid = pids(&log)[0];
    assert!(alive(pid));
    wait_for(cx, "the session to be dropped", |cx| {
        state("fake", cx).is_none()
    });
    wait_for(cx, "the process to exit", |cx| {
        pooled(cx) == 0 && !alive(pid)
    });
    // The models stay saved, so the dropdown still has them.
    assert!(note(&dialog, cx).is_none());
    assert!(!saved_models(&f, "fake").is_empty());
}

#[gpui::test]
fn opening_the_dropdown_starts_the_default_agent_only_without_a_saved_list(
    cx: &mut TestAppContext,
) {
    let (_log_dir, log) = start_log();
    let f = Fixture::with_env(&[("MARGIN_FAKE_AGENT_START_LOG", &log)]);
    let (_view, dialog, mut cx) = open_settings(&f, cx);
    let cx = &mut cx;
    // What the dropdown's open handler calls.
    dialog.update(cx, |d, cx| d.start_default_agent(cx));
    assert_eq!(state("fake", cx), Some(StartState::Loading));
    wait_for(cx, "the models", |cx| note(&dialog, cx).is_none());
    assert_eq!(pids(&log).len(), 1);

    // With a saved list, choosing another agent starts nothing.
    let lists = saved_models(&f, "fake");
    assert!(!lists.is_empty());
    dialog.update(cx, |d, cx| d.set_default_agent("fake", cx));
    dialog.update(cx, |d, cx| d.start_default_agent(cx));
    cx.run_until_parked();
    assert_eq!(pids(&log).len(), 1);
}
