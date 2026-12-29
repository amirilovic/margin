//! MCP over Margin's control channel: PhotoCraft's own agent tools (`photocraft-automation`'s
//! server, the one behind `photocraft-cli mcp`), answered on the editor's main thread by the
//! running app.
//!
//! PhotoCraft's server is built on rmcp and tokio and talks to a running window over a socket.
//! This host keeps its tool names, descriptions and parameter schemas (the schemas come from the
//! server's own parameter types, so they cannot drift) and answers each call by running the
//! matching control method on the app's own session through
//! `photocraft_ui_egui::control::handle`. Every call is synchronous: the change shows in the tab
//! and `edit.undo` takes it back as one step. The host:
//!
//! - drops `doc` and `index` from every call. Margin fills `doc` with its own document id and
//!   this app holds one document.
//! - never waits for a command: a command that starts a background job answers with the job, and
//!   the agent polls `jobs_list`.
//! - refuses the tools that open, save, export, close, create or select documents, take a path,
//!   list agent folders, or drive the window. `tools.json` marks them `"agent": false`, so
//!   Margin's agent never sees them. The refusal is for any other caller.
//! - refuses at the backend, under every tool, a control method that opens, saves or exports a
//!   file, any command the app's embedded mode refuses (`photocraft_ui_egui::embedded`), and any
//!   call that names a file on disk. JSON-RPC batches are refused, so every call goes through
//!   these checks.

use std::cell::RefCell;
use std::rc::Rc;

use margin_editor::commands::{Blocking, export_refusal, mark_blocked};
use photocraft_automation::server::{
    BatchParams, DocIndex, JobCancelParams, ListParams, PreviewParams, RunParams,
};
use photocraft_ui_egui::PhotocraftApp;
use photocraft_ui_egui::control::{self, ControlRequest, Reply};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Tools the agent must not call: they open, save, export, close, create or select documents,
/// take a path, list agent folders, or drive the window.
pub const NOT_FOR_AGENTS: &[&str] = &[
    "doc_open",
    "doc_place",
    "doc_replace_smart_object",
    "doc_export_layers",
    "doc_export_data_sets",
    "doc_import_data_sets",
    "doc_new",
    "doc_save",
    "doc_export",
    "doc_select",
    "doc_close",
    "session_list",
    "agent_folders",
    "ui_inspect",
    "ui_screenshot",
    "ui_pointer",
    "ui_menu_invoke",
    "ui_set",
    "control_call",
];

/// Tools that only read the document.
pub const READ_ONLY: &[&str] = &["doc_inspect", "render_preview", "command_list", "jobs_list"];

/// The longest side of a `render_preview`, as in PhotoCraft's own server.
const MAX_PREVIEW_SIDE: u32 = 2048;

/// Control methods that open, save or export a file, list the agent folders, drive the window
/// or write a capture.
const REFUSED_METHODS: &[&str] = &[
    "app.open",
    "app.save",
    "app.quit",
    "agent.folders",
    "ui.screenshot",
    "ui.window.open",
    "ui.window.close",
    "ui.resize",
    "ui.focus",
    "ui.pointer",
    "ui.click",
    "ui.move",
    "ui.wheel",
    "ui.release",
    "ui.key",
    "ui.type",
    "ui.capsLock",
    "ui.menu.invoke",
    "ui.set",
    "ui.dialog.confirm",
    "ui.dialog.cancel",
];

/// Control methods that run a command by id.
const COMMAND_METHODS: &[&str] = &["engine.execute"];

/// Parameters that name a file on disk to read or write, for any control method.
const PATH_KEYS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];

/// Commands outside `file.*` that write a file through a dialog or a quick export. Embedded mode
/// leaves them to the person, so the agent's own block lists them.
const AGENT_BLOCKED: &[&str] = &["layer.exportAs", "layer.quickExportAsPng"];

/// Whether `id` exports something to a file: the named ones, and any other command with "export"
/// in its id (smart object, preset, swatch and pattern exports). The person keeps them. The
/// agent has Margin's export.
fn exports_a_file(id: &str) -> bool {
    AGENT_BLOCKED.contains(&id) || id.to_ascii_lowercase().contains("export")
}

/// Whether the agent may not run command `id`: everything embedded mode refuses for it, which
/// includes Export As, and the layer exports.
fn blocked_for_agent(id: &str) -> bool {
    photocraft_ui_egui::embedded::blocked_for_agent(id) || exports_a_file(id)
}

/// Whether command `id` writes a file, so the agent has Margin's export instead.
fn writes_a_file(id: &str) -> bool {
    id.starts_with("file.export.")
        || id.starts_with("file.saveAs")
        || id.starts_with("file.saveACopy")
        || exports_a_file(id)
}

