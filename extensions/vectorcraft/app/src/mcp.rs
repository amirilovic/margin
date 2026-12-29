//! MCP over Margin's control channel: VectorCraft's own MCP server (`vectorcraft-mcp`, the one
//! behind `vectorcraft-cli mcp`) answering Margin, so the agent lists and calls the same tools as
//! the CLI.
//!
//! The server runs on the editor's main thread with the running app as its [`Backend`], which
//! calls the app's control handler (`vectorcraft_ui_egui::control::handle`) directly, so every call
//! is synchronous and runs on the app's own session: the change shows in the tab and `edit.undo`
//! takes it back as one step. The wrapper:
//!
//! - drops `doc` from every call. Margin fills it with its own document id, while VectorCraft's
//!   tools take a document index; this app holds one document, so the call acts on it.
//! - refuses the tools that open, save, export or list files, reach a path, or drive the window
//!   (`open_file`, `save_file`, `export`, `agent_folders`, `screenshot`, the pointer, key and
//!   dialog tools). `tools.json` marks them `"agent": false`, so Margin's agent never sees them;
//!   the refusal is for any other caller.
//! - refuses at the backend, under every tool, a control method that opens, saves or exports a
//!   file, any command the app's embedded mode refuses (`vectorcraft_ui_egui::embedded`), and any
//!   call that names a file on disk. JSON-RPC batches are refused, so every call goes through
//!   these checks.

use std::cell::RefCell;
use std::rc::Rc;

use craft::automation::control::{ControlRequest, Reply};
use margin_editor::commands::{self, Blocking};
use serde_json::{Value, json};
use vectorcraft_mcp::{Backend, Server};
use vectorcraft_ui_egui::VectorcraftApp;
use vectorcraft_ui_egui::control;

/// Tools the agent must not call: they open, save, export or list files, take a path, or drive the
/// window with pointer, key and dialog input.
pub const NOT_FOR_AGENTS: &[&str] = &[
    "open_file",
    "save_file",
    "export",
    "agent_folders",
    "screenshot",
    "ui_screenshot",
    "ui_inspect",
    "inspect_ui",
    "open_panel",
    "type_text",
    "press_key",
    "pointer_gesture",
    "answer_dialog",
];

/// Control methods that open, save or export a file, list the agent folders or write a capture.
const REFUSED_METHODS: &[&str] = &[
    "app.open",
    "app.save",
    "app.export",
    "agent.folders",
    "ui.screenshot",
];

/// Control methods that run a command by id.
const COMMAND_METHODS: &[&str] = &["engine.execute", "ui.menu.invoke", "command"];

/// Parameters that name a file on disk to read or write, for any control method.
const PATH_KEYS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];

/// Whether command `id` writes an export file. The agent exports through Margin.
fn is_export(id: &str) -> bool {
    id.starts_with("document.export") || id.starts_with("file.export")
}

/// How Margin treats command `id` for the agent: the commands embedded mode refuses, an export
/// as one the agent replaces with `export_document`.
fn blocking(id: &str) -> Blocking {
    if !vectorcraft_ui_egui::embedded::blocked_for_agent(id) {
        Blocking::Allowed
    } else if is_export(id) {
        Blocking::BlockedExport
    } else {
        Blocking::Blocked
    }
}

/// The reason `method` with `params` is refused, or `None` when it may run.
pub fn refusal(method: &str, params: &Value) -> Option<String> {
    if method == "app.export" {
        return Some(commands::export_refusal());
    }
    if REFUSED_METHODS.contains(&method) {
        return Some(format!(
            "{method}: not available in Margin. Margin owns the file and saves it after your turn."
        ));
    }
    if COMMAND_METHODS.contains(&method) {
        let id = params
            .get("command")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)?;
        let inner = params.get("params").unwrap_or(&Value::Null);
        if vectorcraft_ui_egui::embedded::blocked_call(id, inner) {
            if is_export(id) {
                return Some(commands::export_refusal());
            }
            return Some(format!(
                "{id}: Margin owns the file and saves it after your turn, so commands that open, save, close, create, print or export files, or that read or write a file by path, are not available. Pass the content itself (text or data) instead of a path."
            ));
        }
        return None;
    }
    let names_a_file = PATH_KEYS
        .iter()
        .any(|k| params.get(*k).is_some_and(Value::is_string));
    names_a_file
        .then(|| format!("{method}: calls that name a file on disk are not available in Margin"))
}

/// The running app as a control-channel backend.
struct AppBackend {
    app: Rc<RefCell<VectorcraftApp>>,
    ctx: egui::Context,
}

impl Backend for AppBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(why) = refusal(method, &params) {
            return Err(why);
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "VectorCraft is busy".to_string())?;
        let (request, _reply) = ControlRequest::new(method, params);
        match control::handle(&mut app, &self.ctx, &request) {
            Reply::Done(reply) if reply.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(reply.get("result").cloned().unwrap_or(Value::Null))
            }
            Reply::Done(reply) => Err(reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_string()),
            _ => Err(format!("{method}: not available in a Margin tab")),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "VectorCraft in a Margin tab".to_string()
    }
}

