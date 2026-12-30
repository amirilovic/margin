//! The bridge between GPUI and the agent core.
//!
//! `margin-agent` runs on tokio. [`AgentHub`] is a GPUI global that owns one
//! multi-threaded tokio runtime (its worker threads run in the background),
//! the [`AgentPool`] and the settings every chat shares: the data folder, the
//! MCP shim command and the default agent. Chats talk to their tokio side
//! through channels; see `chat::actor`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, Result};
use gpui::{App, Global, Hsla, rgb};
use margin_agent::agent_lists::AgentLists;
use margin_agent::chat_store::attachments_dir;
use margin_agent::client::AgentPool;
use margin_agent::client::{StartError, StartErrorKind};
use margin_agent::mcp::ShimCommand;
use margin_agent::pi::{self, PiHome};
use margin_agent::policy::{BoxFuture, Decision, PermissionAsk, PermissionPolicy, canonical};
use margin_agent::registry::{DetectedAgent, Registry, ResolvedLaunch};
use margin_agent::{DataDir, FileChatOptions};
use serde::{Deserialize, Serialize};

use crate::chat::actor::Update;

/// The `margin` binary's hidden mode that runs the MCP stdio shim.
pub const SHIM_ARG: &str = "mcp-shim";

pub use crate::settings::Settings;

/// Answers permission requests: edits of the open document and calls to
/// Margin's own tools are allowed, as in T3a. Everything else goes to the
/// chat of that document, which shows Allow and Deny. With no chat to ask,
/// the request is rejected.
pub struct AppPolicy {
    /// Where each chat keeps its attachments: the agent may read them, for the document.
    data: DataDir,
    chats: Mutex<HashMap<PathBuf, futures::channel::mpsc::UnboundedSender<Update>>>,
}

/// A permission request waiting for the person.
pub struct PermissionRequest {
    pub title: String,
    pub kind: String,
    pub reply: tokio::sync::oneshot::Sender<Decision>,
}

impl AppPolicy {
    pub fn new(data: DataDir) -> Self {
        Self {
            data,
            chats: Mutex::default(),
        }
    }

    /// Route requests for `path` to a chat.
    pub fn register(&self, path: &Path, updates: &futures::channel::mpsc::UnboundedSender<Update>) {
        lock(&self.chats).insert(canonical(path), updates.clone());
    }

    /// Stops routing `path` to `updates`. Another chat that registered the
    /// same path since keeps its routing.
    pub fn unregister(
        &self,
        path: &Path,
        updates: &futures::channel::mpsc::UnboundedSender<Update>,
    ) {
        let mut chats = lock(&self.chats);
        let key = canonical(path);
        if chats.get(&key).is_some_and(|tx| tx.same_receiver(updates)) {
            chats.remove(&key);
        }
    }

    /// Asks the person, in the chat registered for `document`, and waits for the answer. Blocks
    /// the calling thread, so call it from a tool call (the agent's own thread), never from an
    /// executor. The prompt shows with or without a running turn. No chat to ask is a
    /// rejection, a prompt that is dropped unanswered (the tab closed) is a cancel.
    pub fn ask(&self, document: &Path, title: String) -> Decision {
        let chat = lock(&self.chats).get(&canonical(document)).cloned();
        let Some(chat) = chat else {
            return Decision::Reject;
        };
        let (reply, answer) = tokio::sync::oneshot::channel();
        let request = PermissionRequest {
            title,
            kind: "read".into(),
            reply,
        };
        if chat.unbounded_send(Update::Permission(request)).is_err() {
            return Decision::Reject;
        }
        answer.blocking_recv().unwrap_or(Decision::Cancel)
    }
}

impl PermissionPolicy for AppPolicy {
    /// The document's folder, as by default, and the chat's own attachments folder, where a
    /// long pasted text is kept. Both sides are canonical, so a data folder under a symlink
    /// (/var on macOS) still matches.
    fn allow_read(&self, document: &Path, path: &Path) -> bool {
        if document.parent().is_some_and(|dir| path.starts_with(dir)) {
            return true;
        }
        let attachments = canonical(&attachments_dir(&self.data, document));
        path.starts_with(attachments)
    }

