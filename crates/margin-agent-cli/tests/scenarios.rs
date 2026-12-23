//! The T3a acceptance scenarios, run against the real CLI and the fake agent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use margin_agent::DataDir;
use margin_agent::history::{Author, EntryKind, History};
use serde_json::Value;

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn data(&self) -> DataDir {
        DataDir::new(self.path("data"))
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.path(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    /// Run the CLI with `args` in the temp folder and return its JSON lines.
    fn cli(&self, args: &[&str]) -> Vec<Value> {
        let out = Command::new(env!("CARGO_BIN_EXE_margin-agent-cli"))
            .args(args)
            .current_dir(self.dir.path())
            .env("MARGIN_DATA_DIR", self.path("data"))
            .env("MARGIN_FAKE_AGENT_STATE", self.path("fake-state"))
            .env("MARGIN_FAKE_AGENT", env!("CARGO_BIN_EXE_margin-fake-agent"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(
            out.status.success(),
            "cli {args:?} failed\nstdout:\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    fn history(&self, file: &Path) -> History {
        History::open(&self.data(), &file.canonicalize().unwrap()).unwrap()
    }
}

fn of_type<'a>(events: &'a [Value], ty: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == ty).collect()
}

fn agent_text(events: &[Value]) -> String {
    of_type(events, "agent_message")
        .iter()
        .filter_map(|e| e["text"].as_str())
        .collect()
}

fn turn(events: &[Value]) -> &Value {
    of_type(events, "turn").into_iter().next().unwrap()
}

const NOTES: &str = "# Notes\nSome text.\n";

#[test]
fn agent_edit_arrives_through_mcp_and_is_saved_with_one_history_entry() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "add a summary heading",
    ]);
    let t = turn(&events);
    assert_eq!(t["stop_reason"], "end_turn");
    assert_eq!(t["changed"], true);
    assert_eq!(t["saves"], 1);
    assert_eq!(
        t["tools"],
        serde_json::json!(["read_document", "insert_text"])
    );
    let text = std::fs::read_to_string(&notes).unwrap();
    assert_eq!(
        text,
        "# Notes\n\n## Summary\n\nA short summary.\n\nSome text.\n"
    );
    let history = env.history(&notes);
    assert_eq!(history.entries().len(), 1);
    assert!(history.entries()[0].is_agent());
    assert_eq!(history.entries()[0].summary, "add a summary heading");
    assert_eq!(
        history.mark(&history.entries()[0].id).unwrap(),
        NOTES.as_bytes()
    );
}

#[test]
fn undo_restores_the_snapshot_bytes_and_records_an_undo_entry() {
    let env = Env::new();
    // Odd bytes on purpose: no trailing newline, a non-ASCII character, CRLF.
    let original = "# Notes\r\nCafé\r\nlast line";
    let notes = env.write("notes.md", original);
    env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "add a summary heading",
    ]);
    assert_ne!(std::fs::read(&notes).unwrap(), original.as_bytes());

    env.cli(&["--file", "notes.md", "--undo"]);
    assert_eq!(std::fs::read(&notes).unwrap(), original.as_bytes());
    let history = env.history(&notes);
    let entries = history.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].by, Author::Person);
    assert_eq!(
        entries[1].kind,
        EntryKind::Undo {
            undoes: entries[0].id.clone()
        }
    );
    // Nothing left to undo.
    let out = Command::new(env!("CARGO_BIN_EXE_margin-agent-cli"))
        .args(["--file", "notes.md", "--undo"])
        .current_dir(env.dir.path())
        .env("MARGIN_DATA_DIR", env.path("data"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("nothing to undo"));
}

#[test]
fn fs_write_to_the_open_file_edits_the_document_and_saves_once() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    let events = env.cli(&[
        "--json", "--agent", "fake", "--file", "notes.md", "fs-write",
    ]);
    let changes = of_type(&events, "document_changed");
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| c["change"]["via"] == "fs_write"));
    assert_eq!(of_type(&events, "saved").len(), 1);
    assert_eq!(turn(&events)["saves"], 1);
    let text = agent_text(&events);
    assert!(
        text.contains("Disk unchanged during the turn: true"),
        "{text}"
    );
    assert!(text.contains("Write elsewhere allowed: false"), "{text}");
    assert!(!env.path("fake-agent-elsewhere.txt").exists());
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        format!(
            "{NOTES}Written through fs/write_text_file (1).\nWritten through fs/write_text_file (2).\n"
        )
    );
    assert_eq!(env.history(&notes).entries().len(), 1);
}

