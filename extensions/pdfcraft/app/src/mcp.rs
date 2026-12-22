//! MCP over Margin's control channel: PdfCraft's own agent tools (`pdfcraft-automation`, the
//! table behind `pdfcraft-cli mcp`), run on the tab's own document.
//!
//! The tools act on an engine session. For each call the app's session is swapped into the
//! tools' [`Automation`] and taken back after (Margin's patch adds `Automation::session_mut`), so
//! the agent and the person edit one document with one undo history, and a change shows in the
//! tab at once. The wrapper:
//!
//! - fills `doc` with the tab's document id. Margin removes its own `doc` from every call, and
//!   the agent never sees the argument.
//! - refuses the tools that open, save, close, list, combine, split, export, print or sign files,
//!   or that read or write a file by path ([`hidden`]). `tools.json` marks them `"agent": false`,
//!   so Margin's agent never sees them; the refusal is for any other caller.
//! - refuses `command_run` and `command_batch` steps whose command the embedded app refuses, or
//!   whose tool is refused, and JSON-RPC batches, so every call goes through these checks.

use std::cell::RefCell;
use std::rc::Rc;

use pdfcraft_automation::{Automation, Content, ToolDef, ToolError};
use pdfcraft_ui_egui::PdfCraftApp;
use serde_json::{Map, Value, json};

/// Tools the agent must not call, by name: they open, save, close, list, combine, split, export,
/// print, sign or compare files, open another document, or reach the system's fonts, printers,
/// key stores or links.
pub const NOT_FOR_AGENTS: &[&str] = &[
    "doc_open",
    "doc_close",
    "doc_list",
    "doc_save",
    "doc_combine",
    "doc_create",
    "doc_create_multiple",
    "doc_split",
    "doc_batch",
    "doc_bates_multi",
    "doc_open_revision",
    "doc_compare",
    "doc_compare_report",
    "doc_compare_mark",
    "doc_export_data",
    "doc_import_data",
    "doc_export_images",
    "doc_export_all_images",
    "doc_export_text",
    "doc_export_office",
    "page_extract",
    "page_insert_file",
    "printers",
    "doc_print",
    "printer_options",
    "print_color_profiles",
    "measure_export",
    "link_open",
    "image_save",
    "text_font_files",
    "text_font_import",
    "sign_document",
    "sign_id_create",
    "sign_keychain_ids",
    "sign_windows_ids",
    "sign_trust",
    "accessibility_review_save",
    "accessibility_review_load",
    "ocr_recognize_files",
    "form_merge_data",
    "comments_summarize",
    "doc_rename",
    "printer_papers",
];

/// Argument names that name a file or folder on disk, when they hold text. A tool reading or
/// writing one reaches files the tab does not own. (`path` is also a bookmark's position, a list
/// of numbers, which is not a file.)
const PATH_ARGS: &[&str] = &[
    "path",
    "paths",
    "out",
    "out_dir",
    "output",
    "input",
    "inputs",
    "file",
    "files",
    "dir",
    "folder",
    "source",
    "sources",
    "image",
    "color_profile",
];

/// The arguments of `def` that name files on disk.
pub fn file_args(def: &ToolDef) -> Vec<&str> {
    let Some(properties) = def
        .input_schema
        .get("properties")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    properties
        .iter()
        .filter(|(name, schema)| PATH_ARGS.contains(&name.as_str()) && names_a_file(schema))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// Whether an argument's schema holds text: a string, or an array of strings or objects.
fn names_a_file(schema: &Value) -> bool {
    match schema.get("type").and_then(Value::as_str) {
        Some("string") => true,
        Some("array") => matches!(
            schema.pointer("/items/type").and_then(Value::as_str),
            Some("string" | "object")
        ),
        _ => false,
    }
}

/// Why the agent may not call `def`, or `None` when it may. A tool that needs a file is hidden;
/// one where a file is optional is listed without that argument ([`tools_list`]), and a call
/// that passes it anyway is refused.
pub fn hidden(def: &ToolDef) -> Option<&'static str> {
    if NOT_FOR_AGENTS.contains(&def.name) {
        return Some("opens, saves, exports, prints or lists files, or reaches the system");
    }
    let required = def.input_schema.get("required").and_then(Value::as_array);
    let needs_file = file_args(def)
        .iter()
        .any(|arg| required.is_some_and(|r| r.iter().any(|v| v.as_str() == Some(arg))));
    needs_file.then_some("reads or writes a file by path")
}

/// Whether the tool takes the document id.
fn takes_doc(def: &ToolDef) -> bool {
    def.input_schema.pointer("/properties/doc").is_some()
}