    fn decide(&self, ask: PermissionAsk) -> BoxFuture<Decision> {
        if ask.is_document_edit {
            return Box::pin(async { Decision::Allow });
        }
        let chat = lock(&self.chats).get(&ask.document).cloned();
        let Some(chat) = chat else {
            return Box::pin(async { Decision::Reject });
        };
        let fields = &ask.request.tool_call.fields;
        let title = fields
            .title
            .clone()
            .unwrap_or_else(|| ask.request.tool_call.tool_call_id.to_string());
        let kind = fields
            .kind
            .as_ref()
            .and_then(|k| serde_json::to_value(k).ok())
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "other".into());
        let (reply, answer) = tokio::sync::oneshot::channel();
        let sent =
            chat.unbounded_send(Update::Permission(PermissionRequest { title, kind, reply }));
        Box::pin(async move {
            if sent.is_err() {
                return Decision::Reject;
            }
            // A dropped request (the turn ended, the tab closed) cancels.
            answer.await.unwrap_or(Decision::Cancel)
        })
    }
}

/// What every chat shares. A GPUI global.
pub struct AgentHub {
    runtime: tokio::runtime::Runtime,
    pool: Arc<AgentPool>,
    policy: Arc<AppPolicy>,
    data: DataDir,
    shim: ShimCommand,
    /// Agents as last detected, in registry order.
    detected: Vec<DetectedAgent>,
    /// What each agent's last session offered, kept across restarts.
    lists: AgentLists,
    /// The one session Settings keeps to learn an agent's models, when it has started one.
    settings_start: Option<SettingsStartSlot>,
    /// Tells a message of an older Settings start from one of the current start.
    start_generation: u64,
}

/// Where Settings' start of an agent stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartState {
    /// The agent is starting.
    Loading,
    /// The agent did not start. The text says why, for the menu.
    Failed(String),
    /// The agent started and reported its models.
    Ready,
}

struct SettingsStartSlot {
    agent: String,
    state: StartState,
    generation: u64,
    task: tokio::task::JoinHandle<()>,
}

/// What a Settings start tells the hub.
enum StartMessage {
    Opened {
        models: Option<margin_agent::events::ModelSelector>,
        images: bool,
    },
    Models(Option<margin_agent::events::ModelSelector>),
    /// The sentence for the menu. The pool has logged the full error.
    Failed(String),
    Dropped,
}

/// How long a Settings start may take before it counts as failed. The pool's own limit comes
/// first, so this one only ends a start that hangs outside the pool.
const SETTINGS_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6 * 60);

const _: () =
    assert!(SETTINGS_START_TIMEOUT.as_secs() > margin_agent::client::LONGEST_START_LIMIT.as_secs());

/// How long a background start may sit without a message before its session is dropped, in
/// milliseconds. The pool also stops a process nothing has used for this long. Tests set it
/// lower.
pub static BACKGROUND_IDLE_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(5 * 60 * 1000);

/// How often the pool looks for unused agent processes, in milliseconds. Tests set it lower
/// before they build the hub.
pub static REAP_EVERY_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(60_000);

/// See [`BACKGROUND_IDLE_MS`].
pub fn background_idle() -> std::time::Duration {
    std::time::Duration::from_millis(BACKGROUND_IDLE_MS.load(std::sync::atomic::Ordering::SeqCst))
}

impl Global for AgentHub {}