#[test]
fn shell_change_during_a_turn_is_picked_up_and_recorded_in_that_turn() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    let events = env.cli(&["--json", "--agent", "fake", "--file", "notes.md", "shell"]);
    let t = turn(&events);
    assert_eq!(t["external_reload"], true);
    assert_eq!(t["changed"], true);
    // The disk already holds the new text, so Margin does not write again.
    assert_eq!(t["saves"], 0);
    assert_eq!(
        of_type(&events, "document_changed")[0]["change"]["via"],
        "external_reload"
    );
    let expected = format!("{NOTES}Appended by the shell.\n");
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), expected);
    let history = env.history(&notes);
    assert_eq!(history.entries().len(), 1);
    assert_eq!(history.entries()[0].summary, "shell");
    assert_eq!(
        history.mark(&history.entries()[0].id).unwrap(),
        NOTES.as_bytes()
    );

    // And it can be undone like any other turn.
    env.cli(&["--file", "notes.md", "--undo"]);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), NOTES);
}

#[test]
fn two_files_get_their_own_sessions_and_mcp_servers() {
    let env = Env::new();
    env.write("a.md", "Alpha doc\n");
    env.write("b.md", "Beta doc\n");
    let events = env.cli(&[
        "--json", "--agent", "fake", "--file", "a.md", "--file", "b.md", "probe",
    ]);
    let sessions = of_type(&events, "session");
    assert_eq!(sessions.len(), 2);
    assert_ne!(sessions[0]["session_id"], sessions[1]["session_id"]);
    // Split the agent's replies per turn; turns run a.md, then b.md.
    let mut replies = Vec::new();
    let mut current = String::new();
    for e in &events {
        match e["type"].as_str() {
            Some("agent_message") => current.push_str(e["text"].as_str().unwrap_or("")),
            Some("turn") => replies.push((e["file"].clone(), std::mem::take(&mut current))),
            _ => {}
        }
    }
    assert_eq!(replies.len(), 2);
    let (a_file, a_reply) = &replies[0];
    let (b_file, b_reply) = &replies[1];
    assert!(a_file.as_str().unwrap().ends_with("a.md"));
    assert!(b_file.as_str().unwrap().ends_with("b.md"));
    // Each session was given one MCP server, whose tools read only its own document.
    for reply in [a_reply, b_reply] {
        assert!(reply.contains("MCP servers: 1."), "{reply}");
        assert!(reply.contains("Doc arguments visible: false"), "{reply}");
    }
    assert!(
        a_reply.contains("Document starts with: 1\tAlpha doc"),
        "{a_reply}"
    );
    assert!(
        b_reply.contains("Document starts with: 1\tBeta doc"),
        "{b_reply}"
    );
}

#[test]
fn saved_chat_is_restored_and_the_session_continues() {
    let env = Env::new();
    env.write("notes.md", NOTES);
    let first = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "add a summary heading",
    ]);
    let session_id = of_type(&first, "session")[0]["session_id"].clone();

    // Reopen without a prompt: the transcript comes back, the session resumes.
    let reopened = env.cli(&["--json", "--file", "notes.md"]);
    let session = of_type(&reopened, "session")[0];
    assert_eq!(session["session_id"], session_id);
    assert_eq!(session["agent"], "fake");
    assert!(
        session["start"]
            .as_str()
            .unwrap()
            .starts_with("resumed session"),
        "{session}"
    );
    let transcript = of_type(&reopened, "transcript")[0];
    let items = transcript["items"].as_array().unwrap();
    assert_eq!(
        items[0],
        serde_json::json!({"type": "user", "text": "add a summary heading"})
    );
    assert!(
        items
            .iter()
            .any(|i| i["type"] == "agent" && i["text"] == "Added a summary heading.")
    );
    assert!(items.iter().any(|i| i["type"] == "edited"));

    // The agent remembers the earlier turn.
    let next = env.cli(&["--json", "--file", "notes.md", "recall"]);
    assert_eq!(of_type(&next, "session")[0]["session_id"], session_id);
    assert!(agent_text(&next).contains("add a summary heading"));

    // --new starts a fresh session but keeps the transcript.
    let fresh = env.cli(&["--json", "--new", "--file", "notes.md"]);
    let s = of_type(&fresh, "session")[0];
    assert_ne!(s["session_id"], session_id);
    assert_eq!(s["start"], "new session");
    let items = of_type(&fresh, "transcript")[0]["items"]
        .as_array()
        .unwrap()
        .len();
    assert!(items >= 6, "{items}");
}

