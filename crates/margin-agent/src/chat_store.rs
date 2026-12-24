//! Chat persistence: the transcript and the ACP session id per file, so
//! reopening a file shows the same chat and can resume the session.
//!
//! One JSON file per document under `chats/<path key>.json`. The file holds one chat per agent
//! (its session id, model and messages) and the id of the agent whose chat shows. Files from
//! before that held one chat for all agents; `ChatStore::load` splits them and keeps the old
//! bytes in `<path key>.v1.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::data_dir::{DataDir, path_key, write_atomic};
use crate::events::{PlanItem, SessionEvent, ToolStatus};

/// One item in a chat transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum TranscriptItem {
    User {
        text: String,
        /// The label of the context that went with the prompt, for example
        /// `Lines 14–18`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
        /// The part of an earlier message the question is about. Older transcripts have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote: Option<String>,
        /// Files and images the person attached. Older transcripts have none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// Who sent the message when it came from outside the window, for example `claude`
        /// through the CLI. Messages the person types have none, and neither do older transcripts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender: Option<String>,
    },
    Agent {
        text: String,
    },
    Thought {
        text: String,
    },
    ToolCall {
        id: String,
        title: String,
        kind: String,
        status: ToolStatus,
        /// The call's input as text. Older transcripts have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        /// The call's output as text. Older transcripts have none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    Plan {
        entries: Vec<PlanItem>,
    },
    /// The Edited card: a history entry this chat produced.
    Edited {
        entry_id: String,
        summary: String,
        bytes: usize,
    },
    Notice {
        text: String,
    },
}

/// The record format this build writes. Version 1 had one `items` list and one `session_id`.
pub const RECORD_VERSION: u32 = 2;

/// The agent id that holds the chat of a version 1 record that named no agent.
pub const UNKNOWN_AGENT: &str = "unknown";

/// The line that follows messages the agent cannot load again: its session is gone or was never
/// kept, so its next answer comes from a new session.
pub const LOST_SESSION_TEXT: &str = "The agent does not have the messages above.";

/// What an old record wrote for "the person gave the chat to another agent".
const SWITCHED_PREFIX: &str = "Switched to ";

/// One agent's chat about a file: its session, its model and its messages.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentChat {
    /// The ACP session id, for `session/load`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The model the person picked, by its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub items: Vec<TranscriptItem>,
}

/// A file's saved chats: one per agent, and which agent shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatRecord {
    #[serde(default = "record_version")]
    pub version: u32,
    pub path: PathBuf,
    /// Registry id of the agent whose chat shows.
    pub agent: Option<String>,
    /// The chats by agent id.
    #[serde(default)]
    pub chats: BTreeMap<String, AgentChat>,
}

fn record_version() -> u32 {
    RECORD_VERSION
}

impl Default for ChatRecord {
    fn default() -> Self {
        Self {
            version: RECORD_VERSION,
            path: PathBuf::new(),
            agent: None,
            chats: BTreeMap::new(),
        }
    }
}

impl ChatRecord {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            ..Self::default()
        }
    }

    /// The chat of agent `agent`, if it has one.
    pub fn chat(&self, agent: &str) -> Option<&AgentChat> {
        self.chats.get(agent)
    }

    /// The chat of agent `agent`, created empty when it has none.
    pub fn chat_mut(&mut self, agent: &str) -> &mut AgentChat {
        self.chats.entry(agent.to_string()).or_default()
    }

    /// The chat of the current agent.
    pub fn current(&self) -> Option<&AgentChat> {
        self.chat(self.agent.as_deref()?)
    }

    /// The chat of the current agent, created when there is a current agent without one.
    pub fn current_mut(&mut self) -> Option<&mut AgentChat> {
        let agent = self.agent.clone()?;
        Some(self.chat_mut(&agent))
    }

    /// Give the chat of a version 1 record that named no agent to `agent`. A chat that `agent`
    /// already has stays; the unnamed one goes in front of it.
    pub fn adopt_unknown(&mut self, agent: &str) {
        if agent == UNKNOWN_AGENT {
            return;
        }
        let Some(unknown) = self.chats.remove(UNKNOWN_AGENT) else {
            return;
        };
        let chat = self.chat_mut(agent);
        let own = std::mem::take(&mut chat.items);
        chat.items = unknown.items;
        chat.items.extend(own);
        chat.session_id = chat.session_id.take().or(unknown.session_id);
        chat.model = chat.model.take().or(unknown.model);
    }
}

