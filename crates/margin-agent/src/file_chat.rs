//! One file's chat: its session, its MCP server, its turns and history.
//!
//! A turn:
//!
//! 1. Snapshot the document's bytes as the mark, and read the file on disk.
//! 2. Send `session/prompt` and stream events until the agent answers.
//!    Edits arrive through Margin's MCP tools or `fs/write_text_file`, and
//!    both change only the in-memory document.
//! 3. If the file on disk changed during the turn (for example through the
//!    agent's shell), reload it into the document as part of this turn.
//! 4. If the document differs from the mark, save it once and record a
//!    history entry that points at the mark.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use crate::chat_store::{ChatRecord, ChatStore};
use crate::client::{AgentConnection, SessionRoute};
use crate::data_dir::{DataDir, write_atomic};
use crate::document::TextBuffer;
use crate::events::{ChangeVia, ModelSelector, SessionEvent};
use crate::history::{Author, EntryKind, History, HistoryEntry, one_line};
use crate::mcp::{McpEndpoint, ShimCommand, ToolActivity};
use crate::policy::canonical;
use crate::tools::{EditorTools, FilteredTools, TextDocumentTools};

/// Settings for opening a file's chat.
#[derive(Debug, Clone)]
pub struct FileChatOptions {
    pub data: DataDir,
    /// How the agent starts the MCP shim.
    pub shim: ShimCommand,
    /// Try `session/load` for a saved chat. Default true.
    pub resume: bool,
}

impl FileChatOptions {
    pub fn new(data: DataDir, shim: ShimCommand) -> Self {
        Self {
            data,
            shim,
            resume: true,
        }
    }
}

/// What happened in a turn.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnOutcome {
    /// The agent's stop reason, for example `end_turn` or `cancelled`.
    pub stop_reason: String,
    /// Whether the document changed.
    pub changed: bool,
    /// How many times Margin wrote the file during the turn: 0 or 1.
    pub saves: usize,
    /// The history entry, when the document changed.
    pub entry: Option<HistoryEntry>,
    /// Margin MCP tool calls in this turn.
    pub tools: Vec<ToolActivity>,
    /// Whether a change on disk was reloaded after the turn.
    pub external_reload: bool,
    /// Whether a change on disk was ignored because the document also changed.
    pub external_conflict: bool,
}

/// How a chat was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionStart {
    /// A new ACP session.
    New,
    /// The saved session was resumed with `session/load`. `replayed` counts
    /// the updates the agent replayed while loading.
    Loaded { replayed: usize },
    /// There was a saved session but it could not be resumed; a new one was
    /// started. The transcript is kept.
    LoadFailed { reason: String },
}

/// Cancels the running turn of a chat from another task.
#[derive(Clone)]
pub struct Canceller {
    conn: Arc<AgentConnection>,
    session_id: String,
}

impl Canceller {
    pub fn cancel(&self) -> anyhow::Result<()> {
        self.conn.cancel(&self.session_id)
    }
}

/// One file's chat.
pub struct FileChat {
    path: PathBuf,
    conn: Arc<AgentConnection>,
    buffer: Arc<dyn TextBuffer>,
    session_id: String,
    start: SessionStart,
    endpoint: McpEndpoint,
    /// The file's bytes as Margin last read or wrote them.
    known_disk: Option<Vec<u8>>,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    activity: mpsc::UnboundedReceiver<ToolActivity>,
    history: History,
    store: ChatStore,
    record: ChatRecord,
    models: Option<ModelSelector>,
}

impl FileChat {
    /// Open the chat of a text file with [`TextDocumentTools`].
    pub async fn open(
        conn: Arc<AgentConnection>,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document".into());
        let tools = Arc::new(TextDocumentTools::new(buffer.clone(), file_name));
        Self::open_with_tools(conn, path, buffer, tools, options).await
    }