impl AgentHub {
    /// Starts the runtime. `support_dir` holds settings, history, chats and
    /// `agents.json`; `shim` is how agents start Margin's MCP shim.
    pub fn new(support_dir: &Path, shim: ShimCommand) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_name("margin-agent")
            .enable_all()
            .build()
            .context("starting the agent runtime")?;
        let data = DataDir::new(support_dir);
        let registry = load_registry(&data, &shim);
        let policy = Arc::new(AppPolicy::new(data.clone()));
        let pool = Arc::new(AgentPool::new(registry.clone(), policy.clone()));
        let reaper = pool.clone();
        runtime.spawn(async move {
            loop {
                let every = REAP_EVERY_MS
                    .load(std::sync::atomic::Ordering::SeqCst)
                    .max(10);
                tokio::time::sleep(std::time::Duration::from_millis(every)).await;
                let stopped = reaper.reap(background_idle()).await;
                if stopped > 0 {
                    log::debug!("stopped {stopped} unused agent process(es)");
                }
            }
        });
        let lists = AgentLists::load(&data);
        Ok(Self {
            runtime,
            pool,
            policy,
            data,
            shim,
            detected: registry.detect(),
            lists,
            settings_start: None,
            start_generation: 0,
        })
    }

    /// The shim command of the running `margin` binary.
    pub fn own_shim() -> Result<ShimCommand> {
        let exe = std::env::current_exe().context("finding the margin binary")?;
        Ok(ShimCommand::new(exe, vec![SHIM_ARG.into()]))
    }

    /// Installs the hub as a global.
    pub fn install(self, cx: &mut App) {
        cx.set_global(self);
    }

    pub fn global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }

    pub fn runtime(&self) -> &tokio::runtime::Runtime {
        &self.runtime
    }

    pub fn pool(&self) -> Arc<AgentPool> {
        self.pool.clone()
    }

    pub fn policy(&self) -> Arc<AppPolicy> {
        self.policy.clone()
    }

    pub fn data(&self) -> &DataDir {
        &self.data
    }

    pub fn options(&self) -> FileChatOptions {
        FileChatOptions::new(self.data.clone(), self.shim.clone())
    }

    /// The shim command of the running `margin` binary.
    pub fn shim(&self) -> ShimCommand {
        self.shim.clone()
    }

    pub fn agents_config(&self) -> PathBuf {
        self.data.agents_config()
    }

    /// The agents config, created as an empty list when it does not exist,
    /// so the person can open it and add an agent.
    pub fn ensure_agents_config(&self) -> Result<PathBuf> {
        let path = self.data.agents_config();
        if !path.exists() {
            std::fs::create_dir_all(self.data.root())
                .with_context(|| format!("creating {}", self.data.root().display()))?;
            std::fs::write(&path, "[]\n").with_context(|| format!("writing {}", path.display()))?;
        }
        Ok(path)
    }

    /// Reloads `agents.json` and detects installed agents again.
    pub fn refresh(&mut self) {
        let registry = load_registry(&self.data, &self.shim);
        self.detected = registry.detect();
        self.pool.set_registry(registry);
    }

    pub fn detected(&self) -> &[DetectedAgent] {
        &self.detected
    }

    pub fn installed(&self) -> impl Iterator<Item = &DetectedAgent> {
        self.detected.iter().filter(|a| a.launch.is_some())
    }

    pub fn agent_name(&self, id: &str) -> String {
        self.detected
            .iter()
            .find(|a| a.spec.id == id)
            .map(|a| a.spec.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// Installed agents the person did not hide, for the composer's menu and the default.
    pub fn available<'a>(
        &'a self,
        settings: &'a Settings,
    ) -> impl Iterator<Item = &'a DetectedAgent> + 'a {
        self.installed().filter(|a| !settings.is_hidden(&a.spec.id))
    }

    /// The agent new files start with: the saved default when it is still
    /// installed and shown, otherwise the first such agent.
    pub fn default_agent(&self, settings: &Settings) -> Option<String> {
        settings
            .default_agent
            .clone()
            .filter(|id| self.available(settings).any(|a| &a.spec.id == id))
            .or_else(|| self.available(settings).next().map(|a| a.spec.id.clone()))
    }

    /// Checks that `launch` starts and answers ACP `initialize` within `timeout`, then stops it.
    pub fn probe(
        &self,
        launch: ResolvedLaunch,
        timeout: std::time::Duration,
    ) -> tokio::task::JoinHandle<Result<()>> {
        let policy: Arc<dyn PermissionPolicy> = self.policy.clone();
        self.runtime.spawn(async move {
            margin_agent::client::AgentConnection::spawn_within("probe", &launch, policy, timeout)
                .await
                .map(drop)
        })
    }

    /// The models `agent`'s last session offered, also from before a restart.
    pub fn models_for(&self, agent: &str) -> Option<&margin_agent::events::ModelSelector> {
        self.lists.models(agent).flatten()
    }

    /// Whether `agent` opened a session and offered no model choice.
    pub fn has_no_models(&self, agent: &str) -> bool {
        matches!(self.lists.models(agent), Some(None))
    }

    /// Remembers what `agent`'s session offered and saves it. An agent that offered no models is
    /// recorded too, but never replaces a list it showed before.
    pub fn remember_models(
        &mut self,
        agent: &str,
        models: Option<margin_agent::events::ModelSelector>,
    ) {
        if self.lists.set_models(agent, models) {
            self.save_lists();
        }
    }

    /// The commands and skills `agent`'s last session reported, also from before a restart.
    pub fn commands_for(&self, agent: &str) -> Option<&[margin_agent::AgentCommand]> {
        self.lists.commands(agent).map(|c| c.list.as_slice())
    }

    /// Remembers the commands `agent` reported in a session that ran in `folder`, and saves them.
    pub fn remember_commands(
        &mut self,
        agent: &str,
        folder: &Path,
        list: Vec<margin_agent::AgentCommand>,
    ) {
        if self
            .lists
            .set_commands(agent, &folder.to_string_lossy(), list)
        {
            self.save_lists();
        }
    }

    /// Whether `agent` takes images, as its last session said; `None` before it had one.
    pub fn takes_images(&self, agent: &str) -> Option<bool> {
        self.lists.images(agent)
    }

    pub fn remember_images(&mut self, agent: &str, images: bool) {
        if self.lists.set_images(agent, images) {
            self.save_lists();
        }
    }

    /// Where Settings' start of `agent` stands. `None` when Settings has none for it: it never
    /// started one, or dropped it after the idle time.
    pub fn settings_start_state(&self, agent: &str) -> Option<&StartState> {
        self.settings_start
            .as_ref()
            .filter(|slot| slot.agent == agent)
            .map(|slot| &slot.state)
    }

    /// Starts `agent` in the background for Settings, which has no document: the session belongs
    /// to no file, gets no prompt and leaves no chat. Settings keeps one such start. A start of
    /// another agent replaces it, and the replaced agent's process stops when nothing else uses
    /// it. The agent's models and image support are saved when it reports them, and the global
    /// updates so observers redraw. After the idle time without use the session is dropped.
    /// Does nothing while a start of `agent` runs, is ready or failed; [`Self::retry_for_settings`]
    /// starts a failed one again.
    pub fn start_for_settings(agent: &str, cx: &mut App) {
        Self::start_settings(agent, false, cx);
    }

    /// "Try again": starts `agent` for Settings, also when its last start failed.
    pub fn retry_for_settings(agent: &str, cx: &mut App) {
        Self::start_settings(agent, true, cx);
    }

    fn start_settings(agent: &str, again: bool, cx: &mut App) {
        let Some(hub) = cx.try_global::<Self>() else {
            return;
        };
        if !hub.installed().any(|a| a.spec.id == agent) {
            return;
        }
        if hub.settings_start.as_ref().is_some_and(|slot| {
            slot.agent == agent && !(again && matches!(slot.state, StartState::Failed(_)))
        }) {
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let hub = cx.global_mut::<Self>();
        let previous = hub.settings_start.take();
        hub.start_generation += 1;
        let generation = hub.start_generation;
        let task = hub.runtime.spawn(run_settings_start(
            hub.pool.clone(),
            agent.to_string(),
            hub.data.agent_start_dir(),
            tx,
        ));
        hub.settings_start = Some(SettingsStartSlot {
            agent: agent.to_string(),
            state: StartState::Loading,
            generation,
            task,
        });
        if let Some(previous) = previous {
            let pool = hub.pool.clone();
            hub.runtime.spawn(async move {
                previous.task.abort();
                // The aborted task has dropped its session when this returns.
                let _ = previous.task.await;
                pool.release(&previous.agent).await;
            });
        }
        let agent = agent.to_string();
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(message) = rx.next().await {
                let agent = agent.clone();
                cx.update(|cx| Self::apply_start_message(generation, &agent, message, cx));
            }
        })
        .detach();
    }

    fn apply_start_message(generation: u64, agent: &str, message: StartMessage, cx: &mut App) {
        let Some(hub) = cx.try_global::<Self>() else {
            return;
        };
        if hub
            .settings_start
            .as_ref()
            .is_none_or(|slot| slot.generation != generation)
        {
            return;
        }
        let hub = cx.global_mut::<Self>();
        match message {
            StartMessage::Opened { models, images } => {
                hub.remember_models(agent, models);
                hub.remember_images(agent, images);
                if let Some(slot) = hub.settings_start.as_mut() {
                    slot.state = StartState::Ready;
                }
            }
            StartMessage::Models(models) => hub.remember_models(agent, models),
            StartMessage::Failed(sentence) => {
                if let Some(slot) = hub.settings_start.as_mut() {
                    slot.state = StartState::Failed(sentence);
                }
            }
            StartMessage::Dropped => hub.settings_start = None,
        }
    }

    fn save_lists(&self) {
        if let Err(err) = self.lists.save(&self.data) {
            log::warn!("cannot save the agent lists: {err:#}");
        }
    }
}

