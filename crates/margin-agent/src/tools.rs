//! Editor tools: the trait an open document implements so the agent can use
//! it through MCP, the filter that decides what the agent sees, and
//! [`TextDocumentTools`] for the built-in text editors.
//!
//! Tools are plain MCP tool JSON objects (`name`, `description`,
//! `inputSchema`, `annotations`, ...), the same shape as an extension's
//! `tools.json`, so extension editors can reuse the filter unchanged.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::document::TextBuffer;

/// Why a tool call failed. The message goes back to the agent as a tool error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ToolError {}

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// The open document's tools.
pub trait EditorTools: Send + Sync {
    /// MCP tool definitions as JSON objects.
    fn tools(&self) -> Vec<Value>;

    /// Call tool `name` with `args` (a JSON object). A string result is sent
    /// to the agent as text, anything else as JSON.
    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError>;
}

/// Whether a tool changes the document. Per `PROTOCOL.md`, a tool without
/// `annotations.readOnlyHint` counts as changing it.
pub fn is_read_only(tool: &Value) -> bool {
    tool.pointer("/annotations/readOnlyHint")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Argument names that identify the document. The filter fills them from the
/// session and hides them from the agent.
const DOC_ARGS: [&str; 2] = ["doc", "document"];

/// Verbs that always mean file lifecycle: the agent must not open, save or
/// export. Margin saves after each turn itself.
const LIFECYCLE_VERBS: [&str; 4] = ["open", "save", "export", "saveas"];

/// Verbs that are only hidden when they act on a whole document.
const DOCUMENT_VERBS: [&str; 4] = ["create", "new", "switch", "close"];

/// Nouns that make a [`DOCUMENT_VERBS`] tool a document-level one.
const DOCUMENT_NOUNS: [&str; 10] = [
    "document",
    "documents",
    "doc",
    "file",
    "files",
    "workbook",
    "presentation",
    "deck",
    "tab",
    "project",
];

/// Words that mean driving a window instead of the document model.
const WINDOW_WORDS: [&str; 14] = [
    "click",
    "tap",
    "keypress",
    "keystroke",
    "keyboard",
    "key",
    "keys",
    "pointer",
    "mouse",
    "hover",
    "screenshot",
    "window",
    "ui",
    "accessibility",
];

/// Verbs that drive a window when they lead a tool name.
const WINDOW_VERBS: [&str; 6] = ["press", "type", "drag", "scroll", "inspect", "focus"];

/// Why a tool is hidden from the agent, or `None` when the agent may see it.
///
/// A tool marked `"agent": false` is always hidden. A tool marked `"agent": true` is always
/// shown: the editor vouches that it edits or reads the document model, so the name rules
/// below, which would hide for example `inspect_slide` or `type_text`, do not apply. Unmarked
/// tools go through the name rules.
pub fn hidden_reason(tool: &Value) -> Option<&'static str> {
    let marked = tool
        .get("agent")
        .and_then(Value::as_bool)
        .or_else(|| tool.pointer("/_meta/agent").and_then(Value::as_bool));
    match marked {
        Some(false) => return Some("marked \"agent\": false"),
        Some(true) => return None,
        None => {}
    }
    let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
    let words = name_words(name);
    let Some(first) = words.first() else {
        return Some("has no name");
    };
    // Verbs can come first (`save_as`) or last (`document_save`).
    if words.iter().any(|w| LIFECYCLE_VERBS.contains(&w.as_str())) {
        return Some("opens, saves or exports documents");
    }
    if words.iter().any(|w| DOCUMENT_VERBS.contains(&w.as_str()))
        && words.iter().any(|w| DOCUMENT_NOUNS.contains(&w.as_str()))
    {
        return Some("creates, switches or closes documents");
    }
    if WINDOW_VERBS.contains(&first.as_str())
        || words.iter().any(|w| WINDOW_WORDS.contains(&w.as_str()))
    {
        return Some("drives a window");
    }
    None
}