    /// Open the chat of a file whose editor provides its own tools.
    pub async fn open_with_tools(
        conn: Arc<AgentConnection>,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        tools: Arc<dyn EditorTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let path = canonical(path);
        let cwd = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let doc_id = path.to_string_lossy().into_owned();
        let (activity_tx, activity) = mpsc::unbounded_channel();
        let endpoint =
            McpEndpoint::start(Arc::new(FilteredTools::new(tools, doc_id)), activity_tx).await?;
        let mcp = vec![endpoint.acp_server(&options.shim)];

        let store = ChatStore::new(&options.data);
        let mut record = store.load(&path)?.unwrap_or_else(|| ChatRecord::new(&path));
        let history = History::open(&options.data, &path)?;
        let (events_tx, events) = mpsc::unbounded_channel();

        let saved_session = record
            .session_id
            .clone()
            .filter(|_| options.resume && record.agent.as_deref() == Some(conn.agent_id()));

        let mut start = SessionStart::New;
        let mut session = None;
        if let Some(saved) = saved_session {
            if conn.supports_load() {
                // Replayed history goes to a separate channel: the saved
                // transcript is already the record of it.
                let (replay_tx, mut replay_rx) = mpsc::unbounded_channel();
                conn.register(
                    &saved,
                    SessionRoute {
                        document: path.clone(),
                        buffer: buffer.clone(),
                        events: replay_tx,
                    },
                );
                match conn.load_session(&saved, &cwd, mcp.clone()).await {
                    Ok(resp) => {
                        let mut replayed = 0;
                        while replay_rx.try_recv().is_ok() {
                            replayed += 1;
                        }
                        start = SessionStart::Loaded { replayed };
                        session = Some((
                            saved.clone(),
                            resp.config_options
                                .as_deref()
                                .and_then(ModelSelector::from_config_options),
                        ));
                    }
                    Err(e) => {
                        conn.unregister(&saved);
                        start = SessionStart::LoadFailed {
                            reason: e.to_string(),
                        };
                    }
                }
            } else {
                start = SessionStart::LoadFailed {
                    reason: format!("{} does not support session/load", conn.agent_id()),
                };
            }
        }

        let (session_id, models) = match session {
            Some(s) => s,
            None => {
                let resp = conn.new_session(&cwd, mcp).await?;
                (
                    resp.session_id.to_string(),
                    resp.config_options
                        .as_deref()
                        .and_then(ModelSelector::from_config_options),
                )
            }
        };
        conn.register(
            &session_id,
            SessionRoute {
                document: path.clone(),
                buffer: buffer.clone(),
                events: events_tx,
            },
        );

        record.agent = Some(conn.agent_id().to_string());
        record.session_id = Some(session_id.clone());
        if let SessionStart::LoadFailed { reason } = &start {
            record.apply(&SessionEvent::Notice {
                text: format!("Started a new session: {reason}"),
            });
        }
        store.save(&record)?;

        let known_disk = std::fs::read(&path).ok();
        Ok(Self {
            path,
            conn,
            buffer,
            session_id,
            start,
            endpoint,
            known_disk,
            events,
            activity,
            history,
            store,
            record,
            models,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn agent_id(&self) -> &str {
        self.conn.agent_id()
    }

    pub fn start(&self) -> &SessionStart {
        &self.start
    }

    /// The saved transcript, including this session's turns.
    pub fn transcript(&self) -> &ChatRecord {
        &self.record
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// The models the agent offers, when it offers a choice.
    pub fn models(&self) -> Option<&ModelSelector> {
        self.models.as_ref()
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            conn: self.conn.clone(),
            session_id: self.session_id.clone(),
        }
    }

    /// Pick a model by its id.
    pub async fn set_model(&mut self, model_id: &str) -> anyhow::Result<()> {
        let selector = self
            .models
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("{} offers no model choice", self.agent_id()))?;
        if !selector.options.iter().any(|o| o.id == model_id) {
            let ids: Vec<&str> = selector.options.iter().map(|o| o.id.as_str()).collect();
            anyhow::bail!(
                "unknown model `{model_id}`; choose one of {}",
                ids.join(", ")
            );
        }
        let resp = self
            .conn
            .set_config_option(&self.session_id, &selector.config_id, model_id)
            .await?;
        self.models = ModelSelector::from_config_options(&resp.config_options).or_else(|| {
            let mut s = selector.clone();
            s.current = model_id.to_string();
            Some(s)
        });
        Ok(())
    }

    /// Run one turn. `on_event` sees every event as it arrives.
    pub async fn prompt(
        &mut self,
        text: &str,
        mut on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        // A change on disk since Margin last saw the file: reload it when the
        // document has no unsaved edits; otherwise the turn's end treats it
        // as a conflict.
        let disk_now = std::fs::read(&self.path).ok();
        if disk_now != self.known_disk
            && let Some(disk) = &disk_now
            && self.known_disk.as_deref() == Some(self.buffer.text().as_bytes())
            && let Ok(text) = std::str::from_utf8(disk)
        {
            self.buffer.set_text(text)?;
            self.buffer.saved();
            self.known_disk = disk_now.clone();
            self.emit(
                SessionEvent::Notice {
                    text: "Reloaded the file: it changed on disk since the last turn.".into(),
                },
                &mut on_event,
            );
        }
        // The disk as Margin knows it. When the reload above did not happen
        // because of unsaved edits, the disk differs from this and the end of
        // the turn keeps the disk version in history before saving.
        let disk_before = self.known_disk.clone();
        let mark = self.buffer.text().into_bytes();
        while self.activity.try_recv().is_ok() {}

        self.record.push_user(text);
        self.store.save(&self.record)?;

        let conn = self.conn.clone();
        let session_id = self.session_id.clone();
        let prompt_text = text.to_string();
        let document = self.path.clone();
        let mut prompt = tokio::spawn(async move {
            conn.prompt(&session_id, &prompt_text, Some(&document))
                .await
        });
        let response = loop {
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => {
                    self.apply(&event);
                    on_event(&event);
                }
                result = &mut prompt => break result,
            }
        };
        // A tool call can still be running when the agent answers, for
        // example after a cancel. Let it land before saving.
        if !self.endpoint.wait_idle(Duration::from_secs(10)).await {
            log::warn!("a Margin tool call was still running 10 s after the turn ended");
        }
        // Updates sent before the prompt response are already queued.
        while let Ok(event) = self.events.try_recv() {
            self.apply(&event);
            on_event(&event);
        }
        let mut tools = Vec::new();
        while let Ok(activity) = self.activity.try_recv() {
            tools.push(activity);
        }
        let response = match response {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                self.finish_turn(text, &mark, disk_before.as_deref(), &mut on_event)?;
                self.store.save(&self.record)?;
                return Err(e);
            }
            Err(e) => anyhow::bail!("prompt task failed: {e}"),
        };
        let mut outcome = self.finish_turn(text, &mark, disk_before.as_deref(), &mut on_event)?;
        outcome.stop_reason = serde_json::to_value(response.stop_reason)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".into());
        outcome.tools = tools;
        self.store.save(&self.record)?;
        Ok(outcome)
    }

