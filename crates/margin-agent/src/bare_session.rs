//! A session that belongs to no file.
//!
//! Settings starts an agent to learn its models before any file chat has. The session has no
//! document, gets no prompt, and writes no chat record, history entry or attachment. Dropping
//! it removes its route; the pool stops the process once nothing else uses it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::client::{AgentConnection, AgentPool, RouteToken, SessionRoute};
use crate::document::TextBuffer;
use crate::events::{ModelSelector, SessionEvent};

/// The buffer of a session with no document: no text, and the agent core does not follow it.
struct NoDocument;

impl TextBuffer for NoDocument {
    fn text(&self) -> String {
        String::new()
    }

    fn replace(&self, _range: std::ops::Range<usize>, _text: &str) -> anyhow::Result<()> {
        anyhow::bail!("this session has no document")
    }

    fn selection(&self) -> Option<crate::document::Selection> {
        None
    }

    fn tracks_document(&self) -> bool {
        false
    }
}

/// An open session with no file. See the module docs.
pub struct BareSession {
    conn: Arc<AgentConnection>,
    session_id: String,
    route: RouteToken,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    models: Option<ModelSelector>,
}

impl BareSession {
    /// Connects to `agent` and opens a session in `folder`, with no MCP servers. The folder
    /// is created when it does not exist.
    pub async fn open(pool: &AgentPool, agent: &str, folder: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(folder)
            .map_err(|e| anyhow::anyhow!("cannot create {}: {e}", folder.display()))?;
        let conn = pool.connect_for(agent, None).await?;
        let resp = conn.new_session(folder, Vec::new()).await?;
        let session_id = resp.session_id.to_string();
        let models = resp
            .config_options
            .as_deref()
            .and_then(ModelSelector::from_config_options);
        let (tx, events) = mpsc::unbounded_channel();
        let route = conn.register(
            &session_id,
            SessionRoute {
                document: PathBuf::from(folder),
                buffer: Arc::new(NoDocument),
                events: tx,
            },
        );
        Ok(Self {
            conn,
            session_id,
            route,
            events,
            models,
        })
    }

    /// The models the session opened with. `None` when the agent offers no choice.
    pub fn models(&self) -> Option<&ModelSelector> {
        self.models.as_ref()
    }

    /// Whether the agent takes images in a prompt.
    pub fn takes_images(&self) -> bool {
        self.conn.takes_images()
    }

    /// Waits for the next change of the agent's models, which it reports outside any prompt.
    /// `None` when the agent's connection ended. Other events are skipped.
    pub async fn next_models(&mut self) -> Option<Option<ModelSelector>> {
        loop {
            match self.events.recv().await? {
                SessionEvent::Models { models } => {
                    self.models = models.clone();
                    return Some(models);
                }
                _ => continue,
            }
        }
    }
}

impl Drop for BareSession {
    fn drop(&mut self) {
        self.conn.unregister_route(&self.session_id, self.route);
    }
}