#[test]
fn permission_requests_follow_the_policy() {
    let env = Env::new();
    env.write("notes.md", NOTES);
    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "permission",
    ]);
    let decided = of_type(&events, "permission_decided");
    assert_eq!(decided[0]["title"], "rm -rf build");
    assert_eq!(decided[0]["allowed"], false);
    assert!(agent_text(&events).contains("Permission answer: reject."));
}

#[test]
fn model_selection_and_cancel() {
    let env = Env::new();
    env.write("notes.md", NOTES);
    let events = env.cli(&["--json", "--agent", "fake", "--file", "notes.md"]);
    let models = &of_type(&events, "session")[0]["models"];
    assert_eq!(models["current"], "fake-fast");
    assert_eq!(models["options"].as_array().unwrap().len(), 2);

    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "--model",
        "fake-smart",
        "which model",
    ]);
    assert_eq!(of_type(&events, "model")[0]["current"], "Fake smart");
    assert!(agent_text(&events).contains("fake-smart"));

    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "--cancel-after",
        "300",
        "slow",
    ]);
    assert_eq!(turn(&events)["stop_reason"], "cancelled");
}

#[test]
fn fs_write_through_an_alias_path_still_hits_the_document() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    // On macOS the temp folder is under /var, a symlink to /private/var.
    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "fs-write alias",
    ]);
    assert_eq!(of_type(&events, "document_changed").len(), 2);
    assert_eq!(turn(&events)["saves"], 1);
    assert!(std::fs::read_to_string(&notes).unwrap().contains("(2)"));
}

#[test]
fn shell_and_mcp_edits_in_one_turn_keep_the_disk_version_in_history() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    let events = env.cli(&["--json", "--agent", "fake", "--file", "notes.md", "mixed"]);
    let t = turn(&events);
    assert_eq!(t["external_conflict"], true);
    assert_eq!(t["saves"], 1);
    // Margin's document wins on disk...
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        format!("Inserted through MCP.\n{NOTES}")
    );
    // ...and the shell's version is kept in history.
    let history = env.history(&notes);
    let kept = history
        .entries()
        .iter()
        .find(|e| e.summary.starts_with("Version on disk"))
        .unwrap();
    assert_eq!(
        history.mark(&kept.id).unwrap(),
        format!("{NOTES}Appended by the shell.\n").as_bytes()
    );
}

#[test]
fn undo_is_refused_when_the_file_changed_after_the_turn() {
    let env = Env::new();
    let notes = env.write("notes.md", NOTES);
    env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "add a summary heading",
    ]);
    let mut text = std::fs::read_to_string(&notes).unwrap();
    text.push_str("Typed by the person.\n");
    std::fs::write(&notes, &text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_margin-agent-cli"))
        .args(["--file", "notes.md", "--undo"])
        .current_dir(env.dir.path())
        .env("MARGIN_DATA_DIR", env.path("data"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("changed after"));
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), text);
}

/// A `FileChat` against the fake agent with steering on, in this process.
mod steering {
    use std::sync::Arc;
    use std::time::Duration;

    use margin_agent::chat_store::TranscriptItem;
    use margin_agent::client::{AgentPool, SteerOutcome};
    use margin_agent::mcp::ShimCommand;
    use margin_agent::policy::AutoPolicy;
    use margin_agent::registry::{AgentSpec, Launch, Registry};
    use margin_agent::{FileChat, FileChatOptions, MemoryDocument, SessionEvent};

    use super::{Env, NOTES};

