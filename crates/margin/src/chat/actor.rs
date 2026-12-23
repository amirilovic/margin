//! The tokio side of one tab's chat.
//!
//! One task per chat owns the [`FileChat`] and runs commands from the
//! [`super::ChatPanel`] one at a time: prompts, model and agent changes,
//! undo and restore. It reports back through [`Update`]s, which the panel
//! applies on the GPUI thread. The agent connects on the first prompt, so
//! restored tabs cost nothing until they are used.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::channel::mpsc::UnboundedSender;
use margin_agent::chat_store::{Attachment, ChatRecord, ChatStore};
use margin_agent::client::AgentPool;
use margin_agent::client::SteerOutcome;
use margin_agent::events::ModelSelector;
use margin_agent::file_chat::{self, Canceller, SessionStart, Steerer};
use margin_agent::history::HistoryEntry;
use margin_agent::tools::EditorTools;
use margin_agent::{
    FileChat, FileChatOptions, PromptContext, SessionEvent, TextBuffer, TurnOutcome,
};
use tokio::sync::mpsc;

use crate::agents::PermissionRequest;

/// What the panel asks its chat to do.
pub enum Command {
    Prompt {
        text: String,
        context: Option<PromptContext>,
        attachments: Vec<Attachment>,
        agent: String,
    },
    /// Start the agent and open the session without a prompt, so the panel
    /// learns what the agent takes (images) before the person sends.
    Connect { agent: String },
    /// Pick a model. Applied now when the session is open, otherwise when it
    /// opens.
    SetModel(String),
    /// Hand the chat to another agent: the transcript stays, the next prompt
    /// starts a new session.
    /// `mark` saves the "Switched to" line, for a switch mid-chat.
    SwitchAgent {
        agent: String,
        name: String,
        mark: bool,
    },
    /// Undo a history entry, or the newest undoable one.
    Undo(Option<String>),
    /// Put back the version the file had when it was opened.
    Restore { bytes: Vec<u8>, summary: String },
    /// The person saved the file in the editor.
    PersonSaved,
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
    /// A `Connect` failed; the panel stops showing that the agent starts.
    ConnectFailed(String),
    /// A session event, as it streams in.
    Event(SessionEvent),
    /// The turn ended.
    TurnDone(Result<TurnOutcome, String>),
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
    /// A queued message was sent into the running turn. `generation` is the panel's Stop count
    /// when it was sent.
    Steered {
        id: u64,
        outcome: SteerOutcome,
        generation: u64,
    },
}

/// Everything the task needs. Built on the GPUI side, moved to tokio.
pub struct ActorSetup {
    pub path: PathBuf,
    pub buffer: Arc<dyn TextBuffer>,
    /// The editor's own tools. `None` gives the text tools.
    pub tools: Option<Arc<dyn EditorTools>>,
    /// Where to save when the editor cannot write the opened file's format.
    pub write_to: Option<PathBuf>,
    pub pool: Arc<AgentPool>,
    pub options: FileChatOptions,
    pub updates: UnboundedSender<Update>,
}

/// `stop` is set by the panel's Stop button; it is checked once the session
/// is open, before the prompt goes out, since there is nothing to cancel yet
/// while the agent starts.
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
    } = setup;
    // The chat keeps its path canonical; compare against the same form, so only a real move
    // (a `.jam` saved as `.figcraft`) counts as one.
    path = margin_agent::policy::canonical(&path);
    let send = |update: Update| {
        let _ = updates.unbounded_send(update);
    };
    let mut chat: Option<FileChat> = None;
    let mut wanted_model: Option<String> = None;
    while let Some(command) = commands.recv().await {
        match command {
            Command::Connect { agent } => {
                if chat.as_ref().is_none_or(|c| c.agent_id() != agent) {
                    chat = None;
                    send(Update::Connecting);
                    // Only a warm start for the image chip: give up rather than hold
                    // the commands queued behind it.
                    let opening = open(&pool, &agent, &path, &buffer, tools.as_ref(), &options);
                    match tokio::time::timeout(CONNECT_TIMEOUT, opening).await {
                        Ok(Ok(mut opened)) => {
                            opened.set_write_to(write_to.clone());
                            send(opened_update(&agent, &opened));
                            chat = Some(opened);
                        }
                        Ok(Err(err)) => send(Update::ConnectFailed(format!("{err:#}"))),
                        Err(_) => send(Update::ConnectFailed(format!(
                            "{agent} did not start within {} s.",
                            CONNECT_TIMEOUT.as_secs()
                        ))),
                    }
                }
            }
            Command::Prompt {
                text,
                context,
                attachments,
                agent,
            } => {
                if chat.as_ref().is_none_or(|c| c.agent_id() != agent) {
                    chat = None;
                    send(Update::Connecting);
                    match open(&pool, &agent, &path, &buffer, tools.as_ref(), &options).await {
                        Ok(mut opened) => {
                            opened.set_write_to(write_to.clone());
                            send(opened_update(&agent, &opened));
                            chat = Some(opened);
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
                if let Some(model) = wanted_model.take()
                    && open_chat.models().is_some_and(|m| m.current != model)
                {
                    match open_chat.set_model(&model).await {
                        Ok(()) => send(Update::Models(open_chat.models().cloned())),
                        Err(err) => log::warn!("cannot pick model {model}: {err:#}"),
                    }
                }
                let result = open_chat
                    .prompt_with_attachments(&text, context.as_ref(), &attachments, |event| {
                        send(Update::Event(event.clone()));
                    })
                    .await;
                if open_chat.path() != path {
                    path = open_chat.path().to_path_buf();
                    write_to = None;
                    send(Update::Moved(path.clone()));
                }
                send(Update::TurnDone(result.map_err(|e| format!("{e:#}"))));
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
            Command::SwitchAgent { agent, name, mark } => {
                chat = None;
                wanted_model = None;
                let notice = mark.then(|| super::switched_text(&name));
                if let Err(err) = save_agent_choice(&options, &path, &agent, notice.as_deref()) {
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

/// How long a `Connect` waits for the agent to start.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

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
    tools: Option<&Arc<dyn EditorTools>>,
    options: &FileChatOptions,
) -> anyhow::Result<FileChat> {
    let conn = pool.connect(agent).await?;
    match tools {
        Some(tools) => {
            FileChat::open_with_tools(conn, path, buffer.clone(), tools.clone(), options).await
        }
        None => FileChat::open(conn, path, buffer.clone(), options).await,
    }
}

/// Record the new agent in the saved chat so a restart shows it, and drop
/// the old session id, which belongs to the old agent.
fn save_agent_choice(
    options: &FileChatOptions,
    path: &std::path::Path,
    agent: &str,
    notice: Option<&str>,
) -> anyhow::Result<()> {
    let path = margin_agent::policy::canonical(path);
    let store = ChatStore::new(&options.data);
    let mut record = store.load(&path)?.unwrap_or_else(|| ChatRecord::new(&path));
    record.agent = Some(agent.to_string());
    record.session_id = None;
    if let Some(notice) = notice {
        record.apply(&SessionEvent::Notice {
            text: notice.to_string(),
        });
    }
    store.save(&record)
}