/// The sentence the menus show when `agent` did not start, with the agent's name.
pub fn failure_sentence(pool: &AgentPool, agent: &str, err: &anyhow::Error) -> String {
    let name = pool
        .registry()
        .get(agent)
        .map_or_else(|| agent.to_string(), |spec| spec.name.clone());
    margin_agent::client::start_sentence(&name, err)
}

/// Opens `agent`'s session for Settings, reports what it offers, and keeps it until the idle
/// time has passed. Ends by dropping the session.
async fn run_settings_start(
    pool: Arc<AgentPool>,
    agent: String,
    folder: PathBuf,
    tx: futures::channel::mpsc::UnboundedSender<StartMessage>,
) {
    use margin_agent::bare_session::BareSession;
    let opened = tokio::time::timeout(
        SETTINGS_START_TIMEOUT,
        BareSession::open(&pool, &agent, &folder),
    )
    .await;
    let mut session = match opened {
        Ok(Ok(session)) => session,
        Ok(Err(err)) => {
            let _ = tx.unbounded_send(StartMessage::Failed(failure_sentence(&pool, &agent, &err)));
            pool.release(&agent).await;
            return;
        }
        Err(_) => {
            let err = anyhow::Error::new(StartError {
                kind: StartErrorKind::Timeout(SETTINGS_START_TIMEOUT),
                detail: format!("no answer within {} s", SETTINGS_START_TIMEOUT.as_secs()),
            });
            log::warn!("{agent} did not start: {err}");
            let _ = tx.unbounded_send(StartMessage::Failed(failure_sentence(&pool, &agent, &err)));
            // The timeout dropped the open half way, which can leave its connection in the pool.
            pool.release(&agent).await;
            return;
        }
    };
    let _ = tx.unbounded_send(StartMessage::Opened {
        models: session.models().cloned(),
        images: session.takes_images(),
    });
    let until = tokio::time::Instant::now() + background_idle();
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(until) => break,
            models = session.next_models() => match models {
                Some(models) => {
                    let _ = tx.unbounded_send(StartMessage::Models(models));
                }
                None => break,
            },
        }
    }
    drop(session);
    let _ = tx.unbounded_send(StartMessage::Dropped);
}

