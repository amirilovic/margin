//! The chat end to end against T3a's fake agent: real tokio threads, real
//! agent processes, the real MCP shim, in a gpui test window.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use futures::channel::mpsc::unbounded;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};
use margin_agent::chat_store::ChatStore;
use margin_agent::history::History;
use margin_agent::mcp::ShimCommand;
use margin_agent::policy::canonical;

use super::{ChatItem, ChatPanel, PermissionState};
use crate::agents::{AgentHub, Settings};
use crate::editors::TextDocument;
use crate::theme;
use crate::workspace::{self, MarginWindow, Save};

/// A program that starts, answers no ACP and exits.
#[cfg(not(windows))]
const NOT_AN_AGENT: &str = "/usr/bin/true";
#[cfg(windows)]
const NOT_AN_AGENT: &str = r"C:\Windows\System32\hostname.exe";

/// The workspace's `target/debug/<name>`, where cargo puts workspace binaries, or else the
/// folder of the test binary's ancestors that holds `name`. The test binary may live in a build
/// directory shared with other checkouts, whose binaries are not this checkout's.
fn find_bin(name: &str) -> Option<PathBuf> {
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
    let exe = std::env::current_exe().ok()?;
    std::iter::once(own.as_path())
        .chain(exe.ancestors())
        .map(|dir| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX)))
        .find(|candidate| candidate.is_file())
}

/// The fake agent and `margin-agent-cli`, built once if this test run did
/// not build them already (`cargo test --workspace` does).
fn agent_bins() -> &'static (PathBuf, PathBuf) {
    static BINS: OnceLock<(PathBuf, PathBuf)> = OnceLock::new();
    BINS.get_or_init(|| {
        if find_bin("margin-fake-agent").is_none() || find_bin("margin-agent-cli").is_none() {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let status = std::process::Command::new(cargo)
                .args(["build", "-p", "margin-agent-cli"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(status.success(), "building the fake agent failed");
        }
        let fake = find_bin("margin-fake-agent").expect("margin-fake-agent was built");
        let cli = find_bin("margin-agent-cli").expect("margin-agent-cli was built");
        (fake, cli)
    })
}

struct Fixture {
    dir: tempfile::TempDir,
    home: PathBuf,
}

/// The file whose existence releases the fake agents' `later` work.
const LATER_GATE_FILE: &str = "later-go";

impl Fixture {
    /// A support folder with two fake agents, `fake` (the default) and
    /// `fake2`.
    fn new() -> Self {
        Self::with_env(&[])
    }

    /// [`Fixture::new`] with the fake agents' `MARGIN_FAKE_AGENT_STEERING` set to `mode`.
    fn with_steering(mode: &str) -> Self {
        Self::with_env(&[("MARGIN_FAKE_AGENT_STEERING", mode)])
    }

    /// [`Fixture::new`] with the fake agents' `later` work held until [`Fixture::release_later`].
    fn with_later_gate() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let gate = dir.path().join(LATER_GATE_FILE);
        let gate = gate.to_str().unwrap().to_string();
        Self::in_dir(dir, &[("MARGIN_FAKE_AGENT_LATER_GATE", &gate)], &[], &[])
    }

    /// Lets the held `later` work of the fake agents start.
    fn release_later(&self) {
        std::fs::write(self.dir.path().join(LATER_GATE_FILE), "").unwrap();
    }

    fn with_env(extra: &[(&str, &str)]) -> Self {
        Self::with_agent_env(extra, &[], &[])
    }

    /// [`Fixture::with_env`], plus variables only `fake` gets and variables only `fake2` gets.
    fn with_agent_env(
        extra: &[(&str, &str)],
        only_fake: &[(&str, &str)],
        only_fake2: &[(&str, &str)],
    ) -> Self {
        Self::in_dir(tempfile::tempdir().unwrap(), extra, only_fake, only_fake2)
    }

    fn in_dir(
        dir: tempfile::TempDir,
        extra: &[(&str, &str)],
        only_fake: &[(&str, &str)],
        only_fake2: &[(&str, &str)],
    ) -> Self {
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let (fake, _) = agent_bins();
        let state = dir.path().join("fake-state");
        let mut env = serde_json::json!({ "MARGIN_FAKE_AGENT_STATE": state });
        for (key, value) in extra {
            env[*key] = (*value).into();
        }
        let mut env2 = env.clone();
        for (key, value) in only_fake {
            env[*key] = (*value).into();
        }
        for (key, value) in only_fake2 {
            env2[*key] = (*value).into();
        }
        let agents = serde_json::json!([
            {
                "id": "fake",
                "name": "Fake agent",
                "command": fake,
                "env": env,
            },
            {
                "id": "fake2",
                "name": "Second fake",
                "command": fake,
                "env": env2,
            },
        ]);
        std::fs::write(
            home.join("agents.json"),
            serde_json::to_vec_pretty(&agents).unwrap(),
        )
        .unwrap();
        Settings {
            default_agent: Some("fake".into()),
            ..Settings::default()
        }
        .save(&home)
        .unwrap();
        Self { dir, home }
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }
}

fn init(cx: &mut TestAppContext, home: &Path) {
    let (_, cli) = agent_bins();
    let shim = ShimCommand::new(cli.clone(), vec!["mcp-shim".into()]);
    let home = home.to_path_buf();
    // The agent core wakes GPUI tasks from tokio threads and agent
    // processes, which the test scheduler would otherwise flag.
    cx.executor().allow_parking();
    // The agent's own turns end after a second of quiet instead of five.
    super::actor::UNPROMPTED_QUIET_MS.store(1000, std::sync::atomic::Ordering::SeqCst);
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::settings::init(&home, cx);
        theme::apply(theme::Appearance::Light, cx);
        workspace::bind_keys(cx);
        // The "+" menu lists the types its extensions create, so Markdown needs its fixture.
        crate::extensions::init_fixtures(&["markdown"], cx);
        let hub = AgentHub::new(&home, shim).unwrap();
        // Never fall back to a real agent installed on this Mac.
        assert_eq!(
            hub.default_agent(&crate::settings::get(cx)).as_deref(),
            Some("fake")
        );
        hub.install(cx);
    });
}

fn open_window<'a>(
    cx: &'a mut TestAppContext,
    home: &Path,
    paths: Vec<PathBuf>,
) -> (Entity<MarginWindow>, &'a mut VisualTestContext) {
    let (tx, rx) = unbounded();
    std::mem::forget(tx);
    let home = home.to_path_buf();
    let (view, cx) =
        cx.add_window_view(move |window, cx| MarginWindow::new(home, paths, rx, window, cx));
    cx.run_until_parked();
    (view, cx)
}

/// Runs the GPUI side until `done` holds. The agent runs on tokio threads
/// and in its own process, so this waits in real time.
fn wait_for(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn chat(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Entity<ChatPanel> {
    view.read_with(cx, |this, _| this.active_chat()).unwrap()
}

/// Picks `agent` in the composer's menu.
fn switch_to(chat: &Entity<ChatPanel>, agent: &str, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.toggle_picker(window, cx);
            chat.pick_agent(agent, cx);
            chat.apply_picker(window, cx);
            chat.close_picker(window, cx);
        })
    });
    cx.run_until_parked();
}

/// The person's and the agent's rows, as `user: text` and `agent: text`.
fn rows(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<String> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|i| match i {
                ChatItem::User { text, .. } => Some(format!("user: {text}")),
                ChatItem::Agent { text } => Some(format!("agent: {text}")),
                _ => None,
            })
            .collect()
    })
}

fn saved_record(f: &Fixture, path: &Path) -> margin_agent::chat_store::ChatRecord {
    ChatStore::new(&margin_agent::DataDir::new(&f.home))
        .load(&canonical(path))
        .unwrap()
        .unwrap()
}

fn current_agent(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |chat, _| chat.agent().map(str::to_string))
}

fn send(chat: &Entity<ChatPanel>, text: &str, cx: &mut VisualTestContext) {
    let text = text.to_string();
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.set_draft(&text, window, cx);
            chat.send(window, cx);
        })
    });
}

fn stop(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.stop(window, cx)));
}

fn wait_idle(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    wait_for(cx, "the turn to end", |cx| {
        chat.read_with(cx, |chat, _| !chat.is_running())
    });
}

fn agent_text(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> String {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|i| match i {
                ChatItem::Agent { text } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn editor_text(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> String {
    view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).text(cx)
    })
}

fn edited_entry(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Option<String> {
    chat.read_with(cx, |chat, _| {
        chat.items().iter().rev().find_map(|i| match i {
            ChatItem::Edited { entry_id, .. } => Some(entry_id.clone()),
            _ => None,
        })
    })
}

/// Tests that change a timing static hold this, so two of them never overlap.
static TIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Sets the timing statics for one test and puts the defaults back when it ends. The guard also
/// keeps other such tests out until then.
struct Timing {
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl Timing {
    /// `slash_wait` is the `/` menu's wait after the session opened, `idle` the idle time of a
    /// background start and `reap` the pool's check interval, in milliseconds.
    fn set(slash_wait: u64, idle: u64, reap: u64) -> Self {
        use std::sync::atomic::Ordering::SeqCst;
        let guard = TIMING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        super::SLASH_WAIT_MS.store(slash_wait, SeqCst);
        crate::agents::BACKGROUND_IDLE_MS.store(idle, SeqCst);
        crate::agents::REAP_EVERY_MS.store(reap, SeqCst);
        Self { _guard: guard }
    }
}

impl Drop for Timing {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        super::SLASH_WAIT_MS.store(30_000, SeqCst);
        crate::agents::BACKGROUND_IDLE_MS.store(5 * 60 * 1000, SeqCst);
        crate::agents::REAP_EVERY_MS.store(60_000, SeqCst);
    }
}

/// Whether the process `pid` is still running. The background-start tests use it to check that
/// a dropped start ends its agent process and a kept one does not.
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether the process `pid` is still running: its handle is not yet signalled. A process that
/// exited but whose handle is still open elsewhere counts as ended.
#[cfg(windows)]
fn alive(pid: i32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let Ok(pid) = u32::try_from(pid) else {
        return false;
    };
    // SAFETY: OpenProcess with the least access a wait needs; the handle is closed before return.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
            return false;
        };
        let running = WaitForSingleObject(handle, 0) == WAIT_TIMEOUT;
        let _ = CloseHandle(handle);
        running
    }
}

mod ask;
mod call_tools;
mod commands;
mod control;
mod diagram_selection;
mod document;
#[cfg(target_os = "macos")]
mod edit_filmcraft;
mod edit_photocraft;
#[cfg(target_os = "macos")]
mod edit_vectorcraft;
#[cfg(target_os = "macos")]
mod export;
#[cfg(target_os = "macos")]
mod export_filmcraft;
#[cfg(target_os = "macos")]
mod export_pdfcraft;
#[cfg(target_os = "macos")]
mod export_photocraft;
mod export_text;
#[cfg(target_os = "macos")]
mod export_wordcraft;
mod figure;
mod import;
mod import_filmcraft;
mod paste;
// Pi setup is Unix only: its tests use shell-script stand-ins for Pi.
#[cfg(unix)]
mod pi_setup;
mod picker;
mod preview;
mod saved_lists;
mod scroll;
mod settings_models;
mod slash_menu;
mod steering;
mod unprompted;