pub struct McpHost {
    server: Server,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<VectorcraftApp>>, ctx: egui::Context) -> Self {
        Self {
            server: Server::new(Box::new(AppBackend { app, ctx })),
        }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, mut message: Value) -> Option<Value> {
        // A batch would pass its calls by the checks below; Margin sends one message at a time.
        if message.is_array() {
            return Some(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "batches are not supported: send one request at a time"}}),
            );
        }
        let mut listing = None;
        if let Some((id, name)) = tool_call(&message) {
            if name == "export" {
                return Some(tool_reply(&id, &commands::export_refusal()));
            }
            if NOT_FOR_AGENTS.contains(&name.as_str()) {
                return Some(tool_reply(
                    &id,
                    &format!(
                        "{name}: not available in Margin. Margin opened this document in the tab and saves it after your turn."
                    ),
                ));
            }
            listing = listing_of(&name, &message);
        }
        if let Some(args) = message
            .pointer_mut("/params/arguments")
            .and_then(Value::as_object_mut)
        {
            args.remove("doc");
        }
        let reply = self.server.handle_line(&message.to_string())?;
        match serde_json::from_str::<Value>(&reply) {
            Ok(mut value) => {
                if let Some(listing) = listing {
                    mark_listing(&mut value, listing);
                }
                Some(value)
            }
            Err(error) => {
                log::error!("VectorCraft's MCP server sent bad JSON: {error}");
                None
            }
        }
    }
}

/// A command listing tool's call: whether it lists bare rows or `{count, commands}`, and whether
/// it asked for the enabled commands only.
#[derive(Clone, Copy)]
struct Listing {
    counted: bool,
    enabled_only: bool,
}

/// The listing a `tools/call` of `name` asks for, when `name` lists commands. `command_list`
/// replies with a bare array and takes `enabled_only`; `list_commands` replies with
/// `{count, commands}` and takes `enabledOnly`.
fn listing_of(name: &str, message: &Value) -> Option<Listing> {
    let (counted, key) = match name {
        "command_list" => (false, "enabled_only"),
        "list_commands" => (true, "enabledOnly"),
        _ => return None,
    };
    let enabled_only = message
        .pointer(&format!("/params/arguments/{key}"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(Listing {
        counted,
        enabled_only,
    })
}

/// Marks the commands Margin blocks in a listing's reply, or drops them for `enabled_only`. The
/// reply keeps its shape; an error or a reply that is not the expected JSON stays as it is.
fn mark_listing(reply: &mut Value, listing: Listing) {
    let Some(text) = reply.pointer_mut("/result/content/0/text") else {
        return;
    };
    let Some(parsed) = text
        .as_str()
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
    else {
        return;
    };
    let marked = if listing.counted {
        let Some(rows) = parsed.get("commands").and_then(Value::as_array) else {
            return;
        };
        let rows = commands::mark_blocked(rows.clone(), blocking, listing.enabled_only);
        let mut out = parsed.clone();
        out["count"] = json!(rows.len());
        out["commands"] = Value::Array(rows);
        out
    } else {
        let Some(rows) = parsed.as_array() else {
            return;
        };
        Value::Array(commands::mark_blocked(
            rows.clone(),
            blocking,
            listing.enabled_only,
        ))
    };
    if let Ok(pretty) = serde_json::to_string_pretty(&marked) {
        *text = Value::String(pretty);
    }
}

/// The request id and tool name when `message` is a `tools/call`.
fn tool_call(message: &Value) -> Option<(Value, String)> {
    if message.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let name = message.pointer("/params/name").and_then(Value::as_str)?;
    let id = message
        .get("id")
        .filter(|id| id.is_string() || id.is_number())?;
    Some((id.clone(), name.to_string()))
}

/// The `tools/call` error response for `id`: one text block.
fn tool_reply(id: &Value, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": true}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_file_commands_by_any_route() {
        for method in COMMAND_METHODS {
            assert!(
                refusal(method, &json!({"command": "file.save", "params": {}})).is_some(),
                "{method}"
            );
            assert!(
                refusal(method, &json!({"command": "file.new"})).is_some(),
                "{method}"
            );
        }
        assert!(
            refusal(
                "engine.execute",
                &json!({"command": "file.place", "params": {"path": "/etc/hosts"}})
            )
            .is_some()
        );
        assert!(
            refusal(
                "engine.execute",
                &json!({"command": "paint.setFill", "params": {"color": "#ff0000"}})
            )
            .is_none()
        );
        for method in REFUSED_METHODS {
            assert!(refusal(method, &json!({})).is_some(), "{method}");
        }
        assert!(refusal("document.inspect", &json!({"depth": 1})).is_none());
        assert!(refusal("ui.render", &json!({"path": "/tmp/x.png"})).is_some());
        // A `path` that is an object id (text flowed along a path) is not a file.
        assert!(
            refusal(
                "engine.execute",
                &json!({"command": "text.add", "params": {"path": 12}})
            )
            .is_none()
        );
    }

    #[test]
    fn finds_tool_calls() {
        let call = json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "open_file", "arguments": {}}});
        assert_eq!(tool_call(&call), Some((json!(3), "open_file".into())));
        let note = json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "undo"}});
        assert_eq!(tool_call(&note), None);
    }
}