    async fn open(env: &Env, file: &str, mode: &str) -> FileChat {
        let mut registry = Registry::default();
        registry.add(AgentSpec {
            id: "fake".into(),
            name: "Fake".into(),
            launches: vec![Launch {
                command: env!("CARGO_BIN_EXE_margin-fake-agent").into(),
                args: Vec::new(),
                requires: Vec::new(),
            }],
            env: [
                ("MARGIN_FAKE_AGENT_STEERING".to_string(), mode.to_string()),
                (
                    "MARGIN_FAKE_AGENT_STATE".to_string(),
                    env.path("fake-state").to_string_lossy().into_owned(),
                ),
            ]
            .into(),
            multi_session: true,
            mcp_env: false,
        });
        let pool = AgentPool::new(registry, Arc::new(AutoPolicy));
        let conn = pool.connect("fake").await.unwrap();
        let options = FileChatOptions::new(
            env.data(),
            ShimCommand::new(
                env!("CARGO_BIN_EXE_margin-agent-cli"),
                vec!["mcp-shim".into()],
            ),
        );
        let path = env.path(file);
        let doc = Arc::new(MemoryDocument::new(std::fs::read_to_string(&path).unwrap()));
        FileChat::open(conn, &path, doc, &options).await.unwrap()
    }

    #[tokio::test]
    async fn a_steered_message_is_in_the_saved_transcript_once_and_in_order() {
        let env = Env::new();
        env.write("notes.md", NOTES);
        let mut chat = open(&env, "notes.md", "on").await;
        let steerer = chat.steerer();
        assert!(steerer.supported());

        let mut events = Vec::new();
        let (outcome, steered) = tokio::join!(
            chat.prompt("slow please", |e| events.push(e.clone())),
            async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                steerer.steer("also mention cheese", None, &[]).await
            }
        );
        assert_eq!(steered, SteerOutcome::Delivered);
        let outcome = outcome.unwrap();
        assert_eq!(outcome.stop_reason, "end_turn");
        assert_eq!(outcome.saves, 0);

        let steered_events = events
            .iter()
            .filter(|e| matches!(e, SessionEvent::UserSteered { .. }))
            .count();
        assert_eq!(steered_events, 1);
        let shown: Vec<(String, String)> = chat
            .transcript()
            .current()
            .unwrap()
            .items
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::User { text, .. } => Some(("user".to_string(), text.clone())),
                TranscriptItem::Agent { text } => Some(("agent".to_string(), text.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                ("user".into(), "slow please".into()),
                ("agent".into(), "Working on it. ".into()),
                ("user".into(), "also mention cheese".into()),
                (
                    "agent".into(),
                    "Done waiting. Steered: also mention cheese".into()
                ),
            ]
        );
        // The saved file holds the same transcript.
        let saved = margin_agent::chat_store::ChatStore::new(&env.data())
            .load(chat.path())
            .unwrap()
            .unwrap();
        assert_eq!(&saved, chat.transcript());
    }

    #[tokio::test]
    async fn a_steered_edit_is_one_history_step_saved_once_at_the_end_of_the_turn() {
        let env = Env::new();
        let notes = env.write("notes.md", NOTES);
        let mut chat = open(&env, "notes.md", "on").await;
        let steerer = chat.steerer();

        let disk_when_answered = notes.clone();
        let (outcome, (steered, disk)) = tokio::join!(chat.prompt("slow please", |_| {}), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let steered = steerer.steer("edit the file", None, &[]).await;
            (
                steered,
                std::fs::read_to_string(disk_when_answered).unwrap(),
            )
        });
        assert_eq!(steered, SteerOutcome::Delivered);
        // Margin saves when the prompt answers, not when the steered message was answered.
        assert_eq!(disk, NOTES);
        let outcome = outcome.unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.saves, 1);
        assert!(
            std::fs::read_to_string(&notes)
                .unwrap()
                .contains("## Summary")
        );

        let history = env.history(&notes);
        assert_eq!(history.entries().len(), 1);
        assert_eq!(history.entries()[0].summary, "slow please");

        drop(chat);
        env.cli(&["--file", "notes.md", "--undo"]);
        assert_eq!(std::fs::read(&notes).unwrap(), NOTES.as_bytes());
    }

    #[tokio::test]
    async fn work_after_the_prompt_is_saved_in_arrival_order_before_the_next_question() {
        let env = Env::new();
        env.write("notes.md", NOTES);
        let mut chat = open(&env, "notes.md", "").await;
        chat.prompt("later please", |_| {}).await.unwrap();

        let first = chat.next_unprompted().await.unwrap();
        let mut events = Vec::new();
        let outcome = chat
            .run_unprompted(first, Duration::from_millis(700), |e| {
                events.push(e.clone())
            })
            .await
            .unwrap();
        assert_eq!(outcome.stop_reason, "end_turn");
        assert!(!outcome.changed);
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SessionEvent::ToolCallUpdate { .. }))
        );

        chat.prompt("echo hi", |_| {}).await.unwrap();
        let saved = margin_agent::chat_store::ChatStore::new(&env.data())
            .load(chat.path())
            .unwrap()
            .unwrap();
        assert_eq!(&saved, chat.transcript());
        let shown: Vec<String> = saved
            .current()
            .unwrap()
            .items
            .iter()
            .map(|item| match item {
                TranscriptItem::User { text, .. } => format!("user: {text}"),
                TranscriptItem::Agent { text } => format!("agent: {text}"),
                TranscriptItem::ToolCall { title, .. } => format!("tool: {title}"),
                TranscriptItem::Thought { .. } => "thought".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            shown,
            [
                "user: later please",
                "agent: Working on it in the background.Background work done.",
                "tool: Background command",
                "user: echo hi",
                "thought",
                "agent: You sent: echo hi",
            ]
        );
    }

    #[tokio::test]
    async fn without_a_running_turn_the_agent_answers_prompt_required() {
        let env = Env::new();
        env.write("notes.md", NOTES);
        let chat = open(&env, "notes.md", "on").await;
        let outcome = chat.steerer().steer("hello", None, &[]).await;
        assert_eq!(outcome, SteerOutcome::NotRunning);
    }

    #[tokio::test]
    async fn an_agent_that_does_not_advertise_steering_is_not_asked() {
        let env = Env::new();
        env.write("notes.md", NOTES);
        let mut chat = open(&env, "notes.md", "").await;
        let steerer = chat.steerer();
        assert!(!steerer.supported());
        assert_eq!(
            steerer.steer("hello", None, &[]).await,
            SteerOutcome::NotRunning
        );
        let outcome = chat.prompt("echo hi", |_| {}).await.unwrap();
        assert_eq!(outcome.stop_reason, "end_turn");
    }
}