const NOTES: &str = "# Notes\n\nBody text here.\n";

#[gpui::test]
fn agent_edit_lands_in_the_editor_is_saved_and_undone(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    // The person's caret sits after "Body".
    let caret = NOTES.find("Body").unwrap() + 4;
    cx.update(|_, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.set_selected_range(caret..caret, cx));
    });

    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    assert!(chat.read_with(cx, |chat, _| chat.is_running()));
    wait_idle(&chat, cx);

    assert_eq!(agent_text(&chat, cx), "Added a summary heading.");
    let text = editor_text(&view, cx);
    assert!(text.contains("## Summary"), "{text}");
    // The caret stayed after "Body", shifted by the inserted lines.
    let selection = cx.update(|_, cx| editor.selection(cx));
    assert_eq!(selection.start, selection.end);
    assert!(
        text[..selection.start].ends_with("Body"),
        "caret moved: {selection:?}"
    );
    // Saved after the turn, and the editor is clean.
    assert_eq!(std::fs::read_to_string(&md).unwrap(), text);
    assert!(!view.read_with(cx, |this, cx| {
        this.active_text_editor().unwrap().read(cx).is_dirty()
    }));
    // The Edited card names what changed.
    let card = chat.read_with(cx, |chat, _| {
        chat.items().iter().find_map(|i| match i {
            ChatItem::Edited { change, .. } => change.clone(),
            _ => None,
        })
    });
    assert_eq!(card, Some(("Lines 3\u{2013}7".into(), "+5 lines".into())));

    // Undo from the card.
    let entry = edited_entry(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.undo(Some(entry), cx));
    // The actor sets the editor text before it records the history entry, so wait for both.
    wait_for(cx, "the undo and its history entry", |cx| {
        editor_text(&view, cx) == NOTES
            && chat
                .read_with(cx, |chat, cx| chat.history_entries(cx))
                .len()
                == 2
    });
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(entries[0].summary.starts_with("Undid"));

    // ⌘Y opens the history popover for the active tab.
    cx.simulate_keystrokes("secondary-y");
    assert!(chat.read_with(cx, |chat, _| chat.history_open()));
    cx.simulate_keystrokes("secondary-y");
    assert!(!chat.read_with(cx, |chat, _| chat.history_open()));
}

#[gpui::test]
fn two_tabs_keep_their_own_chats_and_a_turn_runs_across_tab_switches(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let a = f.file("a.md", "# A\n\nAlpha.\n");
    let b = f.file("b.md", "# B\n\nBeta.\n");
    let (view, cx) = open_window(cx, &f.home, vec![a.clone(), b.clone()]);
    let chat_a = view.read_with(cx, |this, _| this.chat_at(0)).unwrap();
    let chat_b = view.read_with(cx, |this, _| this.chat_at(1)).unwrap();

    // A slow turn in a.md, then switch to b.md while it runs.
    cx.simulate_keystrokes("secondary-1");
    send(&chat_a, "slow please", cx);
    wait_for(cx, "the session to open", |cx| {
        chat_a.read_with(cx, |chat, _| chat.canceller.is_some())
    });
    cx.simulate_keystrokes("secondary-2");
    cx.run_until_parked();
    assert!(chat_a.read_with(cx, |chat, _| chat.is_running()));
    assert!(chat_b.read_with(cx, |chat, _| chat.items().is_empty() && !chat.is_running()));

    // Back on a.md, the turn is still running and its rows are there.
    cx.simulate_keystrokes("secondary-1");
    assert!(chat_a.read_with(cx, |chat, _| chat.is_running()));
    stop(&chat_a, cx);
    wait_idle(&chat_a, cx);
    assert_eq!(agent_text(&chat_a, cx), "Stopped.");

    // A turn that edits a.md leaves b.md and its chat alone.
    send(&chat_a, "add a summary heading", cx);
    wait_idle(&chat_a, cx);
    assert!(std::fs::read_to_string(&a).unwrap().contains("## Summary"));
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "# B\n\nBeta.\n");
    assert!(chat_b.read_with(cx, |chat, _| chat.items().is_empty()));
}

#[gpui::test]
fn selection_becomes_a_chip_and_goes_with_the_prompt(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", "one\ntwo\nthree\nfour\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|_, cx| {
        let state = editor.read(cx).state().clone();
        // "two\nthree\n": lines 2 and 3.
        state.update(cx, |state, cx| state.set_selected_range(4..14, cx));
    });
    cx.run_until_parked();
    let chat = chat(&view, cx);
    let chip = chat.read_with(cx, |chat, _| chat.selection_chip().cloned());
    assert_eq!(chip.map(|c| c.label), Some("Lines 2\u{2013}3".to_string()));

    send(&chat, "echo what you got", cx);
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(reply.contains("selected lines 2-3 of notes.md"), "{reply}");
    assert!(reply.contains("two\nthree\n"), "{reply}");
    // The person's row keeps the chip. Margin draws nothing over the editor.
    let context = chat.read_with(cx, |chat, _| match &chat.items()[0] {
        ChatItem::User { context, .. } => context.clone(),
        _ => None,
    });
    assert_eq!(context.as_deref(), Some("Lines 2\u{2013}3"));

    // Removing the chip sends the next prompt without it.
    chat.update(cx, |chat, cx| chat.dismiss_selection(cx));
    assert!(chat.read_with(cx, |chat, _| chat.selection_chip().is_none()));
}

#[gpui::test]
fn switching_before_the_first_message_adds_no_line(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.toggle_picker(window, cx);
            chat.pick_agent("fake2", cx);
            chat.apply_picker(window, cx);
            chat.close_picker(window, cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.agent().map(str::to_string))
            .as_deref(),
        Some("fake2")
    );
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));
}

#[gpui::test]
fn the_agent_menu_switches_the_agent(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    // The fake agent reported its two models.
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.models().map(|m| m.options.len())),
        Some(2)
    );

    // The first time the other agent is picked, its chat is empty: no rows, no line.
    switch_to(&chat, "fake2", cx);
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake2"));
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));
    // The menu changes this file's chat only; the default stays in Settings.
    assert_eq!(
        Settings::load(&f.home).default_agent.as_deref(),
        Some("fake")
    );

    // The next turn runs on the new agent, in its own session.
    send(&chat, "echo again", cx);
    wait_idle(&chat, cx);
    let record = saved_record(&f, &md);
    assert_eq!(record.agent.as_deref(), Some("fake2"));
    let users = |agent: &str| {
        record
            .chat(agent)
            .unwrap()
            .items
            .iter()
            .filter(|i| matches!(i, margin_agent::chat_store::TranscriptItem::User { .. }))
            .count()
    };
    assert_eq!((users("fake"), users("fake2")), (1, 1));
    assert_ne!(
        record.chat("fake").unwrap().session_id,
        record.chat("fake2").unwrap().session_id
    );
    let saved = format!("{:?}", record.chats);
    assert!(!saved.contains("Switched to"), "{saved}");
    assert_eq!(
        rows(&chat, cx)
            .iter()
            .map(|r| r.split(':').next().unwrap().to_string())
            .collect::<Vec<_>>(),
        ["user", "agent"]
    );

    // A file opened next starts with the default from Settings, not the menu's choice.
    let other = f.file("other.md", "x\n");
    view.update_in(cx, |this, window, cx| this.open_path(&other, window, cx))
        .unwrap();
    let chat = view.read_with(cx, |this, _| this.active_chat()).unwrap();
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake"));
}

#[gpui::test]
fn switching_back_and_forth_shows_each_agents_own_messages(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo one", cx);
    wait_idle(&chat, cx);
    let first = rows(&chat, cx);
    assert_eq!(first.len(), 2);
    switch_to(&chat, "fake2", cx);
    send(&chat, "echo two", cx);
    wait_idle(&chat, cx);
    let second = rows(&chat, cx);
    assert_eq!(second.len(), 2);
    assert_ne!(first, second);
    for _ in 0..2 {
        switch_to(&chat, "fake", cx);
        assert_eq!(rows(&chat, cx), first);
        switch_to(&chat, "fake2", cx);
        assert_eq!(rows(&chat, cx), second);
    }
}

#[gpui::test]
fn a_session_resumes_after_the_other_agent_took_a_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo first prompt", cx);
    wait_idle(&chat, cx);
    let before = saved_record(&f, &md)
        .chat("fake")
        .unwrap()
        .session_id
        .clone();
    assert!(before.is_some());
    switch_to(&chat, "fake2", cx);
    send(&chat, "echo other", cx);
    wait_idle(&chat, cx);
    switch_to(&chat, "fake", cx);
    send(&chat, "recall", cx);
    wait_idle(&chat, cx);
    let record = saved_record(&f, &md);
    assert_eq!(record.chat("fake").unwrap().session_id, before);
    assert!(
        agent_text(&chat, cx).contains("you said: echo first prompt"),
        "{}",
        agent_text(&chat, cx)
    );
}

#[gpui::test]
fn the_last_agent_and_every_chat_come_back_after_a_restart(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (fake_rows, fake2_rows) = {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "echo one", cx);
        wait_idle(&chat, cx);
        let fake_rows = rows(&chat, cx);
        switch_to(&chat, "fake2", cx);
        send(&chat, "echo two", cx);
        wait_idle(&chat, cx);
        let fake2_rows = rows(&chat, cx);
        cx.update(|window, _| window.remove_window());
        (fake_rows, fake2_rows)
    };
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake2"));
    assert_eq!(rows(&chat, cx), fake2_rows);
    switch_to(&chat, "fake", cx);
    assert_eq!(rows(&chat, cx), fake_rows);
}

/// A long saved chat for each of `fake` and `fake2`, written before the window opens.
fn save_long_chats(f: &Fixture, md: &Path, current: &str) {
    use margin_agent::chat_store::{ChatRecord, TranscriptItem};
    let mut record = ChatRecord::new(&canonical(md));
    record.agent = Some(current.into());
    for agent in ["fake", "fake2"] {
        let chat = record.chat_mut(agent);
        for n in 0..60 {
            chat.items.push(TranscriptItem::User {
                quote: None,
                text: format!("{agent} question {n}"),
                context: None,
                attachments: Vec::new(),
                sender: None,
            });
            chat.items.push(TranscriptItem::Agent {
                text: format!("{agent} answer {n}\n\nwith a second paragraph"),
            });
        }
    }
    ChatStore::new(&margin_agent::DataDir::new(&f.home))
        .save(&record)
        .unwrap();
}

