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
use margin_agent::client::AgentPool;
use margin_agent::mcp::ShimCommand;
use margin_agent::policy::{BoxFuture, Decision, PermissionAsk, PermissionPolicy, canonical};
use margin_agent::registry::{DetectedAgent, Registry};
use margin_agent::{DataDir, FileChatOptions};
use serde::{Deserialize, Serialize};

use crate::chat::actor::Update;

/// The `margin` binary's hidden mode that runs the MCP stdio shim.
pub const SHIM_ARG: &str = "mcp-shim";

/// Settings shared by every chat, kept in `settings.json`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Registry id of the agent new files start with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent: Option<String>,
    /// Where the extension catalog's `index.json` is: a `file://` or `https://` URL. Unset means
    /// [`crate::extensions::catalog::default_url`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_url: Option<String>,
}

impl Settings {
    /// The catalog URL to read.
    pub fn catalog_url(&self) -> String {
        self.catalog_url
            .clone()
            .filter(|url| !url.trim().is_empty())
            .unwrap_or_else(crate::extensions::catalog::default_url)
    }
}

impl Settings {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("settings.json")
    }

    /// Reads the settings. A missing or unreadable file gives the defaults.
    pub fn load(dir: &Path) -> Self {
        let path = Self::path(dir);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                log::warn!("ignoring {}: {err}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        margin_agent::data_dir::write_atomic(&Self::path(dir), &serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", Self::path(dir).display()))
    }
}

/// Answers permission requests: edits of the open document and calls to
/// Margin's own tools are allowed, as in T3a. Everything else goes to the
/// chat of that document, which shows Allow and Deny. With no chat to ask,
/// the request is rejected.
#[derive(Default)]
pub struct AppPolicy {
    chats: Mutex<HashMap<PathBuf, futures::channel::mpsc::UnboundedSender<Update>>>,
}

/// A permission request waiting for the person.
pub struct PermissionRequest {
    pub title: String,
    pub kind: String,
    pub reply: tokio::sync::oneshot::Sender<Decision>,
}

impl AppPolicy {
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
}

impl PermissionPolicy for AppPolicy {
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
    settings: Settings,
    /// Agents as last detected, in registry order.
    detected: Vec<DetectedAgent>,
    /// Models each agent offered in its last session, for the picker.
    models: HashMap<String, margin_agent::events::ModelSelector>,
    /// Whether each agent takes images, from its last session in this run.
    images: HashMap<String, bool>,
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
        let registry = load_registry(&data);
        let policy = Arc::new(AppPolicy::default());
        let pool = Arc::new(AgentPool::new(registry.clone(), policy.clone()));
        Ok(Self {
            runtime,
            pool,
            policy,
            data,
            shim,
            settings: Settings::load(support_dir),
            detected: registry.detect(),
            models: HashMap::new(),
            images: HashMap::new(),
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
        let registry = load_registry(&self.data);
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

    /// The agent new files start with: the saved default when it is still
    /// installed, otherwise the first installed agent.
    pub fn default_agent(&self) -> Option<String> {
        self.settings
            .default_agent
            .clone()
            .filter(|id| self.installed().any(|a| &a.spec.id == id))
            .or_else(|| self.installed().next().map(|a| a.spec.id.clone()))
    }

    pub fn saved_default(&self) -> Option<&str> {
        self.settings.default_agent.as_deref()
    }

    /// Makes `agent` the default for files opened next, and saves it.
    pub fn set_default_agent(&mut self, agent: &str) {
        self.settings.default_agent = Some(agent.to_string());
        if let Err(err) = self.settings.save(self.data.root()) {
            log::warn!("cannot save the default agent: {err:#}");
        }
    }

    pub fn models_for(&self, agent: &str) -> Option<&margin_agent::events::ModelSelector> {
        self.models.get(agent)
    }

    pub fn remember_models(&mut self, agent: &str, models: margin_agent::events::ModelSelector) {
        self.models.insert(agent.to_string(), models);
    }

    /// Whether `agent` takes images, as its last session in this run said;
    /// `None` before it had one.
    pub fn takes_images(&self, agent: &str) -> Option<bool> {
        self.images.get(agent).copied()
    }

    pub fn remember_images(&mut self, agent: &str, images: bool) {
        self.images.insert(agent.to_string(), images);
    }
}

fn load_registry(data: &DataDir) -> Registry {
    Registry::load(&data.agents_config()).unwrap_or_else(|err| {
        log::warn!("ignoring the agents config: {err:#}");
        Registry::default()
    })
}

/// The small tile that stands for an agent in the chat and the picker.
pub struct AgentBadge {
    pub glyph: &'static str,
    pub color: Hsla,
}

pub fn badge_for(agent: &str) -> AgentBadge {
    let (glyph, color) = match agent {
        "claude-code" => ("✻", 0xd97757),
        "codex" => ("◎", 0x1c1c1e),
        "opencode" => ("▢", 0x3a3a3c),
        "gemini" => ("✦", 0x7b6cf6),
        "goose" => ("G", 0x2f6fde),
        _ => ("A", 0x6e7781),
    };
    AgentBadge {
        glyph,
        color: rgb(color).into(),
    }
}

/// `~/…` for paths in the home folder, for display.
pub fn display_path(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_tolerate_garbage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(Settings::load(dir.path()), Settings::default());
        let settings = Settings {
            default_agent: Some("codex".into()),
            catalog_url: Some("https://example.com/catalog/index.json".into()),
        };
        settings.save(dir.path())?;
        assert_eq!(Settings::load(dir.path()), settings);
        std::fs::write(Settings::path(dir.path()), b"{")?;
        assert_eq!(Settings::load(dir.path()), Settings::default());
        Ok(())
    }
}