impl AgentChat {
    /// Add the person's prompt.
    pub fn push_user(&mut self, text: &str) {
        self.push_user_with_context(text, None);
    }

    /// Add the person's prompt and the label of the context sent with it.
    pub fn push_user_with_context(&mut self, text: &str, context: Option<&str>) {
        self.push_user_with_attachments(text, context, None, &[]);
    }

    /// Add the person's prompt, its context label, its quote and its attachments.
    pub fn push_user_with_attachments(
        &mut self,
        text: &str,
        context: Option<&str>,
        quote: Option<&str>,
        attachments: &[Attachment],
    ) {
        self.push_user_from(text, context, quote, attachments, None);
    }

    /// Add a prompt with the name of the outside sender that wrote it, if any.
    pub fn push_user_from(
        &mut self,
        text: &str,
        context: Option<&str>,
        quote: Option<&str>,
        attachments: &[Attachment],
        sender: Option<&str>,
    ) {
        self.items.push(TranscriptItem::User {
            text: text.into(),
            context: context.map(str::to_string),
            quote: quote.map(str::to_string),
            attachments: attachments.to_vec(),
            sender: sender.map(str::to_string),
        });
    }

    /// Fold an event into the transcript. Message and thought chunks join the
    /// previous item of the same kind; tool call updates change their call.
    pub fn apply(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserSteered {
                text,
                context,
                quote,
                attachments,
                sender,
            } => self.push_user_from(
                text,
                context.as_deref(),
                quote.as_deref(),
                attachments,
                sender.as_deref(),
            ),
            SessionEvent::AgentMessage { text } => {
                if let Some(TranscriptItem::Agent { text: last }) = self.items.last_mut() {
                    last.push_str(text);
                } else {
                    self.items
                        .push(TranscriptItem::Agent { text: text.clone() });
                }
            }
            SessionEvent::AgentThought { text } => {
                if let Some(TranscriptItem::Thought { text: last }) = self.items.last_mut() {
                    last.push_str(text);
                } else {
                    self.items
                        .push(TranscriptItem::Thought { text: text.clone() });
                }
            }
            SessionEvent::ToolCall {
                id,
                title,
                kind,
                status,
                input,
                output,
            } => self.items.push(TranscriptItem::ToolCall {
                id: id.clone(),
                title: title.clone(),
                kind: kind.clone(),
                status: *status,
                input: input.clone(),
                output: output.clone(),
            }),
            SessionEvent::ToolCallUpdate {
                id,
                title,
                status,
                kind,
                input,
                output,
            } => {
                for item in self.items.iter_mut().rev() {
                    if let TranscriptItem::ToolCall {
                        id: item_id,
                        title: item_title,
                        status: item_status,
                        kind: item_kind,
                        input: item_input,
                        output: item_output,
                    } = item
                        && item_id == id
                    {
                        if let Some(t) = title {
                            *item_title = t.clone();
                        }
                        if let Some(s) = status {
                            *item_status = *s;
                        }
                        if let Some(k) = kind {
                            *item_kind = k.clone();
                        }
                        if input.is_some() {
                            *item_input = input.clone();
                        }
                        if output.is_some() {
                            *item_output = output.clone();
                        }
                        break;
                    }
                }
            }
            SessionEvent::Plan { entries } => {
                if let Some(TranscriptItem::Plan { entries: last }) = self.items.last_mut() {
                    *last = entries.clone();
                } else {
                    self.items.push(TranscriptItem::Plan {
                        entries: entries.clone(),
                    });
                }
            }
            SessionEvent::HistoryRecorded { entry } => self.items.push(TranscriptItem::Edited {
                entry_id: entry.id.clone(),
                summary: entry.summary.clone(),
                bytes: entry.bytes_after,
            }),
            SessionEvent::Notice { text } => self
                .items
                .push(TranscriptItem::Notice { text: text.clone() }),
            SessionEvent::ExternalChangeConflict => self.items.push(TranscriptItem::Notice {
                text: "The file also changed on disk during the turn. Margin kept its own version."
                    .into(),
            }),
            _ => {}
        }
    }
}

