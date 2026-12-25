//! The chat's side of `margin send`, `wait`, `stop` and `chat`.
//!
//! Sending uses the same code as the composer ([`ChatPanel::send_message`]), so steering, the
//! queue, `dispatch` and the stored transcript are one path. Waiting never happens on the GPUI
//! thread. The panel keeps a feed: a list of unbounded senders it tells when a row changes or
//! the turn changes state. The connection thread reads the feed ([`run_waiter`]).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gpui::{App, Context};
use margin_agent::chat_store::{Attachment, TranscriptItem};
use margin_control::commands::chat::{ChatItemOut, RequestInfo};
use margin_control::{ControlError, ErrorCode, Reply};
use serde_json::{Value, json};

use margin_agent::file_chat::selection_lines;
use margin_agent::history::{History, HistoryEntry};
use margin_agent::policy::canonical;
use margin_control::commands::document::{ByteRange, SelectionInfo};

use super::{ChatItem, ChatPanel, PanelEditor, PermissionState, QueuedMessage};
use crate::agents::AgentHub;

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// A new permission request id, `r<n>`, unique while Margin runs.
pub(super) fn next_request_id() -> String {
    format!("r{}", NEXT_REQUEST.fetch_add(1, Ordering::SeqCst))
}

/// What happened to a message that was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// No turn ran, so the message started one.
    Started,
    /// A turn ran and the message went into it.
    Steered,
    /// A turn ran and the message waits for it to end.
    Queued,
}

impl Delivery {
    pub fn as_str(self) -> &'static str {
        match self {
            Delivery::Started => "started",
            Delivery::Steered => "steered",
            Delivery::Queued => "queued",
        }
    }
}

/// How the last turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEnd {
    Done,
    Failed,
    Stopped,
}

/// The turn's state at one moment.
#[derive(Debug, Clone)]
pub struct TurnSnapshot {
    /// `idle`, `connecting`, `running` or `needs_approval`.
    pub state: &'static str,
    /// How many turns have ended in this chat since it opened.
    pub seq: u64,
    /// How the turn number `seq` ended.
    pub end: Option<TurnEnd>,
    /// That turn changed the file.
    pub changed: bool,
    /// The agent's text in the turn. Only filled while the turn is not running.
    pub reply: String,
    /// The first open permission request.
    pub request: Option<RequestInfo>,
}

/// What the feed tells its readers.
#[derive(Debug, Clone)]
pub enum FeedEvent {
    /// Row `index` was added or changed.
    Item { index: usize, item: Value },
    /// The turn changed state.
    State(TurnSnapshot),
}

struct Subscriber {
    tx: mpsc::Sender<FeedEvent>,
    /// Wants every row change, not only turn states.
    items: bool,
}

/// What the panel keeps for the control connection.
#[derive(Default)]
pub(super) struct ControlState {
    subscribers: Vec<Subscriber>,
    /// A cheap fingerprint of each row as last published, to find the rows that changed.
    fingerprints: Vec<u64>,
    fingerprints_valid: bool,
    last_key: Option<(&'static str, u64)>,
    seq: u64,
    end: Option<TurnEnd>,
    changed: bool,
    /// The index of the first row of the current turn.
    pub(super) turn_start: usize,
}

impl ChatPanel {
    /// Records how a turn ended, for `wait`.
    pub(super) fn record_turn_end(&mut self, end: TurnEnd, changed: bool) {
        self.ctl.seq += 1;
        self.ctl.end = Some(end);
        self.ctl.changed = changed;
    }

