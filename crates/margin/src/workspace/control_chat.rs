//! The window's side of `margin send`, `wait`, `stop` and `chat`. Like the other handlers, each
//! does a bounded amount of work on the GPUI thread: waiting and following run on the
//! connection thread, fed by the chat panel's feed (`chat/control.rs`).

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use gpui::{AppContext as _, Context, Window};
use margin_agent::chat_store::{Attachment, ChatStore};
use margin_agent::policy::canonical;
use margin_control::commands::chat::{
    AnswerCall, AnswerOutput, ChatCall, ChatOutput, DEFAULT_LAST, SendCall, SendOutput, StopOutput,
};
use margin_control::{ControlError, ErrorCode, Reply};
use serde::Serialize;
use serde_json::Value;

use super::{MarginWindow, file_name};
use crate::agents::AgentHub;
use crate::chat::control::{Delivery, WaitPlan, Waiter, item_event_of, transcript_view};

/// The sender shown when the request names none.
const DEFAULT_SENDER: &str = "CLI";

impl MarginWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn control_send(
        &mut self,
        call: SendCall,
        dry_run: bool,
        sender: Option<String>,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.send_inner(call, dry_run, sender, &wait, window, cx);
        answer(&reply, result);
    }

    fn send_inner(
        &mut self,
        call: SendCall,
        dry_run: bool,
        sender: Option<String>,
        wait: &Sender<Waiter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, ControlError> {
        let path = call.path.clone();
        let name = file_name(&path);
        // Everything that can be refused is checked before anything changes.
        let hub_agents: Vec<String> = AgentHub::global(cx)
            .map(|hub| hub.installed().map(|d| d.spec.id.clone()).collect())
            .unwrap_or_default();
        if let Some(agent) = &call.agent
            && !hub_agents.contains(agent)
        {
            return Err(ControlError::new(
                ErrorCode::UnknownAgent,
                format!("No installed agent has the id {agent:?}."),
            ));
        }
        for attachment in &call.attach {
            if !attachment.is_file() {
                return Err(ControlError::new(
                    ErrorCode::NotFound,
                    format!("{} is not a file that exists.", attachment.display()),
                ));
            }
        }
        let existing = self.tab_for_path(&path);
        if existing.is_none() {
            require_file(&path)?;
            let settings = crate::settings::get(cx);
            let has_agent = call.agent.is_some()
                || AgentHub::global(cx).is_some_and(|hub| hub.default_agent(&settings).is_some());
            if !has_agent {
                return Err(ControlError::new(
                    ErrorCode::NoAgent,
                    "No agent is set up. The person has to set one up in Margin.",
                ));
            }
        }
        if let Some(ix) = existing {
            let chat = self.tabs[ix].chat.clone();
            let chat = chat.read(cx);
            chat.check_sendable_for(call.agent.as_deref(), cx)?;
            if let Some(model) = &call.model {
                // A model of another agent is checked when the chat has switched to it.
                let same = call.agent.is_none() || chat.agent() == call.agent.as_deref();
                if same && chat.knows_model(model) == Some(false) {
                    return Err(unknown_model(model));
                }
                if !same
                    && AgentHub::global(cx)
                        .zip(call.agent.as_deref())
                        .and_then(|(hub, agent)| hub.models_for(agent))
                        .is_some_and(|m| !m.options.iter().any(|o| &o.id == model))
                {
                    return Err(unknown_model(model));
                }
            }
        }
        if dry_run {
            let (delivery, agent, opened) = match existing {
                Some(ix) => {
                    let chat = self.tabs[ix].chat.read(cx);
                    let agent = call
                        .agent
                        .clone()
                        .or_else(|| chat.agent().map(str::to_string));
                    let delivery = if call.agent.is_some() && chat.agent() != call.agent.as_deref()
                    {
                        // A switch needs an idle chat, and then the message starts a turn.
                        Delivery::Started
                    } else {
                        chat.predict_delivery()
                    };
                    (delivery, agent, false)
                }
                None => (Delivery::Started, call.agent.clone(), true),
            };
            let message = format!(
                "Would send the message to {name}'s agent. The message {}.",
                describe_dry(delivery)
            );
            return to_value(SendOutput {
                path: path.to_string_lossy().into_owned(),
                dry_run: true,
                opened,
                delivery: delivery.as_str().to_string(),
                agent,
                message,
                state: None,
                text: None,
                changed: None,
                request: None,
            });
        }
        let (ix, opened) = match existing {
            Some(ix) => (ix, false),
            None => {
                // With no tab in front, the new tab is the one the window shows.
                let activate = self.active.is_none();
                let ix = self
                    .open_file_tab(&path, activate, window, cx)
                    .map_err(|err| ControlError::internal(format!("{err:#}")))?;
                (ix, true)
            }
        };
        // The agent's tools and exports need the editor running, also for a tab nobody shows.
        self.start_editor(ix, window, cx);
        let chat = self.tabs[ix].chat.clone();
        if let Some(agent) = &call.agent {
            chat.update(cx, |chat, cx| chat.switch_agent_outside(agent, cx))?;
        }
        if let Some(model) = &call.model {
            chat.update(cx, |chat, cx| chat.set_model_outside(model, cx))?;
        }
        let attachments = call.attach.iter().map(|p| Attachment::file(p)).collect();
        let sender = sender.unwrap_or_else(|| DEFAULT_SENDER.to_string());
        let delivery = chat.update(cx, |chat, cx| {
            chat.send_outside(call.text.clone(), attachments, sender, cx)
        })?;
        let (agent, state) = {
            let chat = chat.read(cx);
            (chat.agent().map(str::to_string), chat.agent_state())
        };
        let message = format!(
            "{} to {name}'s agent. It {}.",
            if opened {
                "Opened the file in a tab behind the tab in front and sent the message"
            } else {
                "Sent the message"
            },
            describe(delivery)
        );
        let base = to_value(SendOutput {
            path: path.to_string_lossy().into_owned(),
            dry_run: false,
            opened,
            delivery: delivery.as_str().to_string(),
            agent,
            message,
            state: Some(state.to_string()),
            text: None,
            changed: None,
            request: None,
        })?;
        if call.wait {
            let (feed, first) = chat.update(cx, |chat, _| chat.subscribe(false));
            let _ = wait.send(Waiter {
                feed,
                plan: WaitPlan::Turn {
                    start_seq: first.seq,
                    first,
                    base: base.clone(),
                    timeout: Duration::from_secs(call.timeout),
                },
            });
        }
        Ok(base)
    }

    pub(super) fn control_wait(
        &mut self,
        path: PathBuf,
        timeout: u64,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let ix = self.open_tab_for(&path)?;
            let (feed, first) = self.tabs[ix]
                .chat
                .update(cx, |chat, _| chat.subscribe(false));
            let base = serde_json::json!({"path": path.to_string_lossy()});
            let _ = wait.send(Waiter {
                feed,
                plan: WaitPlan::Turn {
                    start_seq: first.seq,
                    first,
                    base: base.clone(),
                    timeout: Duration::from_secs(timeout),
                },
            });
            Ok(base)
        })();
        answer(&reply, result);
    }

    pub(super) fn control_stop(
        &mut self,
        path: PathBuf,
        dry_run: bool,
        reply: Sender<Reply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let ix = self.open_tab_for(&path)?;
            let chat = self.tabs[ix].chat.clone();
            let name = file_name(&path);
            let stopped = chat.read(cx).is_running();
            if stopped && !dry_run {
                chat.update(cx, |chat, cx| chat.stop(window, cx));
            }
            let message = match (stopped, dry_run) {
                (true, true) => format!("Would stop the running turn of {name}'s agent."),
                (true, false) => format!("Stopped the running turn of {name}'s agent."),
                (false, _) => format!("{name}'s agent runs no turn. Nothing to stop."),
            };
            to_value(StopOutput {
                path: path.to_string_lossy().into_owned(),
                dry_run,
                stopped,
                state: chat.read(cx).agent_state().to_string(),
                message,
            })
        })();
        answer(&reply, result);
    }

    /// `approve` and `deny`: the same code as a click on Allow or Deny.
    pub(super) fn control_answer(
        &mut self,
        call: AnswerCall,
        dry_run: bool,
        reply: Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let ix = self.open_tab_for(&call.path)?;
            let chat = self.tabs[ix].chat.clone();
            let name = file_name(&call.path);
            let unknown = || {
                ControlError::new(
                    ErrorCode::UnknownRequest,
                    format!(
                        "{name} has no pending request {}. It may be answered already.",
                        call.request
                    ),
                )
            };
            let (row, request, pending) = chat
                .read(cx)
                .permission_row(&call.request)
                .ok_or_else(unknown)?;
            if !pending {
                return Err(unknown());
            }
            let (decision, verb) = if call.allow {
                ("allowed", "allow")
            } else {
                ("denied", "deny")
            };
            if !dry_run {
                chat.update(cx, |chat, cx| chat.answer_permission(row, call.allow, cx));
            }
            let message = if dry_run {
                format!("Would {verb} request {} of {name}'s agent.", call.request)
            } else {
                format!(
                    "{} request {} of {name}'s agent.",
                    if call.allow { "Allowed" } else { "Denied" },
                    call.request
                )
            };
            to_value(AnswerOutput {
                path: call.path.to_string_lossy().into_owned(),
                dry_run,
                decision: decision.to_string(),
                request,
                message,
            })
        })();
        answer(&reply, result);
    }

    pub(super) fn control_chat(
        &mut self,
        call: ChatCall,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        cx: &mut Context<Self>,
    ) {
        let ChatCall {
            path,
            last,
            follow,
            agent,
            timeout,
        } = call;
        let path_text = path.to_string_lossy().into_owned();
        let tab = self.tab_for_path(&path);
        let shown = tab.and_then(|ix| self.tabs[ix].chat.read(cx).agent().map(str::to_string));
        // The chat that shows is read from the tab. Another agent's chat is read from disk.
        let from_tab = tab.filter(|_| agent.is_none() || agent == shown);
        if let Some(ix) = from_tab {
            let chat = self.tabs[ix].chat.clone();
            let result = {
                let (items, total) = chat.read(cx).items_out(Some(last.unwrap_or(DEFAULT_LAST)));
                let state = chat.read(cx).agent_state().to_string();
                let agent = chat.read(cx).agent().map(str::to_string);
                if follow {
                    let (feed, _) = chat.update(cx, |chat, _| chat.subscribe(true));
                    // `--last` writes the last rows first. Without it only new rows come.
                    let first_items = if last.is_some() {
                        items.iter().map(item_event_of).collect()
                    } else {
                        Vec::new()
                    };
                    let _ = wait.send(Waiter {
                        feed,
                        plan: WaitPlan::Follow {
                            first_items,
                            timeout: timeout.map(Duration::from_secs),
                        },
                    });
                }
                to_value(ChatOutput {
                    path: path_text,
                    source: "tab".into(),
                    agent,
                    state,
                    total_items: total,
                    truncated: items.len() < total,
                    items,
                })
            };
            answer(&reply, result);
            return;
        }
        if follow {
            let error = if tab.is_some() {
                ControlError::new(
                    ErrorCode::NotSupported,
                    "`--follow` follows the chat that shows, not another agent's chat.",
                )
            } else {
                ControlError::new(ErrorCode::NotOpen, "The file has no tab to follow.")
            };
            answer(&reply, Err(error));
            return;
        }
        // No tab, or another agent's chat: read the saved chat off the GPUI thread.
        let Some(hub) = AgentHub::global(cx) else {
            answer(
                &reply,
                Err(ControlError::internal("Margin has no agent hub.")),
            );
            return;
        };
        let data = hub.data().clone();
        let installed: Vec<String> = hub.installed().map(|d| d.spec.id.clone()).collect();
        let last = last.unwrap_or(DEFAULT_LAST);
        cx.background_spawn(async move {
            answer(
                &reply,
                read_saved(&data, &path, agent.as_deref(), &installed, last),
            );
        })
        .detach();
    }

    /// The chat of the tab that has `path`, for the chat tests.
    #[cfg(test)]
    pub(crate) fn chat_of(
        &self,
        path: &std::path::Path,
    ) -> Option<gpui::Entity<crate::chat::ChatPanel>> {
        self.tab_for_path(path).map(|ix| self.tabs[ix].chat.clone())
    }

    #[cfg(test)]
    pub(crate) fn tab_names_for_test(&self) -> Vec<String> {
        self.tabs.iter().map(super::Tab::name).collect()
    }

    #[cfg(test)]
    pub(crate) fn active_name_for_test(&self) -> String {
        self.active
            .map(|ix| self.tabs[ix].name())
            .unwrap_or_default()
    }

    /// The index of the tab that has `path`, or `not_open`.
    fn open_tab_for(&self, path: &std::path::Path) -> Result<usize, ControlError> {
        self.tab_for_path(path).ok_or_else(|| {
            ControlError::new(
                ErrorCode::NotOpen,
                format!("{} has no tab.", path.display()),
            )
        })
    }
}