pub struct McpHost {
    app: Rc<RefCell<PdfCraftApp>>,
    ctx: egui::Context,
    tools: Automation,
}

impl McpHost {
    pub fn new(app: Rc<RefCell<PdfCraftApp>>, ctx: egui::Context) -> Self {
        Self {
            app,
            ctx,
            tools: Automation::new(),
        }
    }

    /// Answers one JSON-RPC message. Notifications get no reply.
    pub fn handle(&mut self, message: Value) -> Option<Value> {
        // A batch would pass its calls by the checks below; Margin sends one message at a time.
        if message.is_array() {
            return Some(error(
                &Value::Null,
                -32600,
                "batches are not supported: send one request at a time",
            ));
        }
        let id = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())
            .cloned()?;
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => json!({
                "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "pdfcraft-margin", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "PdfCraft edits the PDF open in this tab. Pages are 1-based; rectangles are PDF points from the top-left of the page as shown. Edits are undoable with edit_undo; Margin saves the file after your turn.",
            }),
            "ping" => json!({}),
            "tools/list" => json!({"tools": tools_list()}),
            "tools/call" => self.call(&params),
            other => return Some(error(&id, -32601, &format!("method not found: {other}"))),
        };
        Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    /// One `tools/call`: the result, or the refusal or failure as an `isError` result.
    fn call(&mut self, params: &Value) -> Value {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = params.get("arguments").cloned().unwrap_or(json!({}));
        match self.run(name, args) {
            Ok(content) => json!({"content": content.iter().map(block).collect::<Vec<_>>()}),
            Err(why) => json!({"content": [{"type": "text", "text": why}], "isError": true}),
        }
    }

    fn run(&mut self, name: &str, args: Value) -> Result<Vec<Content>, String> {
        let def = pdfcraft_automation::tools()
            .into_iter()
            .find(|t| t.name == name)
            .ok_or_else(|| format!("unknown tool {name}"))?;
        if let Some(why) = hidden(&def) {
            return Err(format!(
                "{name}: not available in Margin ({why}). Margin opened this PDF in the tab and saves it after your turn."
            ));
        }
        let mut app = self
            .app
            .try_borrow_mut()
            .map_err(|_| "PdfCraft is busy".to_string())?;
        let doc = app
            .host_document()
            .ok_or("the PDF is not open yet: it waits for its password in the tab")?;
        let mut args = match args {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            _ => return Err(format!("{name}: arguments must be an object")),
        };
        if let Some(arg) = file_args(&def)
            .into_iter()
            .find(|arg| args.get(*arg).is_some_and(|v| !v.is_null()))
        {
            return Err(format!(
                "{name}: `{arg}` names a file, and Margin gives the editor no files but the open PDF. Leave it out; Margin saves the PDF after your turn."
            ));
        }
        if takes_doc(&def) {
            args.insert("doc".into(), json!(doc.0));
        }
        if matches!(name, "command_run" | "command_batch") {
            check_steps(name, &mut args, doc.0)?;
        }
        let before = app.host_generation();
        // The tools act on the app's own session for this call.
        std::mem::swap(&mut app.session, self.tools.session_mut());
        let result = self.tools.call(name, &Value::Object(args));
        std::mem::swap(&mut app.session, self.tools.session_mut());
        if app.host_generation() != before {
            app.host_changed(&self.ctx);
        }
        result.map_err(|e| match e {
            ToolError::UnknownTool(t) => format!("unknown tool {t}"),
            ToolError::InvalidArgs(m) => format!("{name}: invalid arguments: {m}"),
            other => format!("{name}: {other}"),
        })
    }
}

/// Every tool with `readOnlyHint` and, on those the agent must not call, `"agent": false`. Tools
/// the agent may call are marked `"agent": true`, so Margin's name rules (which hide names that
/// start with `inspect` or `type`, or name a window) leave them alone.
pub fn tools_list() -> Vec<Value> {
    pdfcraft_automation::tools()
        .iter()
        .map(|t| {
            let mut schema = t.input_schema.clone();
            if hidden(t).is_none() {
                for arg in file_args(t) {
                    if let Some(properties) =
                        schema.get_mut("properties").and_then(Value::as_object_mut)
                    {
                        properties.remove(arg);
                    }
                }
            }
            let mut tool = json!({
                "name": t.name,
                "title": t.title,
                "description": t.description,
                "inputSchema": schema,
                "annotations": {
                    "title": t.title,
                    "readOnlyHint": t.read_only,
                    "destructiveHint": t.destructive,
                },
                "agent": hidden(t).is_none(),
            });
            if let Some(command) = t.command
                && let Some(object) = tool.as_object_mut()
            {
                object.insert("_meta".into(), json!({"command": command}));
            }
            tool
        })
        .collect()
}