/// Split a tool name into lowercase words at `_`, `-`, `.`, `/`, spaces and
/// camelCase boundaries: `exportPdf` and `export_pdf` both give `export`, `pdf`.
fn name_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c == '_' || c == '-' || c == '.' || c == '/' || c.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        prev_lower = c.is_lowercase() || c.is_ascii_digit();
        current.extend(c.to_lowercase());
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// Wraps an [`EditorTools`] with the filtering rules for one session:
///
/// - hides tools marked `"agent": false`,
/// - hides tools that open, save, export, create or switch documents, and
///   tools that drive a window,
/// - fills `doc` and `document` arguments with this session's document id and
///   drops them from the schema the agent sees.
///
/// Calls to hidden tools fail as unknown tools, and a `doc` or `document`
/// argument from the agent is always overwritten, so a session can only
/// reach its own document.
pub struct FilteredTools {
    inner: Arc<dyn EditorTools>,
    doc_id: String,
    /// Tool calls run one at a time: a read-compute-replace in one call must
    /// not interleave with another call's edit.
    calls: std::sync::Mutex<()>,
}

impl FilteredTools {
    pub fn new(inner: Arc<dyn EditorTools>, doc_id: impl Into<String>) -> Self {
        Self {
            inner,
            doc_id: doc_id.into(),
            calls: std::sync::Mutex::new(()),
        }
    }

    /// The tools as the agent sees them.
    pub fn visible_tools(&self) -> Vec<Value> {
        self.inner
            .tools()
            .into_iter()
            .filter(|tool| hidden_reason(tool).is_none())
            .map(strip_doc_args)
            .collect()
    }

    /// The visible tool named `name`, as the agent sees it.
    pub fn visible_tool(&self, name: &str) -> Option<Value> {
        self.visible_tools()
            .into_iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
    }

    /// Call a visible tool, filling the document arguments.
    pub fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        let original = self
            .inner
            .tools()
            .into_iter()
            .find(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
            .filter(|tool| hidden_reason(tool).is_none())
            .ok_or_else(|| ToolError::new(format!("unknown tool `{name}`")))?;
        let mut args = match args {
            Value::Object(map) => map,
            Value::Null => Map::new(),
            _ => return Err(ToolError::new("tool arguments must be a JSON object")),
        };
        for key in DOC_ARGS {
            args.remove(key);
        }
        for key in doc_args_of(&original) {
            args.insert(key, Value::String(self.doc_id.clone()));
        }
        let _one_at_a_time = crate::document::lock(&self.calls);
        self.inner.call(name, Value::Object(args))
    }
}