#[test]
fn a_file_moved_during_the_turn_is_not_created_again() {
    let env = Env::new();
    env.write("notes.md", NOTES);
    let events = env.cli(&[
        "--json",
        "--agent",
        "fake",
        "--file",
        "notes.md",
        "move-away",
    ]);
    assert!(!env.path("notes.md").exists());
    assert_eq!(
        std::fs::read_to_string(env.path("renamed-away.md")).unwrap(),
        NOTES
    );
    assert!(of_type(&events, "saved").is_empty());
    assert!(of_type(&events, "notice").iter().any(|n| {
        n["text"]
            .as_str()
            .is_some_and(|t| t.contains("did not save it"))
    }));
}

/// The agent saves an untitled draft through `save_draft`, in this process.
mod saving_a_draft {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use margin_agent::chat_store::ChatStore;
    use margin_agent::client::AgentPool;
    use margin_agent::draft::DraftSaver;
    use margin_agent::file_chat::SessionStart;
    use margin_agent::history::History;
    use margin_agent::mcp::ShimCommand;
    use margin_agent::policy::{AutoPolicy, canonical};
    use margin_agent::registry::{AgentSpec, Launch, Registry};
    use margin_agent::{FileChat, FileChatOptions, MemoryDocument, TextBuffer};

    use super::Env;

    /// What the app does: writes the editor's text to the new path.
    struct WritesTheText {
        doc: Arc<MemoryDocument>,
        saved: Mutex<Option<PathBuf>>,
    }

    impl DraftSaver for WritesTheText {
        fn saved_at(&self) -> Option<PathBuf> {
            self.saved.lock().unwrap().clone()
        }

