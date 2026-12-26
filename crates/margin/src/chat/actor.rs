//! The tokio side of one tab's chat.
//!
//! One task per chat owns the [`FileChat`] and runs commands from the
//! [`super::ChatPanel`] one at a time: prompts, model and agent changes,
//! undo and restore. It reports back through [`Update`]s, which the panel
//! applies on the GPUI thread. The agent connects on the first prompt, so
//! restored tabs cost nothing until they are used.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use margin_agent::chat_store::{Attachment, ChatRecord, ChatStore};
use margin_agent::client::AgentPool;
use margin_agent::client::SteerOutcome;
use margin_agent::draft::DraftSaver;
use margin_agent::events::ModelSelector;
use margin_agent::file_chat::{self, Canceller, SessionStart, Steerer};
use margin_agent::history::HistoryEntry;
use margin_agent::tools::{FilteredTools, ToolError};
use margin_agent::{
    FileChat, FileChatOptions, PromptContext, SessionEvent, TextBuffer, TurnOutcome,
};
use tokio::sync::mpsc;

use crate::agents::{PermissionRequest, background_idle};

/// The answer to a [`Command::CallTool`] that reached the actor after its deadline. The tool was
/// not called.
pub const CALL_NOT_STARTED: &str = "the call did not start before its time ran out";

/// What the panel asks its chat to do.
pub enum Command {
    Prompt {
        text: String,
        context: Option<PromptContext>,
        attachments: Vec<Attachment>,
        agent: String,
        /// The panel's own list of commands, saved or live, says `text` runs one. The text goes
        /// out as a command even when the session has not reported its list yet.
        as_command: bool,
    },
    /// Start the agent and open the session without a prompt, so the panel gets the agent's
    /// models, commands and image support before the person sends. Writes no chat record.
    Connect { agent: String },
    /// The panel dropped the model it asked for: it is not offered, so none is set when the
    /// session opens.
    ForgetModel,
    /// Pick a model. Applied now when the session is open, otherwise when it
    /// opens.
    SetModel(String),
    /// Show another agent's chat of this file. The next prompt goes to that agent's own
    /// session, resumed when it has one.
    SwitchAgent { agent: String },
    /// Undo a history entry, or the newest undoable one.
    Undo(Option<String>),
    /// Put back the version the file had when it was opened.
    Restore { bytes: Vec<u8>, summary: String },
    /// The person saved the file in the editor.
    PersonSaved,
    /// Run a document tool for `margin call`. The actor runs it between its other commands, so
    /// it never overlaps a turn it started. A command that reaches the actor after `deadline` is
    /// answered with a timeout and does not run.
    CallTool {
        name: String,
        args: serde_json::Value,
        deadline: std::time::Instant,
        reply: std::sync::mpsc::Sender<Result<serde_json::Value, ToolError>>,
    },
}

/// What the chat reports back.
pub enum Update {
    /// The agent is starting or the session is opening.
    Connecting,
    /// The session is open.
    Opened {
        agent: String,
        models: Option<ModelSelector>,
        canceller: Canceller,
        /// Sends messages into a running turn.
        steerer: Steerer,
        start: SessionStart,
        /// Whether the agent takes images in a prompt.
        images: bool,
    },
    /// A `Connect` failed; the panel stops showing that the agent starts and keeps the reason
    /// for its menus.
    ConnectFailed { agent: String, reason: String },
    /// A chat that was started in the background and got no message dropped its session. The
    /// panel keeps the lists and forgets the session.
    BackgroundDropped,
    /// A session event, as it streams in.
    Event(SessionEvent),
    /// The turn ended.
    TurnDone(Result<TurnOutcome, String>),
    /// The agent started working without a prompt.
    OwnTurnStarted,
    /// The agent's own turn ended.
    OwnTurnDone(Result<TurnOutcome, String>),
    /// The person pressed Stop before the prompt was sent.
    Stopped,
    /// The model selector changed.
    Models(Option<ModelSelector>),
    /// An undo finished or was refused.
    Undone(Result<HistoryEntry, String>),
    /// A restore finished or was refused.
    Restored(Result<HistoryEntry, String>),
    /// The agent changed and the notice was saved to the transcript.
    Switched,
    /// A permission request the policy left to the person.
    Permission(PermissionRequest),
    /// The first save went to another file, and the chat moved there with it.
    Moved(PathBuf),
    /// The agent asks to save the untitled draft: the window answers it.
    SaveRequest(SaveRequest),
    /// A queued message was sent into the running turn. `generation` is the panel's Stop count
    /// when it was sent.
    Steered {
        id: u64,
        outcome: SteerOutcome,
        generation: u64,
    },
}

