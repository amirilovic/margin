//! Typed events for one file's chat: what the agent streams through
//! `session/update`, plus what the file chat itself does during a turn.

use agent_client_protocol::v1::schema::{
    ContentBlock, PlanEntryPriority, PlanEntryStatus, SessionConfigKind, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigSelectOptions, SessionUpdate, ToolCallStatus,
    ToolKind,
};
use serde::{Deserialize, Serialize};

use crate::history::HistoryEntry;

/// Status of a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

/// One entry of the agent's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub content: String,
    /// `pending`, `in_progress` or `completed`.
    pub status: String,
    /// `high`, `medium` or `low`.
    pub priority: String,
}

/// A model the agent offers for the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
}

/// The agent's model selector: the session config option with category
/// `model`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSelector {
    pub config_id: String,
    pub current: String,
    pub options: Vec<ModelOption>,
}

impl ModelSelector {
    /// Find the model selector among the session's config options.
    pub fn from_config_options(options: &[SessionConfigOption]) -> Option<Self> {
        options.iter().find_map(|opt| {
            if opt.category != Some(SessionConfigOptionCategory::Model) {
                return None;
            }
            let SessionConfigKind::Select(select) = &opt.kind else {
                return None;
            };
            let list = match &select.options {
                SessionConfigSelectOptions::Ungrouped(list) => list.clone(),
                SessionConfigSelectOptions::Grouped(groups) => {
                    groups.iter().flat_map(|g| g.options.clone()).collect()
                }
                _ => Vec::new(),
            };
            Some(Self {
                config_id: opt.id.to_string(),
                current: select.current_value.to_string(),
                options: list
                    .into_iter()
                    .map(|o| ModelOption {
                        id: o.value.to_string(),
                        name: o.name,
                        description: o.description,
                    })
                    .collect(),
            })
        })
    }

    /// The display name of the current model.
    pub fn current_name(&self) -> &str {
        self.options
            .iter()
            .find(|o| o.id == self.current)
            .map(|o| o.name.as_str())
            .unwrap_or(&self.current)
    }
}

/// How the document changed during a turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "via", content = "detail")]
pub enum ChangeVia {
    /// Through a Margin MCP tool, named here.
    McpTool(String),
    /// Through the client's `fs/write_text_file`.
    FsWrite,
    /// The file changed on disk outside Margin, for example through the
    /// agent's shell, and Margin reloaded it after the turn.
    ExternalReload,
}

/// One event in a file's chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum SessionEvent {
    /// A chunk of the person's message, as the agent echoes or replays it.
    UserMessage { text: String },
    /// A chunk of the agent's reply.
    AgentMessage { text: String },
    /// A chunk of the agent's reasoning.
    AgentThought { text: String },
    /// The agent started a tool call.
    ToolCall {
        id: String,
        title: String,
        kind: String,
        status: ToolStatus,
    },
    /// A tool call changed.
    ToolCallUpdate {
        id: String,
        title: Option<String>,
        status: Option<ToolStatus>,
    },
    /// The agent's plan, replacing any earlier one.
    Plan { entries: Vec<PlanItem> },
    /// The agent's model selector changed.
    Models { models: Option<ModelSelector> },
    /// The session's mode changed.
    Mode { id: String },
    /// A notice from the agent, such as a warning.
    Notice { text: String },
    /// The document changed.
    DocumentChanged { change: ChangeVia },
    /// A permission request was answered by the policy.
    PermissionDecided { title: String, allowed: bool },
    /// Margin saved the document after the turn.
    Saved { bytes: usize },
    /// Margin recorded a history entry.
    HistoryRecorded { entry: HistoryEntry },
    /// The file changed on disk during the turn while Margin also changed the
    /// document. Margin kept its own version and saved it.
    ExternalChangeConflict,
}

impl SessionEvent {
    /// Convert an ACP session update. Returns `None` for updates the chat
    /// does not show (usage, available commands and the like).
    pub fn from_update(update: SessionUpdate) -> Option<Self> {
        Some(match update {
            SessionUpdate::UserMessageChunk(c) => Self::UserMessage {
                text: content_text(&c.content),
            },
            SessionUpdate::AgentMessageChunk(c) => Self::AgentMessage {
                text: content_text(&c.content),
            },
            SessionUpdate::AgentThoughtChunk(c) => Self::AgentThought {
                text: content_text(&c.content),
            },
            SessionUpdate::ToolCall(call) => Self::ToolCall {
                id: call.tool_call_id.to_string(),
                title: call.title,
                kind: kind_name(&call.kind).to_string(),
                status: tool_status(&call.status),
            },
            SessionUpdate::ToolCallUpdate(update) => Self::ToolCallUpdate {
                id: update.tool_call_id.to_string(),
                title: update.fields.title,
                status: update.fields.status.as_ref().map(tool_status),
            },
            SessionUpdate::Plan(plan) => Self::Plan {
                entries: plan
                    .entries
                    .into_iter()
                    .map(|e| PlanItem {
                        content: e.content,
                        status: match e.status {
                            PlanEntryStatus::Pending => "pending",
                            PlanEntryStatus::InProgress => "in_progress",
                            PlanEntryStatus::Completed => "completed",
                            _ => "other",
                        }
                        .into(),
                        priority: match e.priority {
                            PlanEntryPriority::High => "high",
                            PlanEntryPriority::Medium => "medium",
                            PlanEntryPriority::Low => "low",
                            _ => "other",
                        }
                        .into(),
                    })
                    .collect(),
            },
            SessionUpdate::ConfigOptionUpdate(u) => Self::Models {
                models: ModelSelector::from_config_options(&u.config_options),
            },
            SessionUpdate::CurrentModeUpdate(u) => Self::Mode {
                id: u.current_mode_id.to_string(),
            },
            SessionUpdate::Notice(n) => Self::Notice {
                text: match n.description {
                    Some(d) => format!("{}: {d}", n.title),
                    None => n.title,
                },
            },
            _ => return None,
        })
    }
}

/// The text of a content block, or a short placeholder for non-text content.
pub fn content_text(block: &ContentBlock) -> String {
    match block {
        ContentBlock::Text(t) => t.text.clone(),
        ContentBlock::Image(_) => "[image]".into(),
        ContentBlock::Audio(_) => "[audio]".into(),
        ContentBlock::ResourceLink(link) => format!("[{}]", link.uri),
        _ => "[resource]".into(),
    }
}

fn tool_status(status: &ToolCallStatus) -> ToolStatus {
    match status {
        ToolCallStatus::Pending => ToolStatus::Pending,
        ToolCallStatus::InProgress => ToolStatus::InProgress,
        ToolCallStatus::Completed => ToolStatus::Completed,
        _ => ToolStatus::Failed,
    }
}

fn kind_name(kind: &ToolKind) -> &'static str {
    match kind {
        ToolKind::Read => "read",
        ToolKind::Edit => "edit",
        ToolKind::Delete => "delete",
        ToolKind::Move => "move",
        ToolKind::Search => "search",
        ToolKind::Execute => "execute",
        ToolKind::Think => "think",
        ToolKind::Fetch => "fetch",
        ToolKind::SwitchMode => "switch_mode",
        _ => "other",
    }
}