/// The built-in agents, Pi from Margin's own folder, and the extras of `agents.json`. An extra
/// with the id `pi` replaces the built-in Pi.
fn load_registry(data: &DataDir, shim: &ShimCommand) -> Registry {
    let mut registry = Registry::default();
    let pi = PiHome::new(data.root());
    if pi.has_pi() {
        // Keeps pi-acp, the wrapper and the `margin` MCP entry current for this binary.
        if let Err(err) = pi::write_runtime_files(&pi, shim) {
            log::warn!("could not write Pi's files: {err:#}");
        }
    }
    registry.add(pi.spec());
    registry
        .clone()
        .with_config(&data.agents_config())
        .unwrap_or_else(|err| {
            log::warn!("ignoring the agents config: {err:#}");
            registry
        })
}

/// The small tile that stands for an agent in the chat and the picker.
pub struct AgentBadge {
    /// The agent's logo as an asset path ending in `.svg`, or a letter for an agent without one.
    pub glyph: &'static str,
    pub color: Hsla,
}

pub fn badge_for(agent: &str) -> AgentBadge {
    let (glyph, color) = match agent {
        // core-names: allow the app's own icon files
        "claude-code" => ("icons/agents/claude-code.svg", 0xd97757),
        "codex" => ("icons/agents/codex.svg", 0x1c1c1e),
        "opencode" => ("icons/agents/opencode.svg", 0x3a3a3c),
        "gemini" => ("icons/agents/gemini.svg", 0x4c7cf0),
        "goose" => ("icons/agents/goose.svg", 0x1c1c1e),
        "copilot" => ("icons/agents/copilot.svg", 0x24292f),
        "hermes" => ("icons/agents/hermes.svg", 0x3d2a5c),
        "openclaw" => ("icons/agents/openclaw.svg", 0xe5484d),
        // core-names: end
        "pi" => ("π", 0x1c1c1e),
        _ => ("A", 0x6e7781),
    };
    AgentBadge {
        glyph,
        color: rgb(color).into(),
    }
}

