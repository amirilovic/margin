//! MCP over Margin's control channel: GridCraft's own MCP server (`gridcraft-mcp`, the one behind
//! `gridcraft-cli mcp`), answering Margin, so the agent lists and calls the same tools as the CLI.
//!
//! Ported from Band's GridCraft extension (`app/src/mcp.rs`). The server runs on the editor's main
//! thread with the running app as its [`Backend`], which calls the app's control channel handler
//! (`gridcraft_ui_egui::control::handle`) directly. Every call is synchronous, so Band's
//! asynchronous screenshot and its `save_workbook` download are gone. What the wrapper adds:
//!
//! - Every engine call goes through [`AppBackend::call`], which refuses `file.*` commands that
//!   open, close, save, export, import, revert or print, any `file.*` command with a `path`,
//!   window commands, `app.*` and the `ui.*` methods that drive the window or capture it. Margin
//!   owns the file and saves after each agent turn. The app's single-document mode refuses most
//!   of these too; this answers with a message meant for the agent and also covers commands that
//!   write to a path. Commands outside `file.*` that read a file into the workbook (for example
//!   `insert.picture` with a `path`) still run: the agent can read those files anyway.
//! - It also refuses what the tools hidden in `tools.json` would reach through `execute_command`:
//!   undo and redo (Margin undoes an agent turn as a whole), and the interface settings (theme,
//!   interface size, language), which belong to the person.
//! - `window` and `doc` arguments are dropped: one editor serves one workbook, and Margin's own
//!   document id is not a GridCraft workbook id.

use std::cell::RefCell;
use std::rc::Rc;

use gridcraft_mcp::{Backend, Server};
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::control::{self, Outcome};
use serde_json::Value;

/// The running app as a control-channel backend.
struct AppBackend {
    app: Rc<RefCell<SheetApp>>,
    ctx: egui::Context,
}

impl Backend for AppBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(why) = refused(method, &params) {
            return Err(why);
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "GridCraft is busy".to_string())?;
        match control::handle(&mut app, &self.ctx, method, &params) {
            Outcome::Done(reply) if reply.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(reply.get("result").cloned().unwrap_or(Value::Null))
            }
            Outcome::Done(reply) => Err(reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_string()),
            Outcome::Screenshot { .. } => Err(NO_WINDOW.to_string()),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "GridCraft in a Margin tab".to_string()
    }
}

const NO_WINDOW: &str = "window input and captures are not available in Margin: read and change the workbook with the other tools";

/// Words that make a `file.*` command open, close, save, export, import or print a file.
const FILE_VERBS: &[&str] = &[
    "new", "open", "close", "save", "export", "import", "revert", "print", "recent",
];

/// Commands outside `file.*` that make, switch or close windows, undo the person's edits, or
/// change the person's interface settings.
const WINDOW_COMMANDS: &[&str] = &[
    "view.newWindow",
    "view.arrangeAll",
    "view.hideWindow",
    "view.unhideWindow",
    "view.switchWindows",
    "edit.undo",
    "edit.redo",
    "view.darkMode",
    "view.theme",
    "view.interfaceScale",
];

/// Why the control method `method` is refused for the agent, or `None` when it may run.
fn refused(method: &str, params: &Value) -> Option<String> {
    if method.starts_with("ui.") || method.starts_with("app.") {
        return Some(format!("{method}: {NO_WINDOW}"));
    }
    let (command, args) = if method == "engine.execute" {
        let command = params.get("command").and_then(Value::as_str)?;
        (
            command,
            params.get("params").cloned().unwrap_or(Value::Null),
        )
    } else {
        (method, params.clone())
    };
    let writes_path = args.get("path").is_some_and(|p| !p.is_null());
    let file_lifecycle = command.strip_prefix("file.").is_some_and(|verb| {
        let verb = verb.to_ascii_lowercase();
        FILE_VERBS.iter().any(|v| verb.starts_with(v))
    });
    let window = command.starts_with("window.")
        || command.starts_with("app.")
        || command.starts_with("ui.")
        || WINDOW_COMMANDS.contains(&command);
    (file_lifecycle || window || (writes_path && command.starts_with("file.")))
        .then(|| format!("{command}: not available in Margin. Margin owns the file, saves it after your turn and undoes a turn as a whole; commands that open, close, save, export or print files, write to a path, undo, drive windows or change the person's interface settings are refused."))
}

