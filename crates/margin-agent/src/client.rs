//! The ACP client: one agent process, several sessions.
//!
//! [`AgentConnection::spawn`] starts the agent, sends `initialize` with the
//! client file-system capabilities, and keeps the connection running in a
//! background task. Sessions register a [`SessionRoute`] so that the agent's
//! `session/update` notifications, `fs/*` requests and permission requests
//! reach the right file.
//!
//! [`AgentPool`] keeps one process per agent. A start runs in its own task and every caller
//! that wants the agent while it runs joins it, so a download that takes minutes happens once,
//! whoever asks and whoever stops waiting. An agent that goes through `npx` gets
//! [`NPX_START_LIMIT`] instead of [`START_LIMIT`], and a start that failed because npx left a
//! half-installed package is repaired and tried once more (see [`crate::npx`]).
//!
//! The write guard lives here: `fs/write_text_file` to the open document's
//! path edits the in-memory document instead of the disk.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    CancelNotification, ClientCapabilities, ContentBlock, EmbeddedResource,
    EmbeddedResourceResource, FileSystemCapabilities, ImageContent, Implementation,
    InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse, McpServer,
    NewSessionRequest, NewSessionResponse, PromptRequest, PromptResponse, ReadTextFileRequest,
    ReadTextFileResponse, RequestPermissionRequest, ResourceLink, SessionConfigOptionValue,
    SessionId, SessionNotification, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse,
    TextContent, TextResourceContents, WriteTextFileRequest, WriteTextFileResponse,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, LineDirection};
use futures::future::{BoxFuture, FutureExt, Shared};
use tokio::sync::{mpsc, oneshot};

use crate::chat_store::Attachment;
use crate::document::{TextBuffer, lock};
use crate::events::{ChangeVia, SessionEvent};
use crate::policy::{PermissionAsk, PermissionPolicy, is_document_edit, response_for, same_file};
use crate::registry::ResolvedLaunch;

/// What the connection needs to know about one session.
pub struct SessionRoute {
    /// The open document's path, canonical.
    pub document: PathBuf,
    pub buffer: Arc<dyn TextBuffer>,
    pub events: mpsc::UnboundedSender<SessionEvent>,
}

type Job = Box<dyn FnOnce(ConnectionTo<Agent>) + Send>;

/// What `register` returns, so that the chat that registered a route can remove that route and no
/// other. Two chats of one file share a session id: the newer one's route must survive the
/// older one's cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteToken(u64);

#[derive(Default)]
struct Routes {
    /// Each route with the token `register` gave for it.
    sessions: Mutex<HashMap<String, (RouteToken, Arc<SessionRoute>)>>,
    next_token: AtomicU64,
    /// Updates for sessions not registered yet, delivered on registration.
    pending: Mutex<HashMap<String, Vec<SessionNotification>>>,
    /// When the last route went away; `None` while a route exists.
    idle_since: Mutex<Option<std::time::Instant>>,
}

impl Routes {
    fn new() -> Self {
        Self {
            idle_since: Mutex::new(Some(std::time::Instant::now())),
            ..Self::default()
        }
    }

    /// Notes whether any route is left, to know how long the connection has been unused.
    fn note_idle(&self) {
        let empty = lock(&self.sessions).is_empty();
        let mut idle = lock(&self.idle_since);
        match (empty, idle.is_some()) {
            (true, false) => *idle = Some(std::time::Instant::now()),
            (false, _) => *idle = None,
            _ => {}
        }
    }

    /// How long no session has had a route, or `None` while one has.
    fn idle_for(&self) -> Option<Duration> {
        lock(&self.idle_since).map(|since| since.elapsed())
    }

    fn get(&self, id: &SessionId) -> Option<Arc<SessionRoute>> {
        lock(&self.sessions)
            .get(id.0.as_ref())
            .map(|(_, route)| route.clone())
    }

    fn register(&self, session_id: &str, route: SessionRoute) -> RouteToken {
        let route = Arc::new(route);
        let token = RouteToken(self.next_token.fetch_add(1, Ordering::Relaxed));
        lock(&self.sessions).insert(session_id.to_string(), (token, route.clone()));
        self.note_idle();
        let pending = lock(&self.pending).remove(session_id);
        for n in pending.into_iter().flatten() {
            if let Some(event) = SessionEvent::from_update(n.update) {
                let _ = route.events.send(event);
            }
        }
        token
    }

    fn unregister(&self, session_id: &str) {
        lock(&self.sessions).remove(session_id);
        lock(&self.pending).remove(session_id);
        self.note_idle();
    }

    fn unregister_route(&self, session_id: &str, token: RouteToken) {
        let mut sessions = lock(&self.sessions);
        if sessions.get(session_id).is_some_and(|(t, _)| *t == token) {
            sessions.remove(session_id);
            drop(sessions);
            lock(&self.pending).remove(session_id);
            self.note_idle();
        }
    }

    fn deliver(&self, notification: SessionNotification) {
        let route = self.get(&notification.session_id);
        match route {
            Some(route) => {
                if let Some(event) = SessionEvent::from_update(notification.update) {
                    let _ = route.events.send(event);
                }
            }
            None => {
                let mut pending = lock(&self.pending);
                // Bounded: a few sessions that are still being set up.
                if pending.len() >= 16 && !pending.contains_key(notification.session_id.0.as_ref())
                {
                    return;
                }
                let list = pending
                    .entry(notification.session_id.0.to_string())
                    .or_default();
                if list.len() < 1000 {
                    list.push(notification);
                }
            }
        }
    }
}

/// A running agent process and its ACP connection.
pub struct AgentConnection {
    agent_id: String,
    jobs: mpsc::UnboundedSender<Job>,
    routes: Arc<Routes>,
    init: InitializeResponse,
    task: tokio::task::JoinHandle<()>,
}

impl AgentConnection {
    /// Start the agent and initialize the connection.
    pub async fn spawn(
        agent_id: impl Into<String>,
        launch: &ResolvedLaunch,
        policy: Arc<dyn PermissionPolicy>,
    ) -> anyhow::Result<Arc<Self>> {
        Self::start(agent_id.into(), launch, policy, None).await
    }