#[gpui::test]
fn a_switch_scrolls_the_new_chat_to_the_bottom(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    save_long_chats(&f, &md, "fake");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let at_bottom = |chat: &Entity<ChatPanel>, cx: &mut VisualTestContext| {
        cx.run_until_parked();
        chat.read_with(cx, |chat, _| {
            let max = chat.scroll.max_offset().y;
            (max, chat.scroll.offset().y)
        })
    };
    for agent in ["fake2", "fake", "fake2"] {
        // Away from the bottom first, so the switch has to bring it back.
        chat.read_with(cx, |chat, _| {
            chat.scroll
                .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)))
        });
        switch_to(&chat, agent, cx);
        let (max, offset) = at_bottom(&chat, cx);
        assert!(max > gpui::px(0.), "the chat is long enough to scroll");
        assert_eq!(offset, -max, "{agent} shows at the bottom");
        assert!(
            rows(&chat, cx)
                .last()
                .unwrap()
                .starts_with(&format!("agent: {agent} answer 59"))
        );
    }
}

#[gpui::test]
fn a_file_saved_under_another_name_takes_every_agents_chat_along(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    save_long_chats(&f, &md, "fake2");
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let target = f.dir.path().join("renamed.md");
    std::fs::write(&target, NOTES).unwrap();
    view.update_in(cx, |this, window, cx| {
        this.move_tab_file_at(0, target.clone(), window, cx)
    });
    cx.run_until_parked();
    let moved = saved_record(&f, &target);
    assert_eq!(moved.agent.as_deref(), Some("fake2"));
    assert_eq!(moved.chat("fake").unwrap().items.len(), 120);
    assert_eq!(moved.chat("fake2").unwrap().items.len(), 120);
    // The panel follows: the current agent is unchanged and shows its own messages.
    let chat = chat(&view, cx);
    assert_eq!(current_agent(&chat, cx).as_deref(), Some("fake2"));
    assert!(rows(&chat, cx)[0].starts_with("user: fake2 question 0"));
}

#[gpui::test]
fn switching_keeps_the_text_and_attachments_in_the_composer(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let note = f.file("extra.txt", "extra\n");
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.set_draft("keep this", window, cx);
            chat.attach_paths(vec![note.clone()], cx);
        })
    });
    switch_to(&chat, "fake2", cx);
    let draft = |cx: &mut VisualTestContext| {
        chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string())
    };
    assert_eq!(draft(cx), "keep this");
    assert_eq!(
        chat.read_with(cx, |chat, _| chat
            .attachments()
            .iter()
            .map(|a| a.path.clone())
            .collect::<Vec<_>>()),
        vec![note]
    );
}

#[gpui::test]
fn undo_from_the_history_works_while_the_other_agent_shows(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    assert_ne!(editor_text(&view, cx), NOTES);
    switch_to(&chat, "fake2", cx);
    let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    assert_eq!(entries.len(), 1, "{entries:?}");
    let id = entries[0].id.clone();
    chat.update(cx, |chat, cx| chat.undo(Some(id), cx));
    wait_for(cx, "the undo", |cx| editor_text(&view, cx) == NOTES);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    // The undo is recorded in the chat that shows, not in the edit's own.
    wait_for(cx, "the undo in the saved chat", |_| {
        saved_record(&f, &md)
            .chat("fake2")
            .is_some_and(|c| format!("{:?}", c.items).contains("Undid"))
    });
    let record = saved_record(&f, &md);
    assert!(!format!("{:?}", record.chat("fake").unwrap().items).contains("Undid"));
}

#[gpui::test]
fn a_session_the_agent_cannot_load_gives_one_line_and_a_new_session(cx: &mut TestAppContext) {
    use margin_agent::chat_store::{LOST_SESSION_TEXT, TranscriptItem};
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "echo old", cx);
        wait_idle(&chat, cx);
        cx.update(|window, _| window.remove_window());
    }
    let old = saved_record(&f, &md)
        .chat("fake")
        .unwrap()
        .session_id
        .clone()
        .unwrap();
    std::fs::remove_file(f.dir.path().join("fake-state").join(format!("{old}.json"))).unwrap();

    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    assert_eq!(rows(&chat, cx).len(), 2, "the old messages show");
    send(&chat, "echo new", cx);
    wait_idle(&chat, cx);
    let shown: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .map(|i| match i {
                ChatItem::User { .. } => "user".to_string(),
                ChatItem::Agent { .. } => "agent".to_string(),
                ChatItem::Notice { text } => text.clone(),
                _ => String::new(),
            })
            .filter(|r| !r.is_empty())
            .collect()
    });
    assert_eq!(
        shown,
        ["user", "agent", LOST_SESSION_TEXT, "user", "agent"],
        "{shown:?}"
    );
    let saved = saved_record(&f, &md);
    let chat = saved.chat("fake").unwrap();
    assert_ne!(chat.session_id.as_deref(), Some(old.as_str()));
    assert!(chat.session_id.is_some());
    let notices = chat
        .items
        .iter()
        .filter(|i| matches!(i, TranscriptItem::Notice { text } if text == LOST_SESSION_TEXT))
        .count();
    assert_eq!(notices, 1);
}

#[gpui::test]
fn a_model_picked_for_one_agent_comes_back_with_it(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);
    let first = chat.read_with(cx, |chat, _| chat.models().unwrap().clone());
    let other = first
        .options
        .iter()
        .find(|o| o.id != first.current)
        .unwrap()
        .id
        .clone();
    cx.update(|window, cx| {
        chat.update(cx, |chat, cx| {
            chat.toggle_picker(window, cx);
            chat.pick_model(&other, cx);
            chat.apply_picker(window, cx);
        })
    });
    wait_for(cx, "the model to be saved", |_| {
        saved_record(&f, &md).chat("fake").unwrap().model.as_deref() == Some(other.as_str())
    });
    switch_to(&chat, "fake2", cx);
    send(&chat, "echo there", cx);
    wait_idle(&chat, cx);
    let second = chat.read_with(cx, |chat, _| chat.models().unwrap().current.clone());
    assert_eq!(second, first.current, "the other agent has its own model");
    switch_to(&chat, "fake", cx);
    assert_eq!(
        chat.read_with(cx, |chat, _| chat.models().unwrap().current.clone()),
        other
    );
    assert_eq!(
        saved_record(&f, &md).chat("fake").unwrap().model.as_deref(),
        Some(other.as_str())
    );
}

#[gpui::test]
fn reopening_shows_the_saved_transcript(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "add a summary heading", cx);
        wait_idle(&chat, cx);
        cx.update(|window, _| window.remove_window());
    }
    // A new window restores the tab from the session, and its chat.
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    let items = chat.read_with(cx, |chat, _| format!("{:?}", chat.items()));
    assert!(items.contains("add a summary heading"), "{items}");
    assert!(items.contains("Added a summary heading."), "{items}");
    assert!(items.contains("Edited"), "{items}");
    // And the session continues: the fake agent remembers the earlier turn.
    send(&chat, "recall", cx);
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("you said: add a summary heading"));
}

/// A home from before the move: chats and history saved by the agent core for a Markdown, an
/// HTML, a Rust and an image file, and `opens_with` choices by the old editor ids. The agent
/// core's formats did not change with the move, so these files are what the app made before.
#[gpui::test]
fn a_home_from_before_the_move_still_opens_with_its_chats_and_history(cx: &mut TestAppContext) {
    use margin_agent::history::{Author, EntryKind};
    let f = Fixture::new();
    let files = [
        f.file("notes.md", NOTES),
        f.file("page.html", "<h1>Hi</h1>\n"),
        f.file("lib.rs", "fn main() {}\n"),
        f.file("pic.png", "not really a png"),
    ];
    let data = margin_agent::data_dir::DataDir::new(&f.home);
    for path in &files {
        let path = canonical(path);
        let bytes = std::fs::read(&path).unwrap();
        let mut history = History::open(&data, &path).unwrap();
        history
            .record(
                Author::Agent {
                    agent: "fake".into(),
                },
                EntryKind::Change,
                "Added a line",
                &[bytes.as_slice(), b"old\n"].concat(),
                &bytes,
            )
            .unwrap();
        // The record as the first release wrote it: one list of items, one session id.
        let old = format!(
            r#"{{
  "path": {path},
  "agent": "fake",
  "session_id": null,
  "items": [
    {{"type": "user", "text": {text}}},
    {{"type": "agent", "text": "An answer from before the move."}}
  ]
}}"#,
            path = serde_json::to_string(&path).unwrap(),
            text = serde_json::to_string(&format!("about {}", path.display())).unwrap(),
        );
        let chats = data.chats_dir();
        std::fs::create_dir_all(&chats).unwrap();
        std::fs::write(
            chats.join(format!("{}.json", margin_agent::data_dir::path_key(&path))),
            old,
        )
        .unwrap();
    }
    Settings {
        default_agent: Some("fake".into()),
        opens_with: [
            ("md", "markdown"),
            ("html", "html.editor"),
            ("rs", "rust"),
            ("png", "preview"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect(),
        ..Settings::default()
    }
    .save(&f.home)
    .unwrap();
    init(cx, &f.home);
    let (view, cx) = open_window(cx, &f.home, files.to_vec());
    for (ix, path) in files.iter().enumerate() {
        let chat = view.read_with(cx, |this, _| this.chat_at(ix)).unwrap();
        let items = chat.read_with(cx, |chat, _| format!("{:?}", chat.items()));
        assert!(
            items.contains("An answer from before the move."),
            "{path:?}: {items}"
        );
        let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
        assert_eq!(entries.len(), 1, "{path:?}: {entries:?}");
    }
}

#[gpui::test]
fn cmd_z_after_a_turn_undoes_it_and_otherwise_edits(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|window, cx| editor.focus_handle(cx).focus(window, cx));

    // Right after the turn, ⌘Z goes through the agent core.
    cx.simulate_keystrokes("secondary-z");
    wait_for(cx, "the turn's undo", |cx| editor_text(&view, cx) == NOTES);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());

    // After that, ⌘Z is the editor's own undo again.
    let state = editor.read_with(cx, |e, _| e.state().clone());
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            s.set_selected_range(0..0, cx);
            s.insert("Typed. ".to_string(), window, cx)
        })
    });
    assert!(editor_text(&view, cx).starts_with("Typed. "));
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(editor_text(&view, cx), NOTES);
    // The file on disk still has the undone turn's result, not the typing.
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
}