/// `~/…` for paths in the home folder, for display.
pub fn display_path(path: &Path) -> String {
    if let Some(home) = margin_agent::platform::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An agent the person added, as one entry of `agents.json`. Fields Margin does not know are
/// kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomAgent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub command: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl CustomAgent {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }

    /// Reads `agents.json`. A missing file is an empty list.
    pub fn load(path: &Path) -> Result<Vec<Self>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("reading {}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(path: &Path, agents: &[Self]) -> Result<()> {
        let mut bytes = serde_json::to_vec_pretty(agents)?;
        bytes.push(b'\n');
        margin_agent::data_dir::write_atomic(path, &bytes)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// An id for a new agent called `name`: its letters in lower case with dashes, made unique
    /// against `taken`.
    pub fn new_id(name: &str, taken: &[String]) -> String {
        let mut base = String::new();
        for c in name.trim().chars() {
            if c.is_ascii_alphanumeric() {
                base.push(c.to_ascii_lowercase());
            } else if !base.ends_with('-') && !base.is_empty() {
                base.push('-');
            }
        }
        let base = base.trim_end_matches('-').to_string();
        let base = if base.is_empty() {
            "agent".to_string()
        } else {
            base
        };
        let mut id = base.clone();
        let mut n = 2;
        while taken.iter().any(|t| t == &id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn shim() -> ShimCommand {
        ShimCommand::new("/bin/margin", vec![SHIM_ARG.into()])
    }

    #[cfg(unix)]
    fn executable(path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, "#!/bin/sh\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(())
    }

    #[cfg(unix)]
    fn pi_state(support: &Path) -> Result<Option<DetectedAgent>> {
        let registry = load_registry(&DataDir::new(support), &shim());
        Ok(registry.detect().into_iter().find(|a| a.spec.id == "pi"))
    }

    // Pi is not offered on Windows: its launcher is a shell script.
    #[cfg(unix)]
    #[test]
    fn pi_is_installed_when_its_folder_has_pi_and_the_launcher() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = PiHome::new(tmp.path());
        // Nothing in the folder: Pi is known but not installed.
        let pi = pi_state(tmp.path())?.context("pi is in the registry")?;
        assert_eq!(pi.spec.name, "Pi");
        assert!(pi.launch.is_none());
        // Pi and the adapter, no launcher.
        executable(&home.pi_binary())?;
        assert!(pi_state(tmp.path())?.context("pi")?.launch.is_none());
        assert!(
            home.pi_acp().is_file(),
            "the adapter is written once Pi is there"
        );
        assert!(home.mcp_config().is_file());
        // The launcher makes it installed.
        executable(&home.launcher())?;
        let launch = pi_state(tmp.path())?
            .context("pi")?
            .launch
            .context("pi is installed")?;
        assert_eq!(launch.program, home.launcher());
        // A launcher without Pi does not count.
        std::fs::remove_file(home.pi_binary())?;
        assert!(pi_state(tmp.path())?.context("pi")?.launch.is_none());
        Ok(())
    }

    // Pi is not offered on Windows: its launcher is a shell script.
    #[cfg(unix)]
    #[test]
    fn an_extra_agent_with_the_id_pi_replaces_the_built_in_one() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        std::fs::write(
            tmp.path().join("agents.json"),
            r#"[{"id": "pi", "name": "My Pi", "command": "/bin/echo"}]"#,
        )?;
        let pi = pi_state(tmp.path())?.context("pi")?;
        assert_eq!(pi.spec.name, "My Pi");
        assert!(!pi.spec.mcp_env);
        assert!(pi.launch.is_some());
        Ok(())
    }

    #[test]
    fn pi_has_the_pi_badge() {
        let badge = badge_for("pi");
        assert_eq!(badge.glyph, "π");
        assert_eq!(badge.color, rgb(0x1c1c1e).into());
    }

    #[test]
    fn custom_agents_keep_unknown_fields_and_get_unique_ids() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("agents.json");
        assert!(CustomAgent::load(&path)?.is_empty());
        std::fs::write(
            &path,
            br#"[{ "id": "mine", "command": "my-agent", "multi_session": false }]"#,
        )?;
        let agents = CustomAgent::load(&path)?;
        CustomAgent::save(&path, &agents)?;
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(raw[0]["multi_session"], serde_json::Value::from(false));
        assert_eq!(
            CustomAgent::new_id("My agent!", &["my-agent".into()]),
            "my-agent-2"
        );
        assert_eq!(CustomAgent::new_id("  ", &[]), "agent");
        Ok(())
    }
}