    /// Steps 3 and 4 of a turn: pick up disk changes, save, record history.
    fn finish_turn(
        &mut self,
        prompt: &str,
        mark: &[u8],
        disk_before: Option<&[u8]>,
        on_event: &mut impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        let mut outcome = TurnOutcome {
            stop_reason: String::new(),
            changed: false,
            saves: 0,
            entry: None,
            tools: Vec::new(),
            external_reload: false,
            external_conflict: false,
        };
        let disk_after = std::fs::read(&self.path).ok();
        if disk_after.as_deref() != disk_before
            && let Some(disk) = &disk_after
        {
            let doc_now = self.buffer.text().into_bytes();
            // Reload only when nothing else changed the document: no edits in
            // this turn and no unsaved edits from before it.
            if doc_now == mark && disk_before == Some(mark) {
                match std::str::from_utf8(disk) {
                    Ok(text) => {
                        self.buffer.set_text(text)?;
                        outcome.external_reload = true;
                        self.emit(
                            SessionEvent::DocumentChanged {
                                change: ChangeVia::ExternalReload,
                            },
                            on_event,
                        );
                    }
                    Err(_) => {
                        outcome.external_conflict = true;
                        self.emit(
                            SessionEvent::Notice {
                                text: "The file changed on disk but is no longer UTF-8 text, so Margin did not reload it.".into(),
                            },
                            on_event,
                        );
                    }
                }
            } else {
                // Keep the disk version in history before Margin's save
                // replaces it, so it can be recovered.
                outcome.external_conflict = true;
                let doc_now = self.buffer.text().into_bytes();
                let kept = self.history.record(
                    Author::Agent {
                        agent: self.conn.agent_id().to_string(),
                    },
                    EntryKind::Change,
                    "Version on disk that Margin's save replaced",
                    disk,
                    &doc_now,
                )?;
                self.emit(SessionEvent::ExternalChangeConflict, on_event);
                self.emit(SessionEvent::HistoryRecorded { entry: kept }, on_event);
            }
        }

        let doc = self.buffer.text().into_bytes();
        if doc != mark {
            outcome.changed = true;
            if disk_after.as_deref() != Some(doc.as_slice()) {
                write_atomic(&self.path, &doc)?;
                outcome.saves += 1;
                self.emit(SessionEvent::Saved { bytes: doc.len() }, on_event);
            }
            self.known_disk = Some(doc.clone());
            self.buffer.saved();
            let entry = self.history.record(
                Author::Agent {
                    agent: self.conn.agent_id().to_string(),
                },
                EntryKind::Change,
                one_line(prompt),
                mark,
                &doc,
            )?;
            outcome.entry = Some(entry.clone());
            self.emit(SessionEvent::HistoryRecorded { entry }, on_event);
        }
        Ok(outcome)
    }