#[gpui::test]
fn edit_menu_undo_and_redo_take_back_and_put_back_the_whole_turn(cx: &mut TestAppContext) {
    use gpui_component::input;
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let after = editor_text(&view, cx);
    assert_ne!(after, NOTES);
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
    let labels = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            let state = view.read(cx).menu_state(window, cx);
            (state.undo_agent, state.redo_agent)
        })
    };
    // Right after the turn the item reads "Undo Agent Edit".
    assert_eq!(labels(cx), (true, false));
    // In the composer ⌘Z is the composer's own, and the item says plain "Undo".
    let composer = chat.read_with(cx, |chat, _| chat.composer().clone());
    cx.update(|window, cx| composer.read(cx).focus_handle(cx).focus(window, cx));
    cx.run_until_parked();
    assert_eq!(labels(cx), (false, false));
    cx.update(|window, cx| editor.focus_handle(cx).focus(window, cx));
    cx.run_until_parked();
    assert_eq!(labels(cx), (true, false));

    // Edit › Undo, as the menu dispatches it: the whole turn goes.
    cx.update(|window, cx| window.dispatch_action(Box::new(input::Undo), cx));
    wait_for(cx, "the turn's undo", |cx| editor_text(&view, cx) == NOTES);
    wait_for(cx, "the redo label", |cx| labels(cx) == (false, true));
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());

    // Edit › Redo puts it back, as a step of its own, and Undo can take it again.
    cx.update(|window, cx| window.dispatch_action(Box::new(input::Redo), cx));
    wait_for(cx, "the turn's redo", |cx| editor_text(&view, cx) == after);
    wait_for(cx, "the undo label again", |cx| labels(cx) == (true, false));
    assert_eq!(std::fs::read(&md).unwrap(), after.as_bytes());

    // Once the person types, both are the editor's own again.
    let state = editor.read_with(cx, |e, _| e.state().clone());
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            s.set_selected_range(0..0, cx);
            s.insert("Typed. ".to_string(), window, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(labels(cx), (false, false));
    cx.update(|window, cx| window.dispatch_action(Box::new(input::Undo), cx));
    cx.run_until_parked();
    assert_eq!(editor_text(&view, cx), after);
}

#[gpui::test]
fn undo_refusal_is_a_message_and_restore_puts_back_the_opened_file(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let entry = edited_entry(&chat, cx).unwrap();

    // The person edits and saves after the turn: undoing it would lose that.
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    let state = editor.read_with(cx, |e, _| e.state().clone());
    cx.update(|window, cx| {
        state.update(cx, |s, cx| {
            s.set_selected_range(0..0, cx);
            s.insert("Hi. ".to_string(), window, cx)
        })
    });
    cx.dispatch_action(Save);
    cx.run_until_parked();
    chat.update(cx, |chat, cx| chat.toggle_history(cx));
    chat.update(cx, |chat, cx| chat.undo(Some(entry), cx));
    wait_for(cx, "the refusal", |cx| {
        chat.read_with(cx, |chat, _| chat.history_message.is_some())
    });
    let message = chat
        .read_with(cx, |chat, _| chat.history_message.clone())
        .unwrap();
    assert!(
        message.contains("would also discard the later changes"),
        "{message}"
    );
    // The person's save is a step in the history.
    let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    assert!(
        matches!(entries[0].by, margin_agent::history::Author::Person),
        "{entries:?}"
    );

    // Restore goes back to the file as it was opened.
    chat.update(cx, |chat, cx| chat.restore_opened(cx));
    wait_for(cx, "the restore", |cx| editor_text(&view, cx) == NOTES);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    // The restore is a history step of its own, written after the file.
    let data = margin_agent::DataDir::new(&f.home);
    wait_for(cx, "the restore in the history", |_| {
        History::open(&data, &canonical(&md))
            .ok()
            .and_then(|history| {
                history
                    .entries()
                    .last()
                    .map(|e| e.summary.starts_with("Restored notes.md"))
            })
            .unwrap_or(false)
    });
    let history = History::open(&data, &canonical(&md)).unwrap();
    assert!(
        history
            .entries()
            .last()
            .unwrap()
            .summary
            .starts_with("Restored notes.md")
    );
}

#[gpui::test]
fn permission_requests_wait_for_allow_or_deny(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let pending = |chat: &Entity<ChatPanel>, cx: &mut VisualTestContext| {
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
    };

    send(&chat, "permission please", cx);
    wait_for(cx, "the permission row", |cx| pending(&chat, cx).is_some());
    let row = pending(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.answer_permission(row, true, cx));
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("Permission answer: allow."));

    send(&chat, "permission again", cx);
    wait_for(cx, "the second permission row", |cx| {
        pending(&chat, cx).is_some()
    });
    let row = pending(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.answer_permission(row, false, cx));
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("Permission answer: reject."));
}

#[gpui::test]
fn stop_while_the_agent_starts_sends_nothing(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "add a summary heading", cx);
    // No session yet, so there is nothing to cancel; Stop still holds.
    stop(&chat, cx);
    wait_idle(&chat, cx);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    assert_eq!(editor_text(&view, cx), NOTES);
    let stopped = chat.read_with(cx, |chat, _| {
        matches!(chat.items().last(), Some(ChatItem::Notice { text }) if text == "Stopped.")
    });
    assert!(stopped);
}

#[gpui::test]
fn stop_just_as_the_session_opens_cancels_the_turn(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    // Pause the actor after its own stop check, so Stop lands once the session is open and
    // before the prompt goes out.
    let (reached_tx, reached) = std::sync::mpsc::channel::<()>();
    let (go_tx, go) = std::sync::mpsc::channel::<()>();
    super::actor::BEFORE_PROMPT.lock().unwrap().push((
        canonical(&md),
        Box::new(move || {
            let _ = reached_tx.send(());
            let _ = go.recv_timeout(Duration::from_secs(60));
        }),
    ));
    send(&chat, "add a summary heading", cx);
    wait_for(cx, "the actor to reach the prompt", |_| {
        reached.try_recv().is_ok()
    });
    stop(&chat, cx);
    go_tx.send(()).unwrap();
    wait_idle(&chat, cx);
    assert_eq!(std::fs::read(&md).unwrap(), NOTES.as_bytes());
    assert_eq!(editor_text(&view, cx), NOTES);
    let stopped = chat.read_with(cx, |chat, _| {
        matches!(chat.items().last(), Some(ChatItem::Notice { text }) if text == "Stopped.")
    });
    assert!(stopped, "{:?}", rows(&chat, cx));

    // The next message runs normally.
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let disk = String::from_utf8(std::fs::read(&md).unwrap()).unwrap();
    assert!(disk.contains("## Summary"), "{disk}");
    let stopped = chat.read_with(cx, |chat, _| {
        matches!(chat.items().last(), Some(ChatItem::Notice { text }) if text == "Stopped.")
    });
    assert!(!stopped);
}

#[gpui::test]
fn a_person_save_between_turns_is_not_an_outside_change(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    // Type, save, type again, then prompt.
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    let state = editor.read_with(cx, |e, _| e.state().clone());
    let type_at_end = |text: &str, cx: &mut VisualTestContext| {
        let text = text.to_string();
        cx.update(|window, cx| {
            state.update(cx, |s, cx| {
                let end = s.text().len();
                s.set_selected_range(end..end, cx);
                s.insert(text, window, cx)
            })
        });
    };
    type_at_end("Saved line.\n", cx);
    cx.dispatch_action(Save);
    cx.run_until_parked();
    type_at_end("Unsaved line.\n", cx);
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let items = chat.read_with(cx, |chat, _| format!("{:?}", chat.items()));
    assert!(!items.contains("also changed on disk"), "{items}");
    let entries = chat.read_with(cx, |chat, cx| chat.history_entries(cx));
    assert!(
        !entries
            .iter()
            .any(|e| e.summary.contains("Version on disk")),
        "{entries:?}"
    );
    // The turn saved everything, the unsaved line included.
    let disk = std::fs::read(&md).unwrap();
    assert!(String::from_utf8_lossy(&disk).contains("Unsaved line."));
    // The unsaved line has a step of its own before the turn's, so no version is skipped.
    assert!(
        entries
            .iter()
            .any(|e| e.by == margin_agent::history::Author::Person
                && e.summary == "Saved with the agent's turn"),
        "{entries:?}"
    );
    let breaks = cx.update(|_, cx| {
        let hub = AgentHub::global(cx).unwrap();
        History::open(hub.data(), &canonical(&md))
            .unwrap()
            .breaks(Some(&disk))
    });
    assert!(breaks.is_empty(), "{breaks:?}");
}

/// Clicks the element drawn with debug selector `selector`.
fn click(cx: &mut VisualTestContext, selector: String) {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("nothing drawn as {selector}"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

/// The index, title, input and output of each tool call.
type CallRow = (usize, String, Option<String>, Option<String>, bool);

fn tool_calls(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) -> Vec<CallRow> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .enumerate()
            .filter_map(|(ix, item)| match item {
                ChatItem::Tool {
                    title,
                    input,
                    output,
                    open,
                    ..
                } => Some((ix, title.clone(), input.clone(), output.clone(), *open)),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn web_searches_collapse_into_one_row_that_expands(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "search the web", cx);
    wait_idle(&chat, cx);

    // One group row, before the text.
    let groups = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx));
    assert_eq!(groups.len(), 1, "{groups:?}");
    let (start, text) = groups[0].clone();
    assert_eq!(text, "Searched the web");
    let calls = tool_calls(&chat, cx);
    assert_eq!(calls.len(), 3);
    let text_at = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .position(|i| matches!(i, ChatItem::Agent { .. }))
    });
    assert!(text_at > Some(calls[2].0), "the text comes after the group");
    assert!(!chat.read_with(cx, |chat, _| chat.tool_group_open(start)));

    // Clicking the row lists the three queries.
    click(cx, format!("tool-group-{start}"));
    assert!(chat.read_with(cx, |chat, _| chat.tool_group_open(start)));
    for (ix, title, ..) in &calls {
        assert!(
            title.contains("margin editor")
                || title.contains("tool kinds")
                || title.contains("gpui")
        );
        assert!(
            cx.debug_bounds(Box::leak(format!("tool-call-{ix}").into_boxed_str()))
                .is_some()
        );
    }

    // Clicking one call shows its input and output.
    click(cx, format!("tool-call-{}", calls[0].0));
    let calls = tool_calls(&chat, cx);
    let (_, _, input, output, open) = &calls[0];
    assert!(*open);
    assert!(
        input
            .as_deref()
            .unwrap()
            .contains("\"query\": \"margin editor ACP agents\"")
    );
    assert!(
        output
            .as_deref()
            .unwrap()
            .contains("margin editor ACP agents: overview")
    );
    assert!(!calls[1].4, "the other calls stay collapsed");
}

#[gpui::test]
fn a_mix_of_tools_is_one_used_tools_row_and_failures_show(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "use your tools", cx);
    wait_idle(&chat, cx);
    let groups = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx));
    assert_eq!(
        groups.iter().map(|g| g.1.as_str()).collect::<Vec<_>>(),
        ["Used 3 tools"]
    );

    send(&chat, "search, failing once", cx);
    wait_idle(&chat, cx);
    let groups = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx));
    assert_eq!(groups.len(), 2, "the person's message splits the groups");
    assert_eq!(groups[1].1, "Searched the web · 1 failed");
    let failed: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .filter_map(|i| match i {
                ChatItem::Tool { title, status, .. }
                    if *status == margin_agent::events::ToolStatus::Failed =>
                {
                    Some(title.clone())
                }
                _ => None,
            })
            .collect()
    });
    assert_eq!(failed, ["\"agent client protocol tool kinds\""]);
    // The failed call's row draws its mark.
    let start = groups[1].0;
    click(cx, format!("tool-group-{start}"));
    let failed_ix = start + 1;
    click(cx, format!("tool-call-{failed_ix}"));
    let output = tool_calls(&chat, cx)
        .into_iter()
        .find(|c| c.0 == failed_ix)
        .and_then(|c| c.3);
    assert_eq!(output.as_deref(), Some("The search timed out."));
}