/// Reads a file's saved chat: the chat of `agent`, or of the agent that showed last.
fn read_saved(
    data: &margin_agent::DataDir,
    path: &std::path::Path,
    agent: Option<&str>,
    installed: &[String],
    last: usize,
) -> Result<Value, ControlError> {
    let record = ChatStore::new(data)
        .load(&canonical(path))
        .map_err(|err| ControlError::internal(format!("Cannot read the saved chat: {err:#}")))?;
    let agent = agent
        .map(str::to_string)
        .or_else(|| record.as_ref().and_then(|r| r.agent.clone()));
    if let (Some(id), Some(record)) = (&agent, &record)
        && !record.chats.contains_key(id)
        && !installed.contains(id)
    {
        return Err(ControlError::new(
            ErrorCode::UnknownAgent,
            format!("No agent has the id {id:?}."),
        ));
    }
    if let (Some(id), None) = (&agent, &record)
        && !installed.contains(id)
    {
        return Err(ControlError::new(
            ErrorCode::UnknownAgent,
            format!("No agent has the id {id:?}."),
        ));
    }
    let rows = agent
        .as_deref()
        .zip(record.as_ref())
        .and_then(|(id, record)| record.chat(id))
        .map(|chat| chat.items.as_slice())
        .unwrap_or_default();
    let total = rows.len();
    let from = total.saturating_sub(last);
    let items = rows[from..]
        .iter()
        .enumerate()
        .map(|(offset, item)| transcript_view(from + offset, item))
        .collect();
    to_value(ChatOutput {
        path: path.to_string_lossy().into_owned(),
        source: "disk".into(),
        agent,
        state: "idle".into(),
        total_items: total,
        truncated: from > 0,
        items,
    })
}

