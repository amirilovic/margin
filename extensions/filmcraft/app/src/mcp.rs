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
//! - refuses the tools that open files, take a path or drive the window. `tools.json` marks them
//!   `"agent": false`, so Margin's agent never sees them. The refusal is for any other caller.
//! - answers `media_import` for Margin alone. Margin's `import_files` calls it with paths it has
//!   already checked, and `tools.json` marks it `"agent": false`, so the agent cannot reach it.
//!   It imports each path on its own, so one bad file does not stop the rest, and the whole call
//!   is one undo step. It does not go through the path refusal below: it takes paths by design.
//! - refuses under every tool a command the app's embedded mode refuses
//!   (`filmcraft_ui_egui::embedded`) and any call that names a file on disk. JSON-RPC batches are
//!   refused, so every call goes through these checks.
//! - refuses the commands that import (`file.import`, `file.importImageSequence`,
//!   `file.importFromMediaBrowser`, `edit.pasteMedia`, `media.relink`) and sends the agent to
//!   Margin's `import_files`. `command_list` shows them, marked as blocked by Margin.
//! - refuses the commands that export (`mode.export`, `file.exportMedia`, `file.exportFrame` and
//!   `export.*`) and sends the agent to Margin's `export_document`. The app's embedded mode allows
//!   them, so the person's Export button and File > Export keep working. `command_list` shows
//!   them, marked as blocked by Margin.

use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::control::{ControlRequest, Outcome, handle};
use margin_editor::commands::{Blocking, export_refusal, import_refusal, mark_blocked};
use serde_json::{Value, json};

/// The tool Margin's `import_files` calls. It is not for agents: `tools.json` marks it
/// `"agent": false`.
pub const IMPORT_TOOL: &str = "media_import";

/// Tools the agent must not call: Margin's `import_files` calls the first, and the others open
/// files, take a path or drive the window. This host refuses all of them for any caller except
/// Margin's import.
pub const NOT_FOR_AGENTS: &[&str] = &[
    IMPORT_TOOL,
    "ui_inspect",
    "ui_elements",
    "ui_click",
    "ui_drag",
    "ui_key",
    "ui_type",
    "ui_screenshot",
    "ui_control",
];