/// Where the answer to a [`SaveRequest`] goes.
type SaveReply = std::sync::mpsc::Sender<Result<PathBuf, String>>;

/// The agent's `save_draft` call, on its way to the window. The window answers it once, with the
/// path the draft was saved at or the reason it was not.
#[derive(Clone)]
pub struct SaveRequest {
    /// The path as the agent gave it.
    pub path: String,
    reply: Arc<Mutex<Option<SaveReply>>>,
}

impl SaveRequest {
    /// A request for `path`, and where its answer arrives.
    pub fn channel(path: String) -> (Self, std::sync::mpsc::Receiver<Result<PathBuf, String>>) {
        let (reply, answer) = std::sync::mpsc::channel();
        let request = Self {
            path,
            reply: Arc::new(Mutex::new(Some(reply))),
        };
        (request, answer)
    }

    /// Answer the agent. Only the first answer counts.
    pub fn answer(&self, result: Result<PathBuf, String>) {
        let reply = self.reply.lock().ok().and_then(|mut reply| reply.take());
        if let Some(reply) = reply {
            let _ = reply.send(result);
        }
    }
}

/// How long the agent's `save_draft` call waits for the window.
const SAVE_TIMEOUT: Duration = Duration::from_secs(60);

/// Hands the agent's `save_draft` call to the window, through the panel's updates.
struct WindowDraftSaver {
    updates: UnboundedSender<Update>,
    saved: Mutex<Option<PathBuf>>,
}

impl DraftSaver for WindowDraftSaver {
    fn saved_at(&self) -> Option<PathBuf> {
        self.saved.lock().ok().and_then(|saved| saved.clone())
    }

    fn save(&self, path: &str) -> Result<PathBuf, String> {
        let (request, answer) = SaveRequest::channel(path.to_string());
        self.updates
            .unbounded_send(Update::SaveRequest(request))
            .map_err(|_| "Margin closed this tab.".to_string())?;
        let saved = answer
            .recv_timeout(SAVE_TIMEOUT)
            .map_err(|_| "Margin did not answer within 60 seconds.".to_string())??;
        if let Ok(mut state) = self.saved.lock() {
            *state = Some(saved.clone());
        }
        Ok(saved)
    }
}

/// Everything the task needs. Built on the GPUI side, moved to tokio.
pub struct ActorSetup {
    pub path: PathBuf,
    pub buffer: Arc<dyn TextBuffer>,
    /// The document's tools as the agent sees them. The panel keeps the same instance for
    /// `margin call`.
    pub tools: Arc<FilteredTools>,
    /// Where to save when the editor cannot write the opened file's format.
    pub write_to: Option<PathBuf>,
    pub pool: Arc<AgentPool>,
    pub options: FileChatOptions,
    pub updates: UnboundedSender<Update>,
    /// Set while the tab is an untitled draft: a chat opened then offers the agent `save_draft`.
    pub untitled: Arc<AtomicBool>,
}