fn doc_args_of(tool: &Value) -> Vec<String> {
    tool.pointer("/inputSchema/properties")
        .and_then(Value::as_object)
        .map(|props| {
            DOC_ARGS
                .iter()
                .filter(|k| props.contains_key(**k))
                .map(|k| (*k).to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn strip_doc_args(mut tool: Value) -> Value {
    if let Some(schema) = tool.get_mut("inputSchema").and_then(Value::as_object_mut) {
        if let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) {
            for key in DOC_ARGS {
                props.remove(key);
            }
        }
        if let Some(required) = schema.get_mut("required").and_then(Value::as_array_mut) {
            required.retain(|v| !v.as_str().is_some_and(|s| DOC_ARGS.contains(&s)));
        }
    }
    tool
}

/// Tools for the built-in text editors (blocks, code, plain text).
pub struct TextDocumentTools {
    doc: Arc<dyn TextBuffer>,
    file_name: String,
}

impl TextDocumentTools {
    pub fn new(doc: Arc<dyn TextBuffer>, file_name: impl Into<String>) -> Self {
        Self {
            doc,
            file_name: file_name.into(),
        }
    }
}

pub const READ_DOCUMENT: &str = "read_document";
pub const REPLACE_TEXT: &str = "replace_text";
pub const INSERT_TEXT: &str = "insert_text";
pub const GET_SELECTION: &str = "get_selection";
pub const RENDER_PAGE: &str = "render_page";

/// The key of a tool result that is an image; the MCP server sends it as image content.
pub const IMAGE_RESULT: &str = "$margin_image";

/// The key of a tool result that is a list of MCP content blocks, at least one of them an
/// image. Text blocks are `{"type": "text", "text"}`, images `{"type": "image", "data",
/// "mimeType"}`. The MCP server sends them in this order.
pub const CONTENT_RESULT: &str = "$margin_content";

/// A tool result made of MCP content blocks.
pub fn content_result(blocks: Vec<Value>) -> Value {
    json!({ CONTENT_RESULT: blocks })
}

/// A tool result that is a PNG image.
pub fn png_result(png: &[u8]) -> Value {
    use base64::Engine as _;
    json!({ IMAGE_RESULT: {
        "mimeType": "image/png",
        "data": base64::engine::general_purpose::STANDARD.encode(png),
    }})
}

impl EditorTools for TextDocumentTools {
    fn tools(&self) -> Vec<Value> {
        let file = &self.file_name;
        let mut tools = vec![
            json!({
                "name": READ_DOCUMENT,
                "description": format!("Read the open document {file} as the person sees it in Margin, including unsaved edits. Optionally give a 1-based inclusive line range. Each line is prefixed with its number and a tab."),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "start_line": {"type": "integer", "minimum": 1, "description": "First line to read, 1-based. Default 1."},
                        "end_line": {"type": "integer", "minimum": 1, "description": "Last line to read, inclusive. Default: the last line."}
                    }
                },
                "annotations": {"title": "Read document", "readOnlyHint": true}
            }),
            json!({
                "name": REPLACE_TEXT,
                "description": format!("Replace exact text in the open document {file}. old_text must occur exactly once; include enough surrounding text to make it unique. Margin saves the document after your turn."),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "old_text": {"type": "string", "description": "The exact text to replace. Must be unique in the document."},
                        "new_text": {"type": "string", "description": "The replacement text."}
                    },
                    "required": ["old_text", "new_text"]
                },
                "annotations": {"title": "Replace text", "readOnlyHint": false, "destructiveHint": false}
            }),
            json!({
                "name": INSERT_TEXT,
                "description": format!("Insert text before a line of the open document {file}. Line is 1-based; use the line count plus one to append at the end. A newline is added after the text when it does not end with one."),
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "line": {"type": "integer", "minimum": 1, "description": "Insert before this 1-based line."},
                        "text": {"type": "string", "description": "The text to insert."}
                    },
                    "required": ["line", "text"]
                },
                "annotations": {"title": "Insert text", "readOnlyHint": false, "destructiveHint": false}
            }),
            json!({
                "name": GET_SELECTION,
                "description": format!("Get the person's current selection in {file}: the selected text and its 1-based line range, or null when nothing is selected."),
                "inputSchema": {"type": "object", "properties": {}},
                "annotations": {"title": "Get selection", "readOnlyHint": true}
            }),
        ];
        if self.doc.renders_page() {
            tools.push(json!({
                "name": RENDER_PAGE,
                "description": format!("Render {file} as Margin shows it, including unsaved edits, and return a PNG of the visible part of the page at the editor's width. Use it to check how your changes look."),
                "inputSchema": {"type": "object", "properties": {}},
                "annotations": {"title": "Render page", "readOnlyHint": true}
            }));
        }
        tools
    }

    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        match name {
            READ_DOCUMENT => {
                let text = self.doc.text();
                let start = opt_line(&args, "start_line")?.unwrap_or(1);
                let total = line_count(&text);
                let end = opt_line(&args, "end_line")?.unwrap_or(total.max(1));
                if start > end {
                    return Err(ToolError::new("start_line is after end_line"));
                }
                let mut out = String::new();
                for (i, line) in text.split_inclusive('\n').enumerate() {
                    let n = i + 1;
                    if n < start || n > end {
                        continue;
                    }
                    out.push_str(&format!("{n}\t{line}"));
                    if !line.ends_with('\n') {
                        out.push('\n');
                    }
                }
                if out.is_empty() {
                    out = format!("(no lines in range; the document has {total} lines)\n");
                }
                Ok(Value::String(out))
            }
            REPLACE_TEXT => {
                let old = str_arg(&args, "old_text")?;
                let new = str_arg(&args, "new_text")?;
                if old.is_empty() {
                    return Err(ToolError::new("old_text is empty"));
                }
                let text = self.doc.text();
                let mut matches = text.match_indices(old);
                let Some((at, _)) = matches.next() else {
                    return Err(ToolError::new(
                        "old_text was not found in the document. Read it again and copy the text exactly.",
                    ));
                };
                let count = 1 + matches.count();
                if count > 1 {
                    return Err(ToolError::new(format!(
                        "old_text occurs {count} times. Include more surrounding text so it is unique."
                    )));
                }
                self.doc
                    .replace(at..at + old.len(), new)
                    .map_err(|e| ToolError::new(e.to_string()))?;
                Ok(Value::String(format!(
                    "Replaced 1 occurrence in {}.",
                    self.file_name
                )))
            }
            INSERT_TEXT => {
                let line = opt_line(&args, "line")?
                    .ok_or_else(|| ToolError::new("missing argument `line`"))?;
                let mut insert = str_arg(&args, "text")?.to_string();
                let text = self.doc.text();
                let total = line_count(&text);
                if line > total + 1 {
                    return Err(ToolError::new(format!(
                        "line {line} is past the end; the document has {total} lines"
                    )));
                }
                let offset = line_offset(&text, line);
                // Appending after a last line without a newline: start a new line.
                if offset == text.len() && !text.is_empty() && !text.ends_with('\n') {
                    insert.insert(0, '\n');
                }
                if !insert.ends_with('\n') {
                    insert.push('\n');
                }
                self.doc
                    .replace(offset..offset, &insert)
                    .map_err(|e| ToolError::new(e.to_string()))?;
                Ok(Value::String(format!(
                    "Inserted {} line(s) before line {line} of {}.",
                    line_count(&insert),
                    self.file_name
                )))
            }
            GET_SELECTION => {
                let Some(selection) = self.doc.selection() else {
                    return Ok(Value::Null);
                };
                let text = self.doc.text();
                let range = selection.range;
                let selected = text.get(range.clone()).unwrap_or_default();
                let start_line = text
                    .get(..range.start)
                    .map_or(1, |before| before.matches('\n').count() + 1);
                let end_line = start_line + selected.trim_end_matches('\n').matches('\n').count();
                Ok(json!({
                    "text": selected,
                    "start_line": start_line,
                    "end_line": end_line,
                }))
            }
            RENDER_PAGE if self.doc.renders_page() => self
                .doc
                .render_page()
                .map(|png| png_result(&png))
                .map_err(|e| ToolError::new(format!("{e:#}"))),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

fn line_count(text: &str) -> usize {
    text.split_inclusive('\n').count()
}

/// Byte offset of the start of 1-based `line`; the text length for one past the end.
fn line_offset(text: &str, line: usize) -> usize {
    text.split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new(format!("missing string argument `{key}`")))
}

