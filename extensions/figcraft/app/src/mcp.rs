//! MCP over Margin's control channel: FigCraft's own MCP server (`figcraft-mcp`, the one behind
//! `figcraft-cli mcp`), answering Margin, so the agent lists and calls the same tools as the CLI.
//!
//! Ported from Band's FigCraft extension (`app/src/mcp.rs`). The server runs on the editor's main
//! thread with the running app as its [`Backend`], which calls the app's control channel handler
//! (`figcraft_ui_egui::control::handle`) directly. Every call is synchronous. The wrapper answers
//! four tools itself and passes every other call to the server unchanged:
//!
//! - `save_file` and `open_file` read or write a path. Margin owns the file and saves after each
//!   agent turn, so both answer with an error. `tools.json` marks them `"agent": false`.
//! - `export` with `path` would write a file; the wrapper refuses it and says to leave `path` out,
//!   which returns the bytes in the reply.
//! - `screenshot` with `window` set captures a window, and there is none: the wrapper says to
//!   leave `window` out, which renders the page.
//! - `run_command` and `batch` steps that save, open, close, create or revert files, or that pass
//!   a `path` to a `file.*` command, are refused: Margin owns the file, and the agent must not
//!   write anywhere else through the editor.

use std::cell::RefCell;
use std::rc::Rc;

use figcraft_mcp::{Backend, Server};
use figcraft_ui_egui::{FigApp, control};
use serde_json::{Value, json};

/// The running app as a control-channel backend.
struct AppBackend {
    app: Rc<RefCell<FigApp>>,
    ctx: egui::Context,
}

impl Backend for AppBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if method == "ui.screenshot" {
            return Err("a window capture is not available in Margin: call `screenshot` without `window` to render the page".to_string());
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "FigCraft is busy".to_string())?;
        control::handle(&mut app, &self.ctx, method, &params)
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "FigCraft in a Margin tab".to_string()
    }
}

pub struct McpHost {
    server: Server,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<FigApp>>, ctx: egui::Context) -> Self {
        Self {
            server: Server::new(Box::new(AppBackend { app, ctx })),
        }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, message: Value) -> Option<Value> {
        if let Some(id) = tool_call(&message, "save_file", None) {
            return Some(tool_reply(
                &id,
                "save_file: Margin saves the file after your turn; there is nothing to do.",
                true,
            ));
        }
        if let Some(id) = tool_call(&message, "open_file", None) {
            return Some(tool_reply(
                &id,
                "open_file: Margin opened the file in this tab; there is no path to read here.",
                true,
            ));
        }
        if let Some((id, command)) = file_command(&message) {
            return Some(tool_reply(
                &id,
                &format!(
                    "{command}: Margin owns the file and saves it after your turn, so file commands that save, open, close, create or write to a path are not available. To get an export, call `export` without `path`."
                ),
                true,
            ));
        }
        if let Some(id) = tool_call(&message, "export", Some("path")) {
            return Some(tool_reply(
                &id,
                "export: `path` is not available in Margin. Call export without `path` to get the file in the reply.",
                true,
            ));
        }
        let reply = self.server.handle_line(&message.to_string())?;
        match serde_json::from_str(&reply) {
            Ok(value) => Some(value),
            Err(error) => {
                log::error!("FigCraft's MCP server sent bad JSON: {error}");
                None
            }
        }
    }
}

/// The request id when `message` is a `tools/call` of the tool `name`, which sets the argument
/// `arg` when one is given.
fn tool_call(message: &Value, name: &str, arg: Option<&str>) -> Option<Value> {
    let is_call = message.get("method").and_then(Value::as_str) == Some("tools/call")
        && message.pointer("/params/name").and_then(Value::as_str) == Some(name);
    let has_arg = arg.is_none_or(|a| {
        message
            .pointer("/params/arguments")
            .and_then(|args| args.get(a))
            .is_some_and(|v| !v.is_null())
    });
    if is_call && has_arg {
        message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
            .cloned()
    } else {
        None
    }
}

/// Commands that change which file is open or write one.
const FILE_VERBS: &[&str] = &["save", "open", "close", "new", "revert", "import"];

/// The request id and the refused command when `message` is a `run_command` or `batch` call
/// with a step that saves, opens, closes, creates or reverts a file, or gives a `file.*` command
/// a `path`.
fn file_command(message: &Value) -> Option<(Value, String)> {
    let id =
        tool_call(message, "run_command", None).or_else(|| tool_call(message, "batch", None))?;
    let args = message.pointer("/params/arguments")?;
    let steps: Vec<&Value> = match args.get("commands").and_then(Value::as_array) {
        Some(commands) => commands.iter().collect(),
        None => vec![args],
    };
    steps.into_iter().find_map(|step| {
        let command = step.get("command").and_then(Value::as_str)?;
        // What the embedded editor refuses from the person (other files, tabs, windows, the
        // built-in agent, sharing), the agent can't do either.
        if figcraft_ui_egui::embedded::refuses(command) {
            return Some((id.clone(), command.to_string()));
        }
        let verb = command.strip_prefix("file.")?;
        let writes_path = step
            .get("params")
            .and_then(|p| p.get("path"))
            .is_some_and(|p| !p.is_null());
        let lifecycle = FILE_VERBS.iter().any(|v| verb.starts_with(v));
        (writes_path || lifecycle).then(|| (id.clone(), command.to_string()))
    })
}

/// The `tools/call` response for `id`: one text block.
fn tool_reply(id: &Value, text: &str, is_error: bool) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": {"content": [{"type": "text", "text": text}], "isError": is_error}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_file_commands_that_save_or_write_paths() {
        let call = |name: &str, args: Value| json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}});
        let export_to_disk = call(
            "run_command",
            json!({"command": "file.export", "params": {"format": "png", "path": "/tmp/x.png"}}),
        );
        assert_eq!(
            file_command(&export_to_disk),
            Some((json!(3), "file.export".to_string()))
        );
        let save = call(
            "batch",
            json!({"commands": [{"command": "node.create"}, {"command": "file.saveAs", "params": {}}]}),
        );
        assert_eq!(
            file_command(&save).map(|(_, c)| c),
            Some("file.saveAs".into())
        );
        let export_bytes = call(
            "run_command",
            json!({"command": "file.export", "params": {"format": "png"}}),
        );
        assert_eq!(file_command(&export_bytes), None);
        let edit = call(
            "run_command",
            json!({"command": "node.create", "params": {"path": "M0 0"}}),
        );
        assert_eq!(file_command(&edit), None);
        // Whatever the embedded editor refuses, the agent can't run either.
        for command in [
            "file.duplicate",
            "doc.switch",
            "window.new",
            "agent.renameLayers",
        ] {
            let step = call("run_command", json!({"command": command}));
            assert_eq!(file_command(&step).map(|(_, c)| c), Some(command.into()));
        }
    }

    #[test]
    fn finds_tool_calls_by_name_and_argument() {
        let call = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "export", "arguments": {"path": "/tmp/x.png"}}});
        assert_eq!(tool_call(&call, "export", Some("path")), Some(json!(7)));
        assert_eq!(tool_call(&call, "export", Some("format")), None);
        assert_eq!(tool_call(&call, "save_file", None), None);
        let note =
            json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "save_file"}});
        assert_eq!(tool_call(&note, "save_file", None), None);
    }
}