/// `stop` is set by the panel's Stop button. It is checked once the session is open, before the
/// prompt goes out, since there is nothing to cancel yet while the agent starts. After the prompt
/// is sent, the chat watches the flag and cancels the turn when it is set.
pub async fn run(
    setup: ActorSetup,
    mut commands: mpsc::UnboundedReceiver<Command>,
    stop: Arc<AtomicBool>,
) {
    let ActorSetup {
        mut path,
        buffer,
        tools,
        mut write_to,
        pool,
        options,
        updates,
        untitled,
    } = setup;
    // The chat keeps its path canonical; compare against the same form, so only a real move
    // (a `.jam` saved as `.figcraft`) counts as one.
    path = margin_agent::policy::canonical(&path);
    let send = |update: Update| {
        let _ = updates.unbounded_send(update);
    };
    // The options for a chat opened now: the draft tool only while the tab is untitled.
    let options_now = || {
        let mut options = options.clone();
        if untitled.load(Ordering::SeqCst) {
            options.draft = Some(Arc::new(WindowDraftSaver {
                updates: updates.clone(),
                saved: Mutex::new(None),
            }));
        }
        options
    };
    let mut chat: Option<FileChat> = None;
    // Whether the open chat offers `save_draft`.
    let mut draft_chat = false;
    let mut wanted_model: Option<String> = None;
    // Set when the agent's event channel closes, so the first branch stops spinning on `None`.
    let mut events_closed = false;
    // Commands that arrived while a start was running, and the one that aborted it.
    let mut waiting: VecDeque<Command> = VecDeque::new();
    // When a chat that was started in the background and not prompted since opened.
    let mut background_since: Option<tokio::time::Instant> = None;
    loop {
        let from_queue = waiting.pop_front();
        // An update outside a prompt starts a turn of the agent's own, except the agent's
        // settings. Commands wait while it runs. The first branch holds no borrow of `chat`
        // once it is ready.
        let command = if let Some(command) = from_queue {
            command
        } else {
            tokio::select! {
                biased;
                first = async {
                    match chat.as_mut() {
                        Some(open_chat) if !events_closed => open_chat.next_unprompted().await,
                        _ => std::future::pending().await,
                    }
                } => {
                    let (Some(first), Some(open_chat)) = (first, chat.as_mut()) else {
                        events_closed = true;
                        continue;
                    };
                    // The agent's lists and mode are not a turn.
                    if FileChat::is_session_setting(&first) {
                        send(Update::Event(first));
                        continue;
                    }
                    background_since = None;
                    send(Update::OwnTurnStarted);
                    let result = open_chat
                        .run_unprompted(first, unprompted_quiet(), |event| {
                            send(Update::Event(event.clone()));
                        })
                        .await;
                    if open_chat.path() != path {
                        path = open_chat.path().to_path_buf();
                        write_to = None;
                        send(Update::Moved(path.clone()));
                    }
                    send(Update::OwnTurnDone(result.map_err(|e| format!("{e:#}"))));
                    continue;
                }
                () = async {
                    match background_since {
                        Some(since) => tokio::time::sleep_until(since + background_idle()).await,
                        None => std::future::pending().await,
                    }
                } => {
                    chat = None;
                    background_since = None;
                    send(Update::BackgroundDropped);
                    continue;
                }
                command = commands.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
            }
        };
        match command {
            Command::Connect { agent } => {
                if chat.as_ref().is_none_or(|c| c.agent_id() != agent) {
                    chat = None;
                    background_since = None;
                    send(Update::Connecting);
                    let mut now = options_now();
                    now.save_on_open = false;
                    draft_chat = now.draft.is_some();
                    let mut aborted = false;
                    let mut panel_gone = false;
                    let result = {
                        let opening = tokio::time::timeout(
                            CONNECT_TIMEOUT,
                            open(&pool, &agent, &path, &buffer, &tools, &now),
                        );
                        tokio::pin!(opening);
                        loop {
                            tokio::select! {
                                result = &mut opening => break Some(result),
                                next = commands.recv() => match next {
                                    // The person moved on: this start is not wanted.
                                    Some(next @ Command::SwitchAgent { .. }) => {
                                        waiting.push_front(next);
                                        aborted = true;
                                        break None;
                                    }
                                    Some(Command::Connect { agent: other }) if other != agent => {
                                        waiting.push_front(Command::Connect { agent: other });
                                        aborted = true;
                                        break None;
                                    }
                                    Some(Command::Connect { .. }) => {}
                                    Some(next) => waiting.push_back(next),
                                    None => {
                                        aborted = true;
                                        panel_gone = true;
                                        break None;
                                    }
                                },
                            }
                        }
                    };
                    if aborted {
                        pool.release(&agent).await;
                        if panel_gone {
                            break;
                        }
                        continue;
                    }
                    match result {
                        Some(Ok(Ok(mut opened))) => {
                            opened.set_write_to(write_to.clone());
                            opened.set_stop(stop.clone());
                            send(opened_update(&agent, &opened));
                            chat = Some(opened);
                            events_closed = false;
                            background_since = Some(tokio::time::Instant::now());
                        }
                        Some(Ok(Err(err))) => send(Update::ConnectFailed {
                            agent: agent.clone(),
                            reason: crate::agents::failure_sentence(&pool, &agent, &err),
                        }),
                        Some(Err(_)) => {
                            log::warn!(
                                "{agent} did not start within {} s",
                                CONNECT_TIMEOUT.as_secs()
                            );
                            let err = anyhow::Error::new(margin_agent::client::StartError {
                                kind: margin_agent::client::StartErrorKind::Timeout(
                                    CONNECT_TIMEOUT,
                                ),
                                detail: String::new(),
                            });
                            send(Update::ConnectFailed {
                                agent: agent.clone(),
                                reason: crate::agents::failure_sentence(&pool, &agent, &err),
                            })
                        }
                        None => {}
                    }
                }
            }
            Command::ForgetModel => wanted_model = None,
            Command::Prompt {
                text,
                context,
                attachments,
                agent,
                as_command,
            } => {
                background_since = None;
                if chat.as_ref().is_none_or(|c| c.agent_id() != agent) {
                    chat = None;
                    send(Update::Connecting);
                    let now = options_now();
                    draft_chat = now.draft.is_some();
                    match open(&pool, &agent, &path, &buffer, &tools, &now).await {
                        Ok(mut opened) => {
                            opened.set_write_to(write_to.clone());
                            opened.set_stop(stop.clone());
                            send(opened_update(&agent, &opened));
                            chat = Some(opened);
                            events_closed = false;
                        }
                        Err(err) => {
                            send(Update::TurnDone(Err(format!("{err:#}"))));
                            continue;
                        }
                    }
                }
                let Some(open_chat) = chat.as_mut() else {
                    continue;
                };
                if stop.load(Ordering::SeqCst) {
                    send(Update::Stopped);
                    continue;
                }
                #[cfg(test)]
                run_before_prompt_hook(&path);
                // A model the agent no longer offers is not sent; the panel told the person.
                if let Some(model) = wanted_model.take()
                    && open_chat.models().is_some_and(|m| {
                        m.current != model && m.options.iter().any(|o| o.id == model)
                    })
                {
                    match open_chat.set_model(&model).await {
                        Ok(()) => send(Update::Models(open_chat.models().cloned())),
                        Err(err) => log::warn!("cannot pick model {model}: {err:#}"),
                    }
                }
                let result = open_chat
                    .prompt_as(&text, context.as_ref(), &attachments, as_command, |event| {
                        send(Update::Event(event.clone()));
                    })
                    .await;
                let moved = open_chat.path() != path;
                if moved {
                    path = open_chat.path().to_path_buf();
                    write_to = None;
                    send(Update::Moved(path.clone()));
                }
                send(Update::TurnDone(result.map_err(|e| format!("{e:#}"))));
                // The agent saved the draft: the session lives on in the new folder, so the next
                // prompt opens it again with `session/load` there.
                if moved && draft_chat {
                    chat = None;
                    draft_chat = false;
                }
            }
            Command::SetModel(model) => match chat.as_mut() {
                Some(open_chat) if open_chat.models().is_some() => {
                    match open_chat.set_model(&model).await {
                        Ok(()) => send(Update::Models(open_chat.models().cloned())),
                        Err(err) => log::warn!("cannot pick model {model}: {err:#}"),
                    }
                }
                _ => wanted_model = Some(model),
            },
            Command::SwitchAgent { agent } => {
                chat = None;
                background_since = None;
                wanted_model = None;
                if let Err(err) = save_agent_choice(&options, &path, &agent) {
                    log::warn!("cannot save the agent choice: {err:#}");
                }
                send(Update::Switched);
            }
            Command::Undo(id) => {
                let result = match chat.as_mut() {
                    Some(open_chat) => open_chat.undo(id.as_deref()),
                    None => file_chat::undo(&options.data, &path, &*buffer, id.as_deref()),
                };
                send(Update::Undone(result.map_err(|e| format!("{e:#}"))));
            }
            Command::CallTool {
                name,
                args,
                deadline,
                reply,
            } => {
                let result = if std::time::Instant::now() >= deadline {
                    Err(ToolError::new(CALL_NOT_STARTED))
                } else {
                    // The tool blocks on the editor's thread, so it runs where blocking is fine.
                    let tools = tools.clone();
                    tokio::task::spawn_blocking(move || tools.call(&name, args))
                        .await
                        .unwrap_or_else(|err| {
                            Err(ToolError::new(format!("the tool call failed: {err}")))
                        })
                };
                let _ = reply.send(result);
            }
            Command::PersonSaved => {
                if let Some(open_chat) = chat.as_mut() {
                    open_chat.sync_disk();
                }
            }
            Command::Restore { bytes, summary } => {
                let result = match chat.as_mut() {
                    Some(open_chat) => open_chat.restore(&bytes, &summary),
                    None => file_chat::restore(&options.data, &path, &*buffer, &bytes, &summary),
                };
                send(Update::Restored(result.map_err(|e| format!("{e:#}"))));
            }
        }
    }
}

