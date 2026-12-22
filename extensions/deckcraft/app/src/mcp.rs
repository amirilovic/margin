//! MCP over Margin's control channel: DeckCraft's own MCP server (`deckcraft-mcp`, the one behind
//! `deckcraft-cli mcp`), answering Margin, so the agent lists and calls the same tools as the CLI.
//!
//! Ported from Band's DeckCraft extension (`app/src/mcp.rs`). The server runs on the editor's main
//! thread with the running app as its [`Backend`], which calls the app's control channel handler
//! (`deckcraft_ui_egui::control::handle`) directly. Every call is synchronous. Band's wrapper
//! answered `screenshot` from egui's frame loop; here `screenshot` is not offered (`render_slide`
//! renders a slide), and the wrapper refuses instead:
//!
//! - `new_presentation`, `open_presentation`, `save_presentation` and `export` take a path or
//!   replace the open presentation. Margin owns the file and saves it after each agent turn.
//!   `tools.json` marks them `"agent": false`.
//! - `run_command` and `batch` steps that run a `file.*` command other than `file.info` and
//!   `file.render`, which only read: the rest open, save, close, create, export or recover files.
//! - `call_app`, which reaches the whole control channel, including the window-driving methods.
//! - `run_command` and `batch` steps that start a slide show (`show.start`, `show.fromStart`,
//!   `show.fromCurrent`, `show.presenter`, `view.reading`). A show takes over the screen, which is
//!   the person's call. The editor also ends any show an agent call leaves running.

use std::cell::RefCell;
use std::rc::Rc;

use deckcraft_mcp::{Backend, Server};
use deckcraft_ui_egui::SlideApp;
use deckcraft_ui_egui::control::{self, ControlRequest, Outcome};
use serde_json::{Value, json};

/// Tools that take a path, replace the open presentation or reach the whole control channel.
pub const REFUSED_TOOLS: &[&str] = &[
    "new_presentation",
    "open_presentation",
    "save_presentation",
    "export",
    "call_app",
];

/// Commands that start a slide show.
const SHOW_COMMANDS: &[&str] = &[
    "show.start",
    "show.fromStart",
    "show.fromCurrent",
    "show.presenter",
    "view.reading",
];

/// `file.*` commands that only read the open presentation.
const READ_ONLY_FILE_COMMANDS: &[&str] = &["file.info", "file.render"];

/// The running app as a control-channel backend.
struct AppBackend {
    app: Rc<RefCell<SlideApp>>,
    ctx: egui::Context,
}

impl Backend for AppBackend {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "DeckCraft is busy".to_string())?;
        let (request, _reply) = ControlRequest::new(method, params);
        match control::handle(&mut app, &self.ctx, &request) {
            Outcome::Done(reply) if reply.get("ok").and_then(Value::as_bool) == Some(true) => {
                Ok(reply.get("result").cloned().unwrap_or(Value::Null))
            }
            Outcome::Done(reply) => Err(reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("failed")
                .to_string()),
            Outcome::Screenshot { .. } => Err(
                "a window capture is not available in Margin: call `render_slide` to see a slide"
                    .to_string(),
            ),
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "DeckCraft in a Margin tab".to_string()
    }
}

pub struct McpHost {
    server: Server,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<SlideApp>>, ctx: egui::Context) -> Self {
        Self {
            server: Server::new(Box::new(AppBackend { app, ctx })),
        }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, message: Value) -> Option<Value> {
        if let Some((id, name)) = refused_tool(&message) {
            return Some(tool_reply(
                &id,
                &format!(
                    "{name}: Margin owns the file and saves it after your turn, so tools that open, save, export or create presentations are not available here."
                ),
            ));
        }
        if let Some((id, command)) = refused_command(&message, |c| SHOW_COMMANDS.contains(&c)) {
            return Some(tool_reply(
                &id,
                &format!(
                    "{command}: starting a slide show is not available to the agent. The person starts it from the Slide Show tab or with F5."
                ),
            ));
        }
        if let Some((id, command)) = refused_command(&message, |c| {
            c.starts_with("file.") && !READ_ONLY_FILE_COMMANDS.contains(&c)
        }) {
            return Some(tool_reply(
                &id,
                &format!(
                    "{command}: Margin owns the file and saves it after your turn, so file commands that save, open, close, create, export or recover files are not available. To see a slide, call `render_slide`."
                ),
            ));
        }
        let reply = self.server.handle_line(&message.to_string())?;
        match serde_json::from_str(&reply) {
            Ok(value) => Some(value),
            Err(error) => {
                log::error!("DeckCraft's MCP server sent bad JSON: {error}");
                None
            }
        }
    }
}

