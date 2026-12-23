//! Chat persistence: the transcript and the ACP session id per file, so
//! reopening a file shows the same chat and can resume the session.
//!
//! One JSON file per document under `chats/<path key>.json`.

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
        /// Files and images the person attached. Older transcripts have none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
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

/// A file's saved chat.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChatRecord {
    pub path: PathBuf,
    /// Registry id of the agent the session belongs to.
    pub agent: Option<String>,
    /// The ACP session id, for `session/load`.
    pub session_id: Option<String>,
    pub items: Vec<TranscriptItem>,
}

impl ChatRecord {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            ..Self::default()
        }
    }

    /// Add the person's prompt.
    pub fn push_user(&mut self, text: &str) {
        self.push_user_with_context(text, None);
    }

    /// Add the person's prompt and the label of the context sent with it.
    pub fn push_user_with_context(&mut self, text: &str, context: Option<&str>) {
        self.push_user_with_attachments(text, context, &[]);
    }

    /// Add the person's prompt, its context label and its attachments.
    pub fn push_user_with_attachments(
        &mut self,
        text: &str,
        context: Option<&str>,
        attachments: &[Attachment],
    ) {
        self.items.push(TranscriptItem::User {
            text: text.into(),
            context: context.map(str::to_string),
            attachments: attachments.to_vec(),
        });
    }

    /// Fold an event into the transcript. Message and thought chunks join the
    /// previous item of the same kind; tool call updates change their call.
    pub fn apply(&mut self, event: &SessionEvent) {
        match event {
            SessionEvent::UserSteered {
                text,
                context,
                attachments,
            } => self.push_user_with_attachments(text, context.as_deref(), attachments),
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
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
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
    dir: PathBuf,
}

impl ChatStore {
    pub fn new(data: &DataDir) -> Self {
        Self {
            dir: data.chats_dir(),
        }
    }

    fn file(&self, path: &Path) -> PathBuf {
        self.dir.join(format!("{}.json", path_key(path)))
    }

    /// The saved chat of `path`, or `None` when there is none.
    pub fn load(&self, path: &Path) -> anyhow::Result<Option<ChatRecord>> {
        match std::fs::read(self.file(path)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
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

/// A message that waited in the queue when Margin closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedDraft {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

impl ChatStore {
    fn queue_file(&self, path: &Path) -> PathBuf {
        self.dir.join(format!("{}.queue.json", path_key(path)))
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
    fn chunks_merge_and_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ChatStore::new(&DataDir::new(tmp.path()));
        let path = Path::new("/x/notes.md");
        assert!(store.load(path).unwrap().is_none());
        let mut rec = ChatRecord::new(path);
        rec.push_user("hi");
        rec.apply(&SessionEvent::AgentMessage { text: "Hel".into() });
        rec.apply(&SessionEvent::AgentMessage { text: "lo".into() });
        rec.apply(&SessionEvent::ToolCall {
            id: "t1".into(),
            title: "Edit".into(),
            kind: "edit".into(),
            status: ToolStatus::Pending,
            input: Some("{\"line\": 2}".into()),
            output: None,
        });
        rec.apply(&SessionEvent::ToolCallUpdate {
            id: "t1".into(),
            title: None,
            status: Some(ToolStatus::Completed),
            kind: None,
            input: None,
            output: Some("Inserted.".into()),
        });
        rec.session_id = Some("s1".into());
        store.save(&rec).unwrap();
        let back = store.load(path).unwrap().unwrap();
        assert_eq!(back, rec);
        assert_eq!(
            back.items[1],
            TranscriptItem::Agent {
                text: "Hello".into()
            }
        );
        assert!(matches!(
            back.items[2],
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
                attachments: vec![Attachment::file(Path::new("/x/a.png"))],
            },
            QueuedDraft {
                text: "second".into(),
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
        let mut rec = ChatRecord::new(Path::new("/x/notes.md"));
        rec.push_user("go");
        rec.apply(&SessionEvent::AgentMessage { text: "One".into() });
        rec.apply(&SessionEvent::UserSteered {
            text: "also this".into(),
            context: Some("Line 2".into()),
            attachments: Vec::new(),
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

    #[test]
    fn move_file_data_moves_chat_history_and_attachments() {
        use crate::history::{EntryKind, History};
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let store = ChatStore::new(&data);
        let (from, to) = (Path::new("/x/a.md"), Path::new("/x/b.md"));
        let mut rec = ChatRecord::new(from);
        rec.push_user("hi");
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
        assert_eq!(moved.items, rec.items);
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