/// How long the agent is quiet before its own turn counts as over, in milliseconds. Tests set it
/// lower.
pub static UNPROMPTED_QUIET_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(5000);

fn unprompted_quiet() -> std::time::Duration {
    std::time::Duration::from_millis(UNPROMPTED_QUIET_MS.load(Ordering::SeqCst))
}

/// Callbacks tests run in the actor just before it sends a prompt, by the chat's canonical path.
/// Each runs once.
#[cfg(test)]
pub static BEFORE_PROMPT: Mutex<Vec<(PathBuf, PromptHook)>> = Mutex::new(Vec::new());

#[cfg(test)]
pub type PromptHook = Box<dyn FnOnce() + Send>;

#[cfg(test)]
fn run_before_prompt_hook(path: &std::path::Path) {
    let hook = {
        let mut hooks = BEFORE_PROMPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = hooks.iter().position(|(p, _)| p == path);
        at.map(|at| hooks.remove(at).1)
    };
    if let Some(hook) = hook {
        hook();
    }
}

/// How long a `Connect` waits for the agent to start. The pool's own limit comes first, so this
/// one only ends a start that hangs outside the pool.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6 * 60);

const _: () =
    assert!(CONNECT_TIMEOUT.as_secs() > margin_agent::client::LONGEST_START_LIMIT.as_secs());