/// How Margin treats command `id` in the agent's `command_list`.
fn blocking(id: &str) -> Blocking {
    if !blocked_for_agent(id) {
        Blocking::Allowed
    } else if writes_a_file(id) {
        Blocking::BlockedExport
    } else {
        Blocking::Blocked
    }
}

/// The sentence for a refused command. A command that writes a file points to Margin's export.
fn command_refusal(id: &str) -> String {
    if writes_a_file(id) {
        return export_refusal();
    }
    format!(
        "{id}: Margin owns the file and saves it after your turn, so commands that open, save, close, create, print or export files, or that read or write a file by path, are not available. Pass the content itself instead of a path."
    )
}

/// The reason `method` with `params` is refused, or `None` when it may run.
pub fn refusal(method: &str, params: &Value) -> Option<String> {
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
        if blocked_for_agent(id) || photocraft_ui_egui::embedded::blocked_call(id, inner) {
            return Some(command_refusal(id));
        }
        return None;
    }
    let names_a_file = PATH_KEYS
        .iter()
        .any(|k| params.get(*k).is_some_and(Value::is_string));
    names_a_file
        .then(|| format!("{method}: calls that name a file on disk are not available in Margin"))
}

/// One tool of `tools/list`.
fn tool(name: &str, description: &str, schema: Value) -> Value {
    let read_only = READ_ONLY.contains(&name);
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": {"readOnlyHint": read_only},
    })
}

/// The JSON Schema of a parameter type, as `tools/list` shows it.
fn schema_of<T: JsonSchema>() -> Value {
    let mut schema = serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null);
    if let Some(object) = schema.as_object_mut() {
        object.remove("$schema");
        object.remove("title");
    }
    if schema.is_null() {
        json!({"type": "object"})
    } else {
        schema
    }
}

/// An empty parameter object.
fn no_params() -> Value {
    json!({"type": "object", "properties": {}})
}

/// The `tools/list` answer: the tools an agent may call, with PhotoCraft's schemas, then the
/// ones this host refuses (which `tools.json` marks `"agent": false`).
pub fn tools() -> Vec<Value> {
    let mut tools = vec![
        tool(
            "doc_inspect",
            "Document state as JSON: layer tree (top to bottom), history, selection, active layer.",
            schema_of::<DocIndex>(),
        ),
        tool(
            "render_preview",
            "Render the flattened document and return it as a PNG image (default longest side 1024, maximum 2048).",
            schema_of::<PreviewParams>(),
        ),
        tool(
            "command_list",
            "Discover engine commands with {\"compact\": true} for rows with id, label and enabled. Pass {\"id\": \"command.id\"} for one exact command's full row, including its params doc and disabled reason. Returns a bare JSON array. Commands that open, save or export files stay in the list with enabled false and blockedBy margin, and a row that exports names export_document as the tool to call instead; enabledOnly drops them.",
            schema_of::<ListParams>(),
        ),
        tool(
            "command_run",
            "Run an engine command by id with JSON params (see command_list). Returns the command's JSON result. This host never waits: a long command (filters, Content-Aware Fill, Photomerge) runs as a background job and the result is {job: id}; poll it with jobs_list, stop it with jobs_cancel. One edit is one undo step: run edit.undo to take it back.",
            schema_of::<RunParams>(),
        ),
        tool(
            "command_batch",
            "Run several engine commands in one call, in order. Returns {completed, failed, results:[{ok, result|error}]}; stops at the first error unless stop_on_error is false. Not an atomic transaction: earlier successful steps stay applied.",
            schema_of::<BatchParams>(),
        ),
        tool(
            "jobs_list",
            "List background jobs: running ones with progress (0-1), message and elapsed time, then the last few that ended.",
            no_params(),
        ),
        tool(
            "jobs_cancel",
            "Cancel a background job by id (or every running job when `job` is omitted). The document is left unchanged.",
            schema_of::<JobCancelParams>(),
        ),
    ];
    for name in NOT_FOR_AGENTS {
        tools.push(tool(
            name,
            "Not available in Margin: Margin owns the file and its window.",
            json!({"type": "object", "properties": {}}),
        ));
    }
    tools
}

/// What a tool call produced.
enum Output {
    Json(Value),
    Png(Vec<u8>),
}

