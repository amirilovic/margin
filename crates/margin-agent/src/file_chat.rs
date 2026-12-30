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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::chat_store::{
    Attachment, ChatRecord, ChatStore, LOST_SESSION_TEXT, TranscriptItem, move_file_data,
};
use crate::client::{AgentConnection, AgentPool, RouteToken, SessionRoute, SteerOutcome};
use crate::data_dir::{DataDir, write_atomic};
use crate::document::{TextBuffer, lock};
use crate::draft::{DraftSaver, DraftTools};
use crate::events::{AgentCommand, ChangeVia, ModelSelector, SessionEvent, command_in};
use crate::history::{Author, EntryKind, History, HistoryEntry, one_line};
use crate::mcp::{McpEndpoint, ShimCommand, ToolActivity};
use crate::policy::canonical;
use crate::tools::{EditorTools, FilteredTools, TextDocumentTools};

/// Settings for opening a file's chat.
#[derive(Clone)]
pub struct FileChatOptions {
    pub data: DataDir,
    /// How the agent starts the MCP shim.
    pub shim: ShimCommand,
    /// Try `session/load` for a saved chat. Default true.
    pub resume: bool,
    /// Saves the document's untitled draft, for the `save_draft` tool. `None` for the CLI and
    /// for files that are saved already.
    pub draft: Option<Arc<dyn DraftSaver>>,
    /// Write the chat's record when the session opens. Default true. A start without a prompt
    /// turns it off, so a chat nobody wrote in leaves no file; the first prompt saves it.
    pub save_on_open: bool,
}

impl std::fmt::Debug for FileChatOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileChatOptions")
            .field("data", &self.data)
            .field("shim", &self.shim)
            .field("resume", &self.resume)
            .field("draft", &self.draft.is_some())
            .field("save_on_open", &self.save_on_open)
            .finish()
    }
}

impl FileChatOptions {
    pub fn new(data: DataDir, shim: ShimCommand) -> Self {
        Self {
            data,
            shim,
            resume: true,
            draft: None,
            save_on_open: true,
        }
    }
}

/// A file's MCP server, started before the agent connects.
pub struct PreparedChat {
    endpoint: McpEndpoint,
    activity: mpsc::UnboundedReceiver<ToolActivity>,
    relocated: mpsc::UnboundedReceiver<PathBuf>,
}

impl PreparedChat {
    /// The endpoint's socket path.
    pub fn socket_path(&self) -> &Path {
        self.endpoint.socket_path()
    }

    /// The endpoint's token.
    pub fn token(&self) -> &str {
        self.endpoint.token()
    }

    /// The endpoint, for [`AgentPool::connect_for`].
    pub fn endpoint(&self) -> &McpEndpoint {
        &self.endpoint
    }
}

/// Context the person attached to a prompt, such as their selection.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PromptContext {
    /// Short label shown in the chat, for example `Lines 14–18`.
    pub label: String,
    /// What the agent receives as an extra text block with the prompt.
    pub text: String,
    /// The part of an earlier message the question is about. The transcript keeps it.
    pub quote: Option<String>,
    /// Who sent the message when it came from outside the window. The transcript keeps it. A
    /// context with only a sender has no label and no text, and sends no extra block.
    pub sender: Option<String>,
}

impl PromptContext {
    /// `context` with a quote of an earlier message added. The label stays as it was, empty when
    /// there was no context. The quote block comes first in the text.
    pub fn with_quote(context: Option<PromptContext>, quote: &str) -> PromptContext {
        let longest_run = quote.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat((longest_run + 1).max(3));
        let block = format!(
            "The person is asking about this part of an earlier message in this chat:\n{fence}\n{quote}\n{fence}"
        );
        let context = context.unwrap_or_default();
        let text = if context.text.is_empty() {
            block
        } else {
            format!("{block}\n\n{}", context.text)
        };
        PromptContext {
            label: context.label,
            text,
            quote: Some(quote.to_string()),
            sender: context.sender,
        }
    }

    /// The person's selection in a text document: `range` is a byte range
    /// into `text`. The label names the lines, the agent gets the lines and
    /// the selected text.
    pub fn selection(file_name: &str, text: &str, range: std::ops::Range<usize>) -> Option<Self> {
        if range.start >= range.end
            || range.end > text.len()
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return None;
        }
        let (first, last) = selection_lines(text, &range);
        let label = if first == last {
            format!("Line {first}")
        } else {
            format!("Lines {first}\u{2013}{last}")
        };
        let lines = if first == last {
            format!("line {first}")
        } else {
            format!("lines {first}-{last}")
        };
        Some(Self {
            text: format!(
                "The person selected {lines} of {file_name} (bytes {}..{}):\n```\n{}\n```",
                range.start,
                range.end,
                &text[range.clone()]
            ),
            quote: None,
            label,
            sender: None,
        })
    }
}

