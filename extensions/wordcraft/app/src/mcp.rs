//! MCP over Margin's control channel: WordCraft's own MCP server (`wordcraft-mcp`, the one behind
//! `wordcraft-cli mcp`) answering Margin, so the agent lists and calls the same tools as the CLI.
//!
//! Ported from Band's WordCraft extension (`app/src/mcp.rs`). The server runs on the editor's main
//! thread with the running app as its [`Backend`], which calls the app's control handler
//! (`wordcraft_ui_egui::control::handle`) directly, so every call is synchronous. The wrapper:
//!
//! - drops `doc` from every call. Margin fills it with its own document id, while WordCraft's
//!   tools take WordCraft's numeric id; this app holds one document, so the call acts on it.
//! - refuses the tools that open, save, create or list documents, or that drive the window
//!   (`screenshot`, `click`, `key`, `ui_inspect`). `tools.json` marks them `"agent": false`, so
//!   Margin's agent never sees them; the refusal is for any other caller.
//! - refuses `execute` and `batch` steps that the app's embedded mode refuses too: `file.*`
//!   commands other than the few that only read or change the open document, calls that name a
//!   file on disk (`path`, `original`), and commands that make a new document. JSON-RPC batches
//!   are refused, so every call goes through these checks.

use std::cell::RefCell;
use std::rc::Rc;

use craft::automation::control::{ControlRequest, Reply};
use serde_json::{Value, json};
use wordcraft_mcp::{Backend, Server};
use wordcraft_ui_egui::WordApp;
use wordcraft_ui_egui::control;

/// Tools the agent must not call: they take a path, make or list documents, or drive the window.
pub const NOT_FOR_AGENTS: &[&str] = &[
    "new_document",
    "open_document",
    "save_document",
    "list_documents",
    "screenshot",
    "click",
    "key",
    "ui_inspect",
    "agent_folders",
];

/// The running app as a control-channel backend.
struct AppBackend {
    app: Rc<RefCell<WordApp>>,
    ctx: egui::Context,
}

impl Backend for AppBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "WordCraft is busy".to_string())?;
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
        "WordCraft in a Margin tab".to_string()
    }
}

pub struct McpHost {
    server: Server,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<WordApp>>, ctx: egui::Context) -> Self {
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
        if let Some((id, name)) = tool_call(&message)
            && NOT_FOR_AGENTS.contains(&name.as_str())
        {
            return Some(tool_reply(
                &id,
                &format!(
                    "{name}: not available in Margin. Margin opened this document in the tab and saves it after your turn."
                ),
            ));
        }
        if let Some((id, command)) = file_command(&message) {
            return Some(tool_reply(
                &id,
                &format!(
                    "{command}: Margin owns the file and saves it after your turn, so commands that open, save, close, create, print or export files, or that read or write a file by path, are not available. Pass the content itself (text or data) instead of a path."
                ),
            ));
        }
        if let Some(args) = message
            .pointer_mut("/params/arguments")
            .and_then(Value::as_object_mut)
        {
            args.remove("doc");
        }
        let reply = self.server.handle_line(&message.to_string())?;
        match serde_json::from_str(&reply) {
            Ok(value) => Some(value),
            Err(error) => {
                log::error!("WordCraft's MCP server sent bad JSON: {error}");
                None
            }
        }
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

/// The request id and the refused command when `message` is an `execute` or `batch` call with a
/// step the app's embedded mode refuses.
fn file_command(message: &Value) -> Option<(Value, String)> {
    let (id, name) = tool_call(message)?;
    if name != "execute" && name != "batch" {
        return None;
    }
    let args = message.pointer("/params/arguments")?;
    let steps: Vec<&Value> = match args.get("commands").and_then(Value::as_array) {
        Some(commands) => commands.iter().collect(),
        None => vec![args],
    };
    steps.into_iter().find_map(|step| {
        let command = step.get("command").and_then(Value::as_str)?;
        let params = step.get("params").cloned().unwrap_or(Value::Null);
        wordcraft_ui_egui::embedded::blocked_call(command, &params)
            .then(|| (id.clone(), command.to_string()))
    })
}

/// The `tools/call` error response for `id`: one text block.
fn tool_reply(id: &Value, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": true}})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}})
    }

    #[test]
    fn refuses_file_commands_in_execute_and_batch() {
        let save = call("execute", json!({"command": "file.save", "params": {}}));
        assert_eq!(
            file_command(&save),
            Some((json!(3), "file.save".to_string()))
        );
        let batch = call(
            "batch",
            json!({"commands": [{"command": "text.insert", "params": {"text": "x"}}, {"command": "file.exportPdf"}]}),
        );
        assert_eq!(
            file_command(&batch).map(|(_, c)| c),
            Some("file.exportPdf".into())
        );
        let edit = call("execute", json!({"command": "format.bold"}));
        assert_eq!(file_command(&edit), None);
        let props = call("execute", json!({"command": "file.properties"}));
        assert_eq!(file_command(&props), None);
        let merge = call(
            "execute",
            json!({"command": "mailings.finish", "params": {"path": "/tmp/out.docx"}}),
        );
        assert_eq!(
            file_command(&merge).map(|(_, c)| c),
            Some("mailings.finish".into())
        );
        let picture = call(
            "execute",
            json!({"command": "insert.picture", "params": {"path": "/etc/hosts"}}),
        );
        assert_eq!(
            file_command(&picture).map(|(_, c)| c),
            Some("insert.picture".into())
        );
    }

    #[test]
    fn finds_tool_calls() {
        assert_eq!(
            tool_call(&call("open_document", json!({}))),
            Some((json!(3), "open_document".into()))
        );
        let note =
            json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "get_text"}});
        assert_eq!(tool_call(&note), None);
    }
}