    fn emit(&mut self, event: SessionEvent, on_event: &mut impl FnMut(&SessionEvent)) {
        self.apply(&event);
        on_event(&event);
    }

    /// Fold an event into the transcript and the chat's state.
    fn apply(&mut self, event: &SessionEvent) {
        if let SessionEvent::Models { models: Some(m) } = event {
            self.models = Some(m.clone());
        }
        self.record.apply(event);
    }

    /// Undo history entry `id`, or the newest change that is not undone yet.
    /// Fails when the file changed after that entry.
    pub fn undo(&mut self, id: Option<&str>) -> anyhow::Result<HistoryEntry> {
        let entry = undo_in(&mut self.history, &self.path, &*self.buffer, id)?;
        self.known_disk = Some(self.buffer.text().into_bytes());
        self.record.apply(&SessionEvent::HistoryRecorded {
            entry: entry.clone(),
        });
        self.store.save(&self.record)?;
        Ok(entry)
    }
}

impl Drop for FileChat {
    fn drop(&mut self) {
        self.conn.unregister(&self.session_id);
    }
}

/// Undo without an agent: restore the mark of entry `id` (or the newest
/// change that is not undone yet) into `buffer`, write it to `path`, and
/// record the undo. The file's bytes then equal the mark exactly.
pub fn undo(
    data: &DataDir,
    path: &Path,
    buffer: &dyn TextBuffer,
    id: Option<&str>,
) -> anyhow::Result<HistoryEntry> {
    let path = canonical(path);
    let mut history = History::open(data, &path)?;
    let entry = undo_in(&mut history, &path, buffer, id)?;
    let store = ChatStore::new(data);
    if let Some(mut record) = store.load(&path)? {
        record.apply(&SessionEvent::HistoryRecorded {
            entry: entry.clone(),
        });
        store.save(&record)?;
    }
    Ok(entry)
}

fn undo_in(
    history: &mut History,
    path: &Path,
    buffer: &dyn TextBuffer,
    id: Option<&str>,
) -> anyhow::Result<HistoryEntry> {
    let target = match id {
        Some(id) => id.to_string(),
        None => history
            .last_undoable()
            .map(|e| e.id.clone())
            .ok_or_else(|| anyhow::anyhow!("nothing to undo for {}", path.display()))?,
    };
    let current = buffer.text().into_bytes();
    let entry = history
        .entry(&target)
        .ok_or_else(|| anyhow::anyhow!("no history entry `{target}`"))?;
    history.check_undo(entry, &current)?;
    let restored = history.mark(&target)?;
    let text = String::from_utf8(restored.clone())
        .map_err(|_| anyhow::anyhow!("the snapshot is not UTF-8 text"))?;
    write_atomic(path, &restored)?;
    buffer.set_text(&text)?;
    buffer.saved();
    let (_, entry) = history.undo(&target, &current, Author::Person)?;
    Ok(entry)
}