#[gpui::test]
fn working_dots_show_while_a_turn_runs_and_go_after(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    assert!(!chat.read_with(cx, |chat, _| chat.working_dots_visible()));
    send(&chat, "slow please", cx);
    assert!(chat.read_with(cx, |chat, _| chat.working_dots_visible()));
    // Still there once the agent's thought arrived and no text streams.
    wait_for(cx, "the thought", |cx| {
        chat.read_with(cx, |chat, _| {
            chat.items()
                .iter()
                .any(|i| matches!(i, ChatItem::Thought { .. }))
        })
    });
    assert!(chat.read_with(cx, |chat, _| chat.working_dots_visible()));
    stop(&chat, cx);
    wait_idle(&chat, cx);
    assert!(!chat.read_with(cx, |chat, _| chat.working_dots_visible()));
}

#[gpui::test]
fn no_recovery_copy_is_written_during_a_turn_and_one_follows_its_end(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    let tabs = f.home.join("recovery/tabs");
    let entries = || std::fs::read_dir(&tabs).map(|d| d.count()).unwrap_or(0);

    // The agent works on the file (the fake one stays until it is stopped); the person types.
    send(&chat, "slow please", cx);
    assert!(chat.read_with(cx, |chat, _| chat.is_running()));
    cx.update(|window, cx| {
        let editor = view.read(cx).active_text_editor().unwrap();
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| {
            state.insert("typed ".to_string(), window, cx)
        });
    });
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(entries(), 0, "no copy while the turn runs");

    // The turn ends with the tab still unsaved: a copy follows within 3 s.
    stop(&chat, cx);
    wait_idle(&chat, cx);
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(entries(), 1, "a copy after the turn");
    let copy = std::fs::read_dir(&tabs)
        .unwrap()
        .flatten()
        .next()
        .unwrap()
        .path();
    assert_eq!(
        std::fs::read_to_string(copy.join("copy")).unwrap(),
        editor_text(&view, cx)
    );
}

#[gpui::test]
fn restored_tool_groups_show_collapsed(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        send(&chat, "search the web", cx);
        wait_idle(&chat, cx);
        let start = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx))[0].0;
        click(cx, format!("tool-group-{start}"));
        assert!(chat.read_with(cx, |chat, _| chat.tool_group_open(start)));
        cx.update(|window, _| window.remove_window());
    }
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    let groups = chat.read_with(cx, |chat, cx| chat.tool_group_rows(cx));
    assert_eq!(groups.len(), 1, "{groups:?}");
    assert_eq!(groups[0].1, "Searched the web");
    assert!(!chat.read_with(cx, |chat, _| chat.tool_group_open(groups[0].0)));
    // Input and output came back from disk too.
    let calls = tool_calls(&chat, cx);
    assert!(calls.iter().all(|c| c.2.is_some() && c.3.is_some() && !c.4));
}

#[gpui::test]
fn the_composer_sits_right_under_the_transcript(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hello", cx);
    wait_idle(&chat, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let transcript = cx.debug_bounds("chat-transcript").unwrap();
    let composer = cx.debug_bounds("composer-box").unwrap();
    // No line, padding or margin between the scroll area and the box.
    assert_eq!(composer.top(), transcript.bottom());
    // The box keeps its 12 pt side inset.
    assert_eq!(composer.left() - transcript.left(), gpui::px(12.));
    assert_eq!(transcript.right() - composer.right(), gpui::px(12.));
}

/// A 2×2 PNG, small enough to keep inline.
fn tiny_png() -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFklEQVR4nGP4z8DAwMDAxMDAwMDAAAANHQEDasKb6QAAAABJRU5ErkJggg==")
        .unwrap()
}

fn focus_composer(chat: &Entity<ChatPanel>, cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        let handle = chat.read(cx).composer.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    });
    cx.run_until_parked();
}

fn user_attachments(
    chat: &Entity<ChatPanel>,
    cx: &mut VisualTestContext,
) -> Vec<margin_agent::chat_store::Attachment> {
    chat.read_with(cx, |chat, _| {
        chat.items()
            .iter()
            .rev()
            .find_map(|i| match i {
                ChatItem::User { attachments, .. } => Some(attachments.clone()),
                _ => None,
            })
            .unwrap_or_default()
    })
}

#[gpui::test]
fn a_pasted_screenshot_goes_as_an_image_and_comes_back_after_a_restart(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    {
        let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
        let chat = chat(&view, cx);
        focus_composer(&chat, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            tiny_png(),
        )));
        cx.simulate_keystrokes("secondary-v");
        let chips = chat.read_with(cx, |chat, _| chat.attachments().to_vec());
        assert_eq!(chips.len(), 1, "{chips:?}");
        assert_eq!(chips[0].name, "Screenshot");
        assert_eq!(chips[0].image.as_deref(), Some("image/png"));
        // Kept under Margin's data folder, not next to the file.
        assert!(chips[0].path.starts_with(&f.home), "{:?}", chips[0].path);
        assert_eq!(std::fs::read(&chips[0].path).unwrap(), tiny_png());
        // Nothing went into the composer's text.
        assert_eq!(
            chat.read_with(cx, |chat, cx| chat.composer.read(cx).value().to_string()),
            ""
        );

        send(&chat, "echo the picture", cx);
        wait_idle(&chat, cx);
        let reply = agent_text(&chat, cx);
        let bytes = tiny_png().len();
        assert!(
            reply.contains(&format!("[image image/png, {bytes} bytes]")),
            "{reply}"
        );
        assert_eq!(user_attachments(&chat, cx), chips);
        assert!(chat.read_with(cx, |chat, _| chat.attachments().is_empty()));
        cx.update(|window, _| window.remove_window());
    }
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let chat = chat(&view, cx);
    let restored = user_attachments(&chat, cx);
    assert_eq!(restored.len(), 1);
    assert!(restored[0].path.is_file());
}

#[gpui::test]
fn picked_and_dropped_files_go_as_resources(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let a = f.file("a.txt", "Alpha text.\n");
    let b = f.file("b.csv", "x,y\n1,2\n");
    let big = f.file("big.log", &"line\n".repeat(20_000));
    let (view, cx) = open_window(cx, &f.home, vec![md.clone()]);
    let chat = chat(&view, cx);

    // The paperclip opens the Open panel for several files.
    click(cx, "attach-button".into());
    assert!(cx.did_prompt_for_paths());
    let picked = vec![a.clone(), b.clone()];
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(picked)
    });
    cx.run_until_parked();
    let names: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.attachments().iter().map(|a| a.name.clone()).collect()
    });
    assert_eq!(names, ["a.txt", "b.csv"]);
    send(&chat, "echo two files", cx);
    wait_idle(&chat, cx);
    let reply = agent_text(&chat, cx);
    assert!(
        reply.contains("[embedded a.txt] [embedded b.csv]"),
        "{reply}"
    );

    // A file dropped on the chat does the same; a large one goes as a link.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let at = cx.debug_bounds("composer-box").unwrap().center();
    let paths = gpui::ExternalPaths(std::iter::once(big.clone()).collect());
    cx.update(|window, cx| {
        for event in [
            gpui::FileDropEvent::Entered {
                position: at,
                paths,
            },
            gpui::FileDropEvent::Pending { position: at },
            gpui::FileDropEvent::Submit { position: at },
        ] {
            window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
        }
    });
    cx.run_until_parked();
    let names: Vec<String> = chat.read_with(cx, |chat, _| {
        chat.attachments().iter().map(|a| a.name.clone()).collect()
    });
    assert_eq!(names, ["big.log"]);
    // The drop did not open the file in a tab, and the chat still belongs to notes.md.
    assert!(view.read_with(cx, |this, _| this.chat_at(1)).is_none());
    send(&chat, "echo the log", cx);
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("[link big.log]"));
    let record = ChatStore::new(&margin_agent::DataDir::new(&f.home))
        .load(&canonical(&md))
        .unwrap();
    assert!(record.is_some());
}

#[gpui::test]
fn an_image_chip_warns_when_the_agent_takes_no_images(cx: &mut TestAppContext) {
    let f = Fixture::new();
    // The fake agent without image support.
    let (fake, _) = agent_bins();
    let agents = serde_json::json!([{
        "id": "fake",
        "name": "Fake agent",
        "command": fake,
        "env": {
            "MARGIN_FAKE_AGENT_STATE": f.dir.path().join("state"),
            "MARGIN_FAKE_AGENT_NO_IMAGES": "1",
        },
    }]);
    std::fs::write(f.home.join("agents.json"), agents.to_string()).unwrap();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let png = f.dir.path().join("shot.png");
    std::fs::write(&png, tiny_png()).unwrap();
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    assert_eq!(
        chat.read_with(cx, |chat, cx| chat.agent_takes_images(cx)),
        None
    );
    // Attaching an image starts the agent, so the chip knows before sending.
    chat.update(cx, |chat, cx| chat.attach_paths(vec![png], cx));
    wait_for(cx, "the agent's capabilities", |cx| {
        chat.read_with(cx, |chat, cx| chat.agent_takes_images(cx).is_some())
    });
    assert_eq!(
        chat.read_with(cx, |chat, cx| chat.agent_takes_images(cx)),
        Some(false)
    );
    assert!(chat.read_with(cx, |chat, _| chat.items().is_empty()));
    // Sent anyway, the image goes as a link.
    send(&chat, "echo it", cx);
    wait_idle(&chat, cx);
    assert!(agent_text(&chat, cx).contains("[link shot.png]"));
}

#[gpui::test]
fn send_is_a_paper_plane_and_stop_is_a_square_that_stops(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let send_button = cx.debug_bounds("send-button").unwrap();
    send(&chat, "slow please", cx);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("send-button").is_none());
    let stop_bounds = cx.debug_bounds("stop-button").unwrap();
    assert_eq!(stop_bounds.size, send_button.size, "same size as send");
    assert_eq!(stop_bounds.origin, send_button.origin, "same spot as send");
    click(cx, "stop-button".into());
    wait_idle(&chat, cx);

    // With the picker open during a turn, Esc closes the picker and the turn goes on.
    send(&chat, "slow please", cx);
    cx.update(|window, cx| chat.update(cx, |chat, cx| chat.toggle_picker(window, cx)));
    cx.run_until_parked();
    assert!(chat.read_with(cx, |chat, _| chat.picker_open()));
    cx.simulate_keystrokes("escape");
    assert!(!chat.read_with(cx, |chat, _| chat.picker_open()));
    assert!(chat.read_with(cx, |chat, _| chat.is_running()));
    stop(&chat, cx);
    wait_idle(&chat, cx);

    // Esc in the composer stops a turn too, and so does ⌘.
    for keys in ["escape", "cmd-."] {
        send(&chat, "slow please", cx);
        focus_composer(&chat, cx);
        wait_for(cx, "the session", |cx| {
            chat.read_with(cx, |chat, _| chat.canceller.is_some())
        });
        cx.simulate_keystrokes(keys);
        wait_idle(&chat, cx);
    }
}

