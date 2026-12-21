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