/// What the panel hears when a session opens.
fn opened_update(agent: &str, opened: &FileChat) -> Update {
    Update::Opened {
        agent: agent.to_string(),
        models: opened.models().cloned(),
        canceller: opened.canceller(),
        steerer: opened.steerer(),
        start: opened.start().clone(),
        images: opened.takes_images(),
    }
}

async fn open(
    pool: &AgentPool,
    agent: &str,
    path: &std::path::Path,
    buffer: &Arc<dyn TextBuffer>,
    tools: &Arc<FilteredTools>,
    options: &FileChatOptions,
) -> anyhow::Result<FileChat> {
    FileChat::open_connecting_filtered(pool, agent, path, buffer.clone(), tools.clone(), options)
        .await
}

/// Record the new agent in the saved chat so a restart shows it. Each agent keeps its own
/// session id, so nothing else changes.
fn save_agent_choice(
    options: &FileChatOptions,
    path: &std::path::Path,
    agent: &str,
) -> anyhow::Result<()> {
    let path = margin_agent::policy::canonical(path);
    let store = ChatStore::new(&options.data);
    let mut record = store.load(&path)?.unwrap_or_else(|| ChatRecord::new(&path));
    record.agent = Some(agent.to_string());
    record.adopt_unknown(agent);
    store.save(&record)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use margin_agent::client::AgentPool;
    use margin_agent::policy::AutoPolicy;
    use margin_agent::registry::Registry;
    use margin_agent::tools::EditorTools;
    use margin_agent::{DataDir, MemoryDocument};
    use serde_json::{Value, json};

    use super::*;

    /// Tools that remember what reached them.
    struct Recording(Arc<Mutex<Vec<String>>>);

    impl EditorTools for Recording {
        fn tools(&self) -> Vec<Value> {
            vec![
                json!({"name": "change", "description": "Changes.",
                    "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": false}}),
                json!({"name": "save_document", "description": "Saves.",
                    "inputSchema": {"type": "object"}}),
                json!({"name": "internal", "agent": false, "description": "Kept back.",
                    "inputSchema": {"type": "object"}}),
            ]
        }

        fn call(&self, name: &str, _args: Value) -> Result<Value, ToolError> {
            self.0.lock().unwrap().push(name.to_string());
            Ok(json!("done"))
        }
    }

    fn setup(dir: &std::path::Path, tools: Arc<FilteredTools>) -> ActorSetup {
        std::fs::write(dir.join("agents.json"), "[]").unwrap();
        let registry = Registry::load(&dir.join("agents.json")).unwrap();
        let pool = Arc::new(AgentPool::new(registry, Arc::new(AutoPolicy)));
        let shim = margin_agent::mcp::ShimCommand::new(dir.join("none"), Vec::new());
        let (updates, _unused) = futures::channel::mpsc::unbounded();
        ActorSetup {
            path: dir.join("n.txt"),
            buffer: Arc::new(MemoryDocument::new("text")),
            tools,
            write_to: None,
            pool,
            options: FileChatOptions::new(DataDir::new(dir), shim),
            updates,
            untitled: Arc::new(AtomicBool::new(false)),
        }
    }

    fn ask(
        commands: &mpsc::UnboundedSender<Command>,
        name: &str,
        deadline: Instant,
    ) -> std::sync::mpsc::Receiver<Result<Value, ToolError>> {
        let (reply, answer) = std::sync::mpsc::channel();
        commands
            .send(Command::CallTool {
                name: name.to_string(),
                args: json!({}),
                deadline,
                reply,
            })
            .unwrap();
        answer
    }

    #[test]
    fn a_call_after_its_deadline_is_not_made_and_one_before_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let tools = Arc::new(FilteredTools::new(
            Arc::new(Recording(calls.clone())),
            "/doc",
        ));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (commands, receiver) = mpsc::unbounded_channel();
        let actor = runtime.spawn(run(
            setup(dir.path(), tools),
            receiver,
            Arc::new(AtomicBool::new(false)),
        ));
        let limit = Duration::from_secs(10);

        let late = ask(&commands, "change", Instant::now() - Duration::from_secs(1));
        let err = late.recv_timeout(limit).unwrap().unwrap_err();
        assert_eq!(err.0, CALL_NOT_STARTED);
        assert!(calls.lock().unwrap().is_empty());

        let on_time = ask(
            &commands,
            "change",
            Instant::now() + Duration::from_secs(60),
        );
        assert_eq!(on_time.recv_timeout(limit).unwrap().unwrap(), json!("done"));
        assert_eq!(*calls.lock().unwrap(), ["change"]);

        // A tool the agent does not get is refused by the filter, and the editor never hears of it.
        for hidden in ["save_document", "internal"] {
            let refused = ask(&commands, hidden, Instant::now() + Duration::from_secs(60));
            let err = refused.recv_timeout(limit).unwrap().unwrap_err();
            assert!(err.0.contains("unknown tool"), "{}", err.0);
        }
        assert_eq!(*calls.lock().unwrap(), ["change"]);

        drop(commands);
        runtime.block_on(actor).unwrap();
    }
}