    /// The turn's state now.
    pub fn turn_snapshot(&self) -> TurnSnapshot {
        let state = self.agent_state();
        let settled = matches!(state, "idle" | "needs_approval");
        let reply = if settled {
            let start = self.ctl.turn_start.min(self.items.len());
            self.items[start..]
                .iter()
                .filter_map(|item| match item {
                    ChatItem::Agent { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            String::new()
        };
        let request = self.items.iter().find_map(|item| match item {
            ChatItem::Permission {
                id,
                title,
                kind,
                state: PermissionState::Pending(_),
            } => Some(RequestInfo {
                id: id.clone(),
                title: title.clone(),
                kind: kind.clone(),
            }),
            _ => None,
        });
        TurnSnapshot {
            state,
            seq: self.ctl.seq,
            end: self.ctl.end,
            changed: self.ctl.changed,
            reply,
            request,
        }
    }

    /// Starts a feed for the connection thread, with the state it starts from.
    pub fn subscribe(&mut self, items: bool) -> (mpsc::Receiver<FeedEvent>, TurnSnapshot) {
        let (tx, rx) = mpsc::channel();
        if self.ctl.subscribers.is_empty() {
            self.ctl.last_key = Some((self.agent_state(), self.ctl.seq));
        }
        if items && !self.ctl.fingerprints_valid {
            self.ctl.fingerprints = self.items.iter().map(fingerprint).collect();
            self.ctl.fingerprints_valid = true;
        }
        self.ctl.subscribers.push(Subscriber { tx, items });
        (rx, self.turn_snapshot())
    }

    /// Tells the feed what changed since the last call. Cheap while nobody listens. A reader
    /// that went away is dropped at the first event it misses.
    pub(super) fn publish(&mut self) {
        if self.ctl.subscribers.is_empty() {
            self.ctl.fingerprints_valid = false;
            return;
        }
        let mut events = Vec::new();
        let key = (self.agent_state(), self.ctl.seq);
        if self.ctl.last_key != Some(key) {
            self.ctl.last_key = Some(key);
            events.push(FeedEvent::State(self.turn_snapshot()));
        }
        if self.ctl.subscribers.iter().any(|s| s.items) {
            let now: Vec<u64> = self.items.iter().map(fingerprint).collect();
            if self.ctl.fingerprints_valid {
                for (index, print) in now.iter().enumerate() {
                    if self.ctl.fingerprints.get(index) != Some(print) {
                        let view = item_view(index, &self.items[index]);
                        events.push(FeedEvent::Item {
                            index,
                            item: item_event(&view),
                        });
                    }
                }
            }
            self.ctl.fingerprints = now;
            self.ctl.fingerprints_valid = true;
        } else {
            self.ctl.fingerprints_valid = false;
        }
        for event in events {
            let is_item = matches!(event, FeedEvent::Item { .. });
            self.ctl.subscribers.retain(|s| {
                if is_item && !s.items {
                    return true;
                }
                s.tx.send(event.clone()).is_ok()
            });
        }
    }

    /// What `send` would do with a message now, without sending it.
    pub fn predict_delivery(&self) -> Delivery {
        if !(self.running || self.steering_id.is_some()) {
            return Delivery::Started;
        }
        let steers = self.queue.is_empty()
            && self.steering_id.is_none()
            && !self.steer_failed
            && !self.permission_pending()
            && self.updates_tx.is_some()
            && self
                .steerer
                .as_ref()
                .is_some_and(margin_agent::file_chat::Steerer::supported);
        if steers {
            Delivery::Steered
        } else {
            Delivery::Queued
        }
    }

    /// Whether a message can go to this chat now: it has a text editor and an agent that runs.
    pub fn check_sendable(&self, cx: &App) -> Result<(), ControlError> {
        if self.commands.is_none() {
            return Err(ControlError::new(
                ErrorCode::NotSupported,
                "This tab has no chat to send to.",
            ));
        }
        if self.agent.is_none() || !self.has_usable_agent(cx) {
            return Err(ControlError::new(
                ErrorCode::NoAgent,
                "The file's chat has no agent that can run.",
            ));
        }
        Ok(())
    }

    /// [`ChatPanel::check_sendable`] for a chat that is about to switch to `agent`: the agent
    /// the chat has now does not matter then.
    pub fn check_sendable_for(&self, agent: Option<&str>, cx: &App) -> Result<(), ControlError> {
        match agent {
            Some(_) if self.commands.is_some() => Ok(()),
            _ => self.check_sendable(cx),
        }
    }

    /// Shows `agent`'s chat of the file, as the agent picker does. The caller checked that
    /// `agent` is installed.
    pub fn switch_agent_outside(
        &mut self,
        agent: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), ControlError> {
        if self.agent.as_deref() == Some(agent) {
            return Ok(());
        }
        if !self.switch_agent(agent.to_string(), cx) {
            return Err(ControlError::new(
                ErrorCode::NotSupported,
                "A turn is running, so the chat keeps its agent until it ends.",
            ));
        }
        Ok(())
    }

    /// Whether `model` is one the chat's agent offers, when the list is known.
    pub fn knows_model(&self, model: &str) -> Option<bool> {
        self.models
            .as_ref()
            .map(|m| m.options.iter().any(|o| o.id == model))
    }

    /// Picks `model`, as the model picker does. While the agent has not told its models yet the
    /// choice waits for the session, as `show_agent_chat` does for a saved model.
    pub fn set_model_outside(
        &mut self,
        model: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), ControlError> {
        match self.knows_model(model) {
            Some(false) => Err(ControlError::new(
                ErrorCode::UnknownModel,
                format!("The agent has no model with the id {model:?}."),
            )),
            Some(true) => {
                self.choose_model(model.to_string());
                cx.notify();
                Ok(())
            }
            None => {
                self.picked_model = Some(model.to_string());
                if let Some(commands) = &self.commands {
                    let _ = commands.send(super::Command::SetModel(model.to_string()));
                }
                Ok(())
            }
        }
    }

    /// Sends a message that did not come from the composer. It never touches the composer, the
    /// selection chip, the quote or the person's pending attachments.
    pub fn send_outside(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        sender: String,
        cx: &mut Context<Self>,
    ) -> Result<Delivery, ControlError> {
        self.check_sendable(cx)?;
        // An extension tab always tells the agent how to change the file.
        let mut context = match self.editor.as_ref() {
            Some(PanelEditor::Extension(view)) => {
                super::extension_context(&self.file_name, &view.read(cx).editor().label, None)
            }
            _ => Default::default(),
        };
        context.sender = Some(sender);
        self.next_message_id += 1;
        let message = QueuedMessage {
            id: self.next_message_id,
            text,
            context_label: Some(context.label.clone()).filter(|l| !l.is_empty()),
            context: Some(context),
            attachments,
        };
        self.send_message(message, cx).ok_or_else(|| {
            ControlError::internal(
                "The chat stopped working. Close and reopen the file to start it again.",
            )
        })
    }

    /// The part of the chat that is the same for the composer and the CLI: a message goes into
    /// the running turn when the agent takes steering, waits in the queue otherwise, and starts
    /// a turn when none runs. `None` when the message did not go out.
    pub(super) fn send_message(
        &mut self,
        message: QueuedMessage,
        cx: &mut Context<Self>,
    ) -> Option<Delivery> {
        let id = message.id;
        // A steer still in flight after the turn ended answers first, so this message waits
        // behind it instead of starting a turn ahead of the queue.
        let delivery = if self.running || self.steering_id.is_some() {
            self.queue.push_back(message);
            self.save_queue();
            self.steer_next(cx);
            if self.steering_id == Some(id) {
                Delivery::Steered
            } else {
                Delivery::Queued
            }
        } else if self.dispatch(&message, cx) {
            Delivery::Started
        } else {
            return None;
        };
        self.follow = true;
        self.scroll.scroll_to_bottom();
        self.publish();
        cx.notify();
        Some(delivery)
    }

    /// Whether the chat's session is open, so a message can be steered.
    #[cfg(test)]
    pub(crate) fn has_session_for_test(&self) -> bool {
        self.steerer.is_some()
    }

    /// The last `last` rows (all of them when `None`) and the number of rows in the chat.
    pub fn items_out(&self, last: Option<usize>) -> (Vec<ChatItemOut>, usize) {
        let total = self.items.len();
        let from = last.map_or(0, |n| total.saturating_sub(n));
        let items = self.items[from..]
            .iter()
            .enumerate()
            .map(|(offset, item)| item_view(from + offset, item))
            .collect();
        (items, total)
    }
}

/// A cheap fingerprint of a row: its kind and the sizes and states that change. It does not read
/// the text, so a long streamed reply costs the same as a short one.
fn fingerprint(item: &ChatItem) -> u64 {
    let mut h = DefaultHasher::new();
    match item {
        ChatItem::User { text, .. } => (0u8, text.len()).hash(&mut h),
        ChatItem::Agent { text } => (1u8, text.len()).hash(&mut h),
        ChatItem::Thought { text, .. } => (2u8, text.len()).hash(&mut h),
        ChatItem::Tool {
            title,
            status,
            input,
            output,
            ..
        } => (
            3u8,
            title.len(),
            std::mem::discriminant(status),
            input.as_ref().map(String::len),
            output.as_ref().map(String::len),
        )
            .hash(&mut h),
        ChatItem::Plan { entries } => (
            4u8,
            entries
                .iter()
                .map(|e| (e.content.len(), e.status.clone()))
                .collect::<Vec<_>>(),
        )
            .hash(&mut h),
        ChatItem::Edited { summary, bytes, .. } => (5u8, summary.len(), bytes).hash(&mut h),
        ChatItem::Step { text } => (6u8, text.len()).hash(&mut h),
        ChatItem::Notice { text } => (7u8, text.len()).hash(&mut h),
        ChatItem::Error { text } => (8u8, text.len()).hash(&mut h),
        ChatItem::Permission { state, .. } => (9u8, permission_status(state)).hash(&mut h),
    }
    h.finish()
}

impl ChatPanel {
    /// The row of the permission request `id` and whether it still waits for an answer.
    pub fn permission_row(&self, id: &str) -> Option<(usize, RequestInfo, bool)> {
        self.items
            .iter()
            .enumerate()
            .find_map(|(ix, item)| match item {
                ChatItem::Permission {
                    id: row,
                    title,
                    kind,
                    state,
                } if row == id => Some((
                    ix,
                    RequestInfo {
                        id: row.clone(),
                        title: title.clone(),
                        kind: kind.clone(),
                    },
                    matches!(state, PermissionState::Pending(_)),
                )),
                _ => None,
            })
    }
}

fn permission_status(state: &PermissionState) -> &'static str {
    match state {
        PermissionState::Pending(_) => "pending",
        PermissionState::Allowed => "allowed",
        PermissionState::Denied => "denied",
        PermissionState::Cancelled => "cancelled",
    }
}

fn status_str(status: &margin_agent::events::ToolStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn plain(index: usize, kind: &str, text: &str) -> ChatItemOut {
    ChatItemOut {
        index,
        kind: kind.to_string(),
        text: text.to_string(),
        sender: None,
        id: None,
        status: None,
        tool_kind: None,
        input: None,
        output: None,
        attachments: Vec::new(),
    }
}

fn plan_text(entries: &[margin_agent::events::PlanItem]) -> String {
    entries
        .iter()
        .map(|e| format!("- [{}] {}", e.status, e.content))
        .collect::<Vec<_>>()
        .join("\n")
}

/// One row of the live chat, as `margin chat` shows it.
pub fn item_view(index: usize, item: &ChatItem) -> ChatItemOut {
    match item {
        ChatItem::User {
            text,
            attachments,
            sender,
            ..
        } => ChatItemOut {
            sender: sender.clone(),
            attachments: attachments.iter().map(|a| a.name.clone()).collect(),
            ..plain(index, "user", text)
        },
        ChatItem::Agent { text } => plain(index, "agent", text),
        ChatItem::Thought { text, .. } => plain(index, "thought", text),
        ChatItem::Tool {
            id,
            title,
            kind,
            status,
            input,
            output,
            ..
        } => ChatItemOut {
            id: Some(id.clone()),
            status: Some(status_str(status)),
            tool_kind: Some(kind.clone()),
            input: input.clone(),
            output: output.clone(),
            ..plain(index, "tool", title)
        },
        ChatItem::Plan { entries } => plain(index, "plan", &plan_text(entries)),
        ChatItem::Edited { summary, .. } => plain(index, "edited", summary),
        ChatItem::Step { text } => plain(index, "step", text),
        ChatItem::Notice { text } => plain(index, "notice", text),
        ChatItem::Error { text } => plain(index, "error", text),
        ChatItem::Permission {
            id,
            title,
            kind,
            state,
        } => ChatItemOut {
            id: Some(id.clone()),
            status: Some(permission_status(state).to_string()),
            tool_kind: Some(kind.clone()),
            ..plain(index, "permission", title)
        },
    }
}

/// One row of a saved chat, for a file without a tab.
pub fn transcript_view(index: usize, item: &TranscriptItem) -> ChatItemOut {
    match item {
        TranscriptItem::User {
            text,
            attachments,
            sender,
            ..
        } => ChatItemOut {
            sender: sender.clone(),
            attachments: attachments.iter().map(|a| a.name.clone()).collect(),
            ..plain(index, "user", text)
        },
        TranscriptItem::Agent { text } => plain(index, "agent", text),
        TranscriptItem::Thought { text } => plain(index, "thought", text),
        TranscriptItem::ToolCall {
            id,
            title,
            kind,
            status,
            input,
            output,
        } => ChatItemOut {
            id: Some(id.clone()),
            status: Some(status_str(status)),
            tool_kind: Some(kind.clone()),
            input: input.clone(),
            output: output.clone(),
            ..plain(index, "tool", title)
        },
        TranscriptItem::Plan { entries } => plain(index, "plan", &plan_text(entries)),
        TranscriptItem::Edited { summary, .. } => plain(index, "edited", summary),
        TranscriptItem::Notice { text } => plain(index, "notice", text),
    }
}

/// A row as an event line of `chat --follow`.
fn item_event(view: &ChatItemOut) -> Value {
    let mut value = serde_json::to_value(view).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        map.insert("type".into(), json!("item"));
    }
    value
}

/// A row as an event line, for the rows `chat --follow --last` writes first.
pub fn item_event_of(view: &ChatItemOut) -> Value {
    item_event(view)
}

/// What the connection thread does after the window answered.
pub struct Waiter {
    pub feed: mpsc::Receiver<FeedEvent>,
    pub plan: WaitPlan,
}

pub enum WaitPlan {
    /// Wait for the turn to end.
    Turn {
        /// A turn that ended after this many ended turns counts.
        start_seq: u64,
        first: TurnSnapshot,
        /// The reply's own fields, which the turn's result is added to.
        base: Value,
        timeout: Duration,
    },
    /// Wait for a job on another thread, and answer with its result. The job has its own time
    /// limit.
    Job { result: mpsc::Receiver<Reply> },
    /// Write events until the connection closes or the time runs out.
    Follow {
        first_items: Vec<Value>,
        timeout: Option<Duration>,
    },
}

/// Whether the snapshot ends a wait, and with what.
fn decide(snap: &TurnSnapshot, start_seq: u64) -> Option<Value> {
    match snap.state {
        "needs_approval" => Some(json!({
            "state": "needs_approval",
            "text": snap.reply,
            "changed": false,
            "request": snap.request,
        })),
        "idle" => {
            let ended = snap.seq > start_seq;
            let state = match (ended, snap.end) {
                (false, _) => "idle",
                (true, Some(TurnEnd::Failed)) => "failed",
                (true, Some(TurnEnd::Stopped)) => "stopped",
                (true, _) => "done",
            };
            Some(json!({
                "state": state,
                "text": if ended { snap.reply.as_str() } else { "" },
                "changed": ended && snap.changed,
                "request": Value::Null,
            }))
        }
        _ => None,
    }
}

fn merge(base: Value, result: Value) -> Value {
    match (base, result) {
        (Value::Object(mut base), Value::Object(result)) => {
            base.extend(result);
            Value::Object(base)
        }
        (_, result) => result,
    }
}

/// Runs a wait or a follow to its end. It blocks, so it runs on the connection thread.
pub fn run_waiter(waiter: Waiter, emit: &mut dyn FnMut(Value) -> bool) -> Reply {
    let Waiter { feed, plan } = waiter;
    match plan {
        WaitPlan::Turn {
            start_seq,
            first,
            base,
            timeout,
        } => {
            let deadline = Instant::now() + timeout;
            let mut snap = first;
            loop {
                if let Some(result) = decide(&snap, start_seq) {
                    return Reply::Ok(merge(base, result));
                }
                let left = deadline.saturating_duration_since(Instant::now());
                match feed.recv_timeout(left) {
                    Ok(FeedEvent::State(next)) => snap = next,
                    Ok(FeedEvent::Item { .. }) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        return Reply::Err(ControlError::new(
                            ErrorCode::Timeout,
                            format!("The turn did not end within {} s.", timeout.as_secs()),
                        ));
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Reply::Err(ControlError::internal(
                            "The chat closed before the turn ended.",
                        ));
                    }
                }
            }
        }
        WaitPlan::Job { result } => result.recv().unwrap_or_else(|_| {
            Reply::Err(ControlError::internal("The job ended without an answer."))
        }),
        WaitPlan::Follow {
            first_items,
            timeout,
        } => {
            let deadline = timeout.map(|t| Instant::now() + t);
            for item in first_items {
                if !emit(item) {
                    return Reply::Ok(json!({"ended": "closed"}));
                }
            }
            loop {
                let event = match deadline {
                    Some(deadline) => {
                        feed.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    }
                    None => feed.recv_timeout(Duration::from_secs(3600)),
                };
                let line = match event {
                    Ok(FeedEvent::Item { item, .. }) => item,
                    Ok(FeedEvent::State(snap)) => json!({
                        "type": "state",
                        "state": snap.state,
                        "turns": snap.seq,
                    }),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if deadline.is_some() {
                            return Reply::Ok(json!({"ended": "timeout"}));
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Reply::Ok(json!({"ended": "closed"}));
                    }
                };
                if !emit(line) {
                    return Reply::Ok(json!({"ended": "closed"}));
                }
            }
        }
    }
}

/// The saved history of a file that has no chat open, newest first. Reads the same index as
/// [`ChatPanel::history_entries`], so the two lists match.
pub fn saved_history_entries(path: &std::path::Path, cx: &App) -> Vec<HistoryEntry> {
    let Some(hub) = AgentHub::global(cx) else {
        return Vec::new();
    };
    History::open(hub.data(), &canonical(path))
        .map(|h| h.entries().iter().rev().cloned().collect())
        .unwrap_or_default()
}

impl ChatPanel {
    /// What the selection chip stands for, with the selected text: what `margin selection`
    /// returns. `None` when the chip is not there, also after the person removed it.
    pub fn selection_info(&self, cx: &App) -> Option<SelectionInfo> {
        let chip = self.selection_chip()?;
        match self.editor.as_ref()? {
            PanelEditor::Text(editor) => {
                let text = editor.read(cx).text(cx);
                let selected = (chip.range.start < chip.range.end)
                    .then(|| text.get(chip.range.clone()))
                    .flatten();
                let lines = selected.map(|_| selection_lines(&text, &chip.range));
                Some(SelectionInfo {
                    label: chip.label.clone(),
                    range: selected.map(|_| ByteRange {
                        start: chip.range.start,
                        end: chip.range.end,
                    }),
                    first_line: lines.map(|(first, _)| first),
                    last_line: lines.map(|(_, last)| last),
                    address: chip.address.clone(),
                    text: selected.map(str::to_string),
                })
            }
            PanelEditor::Extension(_) => Some(SelectionInfo {
                label: chip.label.clone(),
                range: None,
                first_line: None,
                last_line: None,
                address: chip.address.clone(),
                text: None,
            }),
            PanelEditor::Preview(_) => None,
        }
    }