pub struct McpHost {
    app: Rc<RefCell<PhotocraftApp>>,
    ctx: egui::Context,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<PhotocraftApp>>, ctx: egui::Context) -> Self {
        Self { app, ctx }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, mut message: Value) -> Option<Value> {
        // A batch would pass its calls by the checks below; Margin sends one message at a time.
        if message.is_array() {
            return Some(error_reply(
                &Value::Null,
                -32600,
                "batches are not supported: send one request at a time",
            ));
        }
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str)?.to_string();
        // A notification (initialized, cancelled) has no id: nothing to answer.
        let id = id?;
        let result = match method.as_str() {
            "initialize" => {
                let version = message
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-06-18");
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "photocraft", "version": env!("CARGO_PKG_VERSION")},
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => {
                let name = message
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let mut args = message
                    .pointer_mut("/params/arguments")
                    .map(Value::take)
                    .unwrap_or_else(|| json!({}));
                if let Some(object) = args.as_object_mut() {
                    object.remove("doc");
                    object.remove("index");
                }
                self.ctx.request_repaint();
                match self.call_tool(&name, args) {
                    Ok(Output::Json(value)) => text_result(&value, false),
                    Ok(Output::Png(png)) => image_result(&png),
                    Err(why) => text_result(&Value::String(why), true),
                }
            }
            other => {
                return Some(error_reply(
                    &id,
                    -32601,
                    &format!("method not found: {other}"),
                ));
            }
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    fn call_tool(&mut self, name: &str, args: Value) -> Result<Output, String> {
        if NOT_FOR_AGENTS.contains(&name) {
            return Err(format!(
                "{name}: not available in Margin. Margin opened this document in the tab and saves it after your turn."
            ));
        }
        match name {
            "doc_inspect" => {
                let _: DocIndex = parse(args)?;
                self.control(
                    "engine.execute",
                    json!({"command": "document.inspect", "params": {}}),
                )
                .map(Output::Json)
            }
            "render_preview" => {
                let p: PreviewParams = parse(args)?;
                let side = match p.max_side {
                    None => 1024,
                    Some(0) => MAX_PREVIEW_SIDE,
                    Some(side) => side.min(MAX_PREVIEW_SIDE),
                };
                let app = self
                    .app
                    .try_borrow()
                    .map_err(|_| "PhotoCraft is busy".to_string())?;
                let state = app.session.active().ok_or("no document is open")?;
                photocraft_automation::server::render_document_png(&state.doc, side)
                    .map(Output::Png)
                    .map_err(|e| e.to_string())
            }
            "command_list" => {
                let p: ListParams = parse(args)?;
                let all = self.control("engine.commands", json!({}))?;
                Ok(Output::Json(list_commands(all, &p)))
            }
            "command_run" => {
                let p: RunParams = parse(args)?;
                self.run_step(&p).map(Output::Json)
            }
            "command_batch" => {
                let p: BatchParams = parse(args)?;
                Ok(Output::Json(self.batch(p)))
            }
            "jobs_list" => self.control("jobs.list", json!({})).map(Output::Json),
            "jobs_cancel" => {
                let p: JobCancelParams = parse(args)?;
                let params = p.job.map_or_else(|| json!({}), |job| json!({"job": job}));
                self.control("jobs.cancel", params).map(Output::Json)
            }
            other => Err(format!("unknown tool: {other}")),
        }
    }

    fn run_step(&mut self, p: &RunParams) -> Result<Value, String> {
        self.control(
            "engine.execute",
            json!({
                "command": p.id,
                "params": p.params.clone().unwrap_or_else(|| json!({})),
                "wait": false,
            }),
        )
    }

    fn batch(&mut self, p: BatchParams) -> Value {
        let stop = p.stop_on_error.unwrap_or(true);
        let mut results = Vec::new();
        let mut failed = 0;
        for step in &p.steps {
            let result = self.run_step(step);
            let was_error = result.is_err();
            results.push(match result {
                Ok(value) => json!({"ok": true, "result": value}),
                Err(error) => json!({"ok": false, "error": error}),
            });
            if was_error {
                failed += 1;
                if stop {
                    break;
                }
            }
        }
        json!({"completed": results.len() - failed, "failed": failed, "results": results})
    }

    /// Runs control method `method` on the app: the checks first, then the app's own handler.
    fn control(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(why) = refusal(method, &params) {
            return Err(why);
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "PhotoCraft is busy".to_string())?;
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
            _ => Err(format!(
                "{method}: this call does not finish at once in a Margin tab. Run it with wait false and poll jobs_list."
            )),
        }
    }
}

/// `args` as the parameters of a tool. PhotoCraft's parameter types refuse unknown fields.
fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

