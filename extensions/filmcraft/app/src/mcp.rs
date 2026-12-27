//! MCP over Margin's control channel: FilmCraft's agent tools, answered on the editor's main
//! thread by the running app.
//!
//! FilmCraft's own MCP server (`filmcraft-automation`) is built on rmcp and tokio and talks to a
//! running window over a socket. This host keeps its tool names and descriptions and answers each
//! call by running the matching control method on the app's own session through
//! `filmcraft_ui_egui::control::handle`. A call is synchronous: the change shows in the tab, and
//! `edit.undo` takes an edit back as one step. The host:
//!
//! - drops `doc` and `index` from every call, which Margin fills in.
//! - refuses the tools that import or open files, take a path or drive the window. `tools.json`
//!   marks them `"agent": false`, so Margin's agent never sees them. The refusal is for any other
//!   caller.
//! - refuses under every tool a command the app's embedded mode refuses
//!   (`filmcraft_ui_egui::embedded`) and any call that names a file on disk. JSON-RPC batches are
//!   refused, so every call goes through these checks.

use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::{ControlRequest, Outcome, handle};
use serde_json::{Value, json};

/// Tools the agent must not call: they import files, take a path or drive the window.
pub const NOT_FOR_AGENTS: &[&str] = &[
    "media_import",
    "ui_inspect",
    "ui_elements",
    "ui_click",
    "ui_drag",
    "ui_key",
    "ui_type",
    "ui_screenshot",
    "ui_control",
];

/// Tools that only read the project.
pub const READ_ONLY: &[&str] = &[
    "doc_inspect",
    "project_inspect",
    "sequence_inspect",
    "render_preview",
    "command_list",
];

/// The longest side of a `render_preview`.
const MAX_PREVIEW_SIDE: u32 = 1600;

fn tool(name: &str, description: &str, schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": {"readOnlyHint": READ_ONLY.contains(&name)},
    })
}

fn no_params() -> Value {
    json!({"type": "object", "properties": {}})
}

/// The `tools/list` answer: the tools an agent may call, then the ones this host refuses (which
/// `tools.json` marks `"agent": false`).
pub fn tools() -> Vec<Value> {
    let step = json!({
        "type": "object",
        "properties": {
            "id": {"type": "string", "description": "Command id, e.g. `timeline.razor` or `effects.apply`."},
            "params": {"type": "object", "description": "Parameters (see `params` in `command_list`)."}
        },
        "required": ["id"]
    });
    let mut tools = vec![
        tool(
            "command_list",
            "List commands (id, label, menu path, parameter doc, enabled now). Pass {\"filter\": text} for the ones whose id or label contains it, {\"enabled_only\": true} for the ones that can run now. Commands that open, save or export files are not listed.",
            json!({"type": "object", "properties": {
                "filter": {"type": "string"},
                "enabled_only": {"type": "boolean"}
            }}),
        ),
        tool(
            "command_run",
            "Run a command by id with JSON params, e.g. {\"id\":\"timeline.razor\",\"params\":{\"seconds\":3.5}}. One edit is one undo step: run edit.undo to take it back.",
            step.clone(),
        ),
        tool(
            "command_batch",
            "Run several commands in order: {steps: [{id, params?}], stop_on_error?: true}. Returns {completed, failed, results: [{ok, result | error}]}; each edit is its own undo step.",
            json!({"type": "object", "properties": {
                "steps": {"type": "array", "items": step},
                "stop_on_error": {"type": "boolean"}
            }, "required": ["steps"]}),
        ),
        tool(
            "doc_inspect",
            "The project as JSON: the tree (as project_inspect) plus the active sequence (as sequence_inspect; null when there is none).",
            no_params(),
        ),
        tool(
            "project_inspect",
            "Project tree (bins and items with ids, types, durations), active sequence, source clip.",
            no_params(),
        ),
        tool(
            "sequence_inspect",
            "The active sequence as JSON: settings, tracks, clips (ids, start and duration in ticks and frames, effects), transitions, markers, in and out, playhead, selection. 254016000000 ticks is 1 second.",
            no_params(),
        ),
        tool(
            "render_preview",
            "The active sequence's frame at the playhead as a PNG (longest side `max_side`, default 960, at most 1600).",
            json!({"type": "object", "properties": {"max_side": {"type": "integer"}}}),
        ),
    ];
    for name in NOT_FOR_AGENTS {
        tools.push(tool(
            name,
            "Not available in Margin: Margin owns the file and its window.",
            no_params(),
        ));
    }
    tools
}