/// Checks each step of `command_run` (`id`, `params`) or `command_batch` (`steps`): its command
/// must not be one the embedded app refuses, and the tool behind it must be one the agent may
/// call. Fills each step's `doc`.
fn check_steps(name: &str, args: &mut Map<String, Value>, doc: u64) -> Result<(), String> {
    let check = |step: &mut Map<String, Value>| -> Result<(), String> {
        let id = step
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if pdfcraft_ui_egui::embedded::blocked(&id) {
            return Err(format!(
                "{id}: Margin owns the file and saves it after your turn, so commands that open, save, close, create, print or export files are not available"
            ));
        }
        let tools = pdfcraft_automation::tools();
        let tool = tools.iter().find(|t| t.command == Some(id.as_str()));
        if let Some(why) = tool.and_then(hidden) {
            return Err(format!("{id}: not available in Margin ({why})"));
        }
        let params = step.get("params");
        if let Some(arg) = tool.into_iter().flat_map(file_args).find(|arg| {
            params
                .and_then(|p| p.get(*arg))
                .is_some_and(|v| !v.is_null())
        }) {
            return Err(format!(
                "{id}: `{arg}` names a file, and Margin gives the editor no files but the open PDF"
            ));
        }
        if tool.is_some_and(takes_doc) {
            let params = step.entry("params").or_insert_with(|| json!({}));
            if let Some(params) = params.as_object_mut() {
                params.insert("doc".into(), json!(doc));
            }
        }
        Ok(())
    };
    if name == "command_run" {
        return check(args);
    }
    let steps = args
        .get_mut("steps")
        .and_then(Value::as_array_mut)
        .ok_or("command_batch: steps must be an array")?;
    for step in steps {
        let step = step
            .as_object_mut()
            .ok_or("command_batch: each step must be an object")?;
        check(step)?;
    }
    Ok(())
}

/// One piece of a result as an MCP content block.
fn block(content: &Content) -> Value {
    match content {
        Content::Json(value) => json!({"type": "text", "text": value.to_string()}),
        Content::Png { data, .. } => {
            use base64::Engine as _;
            json!({"type": "image", "mimeType": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(data)})
        }
    }
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn def(name: &str) -> ToolDef {
        pdfcraft_automation::tools()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no tool {name}"))
    }

    #[test]
    fn hides_file_tools_and_keeps_document_tools() {
        for name in [
            "doc_open",
            "doc_save",
            "doc_combine",
            "page_extract",
            "doc_batch",
            "doc_reduce",
            "page_add_image",
        ] {
            assert!(hidden(&def(name)).is_some(), "{name}");
        }
        for name in [
            "doc_info",
            "text_extract",
            "page_move",
            "page_rotate",
            "form_fields",
            "form_fill",
            "comment_add",
            "text_edit",
            "edit_undo",
            "bookmark_rename",
            "measure_snap",
            "fill_sign_add",
        ] {
            assert_eq!(hidden(&def(name)), None, "{name}");
        }
    }

    #[test]
    fn every_listed_tool_says_whether_it_reads_only() {
        for tool in tools_list() {
            assert!(
                tool.pointer("/annotations/readOnlyHint")
                    .is_some_and(Value::is_boolean),
                "{tool}"
            );
        }
    }

    #[test]
    fn refuses_file_commands_in_steps() {
        let mut save = json!({"id": "file.save"});
        let save = save.as_object_mut().unwrap_or_else(|| panic!("object"));
        assert!(check_steps("command_run", save, 1).is_err());
        let mut batch = json!({"steps": [{"id": "page.rotate", "params": {"pages": [1], "degrees": 90}}, {"id": "export.docx"}]});
        let batch = batch.as_object_mut().unwrap_or_else(|| panic!("object"));
        assert!(check_steps("command_batch", batch, 1).is_err());
        let mut ocr = json!({"id": "ocr.recognize", "params": {"output_mode": "editable", "out": "/tmp/x.pdf"}});
        let ocr = ocr.as_object_mut().unwrap();
        assert!(check_steps("command_run", ocr, 1).is_err());
        let mut rotate = json!({"id": "page.rotate", "params": {"pages": [1], "degrees": 90}});
        let rotate = rotate.as_object_mut().unwrap_or_else(|| panic!("object"));
        assert!(check_steps("command_run", rotate, 7).is_ok());
        assert_eq!(
            rotate.get("params").and_then(|p| p.get("doc")),
            Some(&json!(7))
        );
    }
}