pub struct McpHost {
    server: Server,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<SheetApp>>, ctx: egui::Context) -> Self {
        Self {
            server: Server::new(Box::new(AppBackend { app, ctx })),
        }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, mut message: Value) -> Option<Value> {
        drop_target_args(&mut message);
        let reply = self.server.handle_line(&message.to_string())?;
        match serde_json::from_str::<Value>(&reply) {
            Ok(mut value) => {
                if let Some(tools) = value
                    .pointer_mut("/result/tools")
                    .and_then(Value::as_array_mut)
                {
                    strip_target_args(tools);
                }
                Some(value)
            }
            Err(error) => {
                log::error!("GridCraft's MCP server sent bad JSON: {error}");
                None
            }
        }
    }
}

/// Removes `window` and `doc` from a `tools/call`'s arguments.
fn drop_target_args(message: &mut Value) {
    if message.get("method").and_then(Value::as_str) != Some("tools/call") {
        return;
    }
    if let Some(args) = message
        .pointer_mut("/params/arguments")
        .and_then(Value::as_object_mut)
    {
        args.remove("window");
        args.remove("doc");
    }
}

/// `tools/list` without the `window` and `doc` arguments, which [`McpHost`] drops.
fn strip_target_args(tools: &mut [Value]) {
    for tool in tools {
        if let Some(props) = tool
            .pointer_mut("/inputSchema/properties")
            .and_then(Value::as_object_mut)
        {
            props.remove("window");
            props.remove("doc");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A `tools/call` request.
    fn call(name: &str, args: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})
    }

    #[test]
    fn refuses_file_window_and_ui_methods() {
        let exec = |command: &str, params: Value| {
            refused(
                "engine.execute",
                &json!({"command": command, "params": params}),
            )
        };
        assert!(exec("file.open", json!({"path": "/tmp/a.xlsx"})).is_some());
        assert!(exec("file.new", json!({})).is_some());
        assert!(exec("file.saveAs", json!({})).is_some());
        assert!(exec("file.exportCsv", json!({"path": "/tmp/a.csv"})).is_some());
        assert!(exec("file.print", json!({})).is_some());
        assert!(exec("window.activate", json!({"index": 1})).is_some());
        assert!(exec("view.newWindow", json!({})).is_some());
        assert!(exec("edit.undo", json!({})).is_some());
        assert!(exec("view.darkMode", json!({"on": true})).is_some());
        assert!(refused("ui.screenshot", &json!({})).is_some());
        assert!(refused("ui.click", &json!({"x": 1, "y": 2})).is_some());
        assert!(refused("file.save", &json!({"path": "/tmp/x.xlsx"})).is_some());
        assert!(refused("window.list", &json!({})).is_some());
    }

    #[test]
    fn lets_document_edits_and_reads_through() {
        let exec = |command: &str, params: Value| {
            refused(
                "engine.execute",
                &json!({"command": command, "params": params}),
            )
        };
        assert!(exec("cell.set", json!({"cell": "B2", "input": "=1+1"})).is_none());
        assert!(
            exec(
                "home.numberFormat",
                json!({"range": "B2", "format": "$#,##0.00"})
            )
            .is_none()
        );
        assert!(exec("file.properties", json!({"title": "Budget"})).is_none());
        assert!(refused("document.inspect", &json!({})).is_none());
        assert!(refused("sheet.read", &json!({"range": "A1:B2"})).is_none());
        assert!(refused("engine.commands", &json!({})).is_none());
    }

    #[test]
    fn window_and_doc_arguments_are_dropped() {
        let mut message = call(
            "set_cell",
            json!({"cell": "A1", "input": "1", "doc": "doc-1", "window": 3}),
        );
        drop_target_args(&mut message);
        assert_eq!(
            message.pointer("/params/arguments"),
            Some(&json!({"cell": "A1", "input": "1"}))
        );
    }
}