    /// Whether the chat can run history commands such as undo: it has a file and an editor.
    pub fn can_edit_history(&self) -> bool {
        self.commands.is_some()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn snap(state: &'static str, seq: u64, end: Option<TurnEnd>) -> TurnSnapshot {
        TurnSnapshot {
            state,
            seq,
            end,
            changed: true,
            reply: "Shorter.".into(),
            request: None,
        }
    }

    fn turn(
        first: TurnSnapshot,
        start_seq: u64,
        timeout: Duration,
    ) -> (mpsc::Sender<FeedEvent>, Waiter) {
        let (tx, rx) = mpsc::channel();
        (
            tx,
            Waiter {
                feed: rx,
                plan: WaitPlan::Turn {
                    start_seq,
                    first,
                    base: json!({"path": "/a.md"}),
                    timeout,
                },
            },
        )
    }

    fn state_of(reply: Reply) -> String {
        match reply {
            Reply::Ok(v) => v["state"].as_str().unwrap().to_string(),
            Reply::Err(e) => format!("error:{}", e.code.as_str()),
        }
    }

    #[test]
    fn an_idle_chat_returns_at_once() {
        let (_tx, waiter) = turn(snap("idle", 0, None), 0, Duration::from_secs(1));
        let reply = run_waiter(waiter, &mut |_| true);
        let Reply::Ok(v) = reply else { panic!() };
        assert_eq!(v["state"], "idle");
        assert_eq!(v["path"], "/a.md");
        assert_eq!(v["text"], "");
    }

    #[test]
    fn a_turn_ends_done_failed_or_stopped() {
        for (end, want) in [
            (TurnEnd::Done, "done"),
            (TurnEnd::Failed, "failed"),
            (TurnEnd::Stopped, "stopped"),
        ] {
            let (tx, waiter) = turn(snap("running", 0, None), 0, Duration::from_secs(5));
            tx.send(FeedEvent::State(snap("idle", 1, Some(end))))
                .unwrap();
            let reply = run_waiter(waiter, &mut |_| true);
            let Reply::Ok(v) = &reply else { panic!() };
            assert_eq!(v["text"], "Shorter.");
            assert_eq!(v["changed"], true);
            assert_eq!(state_of(reply), want);
        }
    }

    #[test]
    fn an_open_request_ends_the_wait_with_its_id() {
        let mut waiting = snap("needs_approval", 0, None);
        waiting.request = Some(RequestInfo {
            id: "r4".into(),
            title: "Run ls".into(),
            kind: "execute".into(),
        });
        let (tx, waiter) = turn(snap("running", 0, None), 0, Duration::from_secs(5));
        tx.send(FeedEvent::State(waiting)).unwrap();
        let Reply::Ok(v) = run_waiter(waiter, &mut |_| true) else {
            panic!()
        };
        assert_eq!(v["state"], "needs_approval");
        assert_eq!(v["request"]["id"], "r4");
        assert_eq!(v["request"]["kind"], "execute");
        assert_eq!(v["request"]["title"], "Run ls");
    }

    #[test]
    fn a_wait_that_runs_out_of_time_is_a_timeout() {
        let (_tx, waiter) = turn(snap("running", 0, None), 0, Duration::from_millis(30));
        assert_eq!(state_of(run_waiter(waiter, &mut |_| true)), "error:timeout");
    }

    #[test]
    fn a_turn_that_ended_before_the_send_does_not_count() {
        // Turn 1 ended before this send started; the chat is running turn 2 now.
        let (tx, waiter) = turn(
            snap("running", 1, Some(TurnEnd::Failed)),
            1,
            Duration::from_secs(5),
        );
        tx.send(FeedEvent::State(snap("idle", 2, Some(TurnEnd::Done))))
            .unwrap();
        assert_eq!(state_of(run_waiter(waiter, &mut |_| true)), "done");
    }

    #[test]
    fn follow_writes_each_event_until_the_feed_closes() {
        let (tx, rx) = mpsc::channel();
        let waiter = Waiter {
            feed: rx,
            plan: WaitPlan::Follow {
                first_items: vec![json!({"type": "item", "index": 0})],
                timeout: Some(Duration::from_secs(5)),
            },
        };
        tx.send(FeedEvent::Item {
            index: 1,
            item: json!({"type": "item", "index": 1}),
        })
        .unwrap();
        tx.send(FeedEvent::State(snap("idle", 1, Some(TurnEnd::Done))))
            .unwrap();
        drop(tx);
        let mut lines = Vec::new();
        let reply = run_waiter(waiter, &mut |v| {
            lines.push(v);
            true
        });
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2]["type"], "state");
        assert_eq!(lines[2]["state"], "idle");
        assert_eq!(reply, Reply::Ok(json!({"ended": "closed"})));
    }

    #[test]
    fn follow_ends_at_the_timeout_and_when_the_client_leaves() {
        let (_tx, rx) = mpsc::channel();
        let waiter = Waiter {
            feed: rx,
            plan: WaitPlan::Follow {
                first_items: vec![],
                timeout: Some(Duration::from_millis(30)),
            },
        };
        assert_eq!(
            run_waiter(waiter, &mut |_| true),
            Reply::Ok(json!({"ended": "timeout"}))
        );
        let (tx, rx) = mpsc::channel();
        tx.send(FeedEvent::State(snap("running", 0, None))).unwrap();
        let waiter = Waiter {
            feed: rx,
            plan: WaitPlan::Follow {
                first_items: vec![],
                timeout: None,
            },
        };
        assert_eq!(
            run_waiter(waiter, &mut |_| false),
            Reply::Ok(json!({"ended": "closed"}))
        );
    }
}