#[gpui::test]
fn a_file_link_in_the_chat_opens_the_file_in_a_tab(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let a = f.file("a.md", "# A\n");
    let b = f.file("b.md", "# B\n");
    let (view, cx) = open_window(cx, &f.home, vec![a.clone()]);
    let chat_a = chat(&view, cx);
    assert!(view.read_with(cx, |this, _| this.chat_at(1)).is_none());

    // The agent wrote `b.md:1`; the link resolves against a.md's folder.
    let base = a.parent().map(Path::to_path_buf);
    let weak = chat_a.downgrade();
    cx.update(|window, cx| super::view::open_link(&weak, "b.md:1", base.as_deref(), window, cx));
    cx.run_until_parked();
    let opened = view.read_with(cx, |this, _| this.active_chat()).unwrap();
    assert_ne!(opened, chat_a);
    let path = opened.read_with(cx, |chat, _| chat.path.clone()).unwrap();
    assert_eq!(canonical(&path), canonical(&b));
}

// Settings (T12).

fn settings_dialog(
    view: &Entity<MarginWindow>,
    cx: &mut VisualTestContext,
) -> Option<Entity<crate::settings_view::SettingsDialog>> {
    view.read_with(cx, |this, _| this.settings_dialog())
}

fn raw_settings(home: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(Settings::path(home)).unwrap()).unwrap()
}

#[gpui::test]
fn settings_apply_at_once_and_are_saved(cx: &mut TestAppContext) {
    use crate::settings::{AccentChoice, ChatSide, ThemeChoice};
    use crate::settings_view::Section;
    let f = Fixture::new();
    // A key another Margin wrote stays in the file.
    let mut raw = raw_settings(&f.home);
    raw["zoom"] = serde_json::json!(1.25);
    std::fs::write(Settings::path(&f.home), raw.to_string()).unwrap();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);

    // ⌘, opens the dialog at Appearance.
    cx.dispatch_action(crate::menus::OpenSettings);
    cx.run_until_parked();
    let dialog = settings_dialog(&view, cx).expect("Settings opened");
    assert_eq!(
        dialog.read_with(cx, |d, _| d.section()),
        Section::Appearance
    );

    // ⌘W and ⌘S typed in the dialog do not reach the tab behind it.
    for action in [
        Box::new(crate::workspace::CloseTab) as Box<dyn gpui::Action>,
        Box::new(Save),
    ] {
        assert!(!cx.update(|window, cx| window.is_action_available(action.as_ref(), cx)));
    }

    dialog.update(cx, |d, cx| d.set_theme(ThemeChoice::Dark, cx));
    cx.run_until_parked();
    assert!(cx.update(|_, cx| theme::tokens(cx).is_dark()));
    assert_eq!(raw_settings(&f.home)["theme"], "dark");
    assert_eq!(raw_settings(&f.home)["zoom"], 1.25);

    dialog.update(cx, |d, cx| {
        d.set_text_size(18., cx);
        d.set_accent(AccentChoice::Purple, cx);
        d.set_chat_side(ChatSide::Left, cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let t = theme::tokens(cx);
        assert_eq!(t.chat_size, gpui::px(18.));
        assert_eq!(t.prose_size, gpui::px(18.));
        assert_eq!(t.code_size, gpui::px(18.));
        assert_eq!(
            gpui::Rgba::from(t.accent),
            gpui::Rgba::from(gpui::Hsla::from(gpui::rgb(0xa550a7)))
        );
    });
    let raw = raw_settings(&f.home);
    assert_eq!(raw["text_size"], 18.0);
    assert_eq!(raw["accent"], "purple");
    assert_eq!(raw["chat_side"], "left");

    // The chat pane is left of the editor.
    let chat_x = cx
        .debug_bounds("chat-pane")
        .map(|b| b.origin.x)
        .unwrap_or_default();
    assert!(chat_x < gpui::px(1.), "chat at {chat_x:?}");

    // Esc closes the dialog.
    cx.simulate_keystrokes("escape");
    assert!(settings_dialog(&view, cx).is_none());

    // A change on disk applies too, and a restart reads it.
    let mut raw = raw_settings(&f.home);
    raw["theme"] = serde_json::json!("light");
    std::fs::write(Settings::path(&f.home), raw.to_string()).unwrap();
    cx.update(|_, cx| crate::settings::reload(cx));
    cx.run_until_parked();
    assert!(!cx.update(|_, cx| theme::tokens(cx).is_dark()));
    let again = Settings::load(&f.home);
    assert_eq!(again.theme, ThemeChoice::Light);
    assert_eq!(again.chat_side, ChatSide::Left);
    assert_eq!(again.text_size(), 18.);
}

#[gpui::test]
fn new_files_start_with_the_default_agent_and_model(cx: &mut TestAppContext) {
    let f = Fixture::new();
    // T13 keeps the window zoom in the same file.
    let mut raw = raw_settings(&f.home);
    raw["zoom"] = serde_json::json!(125);
    std::fs::write(Settings::path(&f.home), raw.to_string()).unwrap();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    // The default agent's models are known once it has started in a chat.
    let chat_a = chat(&view, cx);
    send(&chat_a, "echo hi", cx);
    wait_idle(&chat_a, cx);
    let models = chat_a.read_with(cx, |c, _| c.models().cloned()).unwrap();
    let other = models
        .options
        .iter()
        .find(|o| o.id != models.current)
        .unwrap()
        .id
        .clone();

    view.update_in(cx, |this, window, cx| {
        this.open_settings(crate::settings_view::Section::Chat, window, cx)
    });
    let dialog = settings_dialog(&view, cx).unwrap();
    dialog.update(cx, |d, cx| {
        d.set_default_agent("fake2", cx);
        d.set_default_model(Some(other.clone()), cx);
    });
    let saved = Settings::load(&f.home);
    assert_eq!(saved.default_agent.as_deref(), Some("fake2"));
    // Choosing a default agent keeps the zoom.
    assert_eq!(raw_settings(&f.home)["zoom"], 125);
    assert_eq!(saved.default_model.as_deref(), Some(other.as_str()));

    let next = f.file("next.md", "x\n");
    view.update_in(cx, |this, window, cx| this.open_path(&next, window, cx))
        .unwrap();
    let chat_b = chat(&view, cx);
    assert_eq!(
        chat_b
            .read_with(cx, |c, _| c.agent().map(str::to_string))
            .as_deref(),
        Some("fake2")
    );
    send(&chat_b, "which model", cx);
    wait_idle(&chat_b, cx);
    assert!(
        agent_text(&chat_b, cx).contains(&format!("running as {other}")),
        "{}",
        agent_text(&chat_b, cx)
    );
}

#[gpui::test]
fn add_agent_checks_initialize_before_saving(cx: &mut TestAppContext) {
    use crate::settings_view::SheetStatus;
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    view.update_in(cx, |this, window, cx| {
        this.open_settings(crate::settings_view::Section::Chat, window, cx)
    });
    let dialog = settings_dialog(&view, cx).unwrap();
    let before = std::fs::read(f.home.join("agents.json")).unwrap();

    // A command that is not an ACP agent: it exits without answering.
    cx.update(|window, cx| {
        dialog.update(cx, |d, cx| {
            d.open_sheet(None, window, cx);
            d.fill_sheet("Not an agent", NOT_AN_AGENT, "", "", window, cx);
            d.check_and_save(cx);
        })
    });
    wait_for(cx, "the check to fail", |cx| {
        dialog.read_with(cx, |d, _| {
            matches!(d.sheet_status(), Some(SheetStatus::Failed(_)))
        })
    });
    let message = dialog.read_with(cx, |d, _| match d.sheet_status() {
        Some(SheetStatus::Failed(m)) => m.clone(),
        _ => String::new(),
    });
    assert!(
        message.contains("did not answer the ACP initialize"),
        "{message}"
    );
    assert!(message.contains("nothing was saved"), "{message}");
    assert_eq!(std::fs::read(f.home.join("agents.json")).unwrap(), before);

    // A real ACP agent is saved and shows in the list and in the composer's menu.
    let (fake, _) = agent_bins();
    let state = f.dir.path().join("fake-state");
    let env = format!("MARGIN_FAKE_AGENT_STATE={}", state.display());
    let fake = fake.display().to_string();
    cx.update(|window, cx| {
        dialog.update(cx, |d, cx| {
            d.fill_sheet("Third fake", &fake, "", &env, window, cx);
            d.check_and_save(cx);
        })
    });
    wait_for(cx, "the agent to be saved", |cx| {
        dialog.read_with(cx, |d, _| d.sheet_status().is_none())
    });
    let saved = crate::agents::CustomAgent::load(&f.home.join("agents.json")).unwrap();
    let added = saved.iter().find(|a| a.id == "third-fake").unwrap();
    assert_eq!(added.name.as_deref(), Some("Third fake"));
    assert!(added.env.contains_key("MARGIN_FAKE_AGENT_STATE"));

    cx.update(|_, cx| dialog.update(cx, |d, cx| d.close(cx)));
    let chat = chat(&view, cx);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    let agents = cx.update(|_, cx| chat.read(cx).picker_agents(cx));
    assert!(
        agents
            .iter()
            .any(|(id, name)| id == "third-fake" && name == "Third fake")
    );

    // Removing it takes it out of agents.json.
    view.update_in(cx, |this, window, cx| {
        this.open_settings(crate::settings_view::Section::Chat, window, cx)
    });
    let dialog = settings_dialog(&view, cx).unwrap();
    dialog.update(cx, |d, cx| d.remove_agent("third-fake", cx));
    let saved = crate::agents::CustomAgent::load(&f.home.join("agents.json")).unwrap();
    assert!(saved.iter().all(|a| a.id != "third-fake"));
}

