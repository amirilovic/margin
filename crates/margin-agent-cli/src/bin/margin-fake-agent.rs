//! A fake ACP agent for tests. No network, no credentials.
//!
//! It speaks ACP v1 over stdio, supports `session/load` (sessions persist in
//! `$MARGIN_FAKE_AGENT_STATE`, default a folder in the temp dir), offers two
//! models through a config option, and acts on keywords in the prompt:
//!
//! - default: adds a `## Summary` heading through Margin's MCP tools
//!   (`read_document`, then `insert_text`). A `session/cancel` that arrives after the prompt, by
//!   the time the document is read, skips the edit and ends the turn with `cancelled`.
//! - `fs-write`: reads the document with `fs/read_text_file` and writes it
//!   twice with `fs/write_text_file`, checking the disk between writes.
//! - `shell`: appends a line to the file directly on disk, the way a shell
//!   command would.
//! - `probe`: lists the MCP tools it was given and reads the document.
//! - `permission`: asks permission to run a shell command.
//! - `recall`: lists the earlier prompts of this session.
//! - `echo`: replies with every text block of the prompt, joined by ` | `, then names the
//!   attachments: `[image image/png, 1234 bytes]`, `[embedded notes.txt]`, `[link a.pdf]`.
//!
//! It takes images and embedded resources, unless `MARGIN_FAKE_AGENT_NO_IMAGES` is set.
//! - `slow`: waits up to 10 s, or until the turn is cancelled.
//! - `search`: makes three web searches, 600 ms each, then answers. With `failing`, the second
//!   search fails.
//! - `tools`: reads a file, edits one and runs a command, 300 ms each, then answers.
//! - `board`: calls the board tool `mermaid_to_board` with three connected steps, then waits
//!   2 s before it answers, so a capture can see the edit while the turn runs.
//!
//! - `save to <path>`: calls Margin's `save_draft` tool with the path, and says what the tool
//!   answered. With ` then edit` after the path, it makes the default edit afterwards, in the
//!   same turn.
//!
//! - `export <format> to <path>`: calls Margin's `export_document` tool with the format and the
//!   path, and says what the tool answered. With ` overwrite` after the path, it passes
//!   `overwrite: true`.
//!
//! - `explode`: fails the turn with an error after 700 ms.
//! - `later`: answers "Working on it in the background." and ends the prompt. About 300 ms
//!   later, outside any prompt, it sends a message chunk "Background work done." and a tool call
//!   that completes, the way an adapter reports work that finishes after the turn. Add `edit` to
//!   also make the default edit through Margin's MCP tools (its tool call goes out first), or
//!   `permission` to ask permission outside the prompt, or `slow` to send a thought chunk every
//!   300 ms for up to 10 s, or until the session is cancelled.
//!
//! - `new-commands`: sends a second list of commands (see `MARGIN_FAKE_AGENT_COMMANDS`), the
//!   first one plus `{name: "added", description: "Added later"}`, and answers "Sent new commands."
//! - `/name rest`: when the prompt's first text block starts with `/name` and `name` is in the
//!   list, replies `Ran /name with "rest" in N blocks`, N being the number of blocks the prompt
//!   had, and makes no edit.
//!
//! The open document's path comes from the prompt's resource link.
//!
//! `MARGIN_FAKE_AGENT_COMMANDS` holds a JSON array of `{name, description, hint?}`. The agent
//! reports it with `available_commands_update` right after `session/new`, before its answer, and
//! during `session/load`. Unset, it reports nothing. `MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS`
//! sends the list that many milliseconds later instead.
//!
//! `MARGIN_FAKE_AGENT_START_DELAY_MS` makes the process wait that long before it answers
//! anything, like an agent with a cold start. `MARGIN_FAKE_AGENT_START_LOG` holds a path: each
//! start appends its process id and a newline to that file, so a test can count starts and check
//! that a process is gone.
//!
//! `MARGIN_FAKE_AGENT_MODELS_UPDATE_DELAY_MS` makes a new session send its models again in a
//! `config_option_update` that many milliseconds after `session/new`, outside any prompt.
//!
//! `MARGIN_FAKE_AGENT_LATER_GATE` holds a path. A `later` prompt's own work waits until that file
//! exists, instead of the fixed 300 ms, and fails after 60 s.
//!
//! `MARGIN_FAKE_AGENT_STEERING` decides what the agent does with `_session/steering`. Unset, it
//! does not advertise steering. The other values advertise `_meta.steering.supported`:
//!
//! - `on`: a message sent during a turn is `injected`. The running turn adds it to its reply and
//!   to `recall`, makes the default edit when it contains `edit`, and ends 300 ms after the last
//!   steered message. While idle the answer is `promptRequired`. A `slow` turn streams a first
//!   chunk of text, and a `permission` turn waits up to 3 s after the answer for a steered message.
//! - `refuse`: every steered message is answered `failed`.
//! - `late`: a steered message ends the running turn, and is then answered `promptRequired`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate,
    CancelNotification, ContentBlock, ContentChunk, EmbeddedResourceResource, InitializeRequest,
    InitializeResponse, LoadSessionRequest, LoadSessionResponse, McpServer, NewSessionRequest,
    NewSessionResponse, PermissionOption, PermissionOptionKind, Plan, PlanEntry, PlanEntryPriority,
    PlanEntryStatus, PromptCapabilities, PromptRequest, PromptResponse, ReadTextFileRequest,
    RequestPermissionOutcome, RequestPermissionRequest, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigSelectOption, SessionId, SessionNotification,
    SessionUpdate, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, StopReason,
    TextContent, ToolCall, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    UnstructuredCommandInput, WriteTextFileRequest,
};
use agent_client_protocol::{Agent, Client, JsonRpcRequest, JsonRpcResponse, Stdio};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The models the agent offers, as (id, name). `MARGIN_FAKE_AGENT_MODELS` replaces the two
/// defaults with names separated by `|`; each id is its name in lower case with dashes between
/// the words. The first one is the session's starting model. `none` offers no model choice.
fn models() -> &'static [(String, String)] {
    static MODELS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    MODELS.get_or_init(|| {
        let var = std::env::var("MARGIN_FAKE_AGENT_MODELS").unwrap_or_default();
        if var == "none" {
            return Vec::new();
        }
        let named: Vec<(String, String)> = var
            .split('|')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|name| {
                let id = name
                    .to_lowercase()
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join("-");
                (id, name.to_string())
            })
            .collect();
        if named.is_empty() {
            vec![
                ("fake-fast".to_string(), "Fake fast".to_string()),
                ("fake-smart".to_string(), "Fake smart".to_string()),
            ]
        } else {
            named
        }
    })
}

