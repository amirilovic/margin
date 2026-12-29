//! The chat's export tools: `export_formats` and `export_document`, added to the tab's editor
//! tools when its editor declares export formats. They call the export service, so a chat export
//! is the same code as the menu's and the CLI's.
//!
//! Both tools carry `"agent": true`, because the name filter hides every tool with `export` in its
//! name otherwise, and `readOnlyHint: true`, because Margin saves the document and records a
//! history step after a turn that used a tool without it. An export changes neither the document
//! nor its file.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use margin_agent::tools::{EditorTools, ToolError};
use serde_json::{Value, json};

use super::surface::SurfaceProducer;
use super::text::{TextProducer, TextSource, Themes};
use super::{EXPORT_TIMEOUT, ErrorKind, Producer, export};
use crate::extensions::agent::DocLink;
use crate::extensions::manifest::{ExportFormat, ExportOption, ExportOptionKind};

/// Makes the producer of one export. The argument is the document's file, `None` while the tab
/// is an untitled draft.
pub type ProducerFactory = Arc<dyn Fn(Option<PathBuf>) -> Option<Box<dyn Producer>> + Send + Sync>;

/// The tool that lists the formats.
pub const EXPORT_FORMATS: &str = "export_formats";
/// The tool that exports.
pub const EXPORT_DOCUMENT: &str = "export_document";

/// An editor's tools plus the two export tools.
pub struct ExportTools {
    inner: Arc<dyn EditorTools>,
    formats: Vec<ExportFormat>,
    producer: ProducerFactory,
    /// The tab's file.
    document: PathBuf,
    /// Set while the tab is an untitled draft, which has no folder to resolve a relative path in.
    untitled: Arc<AtomicBool>,
}

impl ExportTools {
    pub fn new(
        inner: Arc<dyn EditorTools>,
        formats: Vec<ExportFormat>,
        producer: ProducerFactory,
        document: PathBuf,
        untitled: Arc<AtomicBool>,
    ) -> Self {
        Self {
            inner,
            formats,
            producer,
            document,
            untitled,
        }
    }

    fn list(&self) -> Value {
        Value::Array(
            self.formats
                .iter()
                .map(|f| {
                    let mut row = json!({"id": f.id, "label": f.label, "extension": f.extension});
                    // A format without options lists none, as before.
                    if !f.options.is_empty() {
                        row["options"] = options_json(&f.options);
                    }
                    row
                })
                .collect(),
        )
    }

    /// Where `path` points: itself when absolute, else in the document's folder.
    fn target(&self, path: &str) -> Result<PathBuf, ToolError> {
        if path.trim().is_empty() {
            return Err(ToolError::new(
                "export_document needs a `path`: where to write the file.",
            ));
        }
        let path = Path::new(path);
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        if self.untitled.load(Ordering::SeqCst) {
            return Err(ToolError::new(
                "bad_path: this document is untitled and has no folder, so `path` must be absolute.",
            ));
        }
        let folder = self.document.parent().unwrap_or(Path::new("."));
        Ok(folder.join(path))
    }

    fn export_document(&self, args: &Value) -> Result<Value, ToolError> {
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        let Some(format) = text("format") else {
            return Err(ToolError::new(
                "export_document needs a `format`: an id from export_formats.",
            ));
        };
        let target = self.target(text("path").unwrap_or_default())?;
        let overwrite = args
            .get("overwrite")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let options = match args.get("options") {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(ToolError::new(
                    "not_supported: `options` must be an object of option ids and values.",
                ));
            }
        };
        let document = (!self.untitled.load(Ordering::SeqCst)).then(|| self.document.clone());
        let Some(producer) = (self.producer)(document) else {
            return Err(ToolError::new(
                "not_running: the document's exporter is not available.",
            ));
        };
        match export(
            producer.as_ref(),
            format,
            &options,
            &target,
            overwrite,
            EXPORT_TIMEOUT,
        ) {
            Ok(done) => {
                Ok(json!({"path": done.path, "bytes": done.bytes, "warnings": done.warnings}))
            }
            Err(error) => {
                let hint = if error.kind == ErrorKind::FileExists {
                    " Pass `overwrite: true` to replace it."
                } else {
                    ""
                };
                Err(ToolError::new(format!(
                    "{}: {}{hint}",
                    error.kind.code(),
                    error.message
                )))
            }
        }
    }
}