/// The commands that bring files into the project, which Margin does for the agent
/// (`import_files`). The first three take paths or open a panel, `edit.pasteMedia` reads the
/// clipboard's files and `media.relink` points an item at another file.
pub const IMPORT_COMMANDS: &[&str] = &[
    "file.import",
    "file.importImageSequence",
    "file.importFromMediaBrowser",
    "edit.pasteMedia",
    "media.relink",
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
            "List commands (id, label, menu path, parameter doc, enabled now). Pass {\"filter\": text} for the ones whose id or label contains it, {\"enabled_only\": true} for the ones that can run now. Commands that open, save, import or export files are listed as blocked (`enabled: false`, `blockedBy: \"margin\"`), with `instead: \"export_document\"` for the exports and `instead: \"import_files\"` for the imports; `enabled_only` leaves them out.",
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
    tools.push(tool(
        IMPORT_TOOL,
        "Not for agents: Margin's import_files calls it with paths it has checked. Imports each file \
         as a project item and answers {items: [{path, id, name, kind}], failed: [{path, reason}]}. \
         `into` is a bin id (integer), a bin name or the name of a new top-level bin. One undo step.",
        json!({"type": "object", "properties": {
            "paths": {"type": "array", "items": {"type": "string"}, "description": "Absolute paths of media files."},
            "into": {"type": ["string", "integer"], "description": "A bin id or name; a name no bin has makes a new top-level bin."}
        }, "required": ["paths"]}),
    ));
    for name in NOT_FOR_AGENTS.iter().filter(|name| **name != IMPORT_TOOL) {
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

/// Whether `id` exports a file, which Margin does for the agent (`export_document`).
pub fn is_export_command(id: &str) -> bool {
    matches!(id, "mode.export" | "file.exportMedia" | "file.exportFrame")
        || id.starts_with("export.")
}

/// How Margin treats the command `id` for the agent.
fn blocking(id: &str) -> Blocking {
    if is_export_command(id) {
        Blocking::BlockedExport
    } else if IMPORT_COMMANDS.contains(&id) {
        Blocking::BlockedImport
    } else if filmcraft_ui_egui::embedded::blocked(id) {
        Blocking::Blocked
    } else {
        Blocking::Allowed
    }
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
        if is_export_command(id) {
            return Some(export_refusal());
        }
        if IMPORT_COMMANDS.contains(&id) {
            return Some(import_refusal());
        }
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
    if name == IMPORT_TOOL {
        return media_import(app, ctx, &args).map(Output::Json);
    }
    if NOT_FOR_AGENTS.contains(&name) {
        return Err(format!(
            "{name}: not available in Margin. Margin opened this file in the tab and saves it after your turn."
        ));
    }
    match name {
        "command_list" => {
            let all = control(app, ctx, "engine.commands", json!({}))?;
            Ok(Output::Json(list_commands(
                with_blocked_ui_commands(all),
                &args,
            )))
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

/// What `into` of a `media_import` names.
enum Target {
    /// No `into`: the project's own default bin.
    Default,
    Bin(u64),
    /// A name no bin has: a new top-level bin.
    New(String),
}

fn bin_named(bin: &filmcraft_project::Bin, name: &str) -> Option<u64> {
    if bin.name == name {
        return Some(bin.id.0);
    }
    bin.children.iter().find_map(|child| match child {
        filmcraft_project::BinEntry::Bin(inner) => bin_named(inner, name),
        filmcraft_project::BinEntry::Item(_) => None,
    })
}

fn resolve_into(app: &FilmcraftApp, into: Option<&Value>) -> Result<Target, String> {
    let root = &app.session.project.root;
    match into {
        None | Some(Value::Null) => Ok(Target::Default),
        Some(Value::String(name)) if name.trim().is_empty() => {
            Err("`into` is empty: give a bin id or a name".into())
        }
        Some(Value::String(name)) => Ok(match bin_named(root, name) {
            Some(id) => Target::Bin(id),
            None => Target::New(name.clone()),
        }),
        Some(value) => {
            let id = value.as_u64().ok_or_else(|| {
                format!("`into` is {value}: give a bin id (an integer) or a bin name")
            })?;
            if root.find_bin(filmcraft_project::BinId(id)).is_some() {
                Ok(Target::Bin(id))
            } else {
                Err(format!(
                    "`into` {id} is not a bin of this project. Use a bin id from project_inspect, or a name"
                ))
            }
        }
    }
}

/// The reason an import of `path` failed, without the `<path>: ` the engine puts in front, once or
/// twice.
fn failure_reason(path: &str, error: &str) -> String {
    let mut reason = error.trim();
    while let Some(rest) = reason
        .strip_prefix(path)
        .and_then(|rest| rest.strip_prefix(':'))
    {
        reason = rest.trim();
    }
    reason.to_string()
}

/// `media_import { paths, into? }`: Margin's `import_files` calls it with paths it has checked.
/// Each path is imported on its own, so a missing file or one FilmCraft cannot read lands in
/// `failed` and the rest still come in. The new bin, if `into` names none, and every item are one
/// undo step. Nothing is copied, transcoded or proxied: the tab switches the project's ingest off
/// when it opens (`FilmcraftEditor::keep_ingest_off`).
fn media_import(
    app: &mut FilmcraftApp,
    ctx: &egui::Context,
    args: &Value,
) -> Result<Value, String> {
    let paths: Vec<String> = args
        .get("paths")
        .and_then(Value::as_array)
        .ok_or("media_import needs `paths`: an array of file paths")?
        .iter()
        .map(|path| {
            path.as_str()
                .map(str::to_string)
                .ok_or_else(|| format!("`paths` holds {path}: every path is a string"))
        })
        .collect::<Result<_, _>>()?;
    if paths.is_empty() {
        return Err("media_import needs at least one path".into());
    }
    let into = resolve_into(app, args.get("into"))?;
    let mut items = Vec::new();
    let mut failed = Vec::new();
    let done = app.session.edit_group("Import", |session| {
        let bin = match &into {
            Target::Default => None,
            Target::Bin(id) => Some(*id),
            Target::New(name) => session
                .execute("file.newBin", json!({"name": name}))?["bin"]
                .as_u64(),
        };
        for path in &paths {
            if !filmcraft_media::is_importable(std::path::Path::new(path)) {
                failed.push(json!({
                    "path": path,
                    "reason": "FilmCraft imports video, audio and still image files, and this is not one of those",
                }));
                continue;
            }
            let mut params = json!({"paths": [path]});
            if let Some(bin) = bin {
                params["bin"] = json!(bin);
            }
            match session.execute("file.import", params) {
                Ok(done) => {
                    let ids: Vec<u64> = done["items"]
                        .as_array()
                        .map(|ids| ids.iter().filter_map(Value::as_u64).collect())
                        .unwrap_or_default();
                    if ids.is_empty() {
                        let why = done["errors"]
                            .as_array()
                            .and_then(|errors| errors.first())
                            .and_then(Value::as_str)
                            .map_or_else(|| "nothing was imported".to_string(), str::to_string);
                        failed.push(json!({"path": path, "reason": failure_reason(path, &why)}));
                    }
                    for id in ids {
                        let item = session.project.item(filmcraft_project::ItemId(id));
                        items.push(json!({
                            "path": path,
                            "id": id,
                            "name": item.map(|item| item.name.clone()),
                            "kind": item.map(|item| item.type_label()),
                        }));
                    }
                }
                Err(error) => {
                    failed.push(json!({
                        "path": path,
                        "reason": failure_reason(path, &error.to_string()),
                    }));
                }
            }
        }
        Ok(())
    });
    ctx.request_repaint();
    done.map_err(|error| error.to_string())?;
    Ok(json!({"items": items, "failed": failed}))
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

/// The engine's commands and the app's own commands that Margin blocks for the agent, such as
/// `mode.export` and `app.quit`. The engine does not list those, and the agent should see what it
/// cannot run. The app's other commands stay out of the list, as they always have.
fn with_blocked_ui_commands(all: Value) -> Value {
    let mut rows = all.as_array().cloned().unwrap_or_default();
    for command in filmcraft_ui_egui::menus::external_commands() {
        if blocking(&command.id) == Blocking::Allowed
            || rows.iter().any(|row| row["id"] == command.id.as_str())
        {
            continue;
        }
        rows.push(json!({
            "id": command.id,
            "label": command.label,
            "menu": command.menu,
            "enabled": true,
        }));
    }
    Value::Array(rows)
}

/// The commands that match `filter` and `enabled_only`. The ones Margin blocks stay in the list,
/// marked as blocked, unless `enabled_only` drops them.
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
    let rows: Vec<Value> = all
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| {
            let id = row["id"].as_str().unwrap_or_default();
            let label = row["label"].as_str().unwrap_or_default();
            filter.is_empty()
                || id.to_ascii_lowercase().contains(&filter)
                || label.to_ascii_lowercase().contains(&filter)
        })
        .collect();
    let rows = mark_blocked(rows, blocking, enabled_only);
    Value::Array(
        rows.into_iter()
            .filter(|row| !enabled_only || row["enabled"].as_bool() == Some(true))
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn rows() -> Value {
        json!([
            {"id": "timeline.razor", "label": "Razor", "enabled": true},
            {"id": "edit.undo", "label": "Undo", "enabled": false},
            {"id": "mode.export", "label": "Export", "enabled": true},
            {"id": "file.exportMedia", "label": "Export Media", "enabled": true},
            {"id": "file.exportFrame", "label": "Export Frame", "enabled": true},
            {"id": "export.quick", "label": "Quick Export", "enabled": true},
            {"id": "export.queue.add", "label": "Add to Queue", "enabled": true},
            {"id": "file.open", "label": "Open", "enabled": true},
            {"id": "file.import", "label": "Import…", "enabled": true},
            {"id": "file.importImageSequence", "label": "Import Image Sequence…", "enabled": true},
            {"id": "file.importFromMediaBrowser", "label": "Import from Media Browser", "enabled": true},
            {"id": "edit.pasteMedia", "label": "Paste Media", "enabled": true},
            {"id": "media.relink", "label": "Relink", "enabled": true},
            {"id": "mode.edit", "label": "Edit", "enabled": true},
        ])
    }

    fn row<'a>(list: &'a Value, id: &str) -> &'a Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} is not listed"))
    }

    #[test]
    fn the_export_commands_are_listed_as_blocked_by_margin() {
        let list = list_commands(rows(), &json!({}));
        for id in [
            "mode.export",
            "file.exportMedia",
            "file.exportFrame",
            "export.quick",
            "export.queue.add",
        ] {
            let row = row(&list, id);
            assert_eq!(row["enabled"], false, "{id}");
            assert_eq!(row["blockedBy"], "margin", "{id}");
            assert_eq!(row["instead"], "export_document", "{id}");
            let reason = row["reason"].as_str().unwrap();
            assert!(reason.contains("export_document"), "{id}: {reason}");
        }
    }

    #[test]
    fn the_import_commands_are_listed_as_blocked_by_margin_with_import_files_instead() {
        let list = list_commands(rows(), &json!({}));
        for id in IMPORT_COMMANDS {
            let row = row(&list, id);
            assert_eq!(row["enabled"], false, "{id}");
            assert_eq!(row["blockedBy"], "margin", "{id}");
            assert_eq!(row["instead"], "import_files", "{id}");
            assert_eq!(row["reason"], import_refusal(), "{id}");
            assert!(row["reason"].as_str().unwrap().contains("import_files"));
        }
        let none = list_commands(rows(), &json!({"enabled_only": true}));
        for id in IMPORT_COMMANDS {
            assert!(
                none.as_array().unwrap().iter().all(|row| row["id"] != *id),
                "{id}"
            );
        }
    }

    #[test]
    fn running_an_import_command_is_refused_with_the_import_sentence_with_or_without_paths() {
        for id in IMPORT_COMMANDS {
            for params in [
                json!({}),
                json!({"paths": ["/tmp/a.mp4"]}),
                json!({"path": "/tmp/a.mp4"}),
            ] {
                for method in ["engine.execute", "ui.menu.invoke"] {
                    let why = refusal(method, &json!({"command": id, "params": params})).unwrap();
                    assert_eq!(why, import_refusal(), "{method} {id} {params}");
                }
            }
        }
    }

    #[test]
    fn another_command_with_a_path_keeps_the_file_rule() {
        let why = refusal(
            "engine.execute",
            &json!({"command": "captions.import", "params": {"path": "/tmp/a.srt"}}),
        )
        .unwrap();
        assert_ne!(why, import_refusal());
        assert!(why.contains("by path"), "{why}");
    }

    #[test]
    fn media_import_has_a_schema_and_is_not_for_agents() {
        let listed = tools();
        let tool = listed.iter().find(|t| t["name"] == IMPORT_TOOL).unwrap();
        assert_eq!(tool["inputSchema"]["required"], json!(["paths"]));
        assert!(tool["inputSchema"]["properties"]["into"].is_object());
        assert!(
            tool["description"]
                .as_str()
                .unwrap()
                .contains("import_files")
        );
        assert!(NOT_FOR_AGENTS.contains(&IMPORT_TOOL));
        assert_eq!(
            listed.iter().filter(|t| t["name"] == IMPORT_TOOL).count(),
            1
        );
    }

    #[test]
    fn another_blocked_command_is_marked_without_a_replacement_and_the_rest_are_untouched() {
        let list = list_commands(rows(), &json!({}));
        let open = row(&list, "file.open");
        assert_eq!(open["blockedBy"], "margin");
        assert_eq!(open["enabled"], false);
        assert!(open.get("instead").is_none());
        for id in ["timeline.razor", "edit.undo", "mode.edit"] {
            assert!(row(&list, id).get("blockedBy").is_none(), "{id}");
        }
        assert_eq!(row(&list, "edit.undo")["enabled"], false);
        assert_eq!(row(&list, "timeline.razor")["enabled"], true);
    }

    #[test]
    fn enabled_only_leaves_out_the_blocked_and_the_disabled() {
        let list = list_commands(rows(), &json!({"enabled_only": true}));
        let ids: Vec<&str> = list
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["id"].as_str())
            .collect();
        assert_eq!(ids, ["timeline.razor", "mode.edit"]);
    }

    #[test]
    fn the_filter_still_finds_a_blocked_export_command() {
        let list = list_commands(rows(), &json!({"filter": "export"}));
        assert_eq!(list.as_array().unwrap().len(), 5);
    }

    #[test]
    fn a_blocked_export_command_is_refused_with_margins_export() {
        for id in [
            "mode.export",
            "file.exportMedia",
            "file.exportFrame",
            "export.quick",
            "export.queue.start",
        ] {
            for method in ["engine.execute", "ui.menu.invoke"] {
                let why = refusal(method, &json!({"command": id, "params": {}})).unwrap();
                assert_eq!(why, export_refusal(), "{method} {id}");
                for name in ["export_formats", "export_document", "File > Export"] {
                    assert!(why.contains(name), "{id}: {why}");
                }
            }
        }
    }

    #[test]
    fn an_export_command_with_a_path_names_margins_export_not_the_file_rule() {
        let why = refusal(
            "engine.execute",
            &json!({"command": "file.exportMedia", "params": {"path": "/tmp/x.mp4"}}),
        )
        .unwrap();
        assert!(why.contains("export_document"), "{why}");
    }

    #[test]
    fn an_edit_is_not_refused_and_the_person_keeps_the_export_screen() {
        assert_eq!(
            refusal(
                "engine.execute",
                &json!({"command": "timeline.razor", "params": {"seconds": 1.0}})
            ),
            None
        );
        // The agent-only set sits on top of the app's list: it does not decide for the person.
        for id in ["mode.export", "file.exportMedia", "export.quick"] {
            assert!(!filmcraft_ui_egui::embedded::blocked(id), "{id}");
        }
    }
}