/// The id of the model a new session starts on.
fn first_model() -> String {
    models().first().map(|m| m.0.clone()).unwrap_or_default()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SavedSession {
    cwd: PathBuf,
    turns: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
struct LiveSession {
    saved: SavedSession,
    mcp: Vec<McpServer>,
    model: String,
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    steer: Arc<SteerState>,
}

/// What a running turn shares with the `_session/steering` handler.
#[derive(Debug, Default)]
struct SteerState {
    /// Whether a turn is running, and the messages steered into it that it has not taken yet.
    /// One lock for both, so a message is either taken by the turn or answered `promptRequired`.
    inner: Mutex<SteerInner>,
    /// Set by a `late` steer to end the running turn.
    end_now: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Default)]
struct SteerInner {
    running: bool,
    inbox: Vec<Vec<ContentBlock>>,
}

/// `MARGIN_FAKE_AGENT_STEERING`: `on`, `refuse`, `late`, or unset.
fn steering_mode() -> Option<String> {
    std::env::var("MARGIN_FAKE_AGENT_STEERING")
        .ok()
        .filter(|v| !v.is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcRequest)]
#[request(method = "_session/steering", response = SteeringResponse)]
#[serde(rename_all = "camelCase")]
struct SteeringRequest {
    session_id: String,
    prompt: Vec<ContentBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonRpcResponse)]
struct SteeringResponse {
    outcome: String,
}

/// What a message's blocks hold.
#[derive(Default)]
struct Parsed {
    /// The first text block.
    prompt: String,
    texts: Vec<String>,
    document: Option<PathBuf>,
    /// Every attachment, such as `[image image/png, 12 bytes]`, without the document's link.
    attached: Vec<String>,
}

fn parse_blocks(blocks: &[ContentBlock]) -> Parsed {
    let mut parsed = Parsed::default();
    for block in blocks {
        match block {
            ContentBlock::Image(image) => {
                use base64::Engine as _;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&image.data)
                    .map_or(0, |b| b.len());
                parsed
                    .attached
                    .push(format!("[image {}, {bytes} bytes]", image.mime_type));
            }
            ContentBlock::Resource(resource) => {
                let uri = match &resource.resource {
                    EmbeddedResourceResource::TextResourceContents(t) => t.uri.clone(),
                    EmbeddedResourceResource::BlobResourceContents(b) => b.uri.clone(),
                    _ => String::new(),
                };
                let name = uri.rsplit('/').next().unwrap_or_default().to_string();
                parsed
                    .attached
                    .push(format!("[embedded {}]", decode(&name)));
            }
            ContentBlock::Text(t) => {
                if parsed.texts.is_empty() {
                    parsed.prompt.push_str(&t.text);
                }
                parsed.texts.push(t.text.clone());
            }
            ContentBlock::ResourceLink(link) => {
                parsed.attached.push(format!("[link {}]", link.name));
                parsed.document = link
                    .uri
                    .strip_prefix("file://")
                    .map(|p| path_from_uri_path(&decode(p)));
            }
            _ => {}
        }
    }
    // The last link is the open document, not an attachment.
    if let Some(n) = parsed
        .attached
        .iter()
        .rposition(|a| a.starts_with("[link "))
    {
        parsed.attached.remove(n);
    }
    parsed
}

/// The path a `file://` URI's path part names. On Windows `/C:/Users/me` is `C:\Users\me`.
fn path_from_uri_path(path: &str) -> PathBuf {
    let bytes = path.as_bytes();
    let drive = cfg!(windows)
        && bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':';
    PathBuf::from(if drive { &path[1..] } else { path })
}

#[derive(Default)]
struct State {
    sessions: Mutex<HashMap<String, LiveSession>>,
}

fn state_dir() -> PathBuf {
    std::env::var_os("MARGIN_FAKE_AGENT_STATE")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("margin-fake-agent"))
}

fn session_file(id: &str) -> PathBuf {
    state_dir().join(format!("{id}.json"))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn model_option(current: &str) -> Vec<SessionConfigOption> {
    if models().is_empty() {
        return Vec::new();
    }
    vec![
        SessionConfigOption::select(
            "model",
            "Model",
            current.to_string(),
            models()
                .iter()
                .map(|(id, name)| SessionConfigSelectOption::new(id.clone(), name.clone()))
                .collect::<Vec<_>>(),
        )
        .category(SessionConfigOptionCategory::Model),
    ]
}

/// One command of `MARGIN_FAKE_AGENT_COMMANDS`.
#[derive(Debug, Clone, Deserialize)]
struct FakeCommand {
    name: String,
    description: String,
    #[serde(default)]
    hint: Option<String>,
}

/// The commands the agent reports, from `MARGIN_FAKE_AGENT_COMMANDS`.
fn fake_commands() -> Vec<FakeCommand> {
    std::env::var("MARGIN_FAKE_AGENT_COMMANDS")
        .ok()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default()
}

/// Reports `commands` to the client in one `available_commands_update`.
fn send_commands(cx: &ConnectionTo<Client>, session: &SessionId, commands: &[FakeCommand]) {
    let list = commands
        .iter()
        .map(|c| {
            let mut command = AvailableCommand::new(&c.name, &c.description);
            if let Some(hint) = &c.hint {
                command.input = Some(AvailableCommandInput::Unstructured(
                    UnstructuredCommandInput::new(hint),
                ));
            }
            command
        })
        .collect();
    say(
        cx,
        session,
        SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(list)),
    );
}

