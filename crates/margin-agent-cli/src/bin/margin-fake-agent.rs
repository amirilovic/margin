//! A fake ACP agent for tests. No network, no credentials.
//!
//! It speaks ACP v1 over stdio, supports `session/load` (sessions persist in
//! `$MARGIN_FAKE_AGENT_STATE`, default a folder in the temp dir), offers two
//! models through a config option, and acts on keywords in the prompt:
//!
//! - default: adds a `## Summary` heading through Margin's MCP tools
//!   (`read_document`, then `insert_text`).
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
//! The open document's path comes from the prompt's resource link.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, EmbeddedResourceResource,
    InitializeRequest, InitializeResponse, LoadSessionRequest, LoadSessionResponse, McpServer,
    NewSessionRequest, NewSessionResponse, PermissionOption, PermissionOptionKind, Plan, PlanEntry,
    PlanEntryPriority, PlanEntryStatus, PromptCapabilities, PromptRequest, PromptResponse,
    ReadTextFileRequest, RequestPermissionOutcome, RequestPermissionRequest, SessionConfigOption,
    SessionConfigOptionCategory, SessionConfigSelectOption, SessionId, SessionNotification,
    SessionUpdate, SetSessionConfigOptionRequest, SetSessionConfigOptionResponse, StopReason,
    TextContent, ToolCall, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
    WriteTextFileRequest,
};
use agent_client_protocol::{Agent, Client, Stdio};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MODELS: [(&str, &str); 2] = [("fake-fast", "Fake fast"), ("fake-smart", "Fake smart")];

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
    vec![
        SessionConfigOption::select(
            "model",
            "Model",
            current.to_string(),
            MODELS
                .iter()
                .map(|(id, name)| SessionConfigSelectOption::new(*id, *name))
                .collect::<Vec<_>>(),
        )
        .category(SessionConfigOptionCategory::Model),
    ]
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
    let state = Arc::new(State::default());
    let new_state = state.clone();
    let load_state = state.clone();
    let prompt_state = state.clone();
    let cancel_state = state.clone();
    let config_state = state;

    Agent
        .v1()
        .name("margin-fake-agent")
        .on_receive_request(
            async move |req: InitializeRequest, responder, _cx| {
                responder.respond(
                    InitializeResponse::new(req.protocol_version).agent_capabilities(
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
            async move |req: NewSessionRequest, responder, _cx| {
                let id = new_session_id();
                let live = LiveSession {
                    saved: SavedSession {
                        cwd: req.cwd.clone(),
                        turns: Vec::new(),
                    },
                    mcp: req.mcp_servers.clone(),
                    model: MODELS[0].0.to_string(),
                    cancelled: Default::default(),
                };
                save(&id, &live.saved);
                lock(&new_state.sessions).insert(id.clone(), live);
                responder
                    .respond(NewSessionResponse::new(id).config_options(model_option(MODELS[0].0)))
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
                lock(&load_state.sessions).insert(
                    id,
                    LiveSession {
                        saved,
                        mcp: req.mcp_servers.clone(),
                        model: MODELS[0].0.to_string(),
                        cancelled: Default::default(),
                    },
                );
                responder
                    .respond(LoadSessionResponse::new().config_options(model_option(MODELS[0].0)))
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
                if req.config_id.0.as_ref() != "model" || !MODELS.iter().any(|(id, _)| *id == value)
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
            async move |req: PromptRequest, responder, cx| {
                let state = prompt_state.clone();
                let task_cx = cx.clone();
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
    live.cancelled
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut prompt = String::new();
    let mut texts: Vec<String> = Vec::new();
    let mut document: Option<PathBuf> = None;
    // Every attachment, with the document's own link last; that one is dropped below.
    let mut attached: Vec<String> = Vec::new();
    for block in &req.prompt {
        match block {
            ContentBlock::Image(image) => {
                use base64::Engine as _;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&image.data)
                    .map_or(0, |b| b.len());
                attached.push(format!("[image {}, {bytes} bytes]", image.mime_type));
            }
            ContentBlock::Resource(resource) => {
                let uri = match &resource.resource {
                    EmbeddedResourceResource::TextResourceContents(t) => t.uri.clone(),
                    EmbeddedResourceResource::BlobResourceContents(b) => b.uri.clone(),
                    _ => String::new(),
                };
                let name = uri.rsplit('/').next().unwrap_or_default().to_string();
                attached.push(format!("[embedded {}]", decode(&name)));
            }
            ContentBlock::Text(t) => {
                if texts.is_empty() {
                    prompt.push_str(&t.text);
                }
                texts.push(t.text.clone());
            }
            ContentBlock::ResourceLink(link) => {
                attached.push(format!("[link {}]", link.name));
                document = link
                    .uri
                    .strip_prefix("file://")
                    .map(|p| PathBuf::from(decode(p)));
            }
            _ => {}
        }
    }
    // The last link is the open document, not an attachment.
    if let Some(n) = attached.iter().rposition(|a| a.starts_with("[link ")) {
        attached.remove(n);
    }
    let lower = prompt.to_lowercase();
    let session = &req.session_id;
    say(
        cx,
        session,
        SessionUpdate::AgentThoughtChunk(text_chunk("Looking at the request. ")),
    );

    let mut stop = StopReason::EndTurn;
    let reply: String = if lower.contains("echo") {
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
    } else if lower.contains("slow") {
        for _ in 0..100 {
            if live.cancelled.load(std::sync::atomic::Ordering::SeqCst) {
                stop = StopReason::Cancelled;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if stop == StopReason::Cancelled {
            "Stopped.".into()
        } else {
            "Done waiting.".into()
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
        match outcome.outcome {
            RequestPermissionOutcome::Selected(s) => format!("Permission answer: {}.", s.option_id),
            _ => "Permission answer: cancelled.".into(),
        }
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
        for (id, title, kind, input, output) in calls {
            tool_call_with(cx, session, id, title, kind, input);
            tokio::time::sleep(Duration::from_millis(300)).await;
            tool_result(cx, session, id, ToolCallStatus::Completed, output);
        }
        "Read, edited and listed the folder.".into()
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
            let read = client
                .call_tool(CallToolRequestParams::new("read_document"))
                .await?;
            Ok((tools, result_text(&read.content)))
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
    } else {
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
        with_mcp(&live.mcp, async |client| {
            client
                .call_tool(CallToolRequestParams::new("read_document"))
                .await?;
            let mut args = serde_json::Map::new();
            args.insert("line".into(), json!(2));
            args.insert("text".into(), json!("\n## Summary\n\nA short summary.\n\n"));
            let result = client
                .call_tool(CallToolRequestParams::new("insert_text").with_arguments(args))
                .await?;
            if result.is_error == Some(true) {
                anyhow::bail!("insert_text failed: {}", result_text(&result.content));
            }
            Ok(())
        })
        .await?;
        tool_done(cx, session, "mcp-1");
        "Added a summary heading.".into()
    };

    for word in reply.split_inclusive(' ') {
        say(
            cx,
            session,
            SessionUpdate::AgentMessageChunk(text_chunk(word)),
        );
    }
    let mut saved = live.saved.clone();
    saved.turns.push((prompt, reply));
    save(&id, &saved);
    if let Some(l) = lock(&state.sessions).get_mut(&id) {
        l.saved = saved;
    }
    Ok(stop)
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