        fn save(&self, path: &str) -> Result<PathBuf, String> {
            let path = PathBuf::from(path);
            if path.exists() {
                return Err("already exists".into());
            }
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&path, self.doc.text()).map_err(|e| e.to_string())?;
            self.doc.saved();
            *self.saved.lock().unwrap() = Some(path.clone());
            Ok(path)
        }
    }

    fn pool(env: &Env) -> AgentPool {
        let mut registry = Registry::default();
        registry.add(AgentSpec {
            id: "fake".into(),
            name: "Fake".into(),
            launches: vec![Launch {
                command: env!("CARGO_BIN_EXE_margin-fake-agent").into(),
                args: Vec::new(),
                requires: Vec::new(),
            }],
            env: [(
                "MARGIN_FAKE_AGENT_STATE".to_string(),
                env.path("fake-state").to_string_lossy().into_owned(),
            )]
            .into(),
            multi_session: true,
            mcp_env: false,
        });
        AgentPool::new(registry, Arc::new(AutoPolicy))
    }

    fn options_for(env: &Env) -> FileChatOptions {
        FileChatOptions::new(
            env.data(),
            ShimCommand::new(
                env!("CARGO_BIN_EXE_margin-agent-cli"),
                vec!["mcp-shim".into()],
            ),
        )
    }

    #[tokio::test]
    async fn the_chat_follows_the_saved_file_and_keeps_its_session() {
        let env = Env::new();
        let pool = pool(&env);
        let draft_dir = env.path("drafts/abc");
        std::fs::create_dir_all(&draft_dir).unwrap();
        let draft = draft_dir.join("Untitled.md");
        // The person typed this; nothing is on disk, as for a text draft.
        let typed = "# Weekly notes\nBuy oat milk.\n";
        let doc = Arc::new(MemoryDocument::new(typed));
        let saver = Arc::new(WritesTheText {
            doc: doc.clone(),
            saved: Mutex::new(None),
        });
        let mut options = options_for(&env);
        options.draft = Some(saver.clone());
        let mut chat = FileChat::open(
            pool.connect("fake").await.unwrap(),
            &draft,
            doc.clone(),
            &options,
        )
        .await
        .unwrap();
        let session = chat.session_id().to_string();
        chat.prompt("echo before the save", |_| {}).await.unwrap();

        // One turn saves into a folder that does not exist yet, then edits the text.
        let target = env.path("Notes/Weekly notes.md");
        let outcome = chat
            .prompt(&format!("save to {} then edit", target.display()), |_| {})
            .await
            .unwrap();
        assert_eq!(outcome.stop_reason, "end_turn");
        let target = canonical(&target);
        assert_eq!(chat.path(), target);
        let text = std::fs::read_to_string(&target).unwrap();
        assert_eq!(text, doc.text());
        assert!(text.contains("## Summary"), "{text}");
        assert!(!draft.exists());

        // The turn's edit is one step in the saved file's history, from the text as typed.
        let history = History::open(&env.data(), &target).unwrap();
        assert_eq!(history.entries().len(), 1, "{:?}", history.entries());
        assert_eq!(
            history.mark(&history.entries()[0].id).unwrap(),
            typed.as_bytes()
        );
        // Nothing is left under the draft's name, and the record moved.
        let canon_draft = canonical(&draft);
        assert!(
            History::open(&env.data(), &canon_draft)
                .unwrap()
                .entries()
                .is_empty()
        );
        let store = ChatStore::new(&env.data());
        assert!(store.load(&canon_draft).unwrap().is_none());
        let record = store.load(&target).unwrap().unwrap();
        assert!(format!("{:?}", record.chat("fake").unwrap().items).contains("before the save"));
        assert_eq!(
            record.chat("fake").unwrap().session_id.as_deref(),
            Some(session.as_str())
        );

        // A second call says where the file is, and writes nothing.
        let again = chat
            .prompt(
                &format!("save to {}", env.path("other.md").display()),
                |_| {},
            )
            .await
            .unwrap();
        assert!(!env.path("other.md").exists());
        let _ = again;
        drop(chat);

        // A new chat on the saved file resumes the same session in the new folder.
        let mut options = options_for(&env);
        options.draft = None;
        let doc = Arc::new(MemoryDocument::new(text));
        let mut reopened =
            FileChat::open(pool.connect("fake").await.unwrap(), &target, doc, &options)
                .await
                .unwrap();
        assert_eq!(reopened.session_id(), session);
        assert!(matches!(reopened.start(), SessionStart::Loaded { .. }));
        let mut said = String::new();
        reopened
            .prompt("where are you", |e| {
                if let margin_agent::SessionEvent::AgentMessage { text } = e {
                    said.push_str(text);
                }
            })
            .await
            .unwrap();
        assert!(
            said.contains(&format!(
                "Working in {}.",
                target.parent().unwrap().display()
            )),
            "{said}"
        );
    }
}