/// The 1-based first and last line a byte range covers. A selection that
/// ends at the start of a line does not count that line.
pub fn selection_lines(text: &str, range: &std::ops::Range<usize>) -> (usize, usize) {
    let line_at = |offset: usize| text[..offset].matches('\n').count() + 1;
    let first = line_at(range.start);
    let mut end = range.end;
    if end > range.start && text[..end].ends_with('\n') {
        end -= 1;
    }
    (first, line_at(end).max(first))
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

/// A message the running turn took, on its way into the transcript.
#[derive(Debug)]
pub struct SteeredMessage {
    text: String,
    context: Option<String>,
    quote: Option<String>,
    attachments: Vec<Attachment>,
    sender: Option<String>,
}

/// Sends messages into the running turn of a chat from another task. Unlike a prompt, a steered
/// message does not wait for the turn to end.
#[derive(Clone)]
pub struct Steerer {
    conn: Arc<AgentConnection>,
    session_id: String,
    supported: bool,
    /// The open document, which the steered message links last, as a prompt does.
    document: Arc<Mutex<PathBuf>>,
    /// Steers sent and not answered yet. The turn waits for them before it ends.
    in_flight: Arc<AtomicUsize>,
    tx: mpsc::UnboundedSender<SteeredMessage>,
}

impl Steerer {
    /// Whether the agent takes steered messages.
    pub fn supported(&self) -> bool {
        self.supported
    }

    /// Send a message into the running turn. [`SteerOutcome::Delivered`] means the chat records
    /// it in the transcript, in the turn it joined.
    ///
    /// The steer counts as in flight from this call on, not from the first poll of the returned
    /// future, so a turn that ends in between still waits for it.
    pub fn steer(
        &self,
        text: &str,
        context: Option<&PromptContext>,
        attachments: &[Attachment],
    ) -> impl std::future::Future<Output = SteerOutcome> + Send + 'static {
        let supported = self.supported;
        let guard = supported.then(|| InFlight::new(&self.in_flight));
        let document = lock(&self.document).clone();
        let blocks = self.conn.prompt_blocks(
            text,
            context.map(|c| c.text.as_str()).filter(|t| !t.is_empty()),
            attachments,
            Some(&document),
        );
        let conn = self.conn.clone();
        let session_id = self.session_id.clone();
        let tx = self.tx.clone();
        let message = SteeredMessage {
            text: text.to_string(),
            context: context.map(|c| c.label.clone()).filter(|l| !l.is_empty()),
            quote: context.and_then(|c| c.quote.clone()),
            attachments: attachments.to_vec(),
            sender: context.and_then(|c| c.sender.clone()),
        };
        async move {
            // The guard lowers the count when this future ends or is dropped, after the
            // message is queued for the chat.
            let _guard = guard;
            if !supported {
                return SteerOutcome::NotRunning;
            }
            let outcome = conn.steer(&session_id, blocks).await;
            if outcome == SteerOutcome::Delivered {
                let _ = tx.send(message);
            }
            outcome
        }
    }
}

/// Keeps a steer counted as in flight until it is dropped.
struct InFlight(Arc<AtomicUsize>);

impl InFlight {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// One file's chat.
pub struct FileChat {
    path: PathBuf,
    /// Where the agent core saves, when that is not `path`: a file format the editor opens but
    /// cannot write, such as FigJam's `.jam`. The first save moves the chat to this file.
    write_to: Option<PathBuf>,
    data: DataDir,
    conn: Arc<AgentConnection>,
    buffer: Arc<dyn TextBuffer>,
    /// The session's event channel, kept to register the session again after a move.
    events_tx: mpsc::UnboundedSender<SessionEvent>,
    session_id: String,
    /// Which route of the session is this chat's, so closing it leaves a newer chat's route alone.
    route: RouteToken,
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
    /// The commands the agent reported last.
    commands: Vec<AgentCommand>,
    /// Messages a [`Steerer`] delivered, not yet in the transcript.
    steered: mpsc::UnboundedReceiver<SteeredMessage>,
    steerer: Steerer,
    /// Paths the agent saved the untitled draft at, through `save_draft`. The turn moves the chat
    /// there.
    relocated: mpsc::UnboundedReceiver<PathBuf>,
    /// The person's Stop flag. A running turn cancels the session while it is set.
    stop: Option<Arc<AtomicBool>>,
}

impl FileChat {
    /// Open the chat of a text file with [`TextDocumentTools`].
    pub async fn open(
        conn: Arc<AgentConnection>,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let tools = Self::text_tools(path, buffer.clone());
        Self::open_with_tools(conn, path, buffer, tools, options).await
    }

    /// The tools [`FileChat::open`] gives a text file, for [`FileChat::open_connecting`].
    pub fn text_tools(path: &Path, buffer: Arc<dyn TextBuffer>) -> Arc<dyn EditorTools> {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "document".into());
        Arc::new(TextDocumentTools::new(buffer, file_name))
    }

    /// Open the chat of a file whose editor provides its own tools.
    pub async fn open_with_tools(
        conn: Arc<AgentConnection>,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        tools: Arc<dyn EditorTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let prepared = Self::prepare(path, tools, options).await?;
        Self::open_prepared(conn, path, buffer, prepared, options).await
    }