/// `engine.commands`' rows, narrowed as PhotoCraft's `command_list` does. The commands this host
/// refuses stay in the list, marked `enabled: false` and `blockedBy: "margin"`, and `enabled_only`
/// drops them.
fn list_commands(all: Value, p: &ListParams) -> Value {
    let rows = match all {
        Value::Array(rows) => rows,
        Value::Object(mut object) => match object.remove("commands") {
            Some(Value::Array(rows)) => rows,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    let needle = p.filter.as_ref().map(|f| f.to_lowercase());
    let compact = p.compact.unwrap_or(false);
    let enabled_only = p.enabled_only.unwrap_or(false);
    let rows = mark_blocked(rows, blocking, enabled_only);
    let rows = rows
        .into_iter()
        .filter(|row| {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                return false;
            };
            p.id.as_deref().is_none_or(|wanted| wanted == id)
                && needle.as_ref().is_none_or(|n| {
                    ["id", "label", "keywords"].iter().any(|key| {
                        row.get(*key)
                            .map(|v| v.to_string().to_lowercase().contains(n))
                            .unwrap_or(false)
                    })
                })
                && (!enabled_only || row.get("enabled").and_then(Value::as_bool).unwrap_or(true))
        })
        .map(|row| {
            if compact {
                let mut slim =
                    json!({"id": row["id"], "label": row["label"], "enabled": row["enabled"]});
                for key in ["blockedBy", "reason", "instead"] {
                    if let Some(value) = row.get(key) {
                        slim[key] = value.clone();
                    }
                }
                slim
            } else {
                row
            }
        })
        .collect();
    Value::Array(rows)
}

fn error_reply(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// A `tools/call` result with one text block.
fn text_result(value: &Value, is_error: bool) -> Value {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

/// A `tools/call` result with one PNG.
fn image_result(png: &[u8]) -> Value {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    json!({"content": [{"type": "image", "data": data, "mimeType": "image/png"}], "isError": false})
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
                &json!({"command": "file.placeEmbedded", "params": {"path": "/etc/hosts"}})
            )
            .is_some()
        );
        assert!(
            refusal(
                "engine.execute",
                &json!({"command": "layer.setOpacity", "params": {"opacity": 50}})
            )
            .is_none()
        );
        for method in REFUSED_METHODS {
            assert!(refusal(method, &json!({})).is_some(), "{method}");
        }
        assert!(refusal("jobs.list", &json!({})).is_none());
        assert!(refusal("ui.render", &json!({"path": "/tmp/x.png"})).is_some());
        // A `path` that is an object id is not a file.
        assert!(
            refusal(
                "engine.execute",
                &json!({"command": "layer.setOpacity", "params": {"path": 12}})
            )
            .is_none()
        );
    }

    #[test]
    fn every_refused_tool_is_listed() {
        let listed: Vec<String> = tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        for name in NOT_FOR_AGENTS {
            assert!(
                listed.iter().any(|l| l == name),
                "{name} is not a listed tool"
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod export_tests {
    use super::*;

    const WRITES_A_FILE: &[&str] = &[
        "file.export.exportAs",
        "file.export.quickExportAsPng",
        "file.saveAs",
        "layer.exportAs",
        "layer.quickExportAsPng",
    ];

    #[test]
    fn command_list_marks_each_command_that_writes_a_file() {
        let mut rows: Vec<Value> = WRITES_A_FILE
            .iter()
            .map(|id| json!({"id": id, "label": id, "enabled": true}))
            .collect();
        rows.push(json!({"id": "layer.setOpacity", "label": "Opacity", "enabled": true}));
        let list: ListParams = serde_json::from_value(json!({"compact": true})).unwrap();
        let listed = list_commands(Value::Array(rows.clone()), &list);
        let listed = listed.as_array().unwrap();
        assert_eq!(listed.len(), rows.len());
        for row in listed.iter().filter(|r| r["id"] != "layer.setOpacity") {
            assert_eq!(row["enabled"], false, "{row}");
            assert_eq!(row["blockedBy"], "margin", "{row}");
            assert_eq!(row["instead"], "export_document", "{row}");
        }
        let list: ListParams =
            serde_json::from_value(json!({"compact": true, "enabled_only": true})).unwrap();
        let listed = list_commands(Value::Array(rows), &list);
        let ids: Vec<&str> = listed
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["id"].as_str())
            .collect();
        assert_eq!(ids, ["layer.setOpacity"]);
    }

    #[test]
    fn a_file_writing_command_is_refused_with_margins_export_sentence() {
        for id in WRITES_A_FILE {
            let why = refusal("engine.execute", &json!({"command": id, "params": {}})).unwrap();
            assert_eq!(why, export_refusal());
        }
        let other = refusal("engine.execute", &json!({"command": "file.close"})).unwrap();
        assert!(!other.contains("export_document"), "{other}");
    }
}