#[gpui::test]
fn the_agent_menu_lists_agents_and_models_and_opens_settings(cx: &mut TestAppContext) {
    use super::PickerRow;
    let f = Fixture::new();
    init(cx, &f.home);
    let md = f.file("notes.md", NOTES);
    let (view, cx) = open_window(cx, &f.home, vec![md]);
    let chat = chat(&view, cx);
    send(&chat, "echo hi", cx);
    wait_idle(&chat, cx);

    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    let agents: Vec<String> = cx
        .update(|_, cx| chat.read(cx).picker_agents(cx))
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    // Agents installed on this Mac come first; the menu starts on this chat's current model.
    assert!(
        agents.ends_with(&["fake".to_string(), "fake2".to_string()]),
        "{agents:?}"
    );
    assert_eq!(chat.read_with(cx, |c, _| c.picker_models().len()), 2);
    assert_eq!(
        chat.read_with(cx, |c, _| c.picker_row()),
        Some(PickerRow::Model("fake-fast".into()))
    );

    // Typing narrows the models; the agents stay.
    let models_shown =
        |cx: &mut VisualTestContext| chat.read_with(cx, |c, _| c.picker_models().len());
    cx.update(|_, cx| chat.update(cx, |c, cx| c.set_picker_filter("smart", cx)));
    assert_eq!(models_shown(cx), 1);
    // A filter that matches nothing highlights nothing, and Return does nothing.
    cx.update(|_, cx| chat.update(cx, |c, cx| c.set_picker_filter("zzz", cx)));
    assert_eq!(models_shown(cx), 0);
    assert_eq!(chat.read_with(cx, |c, _| c.picker_row()), None);
    cx.simulate_keystrokes("enter");
    assert!(chat.read_with(cx, |c, _| c.picker_open()));
    assert!(settings_dialog(&view, cx).is_none());
    cx.update(|_, cx| chat.update(cx, |c, cx| c.set_picker_filter("", cx)));
    assert_eq!(models_shown(cx), 2);
    cx.update(|window, cx| chat.update(cx, |c, cx| c.close_picker(window, cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));

    // Hidden agents leave the menu.
    cx.update(|_, cx| crate::settings::update(cx, |s| s.hidden_agents = vec!["fake2".into()]));
    let agents = cx.update(|_, cx| chat.read(cx).picker_agents(cx));
    assert!(!agents.iter().any(|(id, _)| id == "fake2"));
    cx.update(|_, cx| crate::settings::update(cx, |s| s.hidden_agents.clear()));

    // Arrows and Return pick the second model.
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert!(!chat.read_with(cx, |c, _| c.picker_open()));
    assert_eq!(
        chat.read_with(cx, |c, _| c.models().map(|m| m.current.clone())),
        Some("fake-smart".to_string())
    );

    // "Agent settings…" opens Settings at Chat.
    cx.update(|window, cx| chat.update(cx, |c, cx| c.toggle_picker(window, cx)));
    cx.simulate_keystrokes("down down");
    assert_eq!(
        chat.read_with(cx, |c, _| c.picker_row()),
        Some(PickerRow::Settings)
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let dialog = settings_dialog(&view, cx).expect("Settings opened");
    assert_eq!(
        dialog.read_with(cx, |d, _| d.section()),
        crate::settings_view::Section::Chat
    );
}

#[gpui::test]
fn a_chat_without_an_agent_points_to_settings_and_starts_once_one_is_added(
    cx: &mut TestAppContext,
) {
    use crate::settings_view::{Section, SheetStatus};
    // No agents.json, and every built-in agent hidden: none can be used, whatever is installed
    // on this Mac.
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    Settings {
        hidden_agents: margin_agent::registry::builtin_agents()
            .into_iter()
            .map(|a| a.id)
            .collect(),
        ..Settings::default()
    }
    .save(&home)
    .unwrap();
    let (fake, cli) = agent_bins();
    let shim = ShimCommand::new(cli.clone(), vec!["mcp-shim".into()]);
    cx.executor().allow_parking();
    let settings_home = home.clone();
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::settings::init(&settings_home, cx);
        theme::apply(theme::Appearance::Light, cx);
        workspace::bind_keys(cx);
        let hub = AgentHub::new(&settings_home, shim).unwrap();
        assert_eq!(hub.default_agent(&crate::settings::get(cx)), None);
        hub.install(cx);
    });
    let md = dir.path().join("notes.md");
    std::fs::write(&md, NOTES).unwrap();
    let (view, cx) = open_window(cx, &home, vec![md]);
    let chat = chat(&view, cx);
    assert!(chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));

    // Text typed before the agent arrives stays in the composer.
    cx.update(|window, cx| chat.update(cx, |c, cx| c.set_draft("half a thought", window, cx)));

    // "Use another agent…" opens Settings at Chat.
    click(cx, "use-another-agent".into());
    let dialog = settings_dialog(&view, cx).expect("Settings opened");
    assert_eq!(dialog.read_with(cx, |d, _| d.section()), Section::Chat);

    // Adding an agent there starts the chat with it, without reopening the file.
    let state = dir.path().join("fake-state");
    let env = format!("MARGIN_FAKE_AGENT_STATE={}", state.display());
    let fake = fake.display().to_string();
    cx.update(|window, cx| {
        dialog.update(cx, |d, cx| {
            d.open_sheet(None, window, cx);
            d.fill_sheet("Added fake", &fake, "", &env, window, cx);
            d.check_and_save(cx);
        })
    });
    wait_for(cx, "the agent to be saved", |cx| {
        dialog.read_with(cx, |d, _| {
            assert!(
                !matches!(d.sheet_status(), Some(SheetStatus::Failed(_))),
                "the check failed"
            );
            d.sheet_status().is_none()
        })
    });
    cx.update(|_, cx| dialog.update(cx, |d, cx| d.close(cx)));
    assert_eq!(
        chat.read_with(cx, |c, _| c.agent().map(str::to_string))
            .as_deref(),
        Some("added-fake")
    );
    assert!(!chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.composer.read(cx).value().to_string()),
        "half a thought"
    );
    cx.update(|window, cx| chat.update(cx, |c, cx| c.set_draft("", window, cx)));
    send(&chat, "hello", cx);
    wait_idle(&chat, cx);
    assert!(!agent_text(&chat, cx).is_empty());
}

#[cfg(unix)]
#[gpui::test]
fn a_chat_without_an_agent_switches_to_pi_when_pi_is_connected(cx: &mut TestAppContext) {
    use crate::pi_setup::{KeyChoice, PiSetup, PiState, Secret};
    use gpui::AppContext as _;
    use std::os::unix::fs::PermissionsExt;
    // Every built-in agent hidden, so only Pi can make the chat usable.
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    Settings {
        hidden_agents: margin_agent::registry::builtin_agents()
            .into_iter()
            .map(|a| a.id)
            .collect(),
        ..Settings::default()
    }
    .save(&home)
    .unwrap();
    // Pi unpacked, but not connected: no launcher.
    let pi = margin_agent::pi::PiHome::new(&home);
    std::fs::create_dir_all(pi.runtime_dir()).unwrap();
    std::fs::write(pi.pi_binary(), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(pi.pi_binary(), std::fs::Permissions::from_mode(0o755)).unwrap();

    let (_, cli) = agent_bins();
    let shim = ShimCommand::new(cli.clone(), vec!["mcp-shim".into()]);
    cx.executor().allow_parking();
    let setup = cx.update(|cx| {
        gpui_component::init(cx);
        crate::settings::init(&home, cx);
        theme::apply(theme::Appearance::Light, cx);
        workspace::bind_keys(cx);
        let hub = AgentHub::new(&home, shim.clone()).unwrap();
        assert_eq!(hub.default_agent(&crate::settings::get(cx)), None);
        hub.install(cx);
        cx.new(|_| PiSetup::accepting_keys(&home, shim))
    });
    assert_eq!(
        setup.read_with(cx, |s, _| s.state().clone()),
        PiState::Installed
    );
    let md = dir.path().join("notes.md");
    std::fs::write(&md, NOTES).unwrap();
    let (view, cx) = open_window(cx, &home, vec![md]);
    let chat = chat(&view, cx);
    assert!(chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));
    cx.update(|window, cx| chat.update(cx, |c, cx| c.set_draft("half a thought", window, cx)));

    setup.update(cx, |s, cx| {
        s.connect_key(
            KeyChoice::OpenAi {
                key: Secret::new("sk-test-key"),
            },
            cx,
        )
    });
    wait_for(cx, "Pi to be connected", |cx| {
        setup.read_with(cx, |s, _| *s.state() == PiState::Ready)
    });
    assert_eq!(
        chat.read_with(cx, |c, _| c.agent().map(str::to_string))
            .as_deref(),
        Some("pi")
    );
    assert!(!chat.read_with(cx, |c, cx| c.needs_agent_setup(cx)));
    assert_eq!(
        chat.read_with(cx, |c, cx| c.composer.read(cx).value().to_string()),
        "half a thought"
    );
}

#[gpui::test]
fn an_untitled_tab_has_a_chat_that_follows_it_on_the_first_save(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let markdown = cx.update(|_, cx| {
        workspace::new_file_types(cx)
            .into_iter()
            .find(|k| k.extension == "md")
            .unwrap()
    });
    view.update_in(cx, |this, window, cx| {
        this.choose_new_file_type(markdown, window, cx)
    });
    cx.run_until_parked();
    let draft_dir = view.read_with(cx, |this, _| this.tab_draft_dir(0)).unwrap();
    let draft = canonical(&draft_dir.join("Untitled.md"));

    // The agent works in the draft's folder and edits the text as usual.
    let chat = chat(&view, cx);
    send(&chat, "where are you", cx);
    wait_idle(&chat, cx);
    let cwd = canonical(&draft_dir);
    assert!(
        agent_text(&chat, cx).contains(&format!("Working in {}.", cwd.display())),
        "{:?}",
        chat.read_with(cx, |chat, _| format!("{:?}", chat.items()))
    );
    // The person typed some notes first.
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|window, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.insert(NOTES, window, cx));
    });
    cx.run_until_parked();
    send(&chat, "add a summary heading", cx);
    wait_idle(&chat, cx);
    let text = editor_text(&view, cx);
    assert!(text.contains("## Summary"), "{text}");
    // The turn's save went to the draft, and the tab is still untitled.
    assert_eq!(std::fs::read_to_string(&draft).unwrap(), text);
    assert!(view.read_with(cx, |this, _| this.tab_untitled(0)));
    let session = session_of(&f, &draft, "fake");
    // The other agent has a chat of this file too.
    switch_to(&chat, "fake2", cx);
    send(&chat, "echo from the second agent", cx);
    wait_idle(&chat, cx);

    // The first save moves the text, the transcript and the history.
    let target = f.dir.path().join("summary.md");
    let task = view.update_in(cx, |this, window, cx| {
        this.save_active_untitled_to(Some(f.dir.path().join("summary")), window, cx)
    });
    wait_for(cx, "the save", |_| task.is_ready());
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    assert!(!draft_dir.exists());
    assert!(view.read_with(cx, |this, _| !this.tab_untitled(0)));
    let data = margin_agent::DataDir::new(&f.home);
    let target = canonical(&target);
    let record = ChatStore::new(&data).load(&target).unwrap().unwrap();
    // Both agents' chats moved, and the current agent is unchanged.
    assert_eq!(record.agent.as_deref(), Some("fake2"));
    assert!(format!("{:?}", record.chat("fake").unwrap().items).contains("add a summary heading"));
    assert!(
        format!("{:?}", record.chat("fake2").unwrap().items).contains("echo from the second agent")
    );
    assert!(ChatStore::new(&data).load(&draft).unwrap().is_none());
    assert_eq!(History::open(&data, &target).unwrap().entries().len(), 1);
    assert!(History::open(&data, &draft).unwrap().entries().is_empty());
    let items = chat.read_with(cx, |chat, _| format!("{:?}", chat.items()));
    assert!(items.contains("from the second agent"), "{items}");

    // The next prompt goes to the same session, which `session/load` brings back: the agent
    // still knows what was said before the save.
    assert_eq!(session_of(&f, &target, "fake"), session);
    switch_to(&chat, "fake", cx);
    send(&chat, "recall", cx);
    wait_idle(&chat, cx);
    assert!(
        agent_text(&chat, cx).contains("add a summary heading"),
        "{}",
        agent_text(&chat, cx)
    );
    assert_eq!(session_of(&f, &target, "fake"), session);

    // The agent works in the new folder from its next turn.
    send(&chat, "where are you", cx);
    wait_idle(&chat, cx);
    let folder = canonical(f.dir.path());
    let folder = folder.display().to_string();
    assert!(
        agent_text(&chat, cx).contains(&format!("Working in {folder}.")),
        "{}\n{:?}",
        agent_text(&chat, cx),
        chat.read_with(cx, |chat, _| format!("{:?}", chat.items()))
    );
}