    /// [`Self::spawn`], giving up when `initialize` is not answered within `timeout`. On any
    /// failure the agent's process is stopped.
    pub async fn spawn_within(
        agent_id: impl Into<String>,
        launch: &ResolvedLaunch,
        policy: Arc<dyn PermissionPolicy>,
        timeout: std::time::Duration,
    ) -> anyhow::Result<Arc<Self>> {
        Self::start(agent_id.into(), launch, policy, Some(timeout)).await
    }

    async fn start(
        agent_id: String,
        launch: &ResolvedLaunch,
        policy: Arc<dyn PermissionPolicy>,
        timeout: Option<std::time::Duration>,
    ) -> anyhow::Result<Arc<Self>> {
        let config = AcpAgentConfig::new(launch.program.clone())
            .args(launch.args.clone())
            .envs(launch.env.clone())
            .env("MARGIN_AGENT", "1");
        let log_id = agent_id.clone();
        // The last lines the agent wrote to stderr, for the error when it does not start.
        let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
        let tail = stderr_tail.clone();
        let agent = AcpAgent::new(config).with_debug(move |line, direction| {
            if matches!(direction, LineDirection::Stderr) {
                log::debug!("[{log_id} stderr] {line}");
                let mut tail = lock(&tail);
                if tail.len() >= STDERR_LINES {
                    tail.pop_front();
                }
                tail.push_back(line.to_string());
            } else {
                log::trace!("[{log_id} {direction:?}] {line}");
            }
        });

        let routes = Arc::new(Routes::new());
        let (jobs_tx, mut jobs_rx) = mpsc::unbounded_channel::<Job>();
        let (init_tx, init_rx) = oneshot::channel::<anyhow::Result<InitializeResponse>>();
        // Shared so the task can report a connection error that ends it
        // before `initialize` was answered.
        let init_tx = Arc::new(Mutex::new(Some(init_tx)));
        let task_init_tx = init_tx.clone();

        let notify_routes = routes.clone();
        let read_routes = routes.clone();
        let write_routes = routes.clone();
        let perm_routes = routes.clone();
        let read_policy = policy.clone();
        let write_policy = policy.clone();
        let perm_policy = policy;

        let builder = Client
            .v1()
            .name("margin")
            .on_receive_notification(
                async move |n: SessionNotification, _cx| {
                    notify_routes.deliver(n);
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |req: ReadTextFileRequest, responder, _cx| {
                    responder.respond_with_result(handle_read(&read_routes, &*read_policy, req))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |req: WriteTextFileRequest, responder, _cx| {
                    responder.respond_with_result(handle_write(&write_routes, &*write_policy, req))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |req: RequestPermissionRequest, responder, cx| {
                    let Some(route) = perm_routes.get(&req.session_id) else {
                        return responder
                            .respond(response_for(&req, crate::policy::Decision::Cancel));
                    };
                    let policy = perm_policy.clone();
                    // The policy may wait for the person, so answer from a
                    // task instead of blocking the dispatch loop.
                    cx.spawn(async move {
                        let ask = PermissionAsk {
                            document: route.document.clone(),
                            is_document_edit: is_document_edit(&route.document, &req),
                            request: req.clone(),
                        };
                        let decision = policy.decide(ask).await;
                        let title = req
                            .tool_call
                            .fields
                            .title
                            .clone()
                            .unwrap_or_else(|| req.tool_call.tool_call_id.to_string());
                        let _ = route.events.send(SessionEvent::PermissionDecided {
                            title,
                            allowed: decision == crate::policy::Decision::Allow,
                        });
                        responder.respond(response_for(&req, decision))
                    })
                },
                agent_client_protocol::on_receive_request!(),
            );

        let task_agent_id = agent_id.clone();
        let task = tokio::spawn(async move {
            let result = builder
                .connect_with(agent, async move |cx: ConnectionTo<Agent>| {
                    let init = cx
                        .send_request(
                            InitializeRequest::new(ProtocolVersion::V1)
                                .client_capabilities(
                                    ClientCapabilities::new().fs(FileSystemCapabilities::new()
                                        .read_text_file(true)
                                        .write_text_file(true)),
                                )
                                .client_info(Implementation::new(
                                    "margin",
                                    env!("CARGO_PKG_VERSION"),
                                )),
                        )
                        .block_task()
                        .await;
                    let ok = init.is_ok();
                    if let Some(tx) = lock(&init_tx).take() {
                        let _ = tx.send(init.map_err(|e| anyhow::anyhow!("initialize: {e}")));
                    }
                    if !ok {
                        return Ok(());
                    }
                    while let Some(job) = jobs_rx.recv().await {
                        job(cx.clone());
                    }
                    Ok(())
                })
                .await;
            if let Err(e) = result {
                log::warn!("agent {task_agent_id} connection ended: {e}");
                if let Some(tx) = lock(&task_init_tx).take() {
                    let _ = tx.send(Err(anyhow::anyhow!(
                        "agent {task_agent_id} failed to start: {e}"
                    )));
                }
            }
        });

        let with_stderr = |text: String| -> String {
            let tail = lock(&stderr_tail);
            if tail.is_empty() {
                text
            } else {
                let lines: Vec<&str> = tail.iter().map(String::as_str).collect();
                format!("{text}\n{}", lines.join("\n"))
            }
        };
        let waited = match timeout {
            Some(limit) => tokio::time::timeout(limit, init_rx).await.ok(),
            None => Some(init_rx.await),
        };
        let init = match waited {
            Some(Ok(Ok(init))) => init,
            Some(Ok(Err(err))) => {
                // Aborting the connection future kills the agent's process group.
                task.abort();
                return Err(anyhow::anyhow!(with_stderr(format!("{err:#}"))));
            }
            Some(Err(_)) => {
                task.abort();
                anyhow::bail!(with_stderr(format!(
                    "agent {agent_id} exited before answering initialize; is it installed and signed in?"
                )))
            }
            None => {
                task.abort();
                let limit = timeout.unwrap_or_default();
                return Err(anyhow::Error::new(StartError {
                    kind: StartErrorKind::Timeout(limit),
                    detail: with_stderr(format!(
                        "agent {agent_id} did not answer initialize within {} seconds",
                        limit.as_secs()
                    )),
                }));
            }
        };
        Ok(Arc::new(Self {
            agent_id,
            jobs: jobs_tx,
            routes,
            init,
            task,
        }))
    }

    pub fn agent_id(&self) -> &str {
        &self.agent_id
    }

    /// The agent's `initialize` answer.
    pub fn init(&self) -> &InitializeResponse {
        &self.init
    }

    /// Whether the agent takes image content blocks in a prompt.
    pub fn takes_images(&self) -> bool {
        self.init.agent_capabilities.prompt_capabilities.image
    }

    /// Whether the agent takes embedded resources in a prompt.
    pub fn takes_embedded(&self) -> bool {
        self.init
            .agent_capabilities
            .prompt_capabilities
            .embedded_context
    }

    /// Whether the agent supports `session/load`.
    pub fn supports_load(&self) -> bool {
        self.init.agent_capabilities.load_session
    }

    /// How long no session has had a route on this connection, or `None` while one has.
    pub fn idle_for(&self) -> Option<Duration> {
        self.routes.idle_for()
    }

    /// Whether the connection is still running.
    pub fn is_alive(&self) -> bool {
        !self.task.is_finished()
    }

    /// Route a session's traffic to `route`, and deliver updates that arrived
    /// before the session was registered.
    ///
    /// The returned token is for [`AgentConnection::unregister_route`], which removes this route
    /// only while it is still the session's route.
    pub fn register(&self, session_id: &str, route: SessionRoute) -> RouteToken {
        self.routes.register(session_id, route)
    }

    /// Drops whatever route the session has now, and its undelivered updates.
    pub fn unregister(&self, session_id: &str) {
        self.routes.unregister(session_id);
    }

    /// Drops the route that `register` gave `token`, unless a newer registration has replaced it.
    /// A closed chat cleans up after itself this way without cutting off the chat that reopened
    /// the same session.
    pub fn unregister_route(&self, session_id: &str, token: RouteToken) {
        self.routes.unregister_route(session_id, token);
    }

    /// Queue `request` on the connection and return where its answer arrives. The message is
    /// on the connection's queue when this returns, so a later [`Self::cancel`] goes out after it.
    fn enqueue<Req>(
        &self,
        request: Req,
    ) -> anyhow::Result<oneshot::Receiver<Result<Req::Response, agent_client_protocol::Error>>>
    where
        Req: agent_client_protocol::JsonRpcRequest + Send + 'static,
        Req::Response: Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move |cx: ConnectionTo<Agent>| {
            // Sent here, in job order, so wire order is job order. Only the wait for the answer
            // runs on its own task.
            let sent = cx.send_request(request);
            tokio::spawn(async move {
                let _ = tx.send(sent.block_task().await);
            });
        });
        self.jobs
            .send(job)
            .map_err(|_| anyhow::anyhow!("agent {} is not running", self.agent_id))?;
        Ok(rx)
    }

    /// Send `request` and wait for the answer.
    async fn request<Req>(&self, request: Req) -> anyhow::Result<Req::Response>
    where
        Req: agent_client_protocol::JsonRpcRequest + Send + 'static,
        Req::Response: Send + 'static,
    {
        let rx = self.enqueue(request)?;
        self.answer(rx).await
    }

    async fn answer<T>(
        &self,
        rx: oneshot::Receiver<Result<T, agent_client_protocol::Error>>,
    ) -> anyhow::Result<T> {
        match rx.await {
            Ok(result) => result.map_err(|e| anyhow::anyhow!("{e}")),
            Err(_) => anyhow::bail!("agent {} stopped", self.agent_id),
        }
    }

    /// Queue `session/prompt` with `blocks` and return a future for its answer. The prompt is on
    /// the connection's queue when this returns, so a `session/cancel` sent afterwards reaches the
    /// agent after it.
    pub fn start_prompt(
        &self,
        session_id: &str,
        blocks: Vec<ContentBlock>,
    ) -> anyhow::Result<impl std::future::Future<Output = anyhow::Result<PromptResponse>> + use<>>
    {
        let rx = self.enqueue(PromptRequest::new(SessionId::new(session_id), blocks))?;
        let agent_id = self.agent_id.clone();
        Ok(async move {
            match rx.await {
                Ok(result) => result.map_err(|e| anyhow::anyhow!("{e}")),
                Err(_) => anyhow::bail!("agent {agent_id} stopped"),
            }
        })
    }

    pub async fn new_session(
        &self,
        cwd: &Path,
        mcp_servers: Vec<McpServer>,
    ) -> anyhow::Result<NewSessionResponse> {
        self.request(NewSessionRequest::new(cwd).mcp_servers(mcp_servers))
            .await
    }

    pub async fn load_session(
        &self,
        session_id: &str,
        cwd: &Path,
        mcp_servers: Vec<McpServer>,
    ) -> anyhow::Result<LoadSessionResponse> {
        self.request(
            LoadSessionRequest::new(SessionId::new(session_id), cwd).mcp_servers(mcp_servers),
        )
        .await
    }

    /// Send `session/prompt` with the person's text and, when given, a
    /// resource link to the open document.
    pub async fn prompt(
        &self,
        session_id: &str,
        text: &str,
        document: Option<&Path>,
    ) -> anyhow::Result<PromptResponse> {
        self.prompt_with_context(session_id, text, None, document)
            .await
    }

    /// Like [`Self::prompt`], with an extra text block that describes the
    /// context the person attached, such as their selection.
    pub async fn prompt_with_context(
        &self,
        session_id: &str,
        text: &str,
        context: Option<&str>,
        document: Option<&Path>,
    ) -> anyhow::Result<PromptResponse> {
        self.prompt_with_attachments(session_id, text, context, &[], document)
            .await
    }

    /// Like [`Self::prompt_with_context`], with files and images the person
    /// attached. They go before the document's link, which stays last.
    pub async fn prompt_with_attachments(
        &self,
        session_id: &str,
        text: &str,
        context: Option<&str>,
        attachments: &[Attachment],
        document: Option<&Path>,
    ) -> anyhow::Result<PromptResponse> {
        let blocks = self.prompt_blocks(text, context, attachments, document);
        self.request(PromptRequest::new(SessionId::new(session_id), blocks))
            .await
    }

    /// Send a slash command as the agent runs it: one text block, nothing else. Claude Code runs
    /// a message as a command only when its last block is text starting with `/name`, and Codex
    /// reads only the first block, so one block is the only shape both take.
    pub async fn prompt_command(
        &self,
        session_id: &str,
        text: &str,
    ) -> anyhow::Result<PromptResponse> {
        self.request(PromptRequest::new(
            SessionId::new(session_id),
            Self::command_blocks(text),
        ))
        .await
    }

    /// The content blocks of a slash command message: the text alone.
    pub fn command_blocks(text: &str) -> Vec<ContentBlock> {
        vec![ContentBlock::Text(TextContent::new(text))]
    }

    /// The content blocks of a message: the text, the context's text, the attachments, and the
    /// open document's link last, or a sentence that it is not on disk yet. A prompt and a
    /// steered message use the same blocks.
    pub fn prompt_blocks(
        &self,
        text: &str,
        context: Option<&str>,
        attachments: &[Attachment],
        document: Option<&Path>,
    ) -> Vec<ContentBlock> {
        // A message of attachments alone has no text; models reject empty text blocks.
        let mut blocks = Vec::new();
        if !text.is_empty() || attachments.is_empty() {
            blocks.push(ContentBlock::Text(TextContent::new(text)));
        }
        if let Some(context) = context {
            blocks.push(ContentBlock::Text(TextContent::new(context)));
        }
        for attachment in attachments {
            blocks.push(attachment_block(
                attachment,
                self.takes_images(),
                self.takes_embedded(),
            ));
        }
        if let Some(path) = document {
            blocks.push(document_block(path));
        }
        blocks
    }

    /// Whether the agent takes a message while it works on a turn (`_session/steering`).
    pub fn steering(&self) -> bool {
        steering_supported(&self.init)
    }

    /// Send a message into the running turn with `_session/steering`. Never fails: every answer
    /// maps to a [`SteerOutcome`].
    pub async fn steer(&self, session_id: &str, blocks: Vec<ContentBlock>) -> SteerOutcome {
        let params = serde_json::json!({
            "sessionId": session_id,
            "prompt": blocks,
            "_meta": { "steering": { "idleBehavior": "promptRequired" } },
        });
        let message = agent_client_protocol::UntypedMessage {
            method: "_session/steering".into(),
            params,
        };
        match self.request(message).await {
            Ok(answer) => match answer.get("outcome").and_then(serde_json::Value::as_str) {
                Some("injected") => SteerOutcome::Delivered,
                Some("promptRequired") => SteerOutcome::NotRunning,
                Some("failed") => SteerOutcome::Failed("the agent refused the message".into()),
                // With `promptRequired` the agent should not start a turn of its own. If it
                // did, Margin has no prompt to follow, so the message goes back to the queue.
                Some(other) => SteerOutcome::Failed(format!("the agent answered `{other}`")),
                None => SteerOutcome::Failed("the agent's answer had no outcome".into()),
            },
            Err(e) => SteerOutcome::Failed(format!("{e:#}")),
        }
    }

    /// Send `session/cancel`. The running prompt then ends with stop reason
    /// `cancelled`.
    pub fn cancel(&self, session_id: &str) -> anyhow::Result<()> {
        let session_id = SessionId::new(session_id);
        let job: Job = Box::new(move |cx: ConnectionTo<Agent>| {
            if let Err(e) = cx.send_notification(CancelNotification::new(session_id)) {
                log::warn!("session/cancel failed: {e}");
            }
        });
        self.jobs
            .send(job)
            .map_err(|_| anyhow::anyhow!("agent {} is not running", self.agent_id))
    }

    pub async fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &str,
    ) -> anyhow::Result<SetSessionConfigOptionResponse> {
        self.request(SetSessionConfigOptionRequest::new(
            SessionId::new(session_id),
            config_id.to_string(),
            SessionConfigOptionValue::value_id(value.to_string()),
        ))
        .await
    }
}