/// What a tool call produced.
enum Output {
    Json(Value),
    Png(Vec<u8>),
}

/// The reason a control method with `params` is refused, or `None` when it may run.
pub fn refusal(method: &str, params: &Value) -> Option<String> {
    if filmcraft_ui_egui::embedded::blocked_method(method) {
        return Some(format!(
            "{method}: not available in Margin. Margin owns the window."
        ));
    }
    if matches!(method, "engine.execute" | "ui.menu.invoke") {
        let id = params
            .get("command")
            .or_else(|| params.get("id"))
            .and_then(Value::as_str)?;
        let inner = params.get("params").unwrap_or(&Value::Null);
        if filmcraft_ui_egui::embedded::blocked_call(id, inner) {
            return Some(format!(
                "{id}: Margin owns the file and saves it after your turn, so commands that open, save, close, create or export projects, or that read or write a file by path, are not available."
            ));
        }
    }
    None
}

#[derive(Default)]
pub struct McpHost;

impl McpHost {
    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(
        &mut self,
        app: &mut FilmcraftApp,
        ctx: &egui::Context,
        mut message: Value,
    ) -> Option<Value> {
        if message.is_array() {
            return Some(error_reply(
                &Value::Null,
                -32600,
                "batches are not supported: send one request at a time",
            ));
        }
        let method = message.get("method").and_then(Value::as_str)?.to_string();
        let id = message.get("id").cloned()?;
        let result = match method.as_str() {
            "initialize" => {
                let version = message
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-06-18");
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "filmcraft", "version": env!("CARGO_PKG_VERSION")},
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
                ctx.request_repaint();
                match call_tool(app, ctx, &name, args) {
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
}

fn call_tool(
    app: &mut FilmcraftApp,
    ctx: &egui::Context,
    name: &str,
    args: Value,
) -> Result<Output, String> {
    if NOT_FOR_AGENTS.contains(&name) {
        return Err(format!(
            "{name}: not available in Margin. Margin opened this file in the tab and saves it after your turn."
        ));
    }
    match name {
        "command_list" => {
            let all = control(app, ctx, "engine.commands", json!({}))?;
            Ok(Output::Json(list_commands(all, &args)))
        }
        "command_run" => {
            let id = args
                .get("id")
                .and_then(Value::as_str)
                .ok_or("command_run needs `id`")?
                .to_string();
            let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
            run_step(app, ctx, &id, params).map(Output::Json)
        }
        "command_batch" => Ok(Output::Json(batch(app, ctx, &args)?)),
        "doc_inspect" => {
            let project = run_step(app, ctx, "project.inspect", json!({}))?;
            let sequence = run_step(app, ctx, "sequence.inspect", json!({})).unwrap_or(Value::Null);
            Ok(Output::Json(
                json!({"project": project, "sequence": sequence}),
            ))
        }
        "project_inspect" => run_step(app, ctx, "project.inspect", json!({})).map(Output::Json),
        "sequence_inspect" => run_step(app, ctx, "sequence.inspect", json!({})).map(Output::Json),
        "render_preview" => {
            let side = args
                .get("max_side")
                .and_then(Value::as_u64)
                .map_or(960, |v| u32::try_from(v).unwrap_or(MAX_PREVIEW_SIDE))
                .clamp(16, MAX_PREVIEW_SIDE);
            render(app, side).map(Output::Png)
        }
        other => Err(format!("unknown tool `{other}`")),
    }
}

/// Runs one command through the refusal checks and the app's own command entry.
fn run_step(
    app: &mut FilmcraftApp,
    ctx: &egui::Context,
    id: &str,
    params: Value,
) -> Result<Value, String> {
    let call = json!({"command": id, "params": params});
    if let Some(why) = refusal("engine.execute", &call) {
        return Err(why);
    }
    control(app, ctx, "engine.execute", call)
}

fn batch(app: &mut FilmcraftApp, ctx: &egui::Context, args: &Value) -> Result<Value, String> {
    let steps = args
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("command_batch needs `steps`")?;
    let stop = args
        .get("stop_on_error")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let (mut completed, mut failed, mut results) = (0u32, 0u32, Vec::new());
    for step in steps {
        let id = step.get("id").and_then(Value::as_str).unwrap_or_default();
        let params = step.get("params").cloned().unwrap_or_else(|| json!({}));
        match run_step(app, ctx, id, params) {
            Ok(result) => {
                completed += 1;
                results.push(json!({"ok": true, "result": result}));
            }
            Err(error) => {
                failed += 1;
                results.push(json!({"ok": false, "error": error}));
                if stop {
                    break;
                }
            }
        }
    }
    Ok(json!({"completed": completed, "failed": failed, "results": results}))
}

/// The commands that match `filter` and `enabled_only`, without the ones the app refuses.
fn list_commands(all: Value, args: &Value) -> Value {
    let filter = args
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let enabled_only = args
        .get("enabled_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let rows = all.as_array().cloned().unwrap_or_default();
    Value::Array(
        rows.into_iter()
            .filter(|row| {
                let id = row["id"].as_str().unwrap_or_default();
                let label = row["label"].as_str().unwrap_or_default();
                let wanted = filter.is_empty()
                    || id.to_ascii_lowercase().contains(&filter)
                    || label.to_ascii_lowercase().contains(&filter);
                wanted
                    && !filmcraft_ui_egui::embedded::blocked(id)
                    && (!enabled_only || row["enabled"].as_bool() == Some(true))
            })
            .collect(),
    )
}

/// The active sequence's frame at the playhead as a PNG whose longest side is at most `side`.
fn render(app: &FilmcraftApp, side: u32) -> Result<Vec<u8>, String> {
    let (width, height) = app
        .session
        .active_sequence()
        .map(|q| (q.settings.width, q.settings.height))
        .ok_or("no sequence is open")?;
    let longest = width.max(height).max(1) as f32;
    let scale = (side as f32 / longest).min(1.0);
    let image = app
        .session
        .try_render_program_at(scale, app.session.playhead())
        .map_err(|e| e.to_string())?;
    let (w, h) = (image.w as u32, image.h as u32);
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&image.over_black_rgba8())
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(png)
}

/// Runs a control-channel request against `app` and returns its `result`, or an error text.
pub fn control(
    app: &mut FilmcraftApp,
    ctx: &egui::Context,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let (request, _reply) = ControlRequest::new(method, params);
    match handle(app, ctx, &request) {
        Outcome::Done(value) => {
            if value["ok"].as_bool() == Some(true) {
                Ok(value["result"].clone())
            } else {
                Err(value["error"].as_str().unwrap_or("failed").to_string())
            }
        }
        Outcome::Retry(why) => Err(format!("retry: {why}")),
        Outcome::AfterInput => Ok(Value::Null),
        Outcome::Screenshot { .. } => Err("screenshots are not served here".into()),
    }
}

fn text_result(value: &Value, is_error: bool) -> Value {
    let text = match value {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn image_result(png: &[u8]) -> Value {
    use base64::Engine as _;
    json!({
        "content": [{
            "type": "image",
            "data": base64::engine::general_purpose::STANDARD.encode(png),
            "mimeType": "image/png",
        }],
        "isError": false,
    })
}

fn error_reply(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}