/// The request id and tool name when `message` is a `tools/call` of the tool `name`.
fn tool_call(message: &Value) -> Option<(Value, &str)> {
    if message.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let name = message.pointer("/params/name").and_then(Value::as_str)?;
    let id = message
        .get("id")
        .filter(|id| id.is_string() || id.is_number())
        .cloned()?;
    Some((id, name))
}

/// The request id and the tool when `message` calls one of [`REFUSED_TOOLS`].
fn refused_tool(message: &Value) -> Option<(Value, String)> {
    let (id, name) = tool_call(message)?;
    REFUSED_TOOLS
        .contains(&name)
        .then(|| (id, name.to_string()))
}

/// The request id and the refused command when `message` is a `run_command` or `batch` call
/// with a step whose command `refuse` matches.
fn refused_command(message: &Value, refuse: impl Fn(&str) -> bool) -> Option<(Value, String)> {
    let (id, name) = tool_call(message)?;
    if name != "run_command" && name != "batch" {
        return None;
    }
    let args = message.pointer("/params/arguments")?;
    let steps: Vec<&Value> = match args.get("commands").and_then(Value::as_array) {
        Some(commands) => commands.iter().collect(),
        None => vec![args],
    };
    steps.into_iter().find_map(|step| {
        let command = step.get("command").and_then(Value::as_str)?;
        refuse(command).then(|| (id.clone(), command.to_string()))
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

    fn file_command(message: &Value) -> Option<(Value, String)> {
        refused_command(message, |c| {
            c.starts_with("file.") && !READ_ONLY_FILE_COMMANDS.contains(&c)
        })
    }

    #[test]
    fn refuses_starting_a_slide_show() {
        let show = |c: &Value| refused_command(c, |c| SHOW_COMMANDS.contains(&c));
        let start = call(
            "run_command",
            json!({"command": "show.start", "params": {"from": 0}}),
        );
        assert_eq!(show(&start), Some((json!(3), "show.start".to_string())));
        let batch = call(
            "batch",
            json!({"commands": [{"command": "slide.new"}, {"command": "view.reading"}]}),
        );
        assert_eq!(show(&batch).map(|(_, c)| c), Some("view.reading".into()));
        let end = call("run_command", json!({"command": "show.end"}));
        assert_eq!(show(&end), None);
    }

    #[test]
    fn refuses_file_commands_that_do_more_than_read() {
        let export = call(
            "run_command",
            json!({"command": "file.export", "params": {"path": "/tmp/x.png"}}),
        );
        assert_eq!(
            file_command(&export),
            Some((json!(3), "file.export".to_string()))
        );
        let save = call(
            "batch",
            json!({"commands": [{"command": "slide.new"}, {"command": "file.saveAs", "params": {}}]}),
        );
        assert_eq!(
            file_command(&save).map(|(_, c)| c),
            Some("file.saveAs".into())
        );
        let render = call(
            "run_command",
            json!({"command": "file.render", "params": {"slide": 0}}),
        );
        assert_eq!(file_command(&render), None);
        let edit = call(
            "run_command",
            json!({"command": "text.set", "params": {"text": "file.save"}}),
        );
        assert_eq!(file_command(&edit), None);
        assert_eq!(file_command(&call("set_text", json!({}))), None);
    }

    #[test]
    fn refuses_tools_that_take_paths() {
        assert_eq!(
            refused_tool(&call("save_presentation", json!({}))),
            Some((json!(3), "save_presentation".to_string()))
        );
        assert_eq!(refused_tool(&call("add_slide", json!({}))), None);
        let note = json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "export"}});
        assert_eq!(refused_tool(&note), None);
    }
}