/// A file or image the person attached to a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// What the chip and the message show: the file name, or "Screenshot".
    pub name: String,
    /// The file. A pasted image lives in Margin's data folder, under the chat's
    /// attachments folder, so a restored transcript still finds it.
    pub path: PathBuf,
    /// The image's MIME type, such as `image/png`; `None` for other files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

impl Attachment {
    /// An attachment for a file on disk; images are recognised by extension.
    pub fn file(path: &Path) -> Self {
        Self {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            path: path.to_path_buf(),
            image: image_mime(path).map(str::to_string),
        }
    }
}

/// The MIME type of an image file, from its extension.
pub fn image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        // core-names: allow chat attachment image formats
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        // core-names: end
        _ => return None,
    })
}

/// The folder for a chat's pasted images, under Margin's data folder.
pub fn attachments_dir(data: &DataDir, path: &Path) -> PathBuf {
    data.root().join("attachments").join(path_key(path))
}

/// Reads and writes saved chats.
#[derive(Debug, Clone)]
pub struct ChatStore {
    data: DataDir,
    dir: PathBuf,
}

impl ChatStore {
    pub fn new(data: &DataDir) -> Self {
        Self {
            data: data.clone(),
            dir: data.chats_dir(),
        }
    }

    fn file(&self, path: &Path) -> PathBuf {
        // core-names: allow the core's own chat file names
        self.dir.join(format!("{}.json", path_key(path)))
        // core-names: end
    }

    /// Where the bytes of a version 1 file are kept once it is migrated.
    fn v1_copy(&self, path: &Path) -> PathBuf {
        // core-names: allow the core's own chat file names
        self.dir.join(format!("{}.v1.json", path_key(path)))
        // core-names: end
    }

    /// The saved chat of `path`, or `None` when there is none. A version 1 file (one chat for
    /// the file, with "Switched to" lines) is split into one chat per agent in memory; its
    /// bytes are copied to `<key>.v1.json` first, if that copy does not exist yet, and the file
    /// itself is rewritten at the next save.
    pub fn load(&self, path: &Path) -> anyhow::Result<Option<ChatRecord>> {
        let bytes = match std::fs::read(self.file(path)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes)?;
        if value.get("chats").is_some() {
            return Ok(Some(serde_json::from_value(value)?));
        }
        let old: RecordV1 = serde_json::from_value(value)?;
        let copy = self.v1_copy(path);
        if !copy.exists() {
            write_atomic(&copy, &bytes)?;
        }
        let registry = crate::registry::Registry::load(&self.data.agents_config())
            .map_err(|e| log::warn!("cannot read the agent list to migrate a chat: {e:#}"))
            .unwrap_or_default();
        let history = crate::history::History::open(&self.data, path)
            .map_err(|e| log::warn!("cannot read the history to migrate a chat: {e:#}"))
            .ok();
        let by_name = |name: &str| {
            registry
                .agents()
                .iter()
                .find(|spec| spec.name == name)
                .map(|spec| spec.id.clone())
        };
        let edited_by = |entry_id: &str| match history.as_ref()?.entry(entry_id)?.by {
            crate::history::Author::Agent { ref agent } => Some(agent.clone()),
            crate::history::Author::Person => None,
        };
        Ok(Some(migrate_v1(old, &by_name, &edited_by)))
    }

    pub fn save(&self, record: &ChatRecord) -> anyhow::Result<()> {
        write_atomic(
            &self.file(&record.path),
            &serde_json::to_vec_pretty(record)?,
        )?;
        Ok(())
    }