/// Opens a new untitled Markdown tab and returns its draft folder.
fn new_default_draft(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> PathBuf {
    let markdown = cx.update(|_, cx| {
        workspace::new_file_types(cx)
            .into_iter()
            .find(|k| k.extension == "md")
            .unwrap()
    });
    let ix = view.read_with(cx, |this, _| this.tab_count());
    view.update_in(cx, |this, window, cx| {
        this.choose_new_file_type(markdown, window, cx)
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| this.tab_draft_dir(ix))
        .unwrap()
}

/// The person types `text` into the active text editor.
fn type_into_editor(view: &Entity<MarginWindow>, text: &str, cx: &mut VisualTestContext) {
    let editor = view
        .read_with(cx, |this, _| this.active_text_editor())
        .unwrap();
    cx.update(|window, cx| {
        let state = editor.read(cx).state().clone();
        state.update(cx, |state, cx| state.insert(text, window, cx));
    });
    cx.run_until_parked();
}

fn session_of(f: &Fixture, path: &Path, agent: &str) -> String {
    saved_record(f, path)
        .chat(agent)
        .and_then(|chat| chat.session_id.clone())
        .unwrap()
}

/// Files and folders under `root`, as paths relative to it, for "nothing else was written".
fn tree(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.path());
        for entry in entries {
            let path = entry.path();
            out.push(
                path.strip_prefix(root)
                    .unwrap()
                    .display()
                    .to_string()
                    .replace('\\', "/"),
            );
            if path.is_dir() {
                walk(&path, root, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out
}

#[gpui::test]
fn the_agent_saves_an_untitled_draft_and_its_session_goes_on(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    // The folder does not exist yet.
    let folder = f.dir.path().join("Notes");
    let target = folder.join("Weekly notes.md");
    let session = {
        let (view, cx) = open_window(cx, &f.home, vec![]);
        let draft_dir = new_default_draft(&view, cx);
        let draft = canonical(&draft_dir.join("Untitled.md"));
        let chat = chat(&view, cx);
        send(&chat, "echo before the save", cx);
        wait_idle(&chat, cx);
        let session = session_of(&f, &draft, "fake");
        // The person has unsaved edits when the agent saves.
        type_into_editor(&view, NOTES, cx);
        let typed = editor_text(&view, cx);

        // The agent sees the tool while the document is a draft.
        send(&chat, "probe", cx);
        wait_idle(&chat, cx);
        assert!(agent_text(&chat, cx).contains("save_draft"));

        send(
            &chat,
            &format!("save to {}", folder.join("Weekly notes").display()),
            cx,
        );
        wait_idle(&chat, cx);
        let reply = agent_text(&chat, cx);
        assert!(reply.contains("Saved the draft at"), "{reply}");

        // The file holds the editor's text, with its unsaved edits.
        assert_eq!(std::fs::read_to_string(&target).unwrap(), typed);
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_name(0)).as_deref(),
            Some("Weekly notes.md")
        );
        assert!(!view.read_with(cx, |this, _| this.tab_untitled(0)));
        assert!(!view.read_with(cx, |this, cx| this.tab_dirty(0, cx)));
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_path(0)),
            Some(target.clone())
        );
        // The draft folder is gone, and no copy is left anywhere else.
        assert!(!draft_dir.exists());
        assert_eq!(
            tree(f.dir.path())
                .into_iter()
                .filter(|p| !p.starts_with("home") && !p.starts_with("fake-state"))
                .collect::<Vec<_>>(),
            ["Notes", "Notes/Weekly notes.md"]
        );
        assert!(tree(&f.home.join("drafts")).is_empty());

        // The conversation is still in the chat, and the chat and its data are the saved file's.
        let shown = rows(&chat, cx);
        assert!(
            shown.iter().any(|r| r.contains("before the save")),
            "{shown:?}"
        );
        let data = margin_agent::DataDir::new(&f.home);
        assert!(ChatStore::new(&data).load(&draft).unwrap().is_none());
        assert_eq!(session_of(&f, &target, "fake"), session);
        assert_eq!(
            History::open(&data, &canonical(&target))
                .unwrap()
                .entries()
                .len(),
            0
        );

        // The agent answers from the same session, now working in the new folder.
        send(&chat, "recall", cx);
        wait_idle(&chat, cx);
        assert!(
            agent_text(&chat, cx).contains("echo before the save"),
            "{}",
            agent_text(&chat, cx)
        );
        send(&chat, "where are you", cx);
        wait_idle(&chat, cx);
        assert!(
            agent_text(&chat, cx)
                .contains(&format!("Working in {}.", canonical(&folder).display())),
            "{}",
            agent_text(&chat, cx)
        );
        assert_eq!(session_of(&f, &target, "fake"), session);
        // The saved file's chat no longer offers the tool.
        send(&chat, "probe", cx);
        wait_idle(&chat, cx);
        assert!(!agent_text(&chat, cx).ends_with("save_draft"));
        cx.update(|window, _| window.remove_window());
        session
    };

    // After Margin restarts the chat is the saved file's, and the session goes on.
    let (view, cx) = open_window(cx, &f.home, vec![]);
    assert_eq!(
        view.read_with(cx, |this, _| this.tab_path(0)),
        Some(target.clone())
    );
    let chat = chat(&view, cx);
    assert!(
        rows(&chat, cx)
            .iter()
            .any(|r| r.contains("before the save"))
    );
    send(&chat, "recall", cx);
    wait_idle(&chat, cx);
    let said = agent_text(&chat, cx);
    assert!(said.contains("echo before the save"), "{said}");
    send(&chat, "where are you", cx);
    wait_idle(&chat, cx);
    assert!(
        agent_text(&chat, cx).ends_with(&format!("Working in {}.", canonical(&folder).display())),
        "{}",
        agent_text(&chat, cx)
    );
    assert_eq!(session_of(&f, &target, "fake"), session);
}

#[gpui::test]
fn a_turn_that_saves_and_then_edits_keeps_its_edits_history_and_queue(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let folder = f.dir.path().join("Notes");
    let target = folder.join("Summary.md");
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let draft_dir = new_default_draft(&view, cx);
    let chat = chat(&view, cx);
    type_into_editor(&view, NOTES, cx);

    send(
        &chat,
        &format!("save to {} then edit", target.display()),
        cx,
    );
    // Messages sent while the turn runs wait in the queue.
    send(&chat, "echo first queued", cx);
    send(&chat, "echo second queued", cx);
    assert!(chat.read_with(cx, |chat, _| chat.is_running()));
    wait_for(cx, "the queued messages", |cx| {
        chat.read_with(cx, |chat, _| !chat.is_running())
            && agent_text(&chat, cx).contains("second queued")
    });
    let composer = chat.read_with(cx, |chat, cx| chat.composer().read(cx).value().to_string());
    assert_eq!(
        composer, "",
        "queued messages stay queued, not in the composer"
    );
    let said = agent_text(&chat, cx);
    assert!(
        said.contains("first queued") && said.contains("second queued"),
        "{said}"
    );

    // The edit is in the editor and the saved file, after the save in the same turn.
    let text = editor_text(&view, cx);
    assert!(text.contains("## Summary"), "{text}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), text);
    assert!(!draft_dir.exists());
    assert!(!view.read_with(cx, |this, cx| this.tab_dirty(0, cx)));

    // History: one step in the saved file, from the text as typed. Nothing under the draft.
    let data = margin_agent::DataDir::new(&f.home);
    let history = History::open(&data, &canonical(&target)).unwrap();
    assert_eq!(history.entries().len(), 1, "{:?}", history.entries());
    assert_eq!(
        history.mark(&history.entries()[0].id).unwrap(),
        NOTES.as_bytes()
    );
    assert!(!history.entries()[0].summary.contains("replaced"));

    // Undo of that turn works on the saved file.
    let entry = edited_entry(&chat, cx).unwrap();
    chat.update(cx, |chat, cx| chat.undo(Some(entry), cx));
    wait_for(cx, "the undo", |cx| {
        editor_text(&view, cx) == NOTES
            && chat
                .read_with(cx, |chat, cx| chat.history_entries(cx))
                .len()
                == 2
    });
    assert_eq!(std::fs::read(&target).unwrap(), NOTES.as_bytes());
}

#[gpui::test]
fn a_target_that_exists_leaves_the_draft_as_it_was(cx: &mut TestAppContext) {
    let f = Fixture::new();
    init(cx, &f.home);
    let taken = f.file("taken.md", "Somebody else's notes\n");
    let (view, cx) = open_window(cx, &f.home, vec![]);
    let draft_dir = new_default_draft(&view, cx);
    let chat = chat(&view, cx);
    type_into_editor(&view, NOTES, cx);
    let before = tree(f.dir.path());

    send(&chat, &format!("save to {}", taken.display()), cx);
    wait_idle(&chat, cx);
    let said = agent_text(&chat, cx);
    assert!(
        said.contains("Could not save") && said.contains("already exists"),
        "{said}"
    );
    assert_eq!(
        std::fs::read_to_string(&taken).unwrap(),
        "Somebody else's notes\n"
    );
    assert!(view.read_with(cx, |this, _| this.tab_untitled(0)));
    assert_eq!(
        view.read_with(cx, |this, _| this.tab_name(0)).as_deref(),
        Some("Untitled.md")
    );
    assert!(draft_dir.exists());
    // The turn's own save went to the draft, and nothing else changed on disk.
    assert_eq!(
        tree(f.dir.path())
            .into_iter()
            .filter(|p| !p.starts_with("home") && !p.contains("fake-state"))
            .collect::<Vec<_>>(),
        before
            .into_iter()
            .filter(|p| !p.starts_with("home") && !p.contains("fake-state"))
            .collect::<Vec<_>>()
    );

    // A relative path and another extension are refused with a reason, and the draft stays.
    send(&chat, "save to notes/plan.md", cx);
    wait_idle(&chat, cx);
    assert!(
        agent_text(&chat, cx).contains("not an absolute path"),
        "{}",
        agent_text(&chat, cx)
    );
    send(
        &chat,
        &format!("save to {}", f.dir.path().join("plan.txt").display()),
        cx,
    );
    wait_idle(&chat, cx);
    assert!(
        agent_text(&chat, cx).contains("has to end in .md"),
        "{}",
        agent_text(&chat, cx)
    );
    assert!(!f.dir.path().join("plan.txt").exists());
    assert!(view.read_with(cx, |this, _| this.tab_untitled(0)));
}