/// Reports the configured commands, now or after `MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS`.
fn report_commands(cx: &ConnectionTo<Client>, session: &SessionId) {
    let commands = fake_commands();
    if commands.is_empty() {
        return;
    }
    let delay = std::env::var("MARGIN_FAKE_AGENT_COMMANDS_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|ms| *ms > 0);
    match delay {
        None => send_commands(cx, session, &commands),
        Some(ms) => {
            let (cx, session) = (cx.clone(), session.clone());
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                send_commands(&cx, &session, &commands);
            });
        }
    }
}

/// The command a prompt runs, and the text after its name.
fn command_run(prompt: &str) -> Option<(String, String)> {
    let rest = prompt.trim().strip_prefix('/')?;
    let (word, args) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(w, a)| (w, a.trim()));
    fake_commands()
        .iter()
        .any(|c| c.name == word)
        .then(|| (word.to_string(), args.to_string()))
}

fn new_session_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("fake-{nanos:x}-{}", std::process::id())
}

fn say(cx: &ConnectionTo<Client>, session: &SessionId, update: SessionUpdate) {
    let _ = cx.send_notification(SessionNotification::new(session.clone(), update));
}

fn text_chunk(text: &str) -> ContentChunk {
    ContentChunk::new(ContentBlock::Text(TextContent::new(text)))
}