    /// Start the file's MCP server before any agent process exists. An agent that gets its
    /// endpoint through its environment is started with [`AgentPool::connect_for`] and this.
    pub async fn prepare(
        path: &Path,
        tools: Arc<dyn EditorTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<PreparedChat> {
        let doc_id = canonical(path).to_string_lossy().into_owned();
        Self::prepare_filtered(Arc::new(FilteredTools::new(tools, doc_id)), options).await
    }

    /// [`FileChat::prepare`] with a filter the caller keeps, so the agent's calls and the
    /// caller's own share one instance and its one-call-at-a-time lock.
    pub async fn prepare_filtered(
        tools: Arc<FilteredTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<PreparedChat> {
        let (activity_tx, activity) = mpsc::unbounded_channel();
        let (relocated_tx, relocated) = mpsc::unbounded_channel();
        let draft = options.draft.clone().map(|saver| DraftTools {
            saver,
            relocated: relocated_tx,
        });
        let endpoint = McpEndpoint::start_with_draft(tools, activity_tx, draft).await?;
        Ok(PreparedChat {
            endpoint,
            activity,
            relocated,
        })
    }

    /// Connect to `agent` with the endpoint of `prepared` in its environment when the agent
    /// wants that, then open the chat.
    pub async fn open_connecting(
        pool: &AgentPool,
        agent: &str,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        tools: Arc<dyn EditorTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let doc_id = canonical(path).to_string_lossy().into_owned();
        let tools = Arc::new(FilteredTools::new(tools, doc_id));
        Self::open_connecting_filtered(pool, agent, path, buffer, tools, options).await
    }

    /// [`FileChat::open_connecting`] with a filter the caller keeps.
    pub async fn open_connecting_filtered(
        pool: &AgentPool,
        agent: &str,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        tools: Arc<FilteredTools>,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let prepared = Self::prepare_filtered(tools, options).await?;
        let conn = pool.connect_for(agent, Some(&prepared.endpoint)).await?;
        Self::open_prepared(conn, path, buffer, prepared, options).await
    }

    /// [`FileChat::open_with_tools`] with an endpoint started by [`FileChat::prepare`].
    pub async fn open_prepared(
        conn: Arc<AgentConnection>,
        path: &Path,
        buffer: Arc<dyn TextBuffer>,
        prepared: PreparedChat,
        options: &FileChatOptions,
    ) -> anyhow::Result<Self> {
        let path = canonical(path);
        let cwd = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("/"));
        let PreparedChat {
            endpoint,
            activity,
            relocated,
        } = prepared;
        endpoint.set_takes_images(conn.takes_images());
        let mcp = vec![endpoint.acp_server(&options.shim)];

        let store = ChatStore::new(&options.data);
        let mut record = store.load(&path)?.unwrap_or_else(|| ChatRecord::new(&path));
        let history = History::open(&options.data, &path)?;
        let (events_tx, events) = mpsc::unbounded_channel();

        let saved_session = record
            .chat(conn.agent_id())
            .and_then(|chat| chat.session_id.clone())
            .filter(|_| options.resume);

        let mut start = SessionStart::New;
        let mut session = None;
        let mut replayed_commands = None;
        if let Some(saved) = saved_session {
            if conn.supports_load() {
                // Replayed history goes to a separate channel: the saved
                // transcript is already the record of it.
                let (replay_tx, mut replay_rx) = mpsc::unbounded_channel();
                let replay_route = conn.register(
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
                        while let Ok(event) = replay_rx.try_recv() {
                            replayed += 1;
                            // The agent sends its commands during the replay; the panel needs them.
                            if let SessionEvent::Commands { .. } = event {
                                replayed_commands = Some(event);
                            }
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
                        conn.unregister_route(&saved, replay_route);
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
        let route = conn.register(
            &session_id,
            SessionRoute {
                document: path.clone(),
                buffer: buffer.clone(),
                events: events_tx.clone(),
            },
        );

        // Delivered through the events, so the panel and `commands()` get it as for a new session.
        if let Some(event) = replayed_commands {
            let _ = events_tx.send(event);
        }

        record.agent = Some(conn.agent_id().to_string());
        let chat = record.chat_mut(conn.agent_id());
        chat.session_id = Some(session_id.clone());
        if let SessionStart::LoadFailed { reason } = &start {
            log::warn!(
                "{} could not load its saved session: {reason}",
                conn.agent_id()
            );
            if !matches!(chat.items.last(), Some(TranscriptItem::Notice { text }) if text == LOST_SESSION_TEXT)
            {
                chat.items.push(TranscriptItem::Notice {
                    text: LOST_SESSION_TEXT.into(),
                });
            }
        }
        if options.save_on_open {
            store.save(&record)?;
        }

        let known_disk = if buffer.tracks_document() && buffer.file_holds_document(&path) {
            std::fs::read(&path).ok()
        } else {
            None
        };
        let (steered_tx, steered) = mpsc::unbounded_channel();
        let steerer = Steerer {
            supported: conn.steering(),
            conn: conn.clone(),
            session_id: session_id.clone(),
            document: Arc::new(Mutex::new(path.clone())),
            in_flight: Arc::new(AtomicUsize::new(0)),
            tx: steered_tx,
        };
        Ok(Self {
            path,
            write_to: None,
            data: options.data.clone(),
            conn,
            buffer,
            events_tx,
            session_id,
            route,
            start,
            endpoint,
            known_disk,
            events,
            activity,
            history,
            store,
            record,
            models,
            commands: Vec::new(),
            steered,
            steerer,
            relocated,
            stop: None,
        })
    }

    /// Cancel the running turn whenever `stop` is set, however early the person pressed Stop.
    pub fn set_stop(&mut self, stop: Arc<AtomicBool>) {
        self.stop = Some(stop);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Save to `path` instead of the opened file, which stays as it is. The first save moves the
    /// chat, its history and its session to `path`, and [`FileChat::path`] returns it from then on.
    pub fn set_write_to(&mut self, path: Option<PathBuf>) {
        self.write_to = path.map(|p| canonical(&p));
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

    /// The commands and skills the agent reported last. Empty until it reports any.
    pub fn commands(&self) -> &[AgentCommand] {
        &self.commands
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            conn: self.conn.clone(),
            session_id: self.session_id.clone(),
        }
    }

    /// Sends messages into a running turn.
    pub fn steerer(&self) -> Steerer {
        self.steerer.clone()
    }

    /// Records a delivered steered message in the transcript, after the text that streamed
    /// before it.
    fn take_steered(
        &mut self,
        message: SteeredMessage,
        on_event: &mut impl FnMut(&SessionEvent),
    ) -> anyhow::Result<()> {
        while let Ok(event) = self.events.try_recv() {
            self.apply(&event);
            on_event(&event);
        }
        let SteeredMessage {
            text,
            context,
            quote,
            attachments,
            sender,
        } = message;
        self.emit(
            SessionEvent::UserSteered {
                text,
                context,
                quote,
                attachments,
                sender,
            },
            on_event,
        );
        self.store.save(&self.record)?;
        Ok(())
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
        self.record.chat_mut(self.conn.agent_id()).model = Some(model_id.to_string());
        self.store.save(&self.record)?;
        Ok(())
    }

    /// Run one turn. `on_event` sees every event as it arrives.
    pub async fn prompt(
        &mut self,
        text: &str,
        on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        self.prompt_with_context(text, None, on_event).await
    }

    /// Run one turn with context the person attached, such as their
    /// selection. The transcript keeps the context's label.
    pub async fn prompt_with_context(
        &mut self,
        text: &str,
        context: Option<&PromptContext>,
        on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        self.prompt_with_attachments(text, context, &[], on_event)
            .await
    }

    /// Whether the agent takes images in a prompt.
    pub fn takes_images(&self) -> bool {
        self.conn.takes_images()
    }

    /// Step 1 of a turn: reload a change on disk the document has not diverged from, and take
    /// the mark and the disk as Margin knows it. Returns `(mark, disk_before)`.
    fn begin_turn(
        &mut self,
        on_event: &mut impl FnMut(&SessionEvent),
    ) -> anyhow::Result<(Vec<u8>, Option<Vec<u8>>)> {
        // A change on disk since Margin last saw the file: reload it when the
        // document has no unsaved edits; otherwise the turn's end treats it
        // as a conflict.
        let tracks = self.buffer.tracks_document();
        let disk_now = if tracks && self.buffer.file_holds_document(&self.path) {
            std::fs::read(&self.path).ok()
        } else {
            self.known_disk.clone()
        };
        let doc_now = if tracks {
            self.buffer.bytes()?
        } else {
            Vec::new()
        };
        if disk_now != self.known_disk
            && let Some(disk) = &disk_now
            && self.known_disk.as_deref() == Some(doc_now.as_slice())
            && self.buffer.can_hold(disk)
        {
            self.buffer.set_bytes(disk)?;
            self.buffer.saved();
            self.known_disk = disk_now.clone();
            self.emit(
                SessionEvent::Notice {
                    text: "Reloaded the file: it changed on disk since the last turn.".into(),
                },
                on_event,
            );
        } else if disk_now != self.known_disk && disk_now.as_deref() == Some(doc_now.as_slice()) {
            // The disk already holds the document, for example after the
            // person saved in the editor. Nothing to reconcile.
            self.known_disk = disk_now.clone();
        }
        // The disk as Margin knows it. When the reload above did not happen
        // because of unsaved edits, the disk differs from this and the end of
        // the turn keeps the disk version in history before saving.
        let disk_before = self.known_disk.clone();
        let mark = if tracks {
            self.buffer.bytes()?
        } else {
            Vec::new()
        };
        while self.activity.try_recv().is_ok() {}
        // A message delivered after the last turn ended still belongs in the transcript.
        while let Ok(message) = self.steered.try_recv() {
            self.take_steered(message, on_event)?;
        }
        Ok((mark, disk_before))
    }

    /// Waits for the next session update outside a prompt. Cancel-safe.
    pub async fn next_unprompted(&mut self) -> Option<SessionEvent> {
        let event = self.events.recv().await;
        match &event {
            Some(SessionEvent::Commands { commands }) => self.commands = commands.clone(),
            Some(SessionEvent::Models { models: Some(m) }) => self.models = Some(m.clone()),
            _ => {}
        }
        event
    }

    /// Whether the agent's report of `event` is a setting of the session and not a turn of the
    /// agent's own: its commands, its models, its mode.
    pub fn is_session_setting(event: &SessionEvent) -> bool {
        matches!(
            event,
            SessionEvent::Commands { .. } | SessionEvent::Models { .. } | SessionEvent::Mode { .. }
        )
    }

    /// Runs a turn the agent started on its own, which began with `first`. The turn ends after
    /// `quiet` without an update, once Margin's tools are idle. The mark is the document when
    /// `first` arrived, so the turn's edit gets its own history entry.
    pub async fn run_unprompted(
        &mut self,
        first: SessionEvent,
        quiet: Duration,
        mut on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        let (mark, mut disk_before) = self.begin_turn(&mut on_event)?;
        // The agent saved the untitled draft during this turn: the chat moved with it.
        let mut relocated = false;
        self.apply(&first);
        on_event(&first);
        loop {
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => {
                    self.apply(&event);
                    on_event(&event);
                }
                Some(message) = self.steered.recv() => {
                    self.take_steered(message, &mut on_event)?;
                }
                Some(path) = self.relocated.recv() => {
                    if self.relocate(path) {
                        disk_before = self.known_disk.clone();
                        relocated = true;
                    }
                }
                () = tokio::time::sleep(quiet) => {
                    if !self.endpoint.wait_idle(Duration::from_secs(10)).await {
                        log::warn!("a Margin tool call was still running 10 s after the turn ended");
                    }
                    // An update that came in while the tools finished keeps the turn going.
                    if self.events.is_empty() {
                        break;
                    }
                }
            }
        }
        while let Ok(message) = self.steered.try_recv() {
            self.take_steered(message, &mut on_event)?;
        }
        while let Ok(path) = self.relocated.try_recv() {
            if self.relocate(path) {
                disk_before = self.known_disk.clone();
                relocated = true;
            }
        }
        while let Ok(event) = self.events.try_recv() {
            self.apply(&event);
            on_event(&event);
        }
        let mut tools = Vec::new();
        while let Ok(activity) = self.activity.try_recv() {
            tools.push(activity);
        }
        let mut outcome = self.finish_turn(
            "The agent's own turn",
            &mark,
            disk_before.as_deref(),
            relocated,
            &mut on_event,
        )?;
        outcome.stop_reason = "end_turn".into();
        outcome.tools = tools;
        self.store.save(&self.record)?;
        Ok(outcome)
    }

    /// Run one turn with context and attachments. The transcript keeps the
    /// context's label and the attachments.
    pub async fn prompt_with_attachments(
        &mut self,
        text: &str,
        context: Option<&PromptContext>,
        attachments: &[Attachment],
        on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        self.prompt_as(text, context, attachments, false, on_event)
            .await
    }

    /// [`FileChat::prompt_with_attachments`], where `as_command` says the caller already knows
    /// `text` runs one of the agent's commands, from a list it saved earlier. The text goes out
    /// as a command then, even when this session has not reported its list yet.
    pub async fn prompt_as(
        &mut self,
        text: &str,
        context: Option<&PromptContext>,
        attachments: &[Attachment],
        as_command: bool,
        mut on_event: impl FnMut(&SessionEvent),
    ) -> anyhow::Result<TurnOutcome> {
        let (mark, mut disk_before) = self.begin_turn(&mut on_event)?;
        // The agent saved the untitled draft during this turn: the chat moved with it.
        let mut relocated = false;

        // The agent's list can still be queued when nothing has polled the events yet, as in a
        // one-shot run. Take what is there, so the check below sees it.
        while let Ok(event) = self.events.try_recv() {
            self.apply(&event);
            on_event(&event);
        }
        // A command goes out as one text block. Context, quote and attachments do not travel
        // with it, and the transcript shows none of them.
        let is_command = as_command || command_in(text, &self.commands).is_some();
        let (context, attachments) = if is_command {
            (None, &[][..])
        } else {
            (context, attachments)
        };
        self.record.chat_mut(self.conn.agent_id()).push_user_from(
            text,
            context.map(|c| c.label.as_str()).filter(|l| !l.is_empty()),
            context.and_then(|c| c.quote.as_deref()),
            attachments,
            context.and_then(|c| c.sender.as_deref()),
        );
        self.store.save(&self.record)?;

        // The prompt is on the connection's queue before anything below can cancel it.
        let blocks = if is_command {
            AgentConnection::command_blocks(text)
        } else {
            self.conn.prompt_blocks(
                text,
                context.map(|c| c.text.as_str()).filter(|t| !t.is_empty()),
                attachments,
                Some(&self.path),
            )
        };
        let sent = match self.conn.start_prompt(&self.session_id, blocks) {
            Ok(sent) => sent,
            Err(e) => {
                self.finish_turn(
                    text,
                    &mark,
                    disk_before.as_deref(),
                    relocated,
                    &mut on_event,
                )?;
                self.store.save(&self.record)?;
                return Err(e);
            }
        };
        let mut prompt = tokio::spawn(sent);
        let mut stop_check = tokio::time::interval(Duration::from_millis(20));
        let mut cancel_sent = false;
        let response = loop {
            tokio::select! {
                biased;
                Some(event) = self.events.recv() => {
                    self.apply(&event);
                    on_event(&event);
                }
                Some(message) = self.steered.recv() => {
                    self.take_steered(message, &mut on_event)?;
                }
                Some(path) = self.relocated.recv() => {
                    if self.relocate(path) {
                        disk_before = self.known_disk.clone();
                        relocated = true;
                    }
                }
                _ = stop_check.tick(), if !cancel_sent => {
                    if self.stop.as_ref().is_some_and(|stop| stop.load(Ordering::SeqCst)) {
                        cancel_sent = true;
                        if let Err(err) = self.conn.cancel(&self.session_id) {
                            log::warn!("cannot cancel the turn: {err:#}");
                        }
                    }
                }
                result = &mut prompt => break result,
            }
        };
        // A steer the agent has not answered yet may still deliver: wait for it, so the message
        // is in this turn's transcript.
        let waited = std::time::Instant::now();
        while self.steerer.in_flight.load(Ordering::SeqCst) > 0
            && waited.elapsed() < Duration::from_secs(10)
        {
            tokio::select! {
                Some(message) = self.steered.recv() => {
                    self.take_steered(message, &mut on_event)?;
                }
                () = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
        while let Ok(message) = self.steered.try_recv() {
            self.take_steered(message, &mut on_event)?;
        }
        // A tool call can still be running when the agent answers, for
        // example after a cancel. Let it land before saving.
        if !self.endpoint.wait_idle(Duration::from_secs(10)).await {
            log::warn!("a Margin tool call was still running 10 s after the turn ended");
        }
        // A save the agent asked for as the turn ended.
        while let Ok(path) = self.relocated.try_recv() {
            if self.relocate(path) {
                disk_before = self.known_disk.clone();
                relocated = true;
            }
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
                self.finish_turn(
                    text,
                    &mark,
                    disk_before.as_deref(),
                    relocated,
                    &mut on_event,
                )?;
                self.store.save(&self.record)?;
                return Err(e);
            }
            Err(e) => anyhow::bail!("prompt task failed: {e}"),
        };
        let mut outcome = self.finish_turn(
            text,
            &mark,
            disk_before.as_deref(),
            relocated,
            &mut on_event,
        )?;
        outcome.stop_reason = serde_json::to_value(response.stop_reason)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "unknown".into());
        outcome.tools = tools;
        self.store.save(&self.record)?;
        Ok(outcome)
    }

    /// Steps 3 and 4 of a turn: pick up disk changes, save, record history. `relocated` is set
    /// when the agent saved the untitled draft during the turn. `disk_before` is then the bytes
    /// of that save, and the unsaved edits from before the turn are not a separate history step,
    /// since the save wrote them.
    fn finish_turn(
        &mut self,
        prompt: &str,
        mark: &[u8],
        disk_before: Option<&[u8]>,
        relocated: bool,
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
        // A document the core does not follow has nothing to reload, save or record.
        if !self.buffer.tracks_document() {
            return Ok(outcome);
        }
        // A file the editor opens by path is not read: it is no copy of the document.
        let disk_after = if self.buffer.file_holds_document(&self.path) {
            std::fs::read(&self.path).ok()
        } else {
            disk_before.map(<[u8]>::to_vec)
        };
        if disk_after.as_deref() != disk_before
            && let Some(disk) = &disk_after
        {
            let doc_now = self.buffer.bytes()?;
            // Reload only when nothing else changed the document: no edits in
            // this turn and no unsaved edits from before it.
            if doc_now == mark && disk_before == Some(mark) {
                match self.buffer.can_hold(disk) {
                    true => {
                        self.buffer.set_bytes(disk)?;
                        outcome.external_reload = true;
                        self.emit(
                            SessionEvent::DocumentChanged {
                                change: ChangeVia::ExternalReload,
                            },
                            on_event,
                        );
                    }
                    false => {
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
                let doc_now = self.buffer.bytes()?;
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

        let mut doc = self.buffer.bytes()?;
        if doc != mark {
            outcome.changed = true;
            let target = self.write_to.clone().unwrap_or_else(|| self.path.clone());
            // The file existed before the turn and is gone now: it was renamed, moved or deleted.
            // Writing would create the old path again, so the edits stay in the editor, unsaved.
            if target == self.path && disk_before.is_some() && disk_after.is_none() {
                self.emit(
                    SessionEvent::Notice {
                        text: "The file moved or was deleted during the turn, so Margin did not save it. The edits are in the editor, unsaved.".into(),
                    },
                    on_event,
                );
                return Ok(outcome);
            }
            // Unsaved edits from before the turn go to disk with the turn's save. They get a step
            // of their own, so every version this save replaces stays in history. A conflict
            // already kept the disk version above, and a save to another file replaces nothing.
            let carried = disk_before
                .filter(|disk| {
                    *disk != mark && target == self.path && !outcome.external_conflict && !relocated
                })
                .map(<[u8]>::to_vec);
            if target != self.path || disk_after.as_deref() != Some(doc.as_slice()) {
                let to_save = self.buffer.bytes_to_save()?;
                if let Err(err) = write_atomic(&target, &to_save) {
                    self.buffer.save_failed(&err.to_string());
                    return Err(err.into());
                }
                doc = to_save;
                outcome.saves += 1;
                self.emit(SessionEvent::Saved { bytes: doc.len() }, on_event);
            }
            self.known_disk = Some(doc.clone());
            self.buffer.saved();
            if target != self.path {
                let opened = self.path.clone();
                self.move_to(target)?;
                self.emit(
                    SessionEvent::Notice {
                        text: moved_notice(&opened, &self.path),
                    },
                    on_event,
                );
            }
            if let Some(disk) = carried {
                let kept = self.history.record(
                    Author::Person,
                    EntryKind::Change,
                    "Saved with the agent's turn",
                    &disk,
                    mark,
                )?;
                self.emit(SessionEvent::HistoryRecorded { entry: kept }, on_event);
            }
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

    /// The file at `path` as the core knows it, or `None` when the editor opens it by path.
    fn read_disk(&self, path: &Path) -> Option<Vec<u8>> {
        if self.buffer.file_holds_document(path) {
            std::fs::read(path).ok()
        } else {
            None
        }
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
        if let SessionEvent::Commands { commands } = event {
            self.commands = commands.clone();
        }
        self.record.chat_mut(self.conn.agent_id()).apply(event);
    }

    /// The agent saved the untitled draft at `path` (already written there by the app): move the
    /// chat's record, history and attachments to the new file and follow it. Returns the bytes of
    /// the file in `known_disk`. Returns whether the chat moved.
    fn relocate(&mut self, path: PathBuf) -> bool {
        let path = canonical(&path);
        if path == self.path {
            return false;
        }
        if let Err(err) = self
            .store
            .save(&self.record)
            .and_then(|()| move_file_data(&self.data, &self.path, &path))
        {
            log::warn!("cannot move the chat data to {}: {err:#}", path.display());
        }
        if let Err(err) = self.move_to(path.clone()) {
            log::warn!("cannot move the chat to {}: {err:#}", path.display());
            return false;
        }
        self.known_disk = self.read_disk(&path);
        true
    }

    /// Moves the chat to `path` after the first save there: the transcript, the history and the
    /// session's document all follow. The file it came from is left as it is.
    fn move_to(&mut self, path: PathBuf) -> anyhow::Result<()> {
        self.history = History::open(&self.data, &path)?;
        self.record.path = path.clone();
        self.store.save(&self.record)?;
        *lock(&self.steerer.document) = path.clone();
        self.route = self.conn.register(
            &self.session_id,
            SessionRoute {
                document: path.clone(),
                buffer: self.buffer.clone(),
                events: self.events_tx.clone(),
            },
        );
        self.path = path;
        self.write_to = None;
        Ok(())
    }

    /// Undo history entry `id`, or the newest change that is not undone yet.
    /// Fails when the file changed after that entry.
    pub fn undo(&mut self, id: Option<&str>) -> anyhow::Result<HistoryEntry> {
        let entry = undo_in(&mut self.history, &self.path, &*self.buffer, id)?;
        self.known_disk = self.buffer.bytes().ok();
        self.record
            .chat_mut(self.conn.agent_id())
            .apply(&SessionEvent::HistoryRecorded {
                entry: entry.clone(),
            });
        self.store.save(&self.record)?;
        Ok(entry)
    }
}

impl FileChat {
    /// Take the file on disk as known, for example after the person saved it
    /// in the editor, so the next turn does not treat it as an outside
    /// change.
    pub fn sync_disk(&mut self) {
        self.known_disk = self.read_disk(&self.path);
    }

    /// Put `bytes` back as the document, for example the version the file
    /// had when it was opened, and record it as a step by the person.
    pub fn restore(&mut self, bytes: &[u8], summary: &str) -> anyhow::Result<HistoryEntry> {
        let entry = restore_in(&mut self.history, &self.path, &*self.buffer, bytes, summary)?;
        self.known_disk = Some(bytes.to_vec());
        self.record
            .chat_mut(self.conn.agent_id())
            .apply(&SessionEvent::HistoryRecorded {
                entry: entry.clone(),
            });
        self.store.save(&self.record)?;
        Ok(entry)
    }
}

/// The chat notice after the first save moved the chat from `opened` to `saved`.
fn moved_notice(opened: &Path, saved: &Path) -> String {
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let kind = opened
        .extension()
        .map(|e| format!(".{} files", e.to_string_lossy()))
        .unwrap_or_else(|| "this file".into());
    format!(
        "Saved as {} next to {}, which stays as it was. This editor opens {kind} but can't write them.",
        name(saved),
        name(opened),
    )
}

impl Drop for FileChat {
    fn drop(&mut self) {
        self.conn.unregister_route(&self.session_id, self.route);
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
        if let Some(chat) = record.current_mut() {
            chat.apply(&SessionEvent::HistoryRecorded {
                entry: entry.clone(),
            });
        }
        store.save(&record)?;
    }
    Ok(entry)
}

/// Restore without an agent: write `bytes` into `buffer` and `path` and
/// record the step as the person's. See [`FileChat::restore`].
pub fn restore(
    data: &DataDir,
    path: &Path,
    buffer: &dyn TextBuffer,
    bytes: &[u8],
    summary: &str,
) -> anyhow::Result<HistoryEntry> {
    let path = canonical(path);
    let mut history = History::open(data, &path)?;
    let entry = restore_in(&mut history, &path, buffer, bytes, summary)?;
    let store = ChatStore::new(data);
    if let Some(mut record) = store.load(&path)? {
        if let Some(chat) = record.current_mut() {
            chat.apply(&SessionEvent::HistoryRecorded {
                entry: entry.clone(),
            });
        }
        store.save(&record)?;
    }
    Ok(entry)
}

fn restore_in(
    history: &mut History,
    path: &Path,
    buffer: &dyn TextBuffer,
    bytes: &[u8],
    summary: &str,
) -> anyhow::Result<HistoryEntry> {
    if !buffer.can_hold(bytes) {
        anyhow::bail!("the version is not UTF-8 text");
    }
    let current = buffer.bytes()?;
    if current == bytes {
        anyhow::bail!("the file already is that version");
    }
    write_atomic(path, bytes)?;
    buffer.set_bytes(bytes)?;
    buffer.saved();
    history.record(Author::Person, EntryKind::Change, summary, &current, bytes)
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
    let current = buffer.bytes()?;
    let entry = history
        .entry(&target)
        .ok_or_else(|| anyhow::anyhow!("no history entry `{target}`"))?;
    history.check_undo(entry, &current)?;
    let restored = history.mark(&target)?;
    if !buffer.can_hold(&restored) {
        anyhow::bail!("the snapshot is not UTF-8 text");
    }
    write_atomic(path, &restored)?;
    buffer.set_bytes(&restored)?;
    buffer.saved();
    let (_, entry) = history.undo(&target, &current, Author::Person)?;
    Ok(entry)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::document::MemoryDocument;

    #[test]
    fn a_quote_goes_first_in_the_context_text_and_keeps_the_label() {
        let sel = PromptContext::selection("a.md", "one\ntwo\n", 0..3);
        let ctx = PromptContext::with_quote(sel.clone(), "some words");
        assert_eq!(ctx.label, "Line 1");
        assert_eq!(ctx.quote.as_deref(), Some("some words"));
        let quote_block = "The person is asking about this part of an earlier message in this chat:\n```\nsome words\n```";
        assert_eq!(ctx.text, format!("{quote_block}\n\n{}", sel.unwrap().text));
        let alone = PromptContext::with_quote(None, "some words");
        assert_eq!(alone.label, "");
        assert_eq!(alone.text, quote_block);
    }

    #[test]
    fn a_quote_with_a_fence_gets_a_longer_fence() {
        let ctx = PromptContext::with_quote(None, "see:\n```rust\nfn a() {}\n```");
        assert!(ctx.text.contains("\n````\nsee:"), "{}", ctx.text);
        assert!(ctx.text.ends_with("\n```\n````"), "{}", ctx.text);
        let ticks = PromptContext::with_quote(None, "a `````` b");
        assert!(ticks.text.contains("\n```````\na `````` b\n```````"));
    }

    #[test]
    fn selection_labels_name_the_lines() {
        let text = "one\ntwo\nthree\nfour\n";
        // "two\nthree\n" ends at the start of line 4, which does not count.
        let ctx = PromptContext::selection("a.md", text, 4..14).unwrap();
        assert_eq!(ctx.label, "Lines 2\u{2013}3");
        assert!(ctx.text.contains("lines 2-3 of a.md"));
        assert!(ctx.text.contains("two\nthree\n"));
        assert_eq!(
            PromptContext::selection("a.md", text, 5..6).unwrap().label,
            "Line 2"
        );
        assert!(PromptContext::selection("a.md", text, 3..3).is_none());
        assert!(PromptContext::selection("a.md", text, 3..99).is_none());
    }

    #[test]
    fn restore_writes_the_version_and_records_a_person_step() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::new(dir.path().join("data"));
        let path = dir.path().join("a.md");
        std::fs::write(&path, "new\n").unwrap();
        let doc = MemoryDocument::new("new\n");
        let entry = restore(&data, &path, &doc, b"old\n", "Restored").unwrap();
        assert_eq!(entry.by, Author::Person);
        assert_eq!(std::fs::read(&path).unwrap(), b"old\n");
        assert_eq!(doc.text(), "old\n");
        let history = History::open(&data, &canonical(&path)).unwrap();
        assert_eq!(history.mark(&entry.id).unwrap(), b"new\n");
        assert!(restore(&data, &path, &doc, b"old\n", "Restored").is_err());
    }
}