pub(super) fn require_file(path: &std::path::Path) -> Result<(), ControlError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => Ok(()),
        Ok(_) => Err(ControlError::new(
            ErrorCode::NotSupported,
            "The path is not a regular file.",
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(ControlError::new(
            ErrorCode::NotFound,
            format!("{} does not exist.", path.display()),
        )),
        Err(err) => Err(ControlError::internal(format!("{}: {err}", path.display()))),
    }
}

fn unknown_model(model: &str) -> ControlError {
    ControlError::new(
        ErrorCode::UnknownModel,
        format!("The agent has no model with the id {model:?}."),
    )
}

fn describe(delivery: Delivery) -> &'static str {
    match delivery {
        Delivery::Started => "starts a turn",
        Delivery::Steered => "goes into the running turn",
        Delivery::Queued => "waits in the queue for the turn to end",
    }
}

fn describe_dry(delivery: Delivery) -> &'static str {
    match delivery {
        Delivery::Started => "would start a turn",
        Delivery::Steered => "would go into the running turn",
        Delivery::Queued => "would wait in the queue for the turn to end",
    }
}

fn to_value<T: Serialize>(value: T) -> Result<Value, ControlError> {
    serde_json::to_value(value).map_err(|err| ControlError::internal(err.to_string()))
}

fn answer(reply: &Sender<Reply>, result: Result<Value, ControlError>) {
    let _ = reply.send(match result {
        Ok(value) => Reply::Ok(value),
        Err(err) => Reply::Err(err),
    });
}
