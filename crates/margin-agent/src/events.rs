//! Typed events for one file's chat: what the agent streams through
//! `session/update`, plus what the file chat itself does during a turn.

use agent_client_protocol::v1::schema::{
    AvailableCommandInput, ContentBlock, PlanEntryPriority, PlanEntryStatus, SessionConfigKind,
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigSelectOptions, SessionUpdate,
    ToolCallContent, ToolCallStatus, ToolKind,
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

/// A slash command or skill the agent reports through `available_commands_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCommand {
    /// The name without the leading `/`. It can hold `:` and `$`.
    pub name: String,
    pub description: String,
    /// The hint for the text after the name, when the agent gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// The command a message runs: the trimmed text starts with `/`, then a reported name exactly
/// (case-sensitive), then whitespace or the end of the text.
pub fn command_in<'a>(text: &str, commands: &'a [AgentCommand]) -> Option<&'a AgentCommand> {
    let rest = text.trim().strip_prefix('/')?;
    let word = rest.split(char::is_whitespace).next().unwrap_or("");
    if word.is_empty() {
        return None;
    }
    commands.iter().find(|c| c.name == word)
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
    /// A message the person sent while the turn ran, and the running turn took. Margin adds it
    /// itself, since agents do not echo a steered message.
    UserSteered {
        text: String,
        /// The label of the context that went with it, for example `Lines 14–18`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
        /// The part of an earlier message it asked about.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<crate::chat_store::Attachment>,
        /// Who sent it, when it came from outside the window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender: Option<String>,
    },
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
        /// The call's input as text, for example its JSON arguments.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        /// What the call returned so far, as text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    /// A tool call changed. Fields that are `None` stay as they were.
    ToolCallUpdate {
        id: String,
        title: Option<String>,
        status: Option<ToolStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
    },
    /// The agent's plan, replacing any earlier one.
    Plan { entries: Vec<PlanItem> },
    /// The commands and skills the agent offers now. Each update carries the whole list.
    Commands { commands: Vec<AgentCommand> },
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
    /// does not show (usage and the like).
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
                kind: kind_name(&call.kind).to_string(),
                status: tool_status(&call.status),
                // An agent that sends no raw input often describes the call in its content
                // instead, as Claude Code does with a task's prompt.
                input: call
                    .raw_input
                    .as_ref()
                    .map(json_text)
                    .or_else(|| tool_content_text(&call.content)),
                output: call.raw_output.as_ref().map(json_text),
                title: call.title,
            },
            SessionUpdate::ToolCallUpdate(update) => {
                let fields = update.fields;
                Self::ToolCallUpdate {
                    id: update.tool_call_id.to_string(),
                    status: fields.status.as_ref().map(tool_status),
                    kind: fields.kind.as_ref().map(|k| kind_name(k).to_string()),
                    input: fields.raw_input.as_ref().map(json_text),
                    output: fields
                        .content
                        .as_deref()
                        .and_then(tool_content_text)
                        .or_else(|| fields.raw_output.as_ref().map(json_text)),
                    title: fields.title,
                }
            }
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
            SessionUpdate::AvailableCommandsUpdate(u) => Self::Commands {
                commands: u
                    .available_commands
                    .into_iter()
                    .map(|c| AgentCommand {
                        name: c.name,
                        description: c.description,
                        hint: match c.input {
                            Some(AvailableCommandInput::Unstructured(u)) => Some(u.hint),
                            _ => None,
                        },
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

/// The most of a tool call's input or output the chat keeps, in bytes.
const TOOL_TEXT_LIMIT: usize = 8 * 1024;

/// Cuts `text` to [`TOOL_TEXT_LIMIT`] at a character boundary, marking the cut.
fn limit_text(mut text: String) -> String {
    if text.len() > TOOL_TEXT_LIMIT {
        let mut end = TOOL_TEXT_LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

/// A tool call's raw input or output as text: a string as it is, anything
/// else as pretty JSON.
fn json_text(value: &serde_json::Value) -> String {
    limit_text(match value {
        serde_json::Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    })
}

/// The text of a tool call's content, or `None` when it has none.
fn tool_content_text(content: &[ToolCallContent]) -> Option<String> {
    let parts: Vec<String> = content
        .iter()
        .filter_map(|c| match c {
            ToolCallContent::Content(c) => Some(content_text(&c.content)),
            ToolCallContent::Diff(d) => Some(format!("Changed {}", d.path.display())),
            ToolCallContent::Terminal(_) => Some("[terminal]".into()),
            _ => None,
        })
        .filter(|t| !t.trim().is_empty())
        .collect();
    (!parts.is_empty()).then(|| limit_text(parts.join("\n")))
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

#[cfg(test)]
#[allow(clippy::panic)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        AvailableCommand, AvailableCommandsUpdate, UnstructuredCommandInput,
    };

    fn cmd(name: &str) -> AgentCommand {
        AgentCommand {
            name: name.into(),
            description: String::new(),
            hint: None,
        }
    }

    #[test]
    fn commands_update_keeps_the_agents_order_and_hints() {
        let mut review = AvailableCommand::new("review", "Review the text");
        review.input = Some(AvailableCommandInput::Unstructured(
            UnstructuredCommandInput::new("what to review"),
        ));
        let update = SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![
            review,
            AvailableCommand::new("init", "Set up"),
        ]));
        let Some(SessionEvent::Commands { commands }) = SessionEvent::from_update(update) else {
            panic!("expected Commands");
        };
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].name, "review");
        assert_eq!(commands[0].description, "Review the text");
        assert_eq!(commands[0].hint.as_deref(), Some("what to review"));
        assert_eq!(commands[1].name, "init");
        assert_eq!(commands[1].hint, None);
    }

    #[test]
    fn an_empty_update_gives_an_empty_list() {
        let update = SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(vec![]));
        assert_eq!(
            SessionEvent::from_update(update),
            Some(SessionEvent::Commands { commands: vec![] })
        );
    }

    #[test]
    fn command_in_matches_a_reported_name_only() {
        let list = vec![cmd("review"), cmd("mcp:srv:prompt"), cmd("$skill")];
        assert_eq!(
            command_in("/review", &list).map(|c| &*c.name),
            Some("review")
        );
        assert!(command_in("  /review the intro \n", &list).is_some());
        assert!(command_in("/review\tx", &list).is_some());
        assert!(command_in("/mcp:srv:prompt a", &list).is_some());
        assert!(command_in("/$skill", &list).is_some());
        assert!(command_in("/Review", &list).is_none());
        assert!(command_in("/reviewer", &list).is_none());
        assert!(command_in("/tmp/notes.md is wrong", &list).is_none());
        assert!(command_in("please /review", &list).is_none());
        assert!(command_in("/", &list).is_none());
        assert!(command_in("/review", &[]).is_none());
    }
}