    /// Forget the chat of `path`.
    pub fn remove(&self, path: &Path) -> anyhow::Result<()> {
        match std::fs::remove_file(self.file(path)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// A chat file as version 1 wrote it: one list of items and one session for all agents.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecordV1 {
    pub path: PathBuf,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub items: Vec<TranscriptItem>,
}

/// Split a version 1 record into one chat per agent.
///
/// Each "Switched to <name>" notice starts a new part and is dropped. `agent_named` maps the name
/// to an agent id. The first part has no name; its agent is the author of the first Edited card
/// that `edited_by` can map from a history entry id to an agent id. A part whose agent cannot be
/// found goes to the record's current agent, in front of that agent's own parts. The record's
/// session id belongs to the current agent's last part. Every other non-empty part ends with the
/// lost-session line, because no session holds its messages.
pub fn migrate_v1(
    old: RecordV1,
    agent_named: &dyn Fn(&str) -> Option<String>,
    edited_by: &dyn Fn(&str) -> Option<String>,
) -> ChatRecord {
    let current = old
        .agent
        .clone()
        .unwrap_or_else(|| UNKNOWN_AGENT.to_string());
    // Parts in order: the agent's display name (none for the first) and its items.
    let mut parts: Vec<(Option<String>, Vec<TranscriptItem>)> = vec![(None, Vec::new())];
    for item in old.items {
        match &item {
            TranscriptItem::Notice { text } if text.starts_with(SWITCHED_PREFIX) => {
                parts.push((Some(text[SWITCHED_PREFIX.len()..].to_string()), Vec::new()));
            }
            _ => {
                if let Some((_, items)) = parts.last_mut() {
                    items.push(item);
                }
            }
        }
    }
    let resolved: Vec<Option<String>> = parts
        .iter()
        .map(|(name, items)| match name {
            Some(name) => agent_named(name),
            None => items.iter().find_map(|item| match item {
                TranscriptItem::Edited { entry_id, .. } => edited_by(entry_id),
                _ => None,
            }),
        })
        .collect();
    // Unresolved parts go in front of the current agent's own.
    let mut order: Vec<(String, usize)> = Vec::new();
    for (ix, agent) in resolved.iter().enumerate() {
        if agent.is_none() {
            order.push((current.clone(), ix));
        }
    }
    for (ix, agent) in resolved.iter().enumerate() {
        if let Some(agent) = agent {
            order.push((agent.clone(), ix));
        }
    }
    let live = order.iter().rposition(|(agent, _)| *agent == current);
    let mut record = ChatRecord {
        path: old.path,
        agent: old.agent,
        ..ChatRecord::default()
    };
    record.chat_mut(&current);
    for (pos, (agent, ix)) in order.into_iter().enumerate() {
        let items = std::mem::take(&mut parts[ix].1);
        let chat = record.chat_mut(&agent);
        let had_items = !items.is_empty();
        chat.items.extend(items);
        if Some(pos) == live {
            chat.session_id = old.session_id.clone();
        } else if had_items
            && !matches!(chat.items.last(), Some(TranscriptItem::Notice { text }) if text == LOST_SESSION_TEXT)
        {
            chat.items.push(TranscriptItem::Notice {
                text: LOST_SESSION_TEXT.into(),
            });
        }
    }
    record
}

/// A message that waited in the queue when Margin closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedDraft {
    pub text: String,
    /// The quote the message was asking about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

impl ChatStore {
    fn queue_file(&self, path: &Path) -> PathBuf {
        // core-names: allow the core's own chat file names
        self.dir.join(format!("{}.queue.json", path_key(path)))
        // core-names: end
    }

    /// Keep the undelivered messages of `path`'s chat. An empty list deletes the file.
    pub fn save_queue(&self, path: &Path, queue: &[QueuedDraft]) -> anyhow::Result<()> {
        if queue.is_empty() {
            return match std::fs::remove_file(self.queue_file(path)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        write_atomic(&self.queue_file(path), &serde_json::to_vec_pretty(queue)?)?;
        Ok(())
    }

    /// The saved queue of `path`'s chat, deleting its file. A file that cannot be read gives an
    /// empty list.
    pub fn take_queue(&self, path: &Path) -> Vec<QueuedDraft> {
        let file = self.queue_file(path);
        let queue = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        queue
    }
}

/// Moves the saved chat of `from` to `to`, for a file the person saved under another name. A
/// chat already saved for `to` is replaced. Both paths are made canonical first.
pub fn move_chat(data: &DataDir, from: &Path, to: &Path) -> anyhow::Result<()> {
    let store = ChatStore::new(data);
    let (from, to) = (crate::policy::canonical(from), crate::policy::canonical(to));
    if let Some(mut record) = store.load(&from)? {
        record.path = to;
        store.save(&record)?;
    }
    Ok(())
}

/// Moves everything Margin keeps for a file (its chat, history and pasted images) from the key
/// `from` to the key `to`, for a file that was renamed. Both keys are already canonical, and
/// this never canonicalises them, so a rename that only changes case works. The old chat record
/// is removed. Anything kept for `to` is replaced. Does nothing when `from == to`.
pub fn move_file_data(data: &DataDir, from: &Path, to: &Path) -> anyhow::Result<()> {
    if from == to {
        return Ok(());
    }
    let store = ChatStore::new(data);
    if let Some(mut record) = store.load(from)? {
        record.path = to.to_path_buf();
        store.save(&record)?;
        store.remove(from)?;
    }
    crate::history::move_history_keys(data, from, to)?;
    let (old, new) = (attachments_dir(data, from), attachments_dir(data, to));
    if old.exists() {
        if new.exists() {
            std::fs::remove_dir_all(&new)?;
        }
        std::fs::rename(&old, &new)?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_commands_event_adds_nothing_to_the_transcript() {
        let mut chat = AgentChat::default();
        chat.apply(&SessionEvent::AgentMessage { text: "hi".into() });
        let before = chat.items.clone();
        chat.apply(&SessionEvent::Commands {
            commands: vec![crate::events::AgentCommand {
                name: "review".into(),
                description: String::new(),
                hint: None,
            }],
        });
        assert_eq!(chat.items, before);
    }

    #[test]
    fn chunks_merge_and_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(&DataDir::new(tmp.path()));
        let path = Path::new("/x/notes.md");
        assert!(store.load(path).unwrap().is_none());
        let mut rec = ChatRecord::new(path);
        rec.agent = Some("fake".into());
        let chat = rec.chat_mut("fake");
        chat.push_user("hi");
        chat.apply(&SessionEvent::AgentMessage { text: "Hel".into() });
        chat.apply(&SessionEvent::AgentMessage { text: "lo".into() });
        chat.apply(&SessionEvent::ToolCall {
            id: "t1".into(),
            title: "Edit".into(),
            kind: "edit".into(),
            status: ToolStatus::Pending,
            input: Some("{\"line\": 2}".into()),
            output: None,
        });
        chat.apply(&SessionEvent::ToolCallUpdate {
            id: "t1".into(),
            title: None,
            status: Some(ToolStatus::Completed),
            kind: None,
            input: None,
            output: Some("Inserted.".into()),
        });
        chat.session_id = Some("s1".into());
        store.save(&rec).unwrap();
        let back = store.load(path).unwrap().unwrap();
        assert_eq!(back, rec);
        let items = &back.current().unwrap().items;
        assert_eq!(
            items[1],
            TranscriptItem::Agent {
                text: "Hello".into()
            }
        );
        assert!(matches!(
            items[2],
            TranscriptItem::ToolCall {
                status: ToolStatus::Completed,
                input: Some(_),
                output: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn the_queue_is_kept_until_taken_and_an_empty_one_deletes_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(&DataDir::new(tmp.path()));
        let path = Path::new("/x/notes.md");
        assert!(store.take_queue(path).is_empty());
        let queue = vec![
            QueuedDraft {
                text: "first".into(),
                quote: Some("an earlier line".into()),
                attachments: vec![Attachment::file(Path::new("/x/a.png"))],
            },
            QueuedDraft {
                text: "second".into(),
                quote: None,
                attachments: Vec::new(),
            },
        ];
        store.save_queue(path, &queue).unwrap();
        // The chat's own file is separate.
        assert!(store.load(path).unwrap().is_none());
        assert_eq!(store.take_queue(path), queue);
        assert!(store.take_queue(path).is_empty(), "taking deletes the file");
        store.save_queue(path, &queue).unwrap();
        store.save_queue(path, &[]).unwrap();
        assert!(store.take_queue(path).is_empty());
    }

    #[test]
    fn a_steered_message_joins_the_transcript_in_order() {
        let mut rec = AgentChat::default();
        rec.push_user("go");
        rec.apply(&SessionEvent::AgentMessage { text: "One".into() });
        rec.apply(&SessionEvent::UserSteered {
            text: "also this".into(),
            context: Some("Line 2".into()),
            quote: None,
            attachments: Vec::new(),
            sender: None,
        });
        rec.apply(&SessionEvent::AgentMessage { text: "Two".into() });
        assert!(matches!(&rec.items[1], TranscriptItem::Agent { text } if text == "One"));
        assert!(matches!(
            &rec.items[2],
            TranscriptItem::User { text, context: Some(c), .. } if text == "also this" && c == "Line 2"
        ));
        assert!(matches!(&rec.items[3], TranscriptItem::Agent { text } if text == "Two"));
    }

    #[test]
    fn tool_calls_saved_without_input_and_output_still_load() {
        let item: TranscriptItem = serde_json::from_str(
            r#"{"type":"tool_call","id":"t1","title":"Edit","kind":"edit","status":"completed"}"#,
        )
        .unwrap();
        assert!(matches!(
            item,
            TranscriptItem::ToolCall {
                input: None,
                output: None,
                ..
            }
        ));
    }

    fn user(text: &str) -> TranscriptItem {
        TranscriptItem::User {
            text: text.into(),
            context: None,
            quote: None,
            attachments: Vec::new(),
            sender: None,
        }
    }

    #[test]
    fn an_old_chat_has_no_sender_and_a_sender_round_trips() {
        let old: TranscriptItem =
            serde_json::from_str(r#"{"type":"user","text":"hi","attachments":[]}"#).unwrap();
        assert!(matches!(old, TranscriptItem::User { sender: None, .. }));
        // A message the person typed writes no `sender` key.
        let typed = serde_json::to_string(&user("hi")).unwrap();
        assert!(!typed.contains("sender"));
        let mut chat = AgentChat::default();
        chat.push_user_from("shorten", None, None, &[], Some("claude"));
        let json = serde_json::to_string(&chat.items[0]).unwrap();
        assert!(json.contains(r#""sender":"claude""#));
        let back: TranscriptItem = serde_json::from_str(&json).unwrap();
        assert_eq!(back, chat.items[0]);
    }

    #[test]
    fn a_quote_is_kept_and_an_old_transcript_without_one_still_loads() {
        let old: TranscriptItem =
            serde_json::from_str(r#"{"type":"user","text":"hi","context":"Line 2"}"#).unwrap();
        assert!(matches!(old, TranscriptItem::User { quote: None, .. }));
        let mut chat = AgentChat::default();
        chat.push_user_with_attachments("why?", None, Some("the quoted text"), &[]);
        let json = serde_json::to_string(&chat.items[0]).unwrap();
        assert!(json.contains("\"quote\":\"the quoted text\""));
        let back: TranscriptItem = serde_json::from_str(&json).unwrap();
        assert_eq!(back, chat.items[0]);
        let plain = serde_json::to_string(&user("hi")).unwrap();
        assert!(!plain.contains("quote"));
        let draft: QueuedDraft = serde_json::from_str(r#"{"text":"x"}"#).unwrap();
        assert_eq!(draft.quote, None);
    }

    fn agent(text: &str) -> TranscriptItem {
        TranscriptItem::Agent { text: text.into() }
    }

    fn notice(text: &str) -> TranscriptItem {
        TranscriptItem::Notice { text: text.into() }
    }

    fn lost() -> TranscriptItem {
        notice(LOST_SESSION_TEXT)
    }

    fn edited(id: &str) -> TranscriptItem {
        TranscriptItem::Edited {
            entry_id: id.into(),
            summary: "Added a line".into(),
            bytes: 3,
        }
    }

    fn names(name: &str) -> Option<String> {
        match name {
            "Fake agent" => Some("fake".into()),
            "Second fake" => Some("fake2".into()),
            _ => None,
        }
    }

    fn authors(entry: &str) -> Option<String> {
        (entry == "e1").then(|| "fake".to_string())
    }

    fn v1(agent: Option<&str>, session: Option<&str>, items: Vec<TranscriptItem>) -> RecordV1 {
        RecordV1 {
            path: PathBuf::from("/x/notes.md"),
            agent: agent.map(str::to_string),
            session_id: session.map(str::to_string),
            items,
        }
    }

    #[test]
    fn an_old_chat_with_switches_splits_into_one_chat_per_agent() {
        let old = v1(
            Some("fake"),
            Some("s-fake"),
            vec![
                user("one"),
                agent("first"),
                edited("e1"),
                notice("Switched to Second fake"),
                user("two"),
                agent("second"),
                notice("Switched to Fake agent"),
                user("three"),
                agent("third"),
            ],
        );
        let rec = migrate_v1(old, &names, &authors);
        assert_eq!(rec.version, 2);
        assert_eq!(rec.agent.as_deref(), Some("fake"));
        let fake = rec.chat("fake").unwrap();
        assert_eq!(
            fake.items,
            vec![
                user("one"),
                agent("first"),
                edited("e1"),
                lost(),
                user("three"),
                agent("third"),
            ]
        );
        assert_eq!(fake.session_id.as_deref(), Some("s-fake"));
        let fake2 = rec.chat("fake2").unwrap();
        assert_eq!(fake2.items, vec![user("two"), agent("second"), lost()]);
        assert_eq!(fake2.session_id, None);
    }

    #[test]
    fn a_first_part_without_an_agent_edit_goes_to_the_current_agent() {
        let old = v1(
            Some("fake2"),
            Some("s2"),
            vec![
                user("one"),
                agent("first"),
                notice("Switched to Second fake"),
                user("two"),
                notice("Switched to Gone agent"),
                user("three"),
            ],
        );
        let rec = migrate_v1(old, &names, &authors);
        assert_eq!(rec.chats.len(), 1);
        let chat = rec.chat("fake2").unwrap();
        // The part by an agent that is no longer known goes to the current agent too, in order,
        // before the current agent's own part; only the last part has the session.
        assert_eq!(
            chat.items,
            vec![
                user("one"),
                agent("first"),
                lost(),
                user("three"),
                lost(),
                user("two"),
            ]
        );
        assert_eq!(chat.session_id.as_deref(), Some("s2"));
    }

    #[test]
    fn an_old_chat_without_a_switch_keeps_its_session_and_gets_no_line() {
        let old = v1(Some("fake"), Some("s1"), vec![user("hi"), agent("hello")]);
        let rec = migrate_v1(old, &names, &authors);
        let chat = rec.chat("fake").unwrap();
        assert_eq!(chat.items, vec![user("hi"), agent("hello")]);
        assert_eq!(chat.session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn an_old_chat_without_an_agent_is_kept_as_unknown_until_adopted() {
        let old = v1(None, Some("s1"), vec![user("hi")]);
        let mut rec = migrate_v1(old, &names, &authors);
        assert_eq!(rec.agent, None);
        assert_eq!(rec.chat(UNKNOWN_AGENT).unwrap().items, vec![user("hi")]);
        rec.adopt_unknown("fake");
        assert!(rec.chat(UNKNOWN_AGENT).is_none());
        let chat = rec.chat("fake").unwrap();
        assert_eq!(chat.items, vec![user("hi")]);
        assert_eq!(chat.session_id.as_deref(), Some("s1"));
    }

    #[test]
    fn loading_an_old_file_migrates_it_and_keeps_the_original_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let store = ChatStore::new(&data);
        let path = Path::new("/x/notes.md");
        let original = r#"{
  "path": "/x/notes.md",
  "agent": "fake",
  "session_id": "s1",
  "items": [
    {"type": "user", "text": "hi"},
    {"type": "agent", "text": "hello"}
  ]
}"#;
        std::fs::create_dir_all(data.chats_dir()).unwrap();
        let key = path_key(path);
        std::fs::write(data.chats_dir().join(format!("{key}.json")), original).unwrap();
        let rec = store.load(path).unwrap().unwrap();
        assert_eq!(rec.chat("fake").unwrap().items.len(), 2);
        let copy = data.chats_dir().join(format!("{key}.v1.json"));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), original);
        // Saving writes the new format; the copy stays and a second load does not touch it.
        store.save(&rec).unwrap();
        assert_eq!(store.load(path).unwrap().unwrap(), rec);
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), original);
    }

    #[test]
    fn moving_a_chat_carries_every_agents_chat() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let store = ChatStore::new(&data);
        // Paths in a real folder, whose canonical form is its own (on Windows `/x` is not).
        let base = crate::policy::canonical(tmp.path());
        let (from, to) = (base.join("draft.md"), base.join("notes.md"));
        let (from, to) = (from.as_path(), to.as_path());
        let mut rec = ChatRecord::new(from);
        rec.agent = Some("fake2".into());
        rec.chat_mut("fake").push_user("one");
        rec.chat_mut("fake2").push_user("two");
        store.save(&rec).unwrap();
        move_chat(&data, from, to).unwrap();
        let moved = store.load(to).unwrap().unwrap();
        assert_eq!(moved.agent.as_deref(), Some("fake2"));
        assert_eq!(moved.chat("fake").unwrap().items.len(), 1);
        assert_eq!(moved.chat("fake2").unwrap().items.len(), 1);
    }

    #[test]
    fn loading_an_old_file_with_switches_finds_the_first_agent_in_the_history() {
        use crate::history::{Author, EntryKind, History};
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let path = Path::new("/x/notes.md");
        std::fs::write(
            data.agents_config(),
            r#"[{"id":"fake","name":"Fake agent","command":"true"},
{"id":"fake2","name":"Second fake","command":"true"}]"#,
        )
        .unwrap();
        let mut history = History::open(&data, path).unwrap();
        let entry = history
            .record(
                Author::Agent {
                    agent: "fake".into(),
                },
                EntryKind::Change,
                "Added a line",
                b"a\n",
                b"a\nb\n",
            )
            .unwrap();
        let original = format!(
            r#"{{"path":"/x/notes.md","agent":"fake","session_id":"s1","items":[
{{"type":"user","text":"one"}},
{{"type":"agent","text":"first"}},
{{"type":"edited","entry_id":"{}","summary":"Added a line","bytes":4}},
{{"type":"notice","text":"Switched to Second fake"}},
{{"type":"user","text":"two"}},
{{"type":"agent","text":"second"}},
{{"type":"notice","text":"Switched to Fake agent"}},
{{"type":"user","text":"three"}}
]}}"#,
            entry.id
        );
        std::fs::create_dir_all(data.chats_dir()).unwrap();
        let key = path_key(path);
        std::fs::write(data.chats_dir().join(format!("{key}.json")), &original).unwrap();
        let rec = ChatStore::new(&data).load(path).unwrap().unwrap();
        let fake = rec.chat("fake").unwrap();
        assert_eq!(fake.session_id.as_deref(), Some("s1"));
        assert_eq!(fake.items.len(), 5, "{:?}", fake.items);
        assert_eq!(fake.items[3], lost());
        assert_eq!(fake.items[4], user("three"));
        let fake2 = rec.chat("fake2").unwrap();
        assert_eq!(fake2.items, vec![user("two"), agent("second"), lost()]);
        let all = format!("{:?}", rec.chats);
        assert!(!all.contains("Switched to"), "{all}");
        let copy = data.chats_dir().join(format!("{key}.v1.json"));
        assert_eq!(std::fs::read_to_string(copy).unwrap(), original);
    }

    #[test]
    fn move_file_data_moves_chat_history_and_attachments() {
        use crate::history::{EntryKind, History};
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let store = ChatStore::new(&data);
        let (from, to) = (Path::new("/x/a.md"), Path::new("/x/b.md"));
        let mut rec = ChatRecord::new(from);
        rec.agent = Some("fake2".into());
        rec.chat_mut("fake").push_user("hi");
        rec.chat_mut("fake2").push_user("there");
        store.save(&rec).unwrap();
        let mut h = History::open(&data, from).unwrap();
        let entry = h
            .record(
                crate::history::Author::Agent {
                    agent: "fake".into(),
                },
                EntryKind::Change,
                "one",
                b"0",
                b"1",
            )
            .unwrap();
        let att = attachments_dir(&data, from);
        std::fs::create_dir_all(&att).unwrap();
        std::fs::write(att.join("p.png"), b"x").unwrap();

        move_file_data(&data, from, to).unwrap();

        assert!(store.load(from).unwrap().is_none());
        let moved = store.load(to).unwrap().unwrap();
        assert_eq!(moved.path, to);
        // Every agent's chat moves, and the current agent stays.
        assert_eq!(moved.agent.as_deref(), Some("fake2"));
        assert_eq!(moved.chats, rec.chats);
        assert!(History::open(&data, from).unwrap().entries().is_empty());
        assert_eq!(
            History::open(&data, to).unwrap().entries(),
            std::slice::from_ref(&entry)
        );
        assert!(!attachments_dir(&data, from).exists());
        assert!(attachments_dir(&data, to).join("p.png").exists());
    }

    #[test]
    fn move_file_data_keeps_keys_that_differ_only_in_case_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let store = ChatStore::new(&data);
        let (from, to) = (Path::new("/x/notes.md"), Path::new("/x/Notes.md"));
        store.save(&ChatRecord::new(from)).unwrap();
        move_file_data(&data, from, to).unwrap();
        assert!(store.load(to).unwrap().is_some());
        assert!(store.load(from).unwrap().is_none());
        // The same key twice is a no-op.
        move_file_data(&data, to, to).unwrap();
        assert!(store.load(to).unwrap().is_some());
    }
}