#[tokio::main]
async fn main() -> agent_client_protocol::Result<()> {
    if let Some(log) = std::env::var_os("MARGIN_FAKE_AGENT_START_LOG") {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(file, "{}", std::process::id());
        }
    }
    if let Some(ms) = std::env::var("MARGIN_FAKE_AGENT_START_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
    {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    let state = Arc::new(State::default());
    let new_state = state.clone();
    let load_state = state.clone();
    let prompt_state = state.clone();
    let cancel_state = state.clone();
    let steer_state = state.clone();
    let config_state = state;

    Agent
        .v1()
        .name("margin-fake-agent")
        .on_receive_request(
            async move |req: InitializeRequest, responder, _cx| {
                let mut response = InitializeResponse::new(req.protocol_version);
                if steering_mode().is_some()
                    && let Value::Object(meta) = json!({ "steering": { "supported": true } })
                {
                    response = response.meta(meta);
                }
                responder.respond(
                    response.agent_capabilities(
                        AgentCapabilities::new()
                            .load_session(true)
                            .prompt_capabilities(
                                PromptCapabilities::new()
                                    .image(
                                        std::env::var_os("MARGIN_FAKE_AGENT_NO_IMAGES").is_none(),
                                    )
                                    .embedded_context(true),
                            ),
                    ),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: NewSessionRequest, responder, cx| {
                let id = new_session_id();
                let live = LiveSession {
                    saved: SavedSession {
                        cwd: req.cwd.clone(),
                        turns: Vec::new(),
                    },
                    mcp: req.mcp_servers.clone(),
                    model: first_model(),
                    cancelled: Default::default(),
                    steer: Default::default(),
                };
                save(&id, &live.saved);
                lock(&new_state.sessions).insert(id.clone(), live);
                report_commands(&cx, &SessionId::new(id.clone()));
                if let Some(ms) = std::env::var("MARGIN_FAKE_AGENT_MODELS_UPDATE_DELAY_MS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    let (cx, session) = (cx.clone(), SessionId::new(id.clone()));
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        say(
                            &cx,
                            &session,
                            SessionUpdate::ConfigOptionUpdate(
                                agent_client_protocol::v1::schema::ConfigOptionUpdate::new(
                                    model_option(&first_model()),
                                ),
                            ),
                        );
                    });
                }
                responder.respond(
                    NewSessionResponse::new(id).config_options(model_option(&first_model())),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: LoadSessionRequest, responder, cx| {
                let id = req.session_id.to_string();
                let Some(mut saved) = std::fs::read(session_file(&id))
                    .ok()
                    .and_then(|b| serde_json::from_slice::<SavedSession>(&b).ok())
                else {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_params()
                            .data(format!("no saved session {id}")),
                    );
                };
                // The session goes on in the folder the client gives now.
                saved.cwd = req.cwd.clone();
                // Replay the conversation, as ACP asks of session/load.
                for (user, agent) in &saved.turns {
                    say(
                        &cx,
                        &req.session_id,
                        SessionUpdate::UserMessageChunk(text_chunk(user)),
                    );
                    say(
                        &cx,
                        &req.session_id,
                        SessionUpdate::AgentMessageChunk(text_chunk(agent)),
                    );
                }
                report_commands(&cx, &req.session_id);
                lock(&load_state.sessions).insert(
                    id,
                    LiveSession {
                        saved,
                        mcp: req.mcp_servers.clone(),
                        model: first_model(),
                        cancelled: Default::default(),
                        steer: Default::default(),
                    },
                );
                responder.respond(
                    LoadSessionResponse::new().config_options(model_option(&first_model())),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: SetSessionConfigOptionRequest, responder, _cx| {
                let value = serde_json::to_value(&req.value)
                    .ok()
                    .and_then(|v| v.get("value").and_then(Value::as_str).map(String::from))
                    .unwrap_or_default();
                let mut sessions = lock(&config_state.sessions);
                let Some(live) = sessions.get_mut(req.session_id.0.as_ref()) else {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_params().data("unknown session"),
                    );
                };
                if req.config_id.0.as_ref() != "model"
                    || !models().iter().any(|(id, _)| *id == value)
                {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_params().data("unknown option"),
                    );
                }
                live.model = value.clone();
                responder.respond(SetSessionConfigOptionResponse::new(model_option(&value)))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |n: CancelNotification, _cx| {
                if let Some(live) = lock(&cancel_state.sessions).get(n.session_id.0.as_ref()) {
                    live.cancelled
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |req: SteeringRequest, responder, cx| {
                let Some(mode) = steering_mode() else {
                    return responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found());
                };
                let Some(steer) = lock(&steer_state.sessions)
                    .get(&req.session_id)
                    .map(|live| live.steer.clone())
                else {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_params().data("unknown session"),
                    );
                };
                cx.spawn(async move {
                    let outcome = steer_outcome(&mode, &steer, req.prompt).await;
                    responder.respond(SteeringResponse {
                        outcome: outcome.into(),
                    })
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: PromptRequest, responder, cx| {
                let state = prompt_state.clone();
                let task_cx = cx.clone();
                // Reset here, in wire order: a cancel after this prompt must survive, and one
                // before it does not count, as in ACP.
                if let Some(live) = lock(&state.sessions).get(req.session_id.0.as_ref()) {
                    live.cancelled
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                }
                // Turns call back into the client, so run them off the dispatch loop.
                cx.spawn(async move {
                    let stop = run_turn(&task_cx, &state, &req).await;
                    match stop {
                        Ok(stop) => responder.respond(PromptResponse::new(stop)),
                        Err(e) => responder.respond_with_internal_error(format!("{e:#}")),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_to(Stdio::new())
        .await
}

async fn steer_outcome(mode: &str, steer: &SteerState, prompt: Vec<ContentBlock>) -> &'static str {
    match mode {
        "refuse" => "failed",
        "late" => {
            let running = lock(&steer.inner).running;
            if !running {
                return "promptRequired";
            }
            steer
                .end_now
                .store(true, std::sync::atomic::Ordering::SeqCst);
            // Answer after the turn ended, so the client sees the turn end first.
            for _ in 0..200 {
                if !lock(&steer.inner).running {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            "promptRequired"
        }
        _ => {
            let mut inner = lock(&steer.inner);
            if inner.running {
                inner.inbox.push(prompt);
                "injected"
            } else {
                "promptRequired"
            }
        }
    }
}

/// Takes the messages steered into the turn so far.
fn take_steered(steer: &SteerState) -> Vec<Vec<ContentBlock>> {
    std::mem::take(&mut lock(&steer.inner).inbox)
}

/// The same as [`take_steered`], and when there is nothing, marks the turn as over in the same
/// step, so a message either reaches this turn or is answered `promptRequired`.
fn take_steered_or_finish(steer: &SteerState) -> Vec<Vec<ContentBlock>> {
    let mut inner = lock(&steer.inner);
    let taken = std::mem::take(&mut inner.inbox);
    if taken.is_empty() {
        inner.running = false;
    }
    taken
}

/// Waits for steered messages for up to `patience`, and again for 300 ms after each one, then
/// handles them. Returns what they add to the reply.
async fn wait_for_steered(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
    patience: Duration,
    recalled: &mut Vec<String>,
) -> anyhow::Result<String> {
    let mut added = String::new();
    let mut deadline = std::time::Instant::now() + patience;
    while std::time::Instant::now() < deadline {
        let cancelled = live.cancelled.load(std::sync::atomic::Ordering::SeqCst);
        let ended = live.steer.end_now.load(std::sync::atomic::Ordering::SeqCst);
        if cancelled || ended {
            break;
        }
        let taken = take_steered(&live.steer);
        if !taken.is_empty() {
            added.push_str(&handle_steered(cx, session, live, taken, recalled).await?);
            deadline = std::time::Instant::now() + Duration::from_millis(300);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(added)
}

/// What the turn does with messages steered into it.
async fn handle_steered(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
    messages: Vec<Vec<ContentBlock>>,
    recalled: &mut Vec<String>,
) -> anyhow::Result<String> {
    let mut added = String::new();
    for blocks in messages {
        let parsed = parse_blocks(&blocks);
        let lower = parsed.prompt.to_lowercase();
        recalled.push(parsed.prompt.clone());
        if lower.contains("edit") {
            default_edit(cx, session, live).await?;
            added.push_str(" Edited.");
        } else if lower.contains("echo") {
            added.push_str(&format!(" You sent: {}", parsed.texts.join(" | ")));
            if !parsed.attached.is_empty() {
                added.push_str(&format!(" Attachments: {}", parsed.attached.join(" ")));
            }
        } else {
            added.push_str(&format!(" Steered: {}", parsed.prompt));
        }
    }
    Ok(added)
}

fn save(id: &str, saved: &SavedSession) {
    let _ = std::fs::create_dir_all(state_dir());
    if let Ok(bytes) = serde_json::to_vec_pretty(saved) {
        let _ = std::fs::write(session_file(id), bytes);
    }
}

async fn run_turn(
    cx: &ConnectionTo<Client>,
    state: &State,
    req: &PromptRequest,
) -> anyhow::Result<StopReason> {
    let id = req.session_id.to_string();
    let live = lock(&state.sessions)
        .get(&id)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("unknown session {id}"))?;
    let Parsed {
        prompt,
        texts,
        document,
        attached,
    } = parse_blocks(&req.prompt);
    {
        let mut inner = lock(&live.steer.inner);
        inner.running = true;
        inner.inbox.clear();
    }
    live.steer
        .end_now
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let steering = steering_mode().is_some();
    // Messages steered into this turn, for `recall`.
    let mut recalled: Vec<String> = Vec::new();
    let lower = prompt.to_lowercase();
    let session = &req.session_id;
    if lower.contains("later") {
        let reply = "Working on it in the background.";
        say(
            cx,
            session,
            SessionUpdate::AgentMessageChunk(text_chunk(reply)),
        );
        let mut saved = live.saved.clone();
        saved.turns.push((prompt, reply.to_string()));
        save(&id, &saved);
        if let Some(l) = lock(&state.sessions).get_mut(&id) {
            l.saved = saved;
        }
        lock(&live.steer.inner).running = false;
        let (cx, session) = (cx.clone(), session.clone());
        tokio::spawn(async move {
            if let Err(err) = work_later(&cx, &session, &live, &lower).await {
                say(
                    &cx,
                    &session,
                    SessionUpdate::AgentMessageChunk(text_chunk(&format!("Failed: {err:#}"))),
                );
            }
        });
        return Ok(StopReason::EndTurn);
    }
    say(
        cx,
        session,
        SessionUpdate::AgentThoughtChunk(text_chunk("Looking at the request. ")),
    );

    let mut stop = StopReason::EndTurn;
    let reply: String = if let Some((name, args)) = command_run(&prompt) {
        format!("Ran /{name} with \"{args}\" in {} blocks", req.prompt.len())
    } else if lower.contains("new-commands") {
        let mut commands = fake_commands();
        commands.push(FakeCommand {
            name: "added".into(),
            description: "Added later".into(),
            hint: None,
        });
        send_commands(cx, session, &commands);
        "Sent new commands.".into()
    } else if let Some(rest) = prompt.strip_prefix("save to ") {
        let (path, then_edit) = match rest.split_once(" then edit") {
            Some((path, _)) => (path, true),
            None => (rest, false),
        };
        save_draft_turn(cx, session, &live, path.trim(), then_edit).await?
    } else if let Some(rest) = prompt.strip_prefix("export ") {
        export_turn(cx, session, &live, rest).await?
    } else if let Some(text) = prompt.strip_prefix("append text ") {
        // The test editor's tool: adds the text to its document, which stays unsaved.
        tool_call(
            cx,
            session,
            "append-1",
            "mcp__margin__append_text",
            ToolKind::Edit,
        );
        let text = text.to_string();
        with_mcp(&live.mcp, async |client| {
            let mut args = serde_json::Map::new();
            args.insert("text".into(), json!(text));
            let result = client
                .call_tool(CallToolRequestParams::new("append_text").with_arguments(args))
                .await?;
            if result.is_error == Some(true) {
                anyhow::bail!("append_text failed: {}", result_text(&result.content));
            }
            Ok(())
        })
        .await?;
        tool_done(cx, session, "append-1");
        "Appended.".into()
    } else if lower.contains("echo") {
        let mut reply = format!("You sent: {}", texts.join(" | "));
        if !attached.is_empty() {
            reply.push_str(&format!(" Attachments: {}", attached.join(" ")));
        }
        reply
    } else if lower.contains("where are you") {
        format!("Working in {}.", live.saved.cwd.display())
    } else if lower.contains("recall") {
        let earlier: Vec<String> = live.saved.turns.iter().map(|(u, _)| u.clone()).collect();
        format!(
            "Earlier in this session you said: {}",
            if earlier.is_empty() {
                "nothing".into()
            } else {
                earlier.join(" | ")
            }
        )
    } else if lower.contains("model") {
        format!("I am running as {}.", live.model)
    } else if lower.contains("explode") {
        tokio::time::sleep(Duration::from_millis(700)).await;
        anyhow::bail!("the fake agent failed on purpose");
    } else if lower.contains("slow") {
        if steering {
            say(
                cx,
                session,
                SessionUpdate::AgentMessageChunk(text_chunk("Working on it. ")),
            );
        }
        let mut steered = String::new();
        let give_up = std::time::Instant::now() + Duration::from_secs(10);
        'wait: while std::time::Instant::now() < give_up {
            if live.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                stop = StopReason::Cancelled;
                break;
            }
            if live.steer.end_now.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let taken = take_steered(&live.steer);
            if !taken.is_empty() {
                steered.push_str(&handle_steered(cx, session, &live, taken, &mut recalled).await?);
                // Let the other messages sent right after it join, then end.
                steered.push_str(
                    &wait_for_steered(
                        cx,
                        session,
                        &live,
                        Duration::from_millis(300),
                        &mut recalled,
                    )
                    .await?,
                );
                break 'wait;
            }
            tokio::time::sleep(Duration::from_millis(if steering { 20 } else { 100 })).await;
        }
        if stop == StopReason::Cancelled {
            "Stopped.".into()
        } else {
            format!("Done waiting.{steered}")
        }
    } else if lower.contains("permission") {
        let outcome = cx
            .send_request(RequestPermissionRequest::new(
                session.clone(),
                ToolCallUpdate::new(
                    "perm-1",
                    ToolCallUpdateFields::new()
                        .kind(ToolKind::Execute)
                        .title("rm -rf build".to_string()),
                ),
                vec![
                    PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
                    PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
                ],
            ))
            .block_task()
            .await?;
        let mut reply = match outcome.outcome {
            RequestPermissionOutcome::Selected(s) => format!("Permission answer: {}.", s.option_id),
            _ => "Permission answer: cancelled.".into(),
        };
        // Stay in the turn a moment, so a message waiting for the answer can still join it.
        if steering {
            reply.push_str(
                &wait_for_steered(cx, session, &live, Duration::from_secs(3), &mut recalled)
                    .await?,
            );
        }
        reply
    } else if lower.contains("fs-write") {
        let mut path = document.ok_or_else(|| anyhow::anyhow!("no document in the prompt"))?;
        // `alias`: write through /var instead of /private/var, the same file.
        if lower.contains("alias")
            && let Ok(rest) = path.strip_prefix("/private")
        {
            path = PathBuf::from("/").join(rest);
        }
        let disk_before = std::fs::read_to_string(&path).unwrap_or_default();
        let read = cx
            .send_request(ReadTextFileRequest::new(session.clone(), path.clone()))
            .block_task()
            .await?;
        let mut text = read.content;
        let mut disk_unchanged = true;
        for n in 1..=2 {
            text.push_str(&format!("Written through fs/write_text_file ({n}).\n"));
            cx.send_request(WriteTextFileRequest::new(
                session.clone(),
                path.clone(),
                text.clone(),
            ))
            .block_task()
            .await?;
            disk_unchanged &= std::fs::read_to_string(&path).unwrap_or_default() == disk_before;
        }
        // Writing anywhere else must be refused.
        let other = path.with_file_name("fake-agent-elsewhere.txt");
        let elsewhere = cx
            .send_request(WriteTextFileRequest::new(
                session.clone(),
                other.clone(),
                "x".to_string(),
            ))
            .block_task()
            .await
            .is_ok();
        format!(
            "Wrote the document twice with fs/write_text_file. Disk unchanged during the turn: {disk_unchanged}. Write elsewhere allowed: {elsewhere}."
        )
    } else if lower.contains("move-away") {
        // An MCP edit, then the file is renamed by another program before the turn ends.
        let path = document.ok_or_else(|| anyhow::anyhow!("no document in the prompt"))?;
        with_mcp(&live.mcp, async |client| {
            let mut args = serde_json::Map::new();
            args.insert("line".into(), json!(1));
            args.insert("text".into(), json!("Inserted through MCP.\n"));
            client
                .call_tool(CallToolRequestParams::new("insert_text").with_arguments(args))
                .await?;
            Ok(())
        })
        .await?;
        std::fs::rename(&path, path.with_file_name("renamed-away.md"))?;
        "Edited through MCP, then the file moved.".into()
    } else if lower.contains("mixed") {
        // An MCP edit and a shell edit in the same turn.
        let path = document.ok_or_else(|| anyhow::anyhow!("no document in the prompt"))?;
        with_mcp(&live.mcp, async |client| {
            let mut args = serde_json::Map::new();
            args.insert("line".into(), json!(1));
            args.insert("text".into(), json!("Inserted through MCP.\n"));
            client
                .call_tool(CallToolRequestParams::new("insert_text").with_arguments(args))
                .await?;
            Ok(())
        })
        .await?;
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str("Appended by the shell.\n");
        std::fs::write(&path, text)?;
        "Edited through MCP and the shell.".into()
    } else if lower.contains("shell") {
        let path = document.ok_or_else(|| anyhow::anyhow!("no document in the prompt"))?;
        tool_call(cx, session, "sh-1", "echo >> file", ToolKind::Execute);
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str("Appended by the shell.\n");
        std::fs::write(&path, text)?;
        tool_done(cx, session, "sh-1");
        "Appended a line through the shell.".into()
    } else if lower.contains("search") {
        let queries = [
            "margin editor ACP agents",
            "agent client protocol tool kinds",
            "gpui animation frames idle cpu",
        ];
        for (n, query) in queries.iter().enumerate() {
            let id = format!("search-{n}");
            tool_call_with(
                cx,
                session,
                &id,
                &format!("\"{query}\""),
                ToolKind::Search,
                json!({ "query": query }),
            );
            tokio::time::sleep(Duration::from_millis(600)).await;
            if lower.contains("failing") && n == 1 {
                tool_result(
                    cx,
                    session,
                    &id,
                    ToolCallStatus::Failed,
                    "The search timed out.",
                );
            } else {
                let found = format!("1. {query}: overview\n2. {query}: discussion");
                tool_result(cx, session, &id, ToolCallStatus::Completed, &found);
            }
        }
        "Here is what the three searches found.".into()
    } else if lower.contains("tools") {
        let calls = [
            (
                "read-1",
                "Read notes.md",
                ToolKind::Read,
                json!({ "file_path": "notes.md" }),
                "# Notes\nA first line.",
            ),
            (
                "edit-1",
                "Edit notes.md",
                ToolKind::Edit,
                json!({ "file_path": "notes.md", "old_string": "first", "new_string": "second" }),
                "Edited notes.md.",
            ),
            (
                "run-1",
                "ls -la",
                ToolKind::Execute,
                json!({ "command": "ls -la" }),
                "total 8\n-rw-r--r--  1 me  staff  24 notes.md",
            ),
        ];
        // A cancelled turn stops where it is and says nothing more, as a real agent does. Its
        // late updates would otherwise reach a chat that reopened the same session.
        let cancelled = || live.cancelled.load(std::sync::atomic::Ordering::SeqCst);
        let mut finished = true;
        for (id, title, kind, input, output) in calls {
            if cancelled() {
                finished = false;
                break;
            }
            tool_call_with(cx, session, id, title, kind, input);
            tokio::time::sleep(Duration::from_millis(300)).await;
            if cancelled() {
                finished = false;
                break;
            }
            tool_result(cx, session, id, ToolCallStatus::Completed, output);
        }
        if finished {
            "Read, edited and listed the folder.".into()
        } else {
            stop = StopReason::Cancelled;
            String::new()
        }
    } else if lower.contains("board") {
        tool_call(
            cx,
            session,
            "board-1",
            "mcp__margin__mermaid_to_board",
            ToolKind::Edit,
        );
        let placed = with_mcp(&live.mcp, async |client| {
            let mut args = serde_json::Map::new();
            args.insert(
                "source".into(),
                json!("flowchart LR\n  A[Ship it] --> B[Measure] --> C[Share results]"),
            );
            args.insert("x".into(), json!(900));
            args.insert("y".into(), json!(640));
            let result = client
                .call_tool(CallToolRequestParams::new("mermaid_to_board").with_arguments(args))
                .await?;
            if result.is_error == Some(true) {
                anyhow::bail!("mermaid_to_board failed: {}", result_text(&result.content));
            }
            Ok(result_text(&result.content))
        })
        .await?;
        tool_done(cx, session, "board-1");
        tokio::time::sleep(Duration::from_secs(2)).await;
        format!(
            "Added three connected steps. {}",
            placed.lines().next().unwrap_or("")
        )
    } else if lower.contains("add a title") {
        // A word processor's tool, as WordCraft lists it: types at the caret.
        tool_call(
            cx,
            session,
            "title-1",
            "mcp__margin__type_text",
            ToolKind::Edit,
        );
        with_mcp(&live.mcp, async |client| {
            let mut args = serde_json::Map::new();
            args.insert("text".into(), json!("A title the agent typed\n"));
            let result = client
                .call_tool(CallToolRequestParams::new("type_text").with_arguments(args))
                .await?;
            if result.is_error == Some(true) {
                anyhow::bail!("type_text failed: {}", result_text(&result.content));
            }
            Ok(())
        })
        .await?;
        tool_done(cx, session, "title-1");
        "Added a title.".into()
    } else if lower.contains("probe") {
        let (tools, first_line) = with_mcp(&live.mcp, async |client| {
            let tools = client.list_all_tools().await?;
            // An extension editor has no `read_document`; the listing still counts.
            let first_line = match client
                .call_tool(CallToolRequestParams::new("read_document"))
                .await
            {
                Ok(read) => result_text(&read.content),
                Err(_) => String::new(),
            };
            Ok((tools, first_line))
        })
        .await?;
        let names: Vec<String> = tools.iter().map(|t| t.name.to_string()).collect();
        let doc_args = tools.iter().any(|t| {
            t.input_schema
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|p| p.contains_key("doc") || p.contains_key("document"))
        });
        format!(
            "MCP servers: {}. Tools: {}. Doc arguments visible: {doc_args}. Document starts with: {}",
            live.mcp.len(),
            names.join(", "),
            first_line.lines().next().unwrap_or("")
        )
    } else if default_edit(cx, session, &live).await? {
        "Added a summary heading.".into()
    } else {
        stop = StopReason::Cancelled;
        String::new()
    };

    // A message that arrived while the last step ran still joins the turn.
    let mut reply = reply;
    loop {
        let taken = take_steered_or_finish(&live.steer);
        if taken.is_empty() {
            break;
        }
        reply.push_str(&handle_steered(cx, session, &live, taken, &mut recalled).await?);
    }
    for word in reply.split_inclusive(' ') {
        say(
            cx,
            session,
            SessionUpdate::AgentMessageChunk(text_chunk(word)),
        );
    }
    let mut saved = live.saved.clone();
    saved.turns.push((prompt, reply));
    for text in recalled {
        saved.turns.push((text, String::new()));
    }
    save(&id, &saved);
    if let Some(l) = lock(&state.sessions).get_mut(&id) {
        l.saved = saved;
    }
    Ok(stop)
}

/// A turn that saves the untitled draft through Margin's `save_draft` tool, and then, when asked,
/// edits it in the same turn.
async fn save_draft_turn(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
    path: &str,
    then_edit: bool,
) -> anyhow::Result<String> {
    tool_call_with(
        cx,
        session,
        "save-1",
        "mcp__margin__save_draft",
        ToolKind::Other,
        json!({ "path": path }),
    );
    let (failed, text) = with_mcp(&live.mcp, async |client| {
        let mut args = serde_json::Map::new();
        args.insert("path".into(), json!(path));
        let result = client
            .call_tool(CallToolRequestParams::new("save_draft").with_arguments(args))
            .await?;
        Ok((result.is_error == Some(true), result_text(&result.content)))
    })
    .await?;
    let status = if failed {
        ToolCallStatus::Failed
    } else {
        ToolCallStatus::Completed
    };
    tool_result(cx, session, "save-1", status, &text);
    if failed {
        return Ok(format!("Could not save: {text}"));
    }
    if then_edit {
        default_edit(cx, session, live).await?;
    }
    Ok(format!("Saved. {text}"))
}

/// A turn that exports the document through Margin's `export_document` tool. `rest` is
/// `<format> to <path>`, with ` overwrite` after the path to replace an existing file.
async fn export_turn(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
    rest: &str,
) -> anyhow::Result<String> {
    let (format, path) = rest.split_once(" to ").unwrap_or((rest, ""));
    let (path, overwrite) = match path.strip_suffix(" overwrite") {
        Some(path) => (path, true),
        None => (path, false),
    };
    let input = json!({ "format": format.trim(), "path": path.trim(), "overwrite": overwrite });
    tool_call_with(
        cx,
        session,
        "export-1",
        "mcp__margin__export_document",
        ToolKind::Other,
        input.clone(),
    );
    let (failed, text) = with_mcp(&live.mcp, async |client| {
        let args = input.as_object().cloned().unwrap_or_default();
        let result = client
            .call_tool(CallToolRequestParams::new("export_document").with_arguments(args))
            .await?;
        Ok((result.is_error == Some(true), result_text(&result.content)))
    })
    .await?;
    let status = if failed {
        ToolCallStatus::Failed
    } else {
        ToolCallStatus::Completed
    };
    tool_result(cx, session, "export-1", status, &text);
    Ok(if failed {
        format!("Could not export: {text}")
    } else {
        format!("Exported. {text}")
    })
}

/// The pause before a `later` prompt's work. See `MARGIN_FAKE_AGENT_LATER_GATE` in the header.
async fn wait_for_later_gate() -> anyhow::Result<()> {
    let Some(gate) = std::env::var_os("MARGIN_FAKE_AGENT_LATER_GATE") else {
        tokio::time::sleep(Duration::from_millis(300)).await;
        return Ok(());
    };
    let give_up = std::time::Instant::now() + Duration::from_secs(60);
    while !std::path::Path::new(&gate).exists() {
        if std::time::Instant::now() >= give_up {
            anyhow::bail!("the later gate {gate:?} was not released within 60 s");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Ok(())
}

/// The work of a `later` prompt, sent after the prompt response.
async fn work_later(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
    lower: &str,
) -> anyhow::Result<()> {
    use std::sync::atomic::Ordering::SeqCst;
    live.cancelled.store(false, SeqCst);
    wait_for_later_gate().await?;
    if lower.contains("slow") {
        let give_up = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < give_up && !live.cancelled.load(SeqCst) {
            say(
                cx,
                session,
                SessionUpdate::AgentThoughtChunk(text_chunk("Still working. ")),
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        return Ok(());
    }
    if lower.contains("permission") {
        let outcome = cx
            .send_request(RequestPermissionRequest::new(
                session.clone(),
                ToolCallUpdate::new(
                    "perm-later",
                    ToolCallUpdateFields::new()
                        .kind(ToolKind::Execute)
                        .title("rm -rf build".to_string()),
                ),
                vec![
                    PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
                    PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
                ],
            ))
            .block_task()
            .await?;
        let text = match outcome.outcome {
            RequestPermissionOutcome::Selected(s) => format!("Permission answer: {}.", s.option_id),
            _ => "Permission answer: cancelled.".into(),
        };
        say(
            cx,
            session,
            SessionUpdate::AgentMessageChunk(text_chunk(&text)),
        );
        return Ok(());
    }
    say(
        cx,
        session,
        SessionUpdate::AgentMessageChunk(text_chunk("Background work done.")),
    );
    if lower.contains("edit") {
        default_edit(cx, session, live).await?;
    } else {
        tool_call(
            cx,
            session,
            "later-1",
            "Background command",
            ToolKind::Execute,
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        tool_done(cx, session, "later-1");
    }
    Ok(())
}

/// The default turn: a plan, then a `## Summary` heading through Margin's MCP tools. A cancel that
/// arrives while it reads the document skips the edit. Returns whether the edit was made.
async fn default_edit(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    live: &LiveSession,
) -> anyhow::Result<bool> {
    say(
        cx,
        session,
        SessionUpdate::Plan(Plan::new(vec![
            PlanEntry::new(
                "Read the document",
                PlanEntryPriority::High,
                PlanEntryStatus::Completed,
            ),
            PlanEntry::new(
                "Add a summary heading",
                PlanEntryPriority::High,
                PlanEntryStatus::InProgress,
            ),
        ])),
    );
    tool_call(
        cx,
        session,
        "mcp-1",
        "mcp__margin__insert_text",
        ToolKind::Edit,
    );
    let edited = with_mcp(&live.mcp, async |client| {
        client
            .call_tool(CallToolRequestParams::new("read_document"))
            .await?;
        if live.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(false);
        }
        let mut args = serde_json::Map::new();
        args.insert("line".into(), json!(2));
        args.insert("text".into(), json!("\n## Summary\n\nA short summary.\n\n"));
        let result = client
            .call_tool(CallToolRequestParams::new("insert_text").with_arguments(args))
            .await?;
        if result.is_error == Some(true) {
            anyhow::bail!("insert_text failed: {}", result_text(&result.content));
        }
        Ok(true)
    })
    .await?;
    if edited {
        tool_done(cx, session, "mcp-1");
    }
    Ok(edited)
}

fn tool_call(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    id: &str,
    title: &str,
    kind: ToolKind,
) {
    say(
        cx,
        session,
        SessionUpdate::ToolCall(
            ToolCall::new(id.to_string(), title.to_string())
                .kind(kind)
                .status(ToolCallStatus::InProgress),
        ),
    );
}

/// Starts a tool call with its raw input.
fn tool_call_with(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    id: &str,
    title: &str,
    kind: ToolKind,
    input: Value,
) {
    say(
        cx,
        session,
        SessionUpdate::ToolCall(
            ToolCall::new(id.to_string(), title.to_string())
                .kind(kind)
                .status(ToolCallStatus::InProgress)
                .raw_input(input),
        ),
    );
}

/// Ends a tool call with `status` and a text output.
fn tool_result(
    cx: &ConnectionTo<Client>,
    session: &SessionId,
    id: &str,
    status: ToolCallStatus,
    output: &str,
) {
    say(
        cx,
        session,
        SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            id.to_string(),
            ToolCallUpdateFields::new()
                .status(status)
                .content(vec![ContentBlock::Text(TextContent::new(output)).into()]),
        )),
    );
}

fn tool_done(cx: &ConnectionTo<Client>, session: &SessionId, id: &str) {
    say(
        cx,
        session,
        SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
            id.to_string(),
            ToolCallUpdateFields::new().status(ToolCallStatus::Completed),
        )),
    );
}

fn result_text(content: &[rmcp::model::ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|c| match c {
            rmcp::model::ContentBlock::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

/// Start the first stdio MCP server from the session and run `f` with a client.
async fn with_mcp<T>(
    servers: &[McpServer],
    f: impl AsyncFnOnce(&rmcp::service::RunningService<rmcp::RoleClient, ()>) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let stdio = servers
        .iter()
        .find_map(|s| match s {
            McpServer::Stdio(s) => Some(s.clone()),
            _ => None,
        })
        .ok_or_else(|| anyhow::anyhow!("no stdio MCP server in the session"))?;
    let mut cmd = tokio::process::Command::new(&stdio.command);
    cmd.args(&stdio.args);
    for var in &stdio.env {
        cmd.env(&var.name, &var.value);
    }
    let transport = rmcp::transport::TokioChildProcess::new(cmd)?;
    let client = ().serve(transport).await?;
    let result = f(&client).await;
    let _ = client.cancel().await;
    result
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