fn opt_line(args: &Value, key: &str) -> Result<Option<usize>, ToolError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| *n >= 1)
            .and_then(|n| usize::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| ToolError::new(format!("`{key}` must be an integer of at least 1"))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::document::MemoryDocument;

    fn tools(text: &str) -> (Arc<MemoryDocument>, TextDocumentTools) {
        let doc = Arc::new(MemoryDocument::new(text));
        let tools = TextDocumentTools::new(doc.clone(), "notes.md");
        (doc, tools)
    }

    #[test]
    fn read_whole_and_range() {
        let (_, t) = tools("a\nb\nc\n");
        assert_eq!(
            t.call(READ_DOCUMENT, json!({})).unwrap(),
            json!("1\ta\n2\tb\n3\tc\n")
        );
        assert_eq!(
            t.call(READ_DOCUMENT, json!({"start_line": 2, "end_line": 2}))
                .unwrap(),
            json!("2\tb\n")
        );
        assert!(t.call(READ_DOCUMENT, json!({"start_line": 0})).is_err());
    }

    #[test]
    fn replace_requires_unique_match() {
        let (doc, t) = tools("one two one\n");
        let err = t
            .call(REPLACE_TEXT, json!({"old_text": "one", "new_text": "1"}))
            .unwrap_err();
        assert!(err.0.contains("2 times"));
        assert!(
            t.call(REPLACE_TEXT, json!({"old_text": "three", "new_text": "3"}))
                .is_err()
        );
        t.call(REPLACE_TEXT, json!({"old_text": "two", "new_text": "2"}))
            .unwrap();
        assert_eq!(doc.text(), "one 2 one\n");
    }

    #[test]
    fn insert_at_line() {
        let (doc, t) = tools("# Title\nbody\n");
        t.call(INSERT_TEXT, json!({"line": 2, "text": "## Summary"}))
            .unwrap();
        assert_eq!(doc.text(), "# Title\n## Summary\nbody\n");
        t.call(INSERT_TEXT, json!({"line": 4, "text": "end\n"}))
            .unwrap();
        assert_eq!(doc.text(), "# Title\n## Summary\nbody\nend\n");
        assert!(
            t.call(INSERT_TEXT, json!({"line": 9, "text": "x"}))
                .is_err()
        );

        let (doc, t) = tools("no newline");
        t.call(INSERT_TEXT, json!({"line": 2, "text": "next"}))
            .unwrap();
        assert_eq!(doc.text(), "no newline\nnext\n");
    }

    #[test]
    fn selection() {
        let (doc, t) = tools("a\nbc\nd\n");
        assert_eq!(t.call(GET_SELECTION, json!({})).unwrap(), Value::Null);
        doc.set_selection(Some(2..7)).unwrap();
        assert_eq!(
            t.call(GET_SELECTION, json!({})).unwrap(),
            json!({"text": "bc\nd\n", "start_line": 2, "end_line": 3})
        );
    }

    /// A document whose editor shows a rendered page, as a page editor does.
    struct Page(MemoryDocument);

    impl TextBuffer for Page {
        fn text(&self) -> String {
            self.0.text()
        }
        fn replace(&self, range: std::ops::Range<usize>, text: &str) -> anyhow::Result<()> {
            self.0.replace(range, text)
        }
        fn selection(&self) -> Option<crate::Selection> {
            None
        }
        fn renders_page(&self) -> bool {
            true
        }
        fn render_page(&self) -> anyhow::Result<Vec<u8>> {
            Ok(b"\x89PNG fake".to_vec())
        }
    }

    #[test]
    fn render_page_is_offered_only_for_a_rendered_page_and_returns_an_image() {
        let (_, plain) = tools("<p>x</p>");
        assert!(plain.tools().iter().all(|t| t["name"] != RENDER_PAGE));
        assert!(plain.call(RENDER_PAGE, json!({})).is_err());

        let page = TextDocumentTools::new(
            Arc::new(Page(MemoryDocument::new("<p>x</p>"))),
            "index.html",
        );
        let tool = page
            .tools()
            .into_iter()
            .find(|t| t["name"] == RENDER_PAGE)
            .unwrap();
        assert!(is_read_only(&tool));
        let result = page.call(RENDER_PAGE, json!({})).unwrap();
        let image = &result[IMAGE_RESULT];
        assert_eq!(image["mimeType"], "image/png");
        use base64::Engine as _;
        let data = base64::engine::general_purpose::STANDARD
            .decode(image["data"].as_str().unwrap())
            .unwrap();
        assert_eq!(data, b"\x89PNG fake");
    }

    #[test]
    fn every_tool_sets_read_only_hint() {
        let (_, t) = tools("");
        for tool in t.tools() {
            assert!(tool.pointer("/annotations/readOnlyHint").is_some());
        }
        assert!(is_read_only(&t.tools()[0]));
        assert!(!is_read_only(&json!({"name": "x"})));
    }

    struct Recorder {
        tools: Vec<Value>,
        calls: std::sync::Mutex<Vec<(String, Value)>>,
    }

    impl EditorTools for Recorder {
        fn tools(&self) -> Vec<Value> {
            self.tools.clone()
        }
        fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
            crate::document::lock(&self.calls).push((name.to_string(), args));
            Ok(Value::Null)
        }
    }

    fn tool(name: &str) -> Value {
        json!({"name": name, "inputSchema": {"type": "object", "properties": {}}})
    }

    #[test]
    fn agent_mark_overrides_the_name_rules() {
        let mut shown = tool("inspect_slide");
        shown["agent"] = json!(true);
        assert_eq!(hidden_reason(&shown), None);
        let mut shown_meta = tool("type_text");
        shown_meta["_meta"] = json!({"agent": true});
        assert_eq!(hidden_reason(&shown_meta), None);
        let mut hidden = tool("set_text");
        hidden["agent"] = json!(false);
        assert_eq!(hidden_reason(&hidden), Some("marked \"agent\": false"));
        assert_eq!(
            hidden_reason(&tool("inspect_slide")),
            Some("drives a window")
        );
        assert_eq!(hidden_reason(&tool("type_text")), Some("drives a window"));
        assert_eq!(hidden_reason(&tool("set_text")), None);
    }

    #[test]
    fn filter_hides_lifecycle_window_and_agent_false() {
        let mut hidden_flag = tool("set_cell");
        hidden_flag["agent"] = json!(false);
        let names = [
            "save",
            "save_as",
            "openFile",
            "export_pdf",
            "create_document",
            "switch_document",
            "new_file",
            "click",
            "press_key",
            "window_screenshot",
            "inspect_ui",
            "mouse_move",
            "document_save",
            "file_open",
            "pdf_export",
            "workbook_save_as",
            "document_create",
        ];
        let mut list: Vec<Value> = names.iter().map(|n| tool(n)).collect();
        list.push(hidden_flag);
        let kept = [
            "set_cell",
            "create_shape",
            "insert_slide",
            "read_range",
            "switch_sheet",
            "replace_text",
        ];
        list.extend(kept.iter().map(|n| tool(n)));
        let inner = Arc::new(Recorder {
            tools: list,
            calls: Default::default(),
        });
        let filtered = FilteredTools::new(inner, "doc-1");
        let visible: Vec<String> = filtered
            .visible_tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(visible, kept);
        for name in names {
            assert!(filtered.call(name, json!({})).is_err(), "{name} callable");
        }
    }

    #[test]
    fn filter_fills_doc_args() {
        let inner = Arc::new(Recorder {
            tools: vec![json!({
                "name": "set_cell",
                "inputSchema": {
                    "type": "object",
                    "properties": {"doc": {"type": "string"}, "document": {"type": "string"}, "cell": {"type": "string"}},
                    "required": ["doc", "cell"]
                }
            })],
            calls: Default::default(),
        });
        let filtered = FilteredTools::new(inner.clone(), "doc-7");
        let seen = filtered.visible_tool("set_cell").unwrap();
        assert_eq!(
            seen["inputSchema"]["properties"],
            json!({"cell": {"type": "string"}})
        );
        assert_eq!(seen["inputSchema"]["required"], json!(["cell"]));
        // The agent cannot point the call at another document.
        filtered
            .call("set_cell", json!({"cell": "A1", "doc": "other"}))
            .unwrap();
        let calls = crate::document::lock(&inner.calls).clone();
        assert_eq!(
            calls,
            vec![(
                "set_cell".to_string(),
                json!({"cell": "A1", "doc": "doc-7", "document": "doc-7"})
            )]
        );
    }

    #[test]
    fn name_words_split() {
        assert_eq!(name_words("exportPdf"), ["export", "pdf"]);
        assert_eq!(name_words("save_as"), ["save", "as"]);
        assert_eq!(name_words("UI.inspect"), ["ui", "inspect"]);
    }

    /// Tools that remember what reached them.
    struct Recording(std::sync::Mutex<Vec<String>>);

    impl EditorTools for Recording {
        fn tools(&self) -> Vec<Value> {
            vec![
                json!({"name": "write_range", "description": "Writes.",
                    "inputSchema": {"type": "object"}}),
                json!({"name": "internal_state", "agent": false, "description": "Kept back.",
                    "inputSchema": {"type": "object"}}),
                json!({"name": "save_document", "description": "Saves.",
                    "inputSchema": {"type": "object"}}),
            ]
        }

        fn call(&self, name: &str, _args: Value) -> Result<Value, ToolError> {
            self.0.lock().unwrap().push(name.to_string());
            Ok(Value::Null)
        }
    }

    #[test]
    fn a_tool_kept_from_agents_is_not_listed_looked_up_or_called() {
        let inner = Arc::new(Recording(std::sync::Mutex::new(Vec::new())));
        let filtered = FilteredTools::new(inner.clone(), "/doc");
        let names: Vec<String> = filtered
            .visible_tools()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        assert_eq!(names, ["write_range"]);
        for hidden in ["internal_state", "save_document", "nope"] {
            assert!(filtered.visible_tool(hidden).is_none(), "{hidden}");
            let err = filtered.call(hidden, json!({})).unwrap_err();
            assert!(err.0.contains("unknown tool"), "{hidden}");
        }
        assert!(inner.0.lock().unwrap().is_empty());
        filtered.call("write_range", json!({})).unwrap();
        assert_eq!(*inner.0.lock().unwrap(), ["write_range"]);
    }
}