/// The options of a format as the agent reads them: id, type, label, default, and the limits or
/// choices the type has.
pub fn options_json(options: &[ExportOption]) -> Value {
    Value::Array(
        options
            .iter()
            .map(|o| {
                let mut row = json!({
                    "id": o.id,
                    "type": o.kind.name(),
                    "label": o.label,
                    "default": o.default,
                });
                if let Some(description) = &o.description {
                    row["description"] = json!(description);
                }
                match &o.kind {
                    ExportOptionKind::Boolean => {}
                    ExportOptionKind::Integer { min, max } => {
                        if let Some(min) = min {
                            row["min"] = json!(min);
                        }
                        if let Some(max) = max {
                            row["max"] = json!(max);
                        }
                    }
                    ExportOptionKind::Number { min, max } => {
                        if let Some(min) = min {
                            row["min"] = json!(min);
                        }
                        if let Some(max) = max {
                            row["max"] = json!(max);
                        }
                    }
                    ExportOptionKind::Choice { choices } => row["choices"] = json!(choices),
                }
                row
            })
            .collect(),
    )
}

fn tool_definitions() -> [Value; 2] {
    [
        json!({
            "name": EXPORT_FORMATS,
            "description": "List the formats this document can be exported to, each with an id, a \
                label and the file extension of the result. A format may list `options`, each with an id, \
                a type, a label and a default. Use it before export_document.",
            "inputSchema": {"type": "object", "properties": {}},
            "annotations": {"readOnlyHint": true},
            "agent": true,
        }),
        json!({
            "name": EXPORT_DOCUMENT,
            "description": "Export the document, with its unsaved changes, to a new file in one \
                of the formats from export_formats, for sharing or publishing. It changes neither \
                the document nor its own file. Returns the absolute path of the file, its size in \
                `bytes` and `warnings`, sentences about what could not be exported faithfully. Pass every \
                warning on to the person in your answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "format": {"type": "string", "description": "A format id from export_formats"},
                    "path": {
                        "type": "string",
                        "description": "Where to write the file. A relative path is in the \
                            document's folder; an untitled document needs an absolute path."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Replace the file when it exists. Default false."
                    },
                    "options": {
                        "type": "object",
                        "description": "Values for the options the format lists in export_formats, \
                            by option id. An option left out has its default."
                    }
                },
                "required": ["format", "path"]
            },
            "annotations": {"readOnlyHint": true},
            "agent": true,
        }),
    ]
}

impl EditorTools for ExportTools {
    fn tools(&self) -> Vec<Value> {
        let mut tools = self.inner.tools();
        tools.extend(tool_definitions());
        tools
    }

    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        match name {
            EXPORT_FORMATS => Ok(self.list()),
            EXPORT_DOCUMENT => self.export_document(&args),
            _ => self.inner.call(name, args),
        }
    }
}

/// `tools` with the export tools added when `editor` declares formats, else `tools` itself.
pub fn wrap(
    tools: Arc<dyn EditorTools>,
    editor: &crate::extensions::manifest::FileEditor,
    link: &DocLink,
    document: &Path,
    untitled: &Arc<AtomicBool>,
) -> Arc<dyn EditorTools> {
    if editor.exports.is_empty() {
        return tools;
    }
    let formats = editor.exports.clone();
    let link = link.clone();
    let producer: ProducerFactory = {
        let formats = formats.clone();
        Arc::new(move |document| {
            // The factory runs on the agent's own thread, so a tab whose editor is still
            // opening its document can be waited for.
            link.wait_running(crate::extensions::agent::START_WAIT);
            Some(Box::new(SurfaceProducer::new(
                formats.clone(),
                link.clone(),
                document,
            )))
        })
    };
    Arc::new(ExportTools::new(
        tools,
        formats,
        producer,
        document.to_path_buf(),
        untitled.clone(),
    ))
}

/// `tools` with the export tools added for a text tab whose `editor` declares formats and has an
/// exporter module, else `tools` itself. `text` reads the tab's text when an export starts, so
/// the file holds the unsaved changes. `themes` are the themes and `imports` as the chat opened.
#[allow(clippy::too_many_arguments)]
pub fn wrap_text(
    tools: Arc<dyn EditorTools>,
    editor: &crate::extensions::manifest::FileEditor,
    name: &str,
    document: &Path,
    untitled: &Arc<AtomicBool>,
    text: TextSource,
    themes: Themes,
    imports: Option<Arc<crate::component::imports::Imports>>,
) -> Arc<dyn EditorTools> {
    if editor.exports.is_empty() || editor.exporter.is_none() {
        return tools;
    }
    let editor = editor.clone();
    let name = name.to_string();
    let formats = editor.exports.clone();
    let producer: ProducerFactory = Arc::new(move |document| {
        TextProducer::for_editor(
            &editor,
            document,
            name.clone(),
            text.clone(),
            themes.clone(),
            imports.clone(),
        )
        .map(|p| Box::new(p) as Box<dyn Producer>)
    });
    Arc::new(ExportTools::new(
        tools,
        formats,
        producer,
        document.to_path_buf(),
        untitled.clone(),
    ))
}