impl Drop for AgentConnection {
    fn drop(&mut self) {
        // Dropping the connection future kills the agent's process group.
        self.task.abort();
    }
}

/// What happened to a message sent with [`AgentConnection::steer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SteerOutcome {
    /// The running turn took the message.
    Delivered,
    /// No turn was running, or it ended first. Send the message as a prompt.
    NotRunning,
    /// The agent refused the message or did not answer.
    Failed(String),
}

/// Whether `init` says the agent takes steered messages.
///
/// Checked against claude-agent-acp 0.117.0 to 0.119.2 and codex-acp 2.17.0. Before 0.117.0
/// claude-agent-acp steers at priority `now`, which aborts the running step, so those versions
/// count as not steering. An unparsable version counts as steering.
fn steering_supported(init: &InitializeResponse) -> bool {
    let advertised = init
        .meta
        .as_ref()
        .and_then(|m| m.get("steering"))
        .and_then(|s| s.get("supported"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    if !advertised {
        return false;
    }
    match &init.agent_info {
        Some(info) if info.name == "@agentclientprotocol/claude-agent-acp" => {
            parse_version(&info.version).is_none_or(|v| v >= (0, 117, 0))
        }
        _ => true,
    }
}

/// `major.minor.patch` of a version such as `0.117.0` or `0.118.0-preview.2`.
fn parse_version(version: &str) -> Option<(u32, u32, u32)> {
    let core = version.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

/// How many lines of an agent's stderr a start error keeps.
const STDERR_LINES: usize = 20;

/// How long a start may take before it counts as failed.
pub const START_LIMIT: Duration = Duration::from_secs(60);

/// How long a start through `npx` may take. npx downloads the package on the first run.
pub const NPX_START_LIMIT: Duration = Duration::from_secs(5 * 60);

/// The longest the pool lets a start take, whatever the launch.
pub const LONGEST_START_LIMIT: Duration = NPX_START_LIMIT;

/// How long the pool lets `launch` take to answer `initialize`.
pub fn start_limit(launch: &ResolvedLaunch) -> Duration {
    if launch.npx_package.is_some() {
        NPX_START_LIMIT
    } else {
        START_LIMIT
    }
}

/// Why an agent did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartErrorKind {
    /// It did not answer `initialize` within the limit.
    Timeout(Duration),
    /// No launch of it is installed.
    NotInstalled,
    /// Anything else.
    Failed,
}

/// An agent that did not start. Clonable, so every caller that joined one start gets it, and a
/// plain error type, so callers find the kind with `anyhow::Error::downcast_ref`. `detail` is
/// the full text for the log. [`start_sentence`] is what the person reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartError {
    pub kind: StartErrorKind,
    pub detail: String,
}

impl StartError {
    fn failed(detail: impl Into<String>) -> Self {
        Self {
            kind: StartErrorKind::Failed,
            detail: detail.into(),
        }
    }

    fn of(err: &anyhow::Error) -> Self {
        match err.downcast_ref::<Self>() {
            Some(known) => known.clone(),
            None => Self::failed(format!("{err:#}")),
        }
    }

    /// The one sentence for the person, for the agent called `name`.
    pub fn sentence(&self, name: &str) -> String {
        match &self.kind {
            StartErrorKind::NotInstalled => format!("{name} is not installed."),
            StartErrorKind::Timeout(limit) => {
                let secs = limit.as_secs();
                if secs >= 60 {
                    let minutes = secs.div_ceil(60);
                    let unit = if minutes == 1 { "minute" } else { "minutes" };
                    format!("{name} did not start within {minutes} {unit}.")
                } else {
                    let unit = if secs == 1 { "second" } else { "seconds" };
                    format!("{name} did not start within {secs} {unit}.")
                }
            }
            StartErrorKind::Failed => format!("{name} did not start."),
        }
    }
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

impl std::error::Error for StartError {}

/// The one sentence the menus show when the agent called `name` did not start. The full error
/// goes to the log, from the pool.
pub fn start_sentence(name: &str, err: &anyhow::Error) -> String {
    StartError::of(err).sentence(name)
}

type StartResult = Result<Arc<AgentConnection>, StartError>;

/// A start in flight, shared by everyone who wants the agent meanwhile.
type Starting = Shared<BoxFuture<'static, StartResult>>;

#[derive(Default)]
struct PoolState {
    running: HashMap<String, Arc<AgentConnection>>,
    starting: HashMap<String, Starting>,
}

/// Agent processes by agent id. One process serves every session of an
/// agent when its spec allows several sessions.
pub struct AgentPool {
    registry: Mutex<crate::registry::Registry>,
    policy: Arc<dyn PermissionPolicy>,
    /// Held briefly. Never while a process starts.
    state: Arc<tokio::sync::Mutex<PoolState>>,
}

impl AgentPool {
    pub fn new(registry: crate::registry::Registry, policy: Arc<dyn PermissionPolicy>) -> Self {
        Self {
            registry: Mutex::new(registry),
            policy,
            state: Arc::default(),
        }
    }

    /// A copy of the registry the pool starts agents from.
    pub fn registry(&self) -> crate::registry::Registry {
        lock(&self.registry).clone()
    }

    /// Replace the registry, for example after the agents config changed.
    /// Running agents keep running; new connections use the new specs.
    pub fn set_registry(&self, registry: crate::registry::Registry) {
        *lock(&self.registry) = registry;
    }

    /// The running process for `agent_id`, starting it if needed. Agents
    /// that serve only one session get a new process each time.
    pub async fn connect(&self, agent_id: &str) -> anyhow::Result<Arc<AgentConnection>> {
        self.connect_for(agent_id, None).await
    }

    /// [`Self::connect`] for one file's chat. An agent whose spec has `mcp_env` gets
    /// `endpoint`'s socket and token in its environment, so it always starts a new process.
    ///
    /// A pooled agent starts in a task of its own. Callers that come while it starts wait for
    /// that start, and the start goes on when a caller stops waiting: the connection then
    /// waits in the pool until [`Self::reap`] drops it. A failure is an [`StartError`].
    pub async fn connect_for(
        &self,
        agent_id: &str,
        endpoint: Option<&crate::mcp::McpEndpoint>,
    ) -> anyhow::Result<Arc<AgentConnection>> {
        let spec = lock(&self.registry)
            .get(agent_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown agent `{agent_id}`"))?;
        let mut launch = spec.resolve().ok_or_else(|| {
            let detail = format!("{} is not installed", spec.name);
            log::warn!("{agent_id} did not start: {detail}");
            anyhow::Error::new(StartError {
                kind: StartErrorKind::NotInstalled,
                detail,
            })
        })?;
        let own_process = !spec.multi_session || spec.mcp_env;
        if let Some(endpoint) = endpoint.filter(|_| spec.mcp_env) {
            launch.env.extend(endpoint.env());
        }
        if own_process {
            return AgentConnection::spawn(agent_id, &launch, self.policy.clone())
                .await
                .inspect_err(|err| log::warn!("{agent_id} did not start: {err:#}"));
        }
        let start = {
            let mut state = self.state.lock().await;
            if let Some(conn) = state.running.get(agent_id).filter(|c| c.is_alive()) {
                return Ok(conn.clone());
            }
            match state.starting.get(agent_id) {
                Some(start) => start.clone(),
                None => {
                    let handle = tokio::spawn(run_start(
                        self.state.clone(),
                        agent_id.to_string(),
                        launch,
                        self.policy.clone(),
                    ));
                    let pool = self.state.clone();
                    let id = agent_id.to_string();
                    let start: Starting = async move {
                        match handle.await {
                            Ok(result) => result,
                            Err(err) => {
                                // The start task ended without clearing its entry.
                                pool.lock().await.starting.remove(&id);
                                Err(StartError::failed(format!("the start stopped: {err}")))
                            }
                        }
                    }
                    .boxed()
                    .shared();
                    state.starting.insert(agent_id.to_string(), start.clone());
                    start
                }
            }
        };
        start.await.map_err(anyhow::Error::new)
    }

    /// Drops pooled connections that nothing but the pool holds and that no session has used for
    /// `max_idle`, and ones whose process ended. Dropping the last handle stops the process.
    /// Returns how many left the pool.
    pub async fn reap(&self, max_idle: Duration) -> usize {
        let mut state = self.state.lock().await;
        let before = state.running.len();
        state.running.retain(|_, conn| {
            let unused = Arc::strong_count(conn) == 1
                && conn.idle_for().is_some_and(|idle| idle >= max_idle);
            conn.is_alive() && !unused
        });
        before - state.running.len()
    }

    /// Drops `agent`'s pooled connection when nothing but the pool holds it and no session
    /// uses it, for a start that was aborted. A start in flight is left alone: it finishes and
    /// the connection waits in the pool for [`Self::reap`].
    pub async fn release(&self, agent: &str) {
        let mut state = self.state.lock().await;
        if state.starting.contains_key(agent) {
            return;
        }
        if state
            .running
            .get(agent)
            .is_some_and(|conn| Arc::strong_count(conn) == 1 && conn.idle_for().is_some())
        {
            state.running.remove(agent);
        }
    }

    /// How many connections the pool holds, for tests.
    pub async fn pooled(&self) -> usize {
        self.state.lock().await.running.len()
    }
}

/// One start of a pooled agent, run in its own task. Puts the connection in the pool before it
/// leaves the starts in flight, so a caller that comes in between finds one or the other.
async fn run_start(
    state: Arc<tokio::sync::Mutex<PoolState>>,
    agent_id: String,
    launch: ResolvedLaunch,
    policy: Arc<dyn PermissionPolicy>,
) -> StartResult {
    let result = start_repairing(&agent_id, &launch, policy).await;
    let mut state = state.lock().await;
    if let Ok(conn) = &result {
        state.running.insert(agent_id.clone(), conn.clone());
    }
    state.starting.remove(&agent_id);
    result
}

/// Texts of an npx failure that a half-installed package causes.
const BROKEN_INSTALL_TEXTS: [&str; 3] = [
    "Missing optional dependency",
    "Cannot find module",
    "ERR_MODULE_NOT_FOUND",
];

/// Starts the agent within its limit. When it goes through npx and the start failed with an
/// install that was broken off, removes that install and starts once more.
async fn start_repairing(
    agent_id: &str,
    launch: &ResolvedLaunch,
    policy: Arc<dyn PermissionPolicy>,
) -> StartResult {
    let limit = start_limit(launch);
    let first = match AgentConnection::spawn_within(agent_id, launch, policy.clone(), limit).await {
        Ok(conn) => return Ok(conn),
        Err(err) => StartError::of(&err),
    };
    // A timeout is a slow download, not a broken one: npx resumes it on the next start.
    let broken = if matches!(first.kind, StartErrorKind::Timeout(_)) {
        Vec::new()
    } else {
        broken_installs(launch, &first.detail)
    };
    if broken.is_empty() {
        log::warn!("{agent_id} did not start: {}", first.detail);
        return Err(first);
    }
    log::warn!(
        "{agent_id} did not start, so Margin removes {} and starts it again: {}",
        broken
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
        first.detail
    );
    crate::npx::remove(&broken);
    match AgentConnection::spawn_within(agent_id, launch, policy, limit).await {
        Ok(conn) => Ok(conn),
        Err(err) => {
            let err = StartError::of(&err);
            log::warn!("{agent_id} did not start again: {}", err.detail);
            Err(err)
        }
    }
}

/// The npx folders to remove after `launch` failed with `detail`: the installs that were broken
/// off, or, when the error reads like one, every install of the package.
fn broken_installs(launch: &ResolvedLaunch, detail: &str) -> Vec<PathBuf> {
    let Some(package) = launch.npx_package.as_deref() else {
        return Vec::new();
    };
    let Some(cache) = crate::npx::cache_dir(&launch.env) else {
        return Vec::new();
    };
    let incomplete = crate::npx::incomplete_folders(&cache, package);
    if !incomplete.is_empty() {
        return incomplete;
    }
    if BROKEN_INSTALL_TEXTS.iter().any(|t| detail.contains(t)) {
        return crate::npx::folders_for(&cache, package);
    }
    Vec::new()
}

fn handle_read(
    routes: &Routes,
    policy: &dyn PermissionPolicy,
    req: ReadTextFileRequest,
) -> Result<ReadTextFileResponse, agent_client_protocol::Error> {
    let route = routes
        .get(&req.session_id)
        .ok_or_else(|| agent_client_protocol::Error::invalid_params().data("unknown session"))?;
    // A document the core does not follow (a media view) is read from disk like any file.
    let text = if same_file(&route.document, &req.path) && route.buffer.tracks_document() {
        route.buffer.text()
    } else {
        let path = crate::policy::canonical(&req.path);
        if !policy.allow_read(&route.document, &path) {
            return Err(agent_client_protocol::Error::invalid_params()
                .data(format!("reading {} is not allowed", req.path.display())));
        }
        read_regular_file(&path).map_err(|e| {
            agent_client_protocol::Error::internal_error()
                .data(format!("{}: {e}", req.path.display()))
        })?
    };
    Ok(ReadTextFileResponse::new(slice_lines(
        &text, req.line, req.limit,
    )))
}

fn handle_write(
    routes: &Routes,
    policy: &dyn PermissionPolicy,
    req: WriteTextFileRequest,
) -> Result<WriteTextFileResponse, agent_client_protocol::Error> {
    let route = routes
        .get(&req.session_id)
        .ok_or_else(|| agent_client_protocol::Error::invalid_params().data("unknown session"))?;
    let is_document = same_file(&route.document, &req.path);
    if is_document && !route.buffer.tracks_document() {
        // A document the core does not follow (a media view) has no buffer to edit: the
        // write goes to disk, and the preview reloads from there.
        crate::data_dir::write_atomic(&req.path, req.content.as_bytes()).map_err(|e| {
            agent_client_protocol::Error::internal_error()
                .data(format!("{}: {e}", req.path.display()))
        })?;
        return Ok(WriteTextFileResponse::new());
    }
    if is_document {
        // The write guard: edit the open document, do not touch the disk.
        // Margin saves once at the end of the turn.
        if route.buffer.text() != req.content {
            route
                .buffer
                .set_text(&req.content)
                .map_err(|e| agent_client_protocol::Error::internal_error().data(e.to_string()))?;
            let _ = route.events.send(SessionEvent::DocumentChanged {
                change: ChangeVia::FsWrite,
            });
        }
        return Ok(WriteTextFileResponse::new());
    }
    if !policy.allow_write(&route.document, &req.path) {
        return Err(agent_client_protocol::Error::invalid_params().data(format!(
            "writing {} is not allowed; only the open document {} can be edited",
            req.path.display(),
            route.document.display()
        )));
    }
    crate::data_dir::write_atomic(&req.path, req.content.as_bytes()).map_err(|e| {
        agent_client_protocol::Error::internal_error().data(format!("{}: {e}", req.path.display()))
    })?;
    Ok(WriteTextFileResponse::new())
}

/// Largest file `fs/read_text_file` returns, other than the open document.
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;

/// Read a regular file of at most [`MAX_READ_BYTES`]. Devices and FIFOs
/// would block or never end, so they are refused.
fn read_regular_file(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(std::io::Error::other(format!(
            "larger than {MAX_READ_BYTES} bytes"
        )));
    }
    std::fs::read_to_string(path)
}

/// A `file://` URI for an absolute path, percent-encoding everything but
/// unreserved characters and `/`.
/// The most of a text file Margin embeds in a prompt; larger files go as links.
const EMBED_LIMIT: usize = 64 * 1024;

/// The largest image Margin sends inline; larger ones go as links. Claude's API
/// takes images up to 5 MB.
pub(crate) const IMAGE_LIMIT: u64 = 5 * 1024 * 1024;

/// The content block for an attachment: an image block when the agent takes
/// images, the text of a small text file when it takes embedded resources,
/// otherwise a link to the file.
pub fn attachment_block(attachment: &Attachment, images: bool, embedded: bool) -> ContentBlock {
    let uri = file_uri(&attachment.path);
    let link =
        || ContentBlock::ResourceLink(ResourceLink::new(attachment.name.clone(), uri.clone()));
    if let Some(mime) = &attachment.image {
        let too_big = std::fs::metadata(&attachment.path).is_ok_and(|m| m.len() > IMAGE_LIMIT);
        if !images || too_big {
            return link();
        }
        return match std::fs::read(&attachment.path) {
            Ok(bytes) => {
                use base64::Engine as _;
                let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                ContentBlock::Image(ImageContent::new(data, mime.clone()).uri(uri.clone()))
            }
            Err(err) => {
                log::warn!("cannot read {}: {err}", attachment.path.display());
                link()
            }
        };
    }
    if embedded
        && let Ok(meta) = std::fs::metadata(&attachment.path)
        && meta.len() as usize <= EMBED_LIMIT
        && let Ok(text) = std::fs::read_to_string(&attachment.path)
    {
        return ContentBlock::Resource(EmbeddedResource::new(
            EmbeddedResourceResource::TextResourceContents(TextResourceContents::new(text, uri)),
        ));
    }
    link()
}

/// The path part of a file URI: the path itself, or on Windows `/C:/Users/me/a.md`.
fn uri_path(path: &Path) -> Vec<u8> {
    if cfg!(windows) {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text.strip_prefix("//?/").unwrap_or(&text);
        let text = if text.starts_with('/') {
            text.to_string()
        } else {
            format!("/{text}")
        };
        text.into_bytes()
    } else {
        path.as_os_str().as_encoded_bytes().to_vec()
    }
}

pub fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for (i, byte) in uri_path(path).iter().enumerate() {
        let c = *byte as char;
        // The colon of a drive letter, as in `/C:/Users`.
        let drive_colon = cfg!(windows) && c == ':' && i == 2;
        if c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | '_' | '~') || drive_colon {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Lines `line..line+limit` (1-based) of `text`, or all of it.
fn slice_lines(text: &str, line: Option<u32>, limit: Option<u32>) -> String {
    if line.is_none() && limit.is_none() {
        return text.to_string();
    }
    let start = line.unwrap_or(1).max(1) as usize - 1;
    let take = limit.map_or(usize::MAX, |l| l as usize);
    text.split_inclusive('\n').skip(start).take(take).collect()
}

/// The block that names the open document: a link to its file, or, while the file does not
/// exist yet (an unsaved text draft), a sentence that says so, since a link to nothing sends the
/// agent looking for it.
fn document_block(path: &Path) -> ContentBlock {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if path.is_file() {
        ContentBlock::ResourceLink(ResourceLink::new(name, file_uri(path)))
    } else {
        ContentBlock::Text(TextContent::new(crate::draft::not_on_disk(&name)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    fn launch_of(npx_package: Option<&str>) -> ResolvedLaunch {
        ResolvedLaunch {
            program: PathBuf::from("agent"),
            args: Vec::new(),
            env: Default::default(),
            npx_package: npx_package.map(str::to_string),
        }
    }

    #[test]
    fn a_launch_through_npx_gets_five_minutes_and_any_other_one_minute() {
        assert_eq!(
            start_limit(&launch_of(Some("@agentclientprotocol/codex-acp"))),
            Duration::from_secs(300)
        );
        assert_eq!(start_limit(&launch_of(None)), Duration::from_secs(60));
    }

    #[test]
    fn a_failed_start_is_one_sentence() {
        let failed = anyhow::anyhow!("agent codex exited before answering initialize");
        assert_eq!(start_sentence("Codex", &failed), "Codex did not start.");
        let not_installed = anyhow::Error::new(StartError {
            kind: StartErrorKind::NotInstalled,
            detail: "Codex is not installed".into(),
        });
        assert_eq!(
            start_sentence("Codex", &not_installed),
            "Codex is not installed."
        );
        let timeout = |secs| {
            anyhow::Error::new(StartError {
                kind: StartErrorKind::Timeout(Duration::from_secs(secs)),
                detail: "no answer".into(),
            })
        };
        assert_eq!(
            start_sentence("Codex", &timeout(300)),
            "Codex did not start within 5 minutes."
        );
        assert_eq!(
            start_sentence("Codex", &timeout(60)),
            "Codex did not start within 1 minute."
        );
        assert_eq!(
            start_sentence("Codex", &timeout(45)),
            "Codex did not start within 45 seconds."
        );
        // The sentence never carries the detail.
        assert!(!start_sentence("Codex", &timeout(300)).contains("no answer"));
    }

    use super::*;

    #[test]
    fn a_command_message_is_one_text_block() {
        for text in ["/review the intro", "/review"] {
            let blocks = AgentConnection::command_blocks(text);
            assert_eq!(blocks.len(), 1);
            let ContentBlock::Text(block) = &blocks[0] else {
                panic!("expected a text block");
            };
            assert_eq!(block.text, text);
        }
    }

    #[test]
    fn a_draft_not_on_disk_is_a_sentence_and_a_saved_file_is_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("Untitled.md");
        let ContentBlock::Text(block) = document_block(&missing) else {
            panic!("expected a text block");
        };
        assert!(
            block.text.contains("Untitled.md is not on disk yet"),
            "{}",
            block.text
        );
        assert!(block.text.contains("Margin's MCP server"), "{}", block.text);

        let saved = dir.path().join("notes.md");
        std::fs::write(&saved, "hi").unwrap();
        let ContentBlock::ResourceLink(link) = document_block(&saved) else {
            panic!("expected a link");
        };
        assert_eq!(link.name, "notes.md");
        assert_eq!(link.uri, file_uri(&saved));
    }

    fn init_with(name: &str, version: &str, supported: Option<bool>) -> InitializeResponse {
        let mut init = InitializeResponse::new(ProtocolVersion::V1)
            .agent_info(Implementation::new(name, version));
        if let Some(supported) = supported {
            let meta = serde_json::json!({ "steering": { "supported": supported } });
            if let serde_json::Value::Object(map) = meta {
                init = init.meta(map);
            }
        }
        init
    }

    #[test]
    fn steering_needs_the_agent_to_advertise_it() {
        assert!(steering_supported(&init_with(
            "codex-acp",
            "2.17.0",
            Some(true)
        )));
        assert!(!steering_supported(&init_with(
            "codex-acp",
            "2.17.0",
            Some(false)
        )));
        assert!(!steering_supported(&init_with("codex-acp", "2.17.0", None)));
    }

    #[test]
    fn old_claude_agent_acp_does_not_steer() {
        let claude = "@agentclientprotocol/claude-agent-acp";
        assert!(!steering_supported(&init_with(
            claude,
            "0.116.9",
            Some(true)
        )));
        assert!(steering_supported(&init_with(
            claude,
            "0.117.0",
            Some(true)
        )));
        assert!(steering_supported(&init_with(
            claude,
            "0.119.2",
            Some(true)
        )));
        assert!(steering_supported(&init_with(claude, "1.0.0", Some(true))));
        assert!(steering_supported(&init_with(
            claude,
            "0.117.0-preview.3",
            Some(true)
        )));
        assert!(!steering_supported(&init_with(
            claude,
            "0.99.0-preview.3",
            Some(true)
        )));
        assert!(steering_supported(&init_with(
            claude,
            "nightly",
            Some(true)
        )));
    }

    #[test]
    fn slices_lines() {
        let t = "a\nb\nc\n";
        assert_eq!(slice_lines(t, None, None), t);
        assert_eq!(slice_lines(t, Some(2), None), "b\nc\n");
        assert_eq!(slice_lines(t, Some(2), Some(1)), "b\n");
        assert_eq!(slice_lines(t, None, Some(1)), "a\n");
    }

    /// A document the core does not follow, like a media view's.
    struct Untracked;

    impl TextBuffer for Untracked {
        fn text(&self) -> String {
            "a preview".into()
        }
        fn replace(&self, _: std::ops::Range<usize>, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("no document")
        }
        fn selection(&self) -> Option<crate::Selection> {
            None
        }
        fn tracks_document(&self) -> bool {
            false
        }
    }

    #[test]
    fn an_untracked_document_is_read_and_written_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let doc = crate::policy::canonical(&dir.path().join("logo.svg"));
        std::fs::write(&doc, "<svg/>").unwrap();
        let routes = Routes::default();
        let (events, _rx) = mpsc::unbounded_channel();
        lock(&routes.sessions).insert(
            "s".into(),
            (
                RouteToken(0),
                Arc::new(SessionRoute {
                    document: doc.clone(),
                    buffer: Arc::new(Untracked),
                    events,
                }),
            ),
        );
        let policy = crate::policy::AutoPolicy;
        let read =
            handle_read(&routes, &policy, ReadTextFileRequest::new("s", doc.clone())).unwrap();
        assert_eq!(read.content, "<svg/>");
        handle_write(
            &routes,
            &policy,
            WriteTextFileRequest::new("s", doc.clone(), "<svg fill=\"red\"/>"),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&doc).unwrap(),
            "<svg fill=\"red\"/>"
        );
    }

    fn route(document: &Path) -> (SessionRoute, mpsc::UnboundedReceiver<SessionEvent>) {
        let (events, rx) = mpsc::unbounded_channel();
        let route = SessionRoute {
            document: document.to_path_buf(),
            buffer: Arc::new(Untracked),
            events,
        };
        (route, rx)
    }

    fn text_update(session: &str, text: &str) -> SessionNotification {
        SessionNotification::new(
            session.to_string(),
            agent_client_protocol::v1::schema::SessionUpdate::AgentMessageChunk(
                agent_client_protocol::v1::schema::ContentChunk::new(text.into()),
            ),
        )
    }

    #[test]
    fn a_closed_chats_cleanup_leaves_the_route_of_the_chat_that_reopened_the_session() {
        let routes = Routes::default();
        let doc = Path::new("/doc.md");
        let (route_a, mut rx_a) = route(doc);
        let (route_b, mut rx_b) = route(doc);
        let a = routes.register("s", route_a);
        let b = routes.register("s", route_b);
        // The window that was closed cleans up after the one that reopened the session.
        routes.unregister_route("s", a);
        routes.deliver(text_update("s", "hello"));
        assert!(rx_a.try_recv().is_err(), "the closed chat hears nothing");
        assert!(
            rx_b.try_recv().is_ok(),
            "the reopened chat still gets the update"
        );
        // Its own cleanup removes its route: later updates wait for a new registration.
        routes.unregister_route("s", b);
        routes.deliver(text_update("s", "later"));
        assert!(rx_b.try_recv().is_err());
        assert!(lock(&routes.pending).contains_key("s"));
    }

    #[test]
    fn routes_know_how_long_they_have_been_unused() {
        let routes = Routes::new();
        assert!(routes.idle_for().is_some());
        let (route, _rx) = route(Path::new("/doc.md"));
        let token = routes.register("s", route);
        assert!(routes.idle_for().is_none(), "a route is in use");
        routes.unregister_route("s", token);
        assert!(routes.idle_for().is_some(), "unused again");
    }

    #[test]
    fn file_uris() {
        #[cfg(not(windows))]
        assert_eq!(file_uri(Path::new("/a b/é.md")), "file:///a%20b/%C3%A9.md");
        #[cfg(windows)]
        assert_eq!(
            file_uri(Path::new(r"C:\a b\é.md")),
            "file:///C:/a%20b/%C3%A9.md"
        );
    }
}
