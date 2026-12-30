//! The chat's `import_files` tool, added to the tab's editor tools when its editor declares
//! `imports` in the manifest.
//!
//! The agent never passes paths to the editor. Margin resolves and checks each path, asks the
//! person about files outside the document's folder, and calls the editor's own import tool
//! (marked `"agent": false`, so only this wrapper reaches it) with the absolute paths it
//! allowed.
//!
//! The tool carries `"agent": true`, because the name filter could hide it otherwise, and no
//! `readOnlyHint`, because an import changes the document: Margin saves it and records a history
//! step after a turn that used the tool.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use margin_agent::DataDir;
use margin_agent::policy::{Decision, canonical};
use margin_agent::tools::{EditorTools, ToolError};
use serde_json::{Value, json};

use super::manifest::{FileEditor, ImportSpec};

/// The tool name.
pub const IMPORT_FILES: &str = "import_files";

/// The files outside the document's folder an import wants to read.
pub struct ImportAsk {
    /// Canonical paths, in the order the agent gave them.
    pub outside: Vec<PathBuf>,
}

impl ImportAsk {
    /// What the person reads in the chat's permission prompt.
    pub fn title(&self) -> String {
        const SHOWN: usize = 5;
        let names: Vec<String> = self
            .outside
            .iter()
            .take(SHOWN)
            .map(|path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let count = self.outside.len();
        let mut names = names.join(", ");
        if count > SHOWN {
            names.push_str(&format!(" and {} more", count - SHOWN));
        }
        let noun = if count == 1 { "file" } else { "files" };
        format!("Import {count} {noun} from outside this file's folder: {names}")
    }
}

/// Asks the person. Blocks until they answer. Runs on the agent's own thread.
pub type Asker = Arc<dyn Fn(ImportAsk) -> Decision + Send + Sync>;

/// An editor's tools plus `import_files`.
pub struct ImportTools {
    inner: Arc<dyn EditorTools>,
    spec: ImportSpec,
    /// The tab's file.
    document: PathBuf,
    /// Set while the tab is an untitled draft, which has no folder to resolve a relative path in.
    untitled: Arc<AtomicBool>,
    data: DataDir,
    /// `None` when nobody can be asked.
    asker: Option<Asker>,
}

impl ImportTools {
    pub fn new(
        inner: Arc<dyn EditorTools>,
        spec: ImportSpec,
        document: PathBuf,
        untitled: Arc<AtomicBool>,
        data: DataDir,
        asker: Option<Asker>,
    ) -> Self {
        Self {
            inner,
            spec,
            document,
            untitled,
            data,
            asker,
        }
    }

    fn definition(&self) -> Value {
        let into = self.spec.into.as_deref().unwrap_or(
            "Where in the document to put the files. Its meaning depends on the editor.",
        );
        json!({
            "name": IMPORT_FILES,
            "description": "Import files from this computer into the document by path. A path is \
                absolute or relative to the document's folder. A file outside that folder needs \
                the person's OK, which Margin asks for. Margin only reads the files: it never \
                changes, moves or copies them. Returns `items`, what was imported, and `failed`, \
                each path that was not imported with the reason.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "The files to import."
                    },
                    "into": {"description": into}
                },
                "required": ["paths"]
            },
            "annotations": {"readOnlyHint": false},
            "agent": true,
        })
    }

    /// Where `path` points: itself when absolute, else in the document's folder.
    fn resolve(&self, path: &str) -> Result<PathBuf, ToolError> {
        let path = Path::new(path);
        if path.is_absolute() {
            return Ok(path.to_path_buf());
        }
        if self.untitled.load(Ordering::SeqCst) {
            return Err(ToolError::new(
                "bad_path: this document is untitled and has no folder, so every path must be absolute.",
            ));
        }
        let folder = self.document.parent().unwrap_or(Path::new("."));
        Ok(folder.join(path))
    }

    fn import(&self, args: &Value) -> Result<Value, ToolError> {
        let paths: Vec<&str> = match args.get("paths") {
            Some(Value::Array(list)) => list
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    ToolError::new("import_files: `paths` must be a list of strings.")
                })?,
            _ => {
                return Err(ToolError::new(
                    "import_files needs `paths`: a list of the files to import.",
                ));
            }
        };
        if paths.is_empty() {
            return Err(ToolError::new(
                "import_files needs at least one path in `paths`.",
            ));
        }
        let own = canonical(&self.document);
        let data = canonical(self.data.root());
        let folder = (!self.untitled.load(Ordering::SeqCst))
            .then(|| own.parent().map(Path::to_path_buf))
            .flatten();

        let mut failed: Vec<Value> = Vec::new();
        let mut allowed: Vec<PathBuf> = Vec::new();
        for given in paths {
            let fail = |reason: &str| json!({"path": given, "reason": reason});
            if given.trim().is_empty() {
                failed.push(fail("is empty"));
                continue;
            }
            let found = self.resolve(given)?;
            let real = match std::fs::canonicalize(&found) {
                Ok(real) => real,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    failed.push(fail("does not exist"));
                    continue;
                }
                Err(error) => {
                    failed.push(fail(&format!("cannot be read: {error}")));
                    continue;
                }
            };
            match std::fs::metadata(&real) {
                Ok(meta) if meta.is_dir() => {
                    failed.push(fail("is a folder, not a file"));
                    continue;
                }
                Ok(meta) if !meta.is_file() => {
                    failed.push(fail("is not a regular file"));
                    continue;
                }
                Ok(_) => {}
                Err(error) => {
                    failed.push(fail(&format!("cannot be read: {error}")));
                    continue;
                }
            }
            if real == own {
                return Err(ToolError::new(format!(
                    "{}: this is the document itself, which cannot be imported into itself. Nothing was imported.",
                    real.display()
                )));
            }
            if real.starts_with(&data) {
                return Err(ToolError::new(format!(
                    "{}: this is inside Margin's own data folder, which holds the chats and history of other files. Nothing was imported.",
                    real.display()
                )));
            }
            if !allowed.contains(&real) {
                allowed.push(real);
            }
        }

        let outside: Vec<PathBuf> = allowed
            .iter()
            .filter(|real| !folder.as_ref().is_some_and(|dir| real.starts_with(dir)))
            .cloned()
            .collect();
        if !outside.is_empty() {
            let shown = outside
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let decision = self.asker.as_ref().map(|ask| ask(ImportAsk { outside }));
            match decision {
                Some(Decision::Allow) => {}
                Some(_) => {
                    return Err(ToolError::new(format!(
                        "{shown}: the person did not allow importing it, because it is outside this file's folder. Nothing was imported."
                    )));
                }
                None => {
                    return Err(ToolError::new(format!(
                        "{shown}: the person did not allow importing it. It is outside this file's folder and there is no chat to ask in. Nothing was imported."
                    )));
                }
            }
        }

        if allowed.is_empty() {
            return Ok(json!({"items": [], "failed": failed}));
        }
        let mut call = serde_json::Map::new();
        call.insert(
            "paths".into(),
            Value::Array(allowed.iter().map(|p| json!(p.to_string_lossy())).collect()),
        );
        if let Some(into) = args.get("into").filter(|v| !v.is_null()) {
            call.insert("into".into(), into.clone());
        }
        let answer = self.inner.call(&self.spec.tool, Value::Object(call))?;
        Ok(merge(answer, failed))
    }
}

/// The editor's answer with Margin's own failures in front of its `failed`. An answer that is
/// not a JSON object comes back as it was, or beside the failures when there are some.
fn merge(answer: Value, mut failed: Vec<Value>) -> Value {
    let parsed = match &answer {
        Value::String(text) => serde_json::from_str::<Value>(text).ok(),
        other => Some(other.clone()),
    };
    match parsed {
        Some(Value::Object(mut map)) => {
            if let Some(Value::Array(theirs)) = map.remove("failed") {
                failed.extend(theirs);
            }
            map.insert("failed".into(), Value::Array(failed));
            map.entry("items").or_insert_with(|| json!([]));
            Value::Object(map)
        }
        _ if failed.is_empty() => answer,
        _ => json!({"items": [], "failed": failed, "editor": answer}),
    }
}

impl EditorTools for ImportTools {
    fn tools(&self) -> Vec<Value> {
        let mut tools = self.inner.tools();
        tools.push(self.definition());
        tools
    }

    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        match name {
            IMPORT_FILES => self.import(&args),
            _ => self.inner.call(name, args),
        }
    }
}

/// `tools` with `import_files` added when `editor` declares `imports`, else `tools` itself.
pub fn wrap(
    tools: Arc<dyn EditorTools>,
    editor: &FileEditor,
    document: &Path,
    untitled: &Arc<AtomicBool>,
    data: &DataDir,
    asker: Option<Asker>,
) -> Arc<dyn EditorTools> {
    let Some(spec) = editor.imports.clone() else {
        return tools;
    };
    Arc::new(ImportTools::new(
        tools,
        spec,
        document.to_path_buf(),
        untitled.clone(),
        data.clone(),
        asker,
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Mutex;

    use margin_agent::tools::{FilteredTools, hidden_reason, is_read_only};

    use super::*;

    /// A stand-in editor: records the calls of its import tool and answers one item per path.
    struct Editor {
        calls: Mutex<Vec<(String, Value)>>,
        reply: Mutex<Value>,
    }

    impl Editor {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::default(),
                reply: Mutex::new(Value::Null),
            })
        }
        fn calls(&self) -> Vec<(String, Value)> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl EditorTools for Editor {
        fn tools(&self) -> Vec<Value> {
            vec![
                json!({"name": "media_import", "description": "x", "agent": false,
                    "inputSchema": {"type": "object"}}),
                json!({"name": "list_items", "description": "y", "agent": true,
                    "annotations": {"readOnlyHint": true}, "inputSchema": {"type": "object"}}),
            ]
        }
        fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
            self.calls.lock().unwrap().push((name.into(), args.clone()));
            let reply = self.reply.lock().unwrap().clone();
            if !reply.is_null() {
                return Ok(reply);
            }
            let items: Vec<Value> = args["paths"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| json!({"path": p, "id": 1, "name": "n", "kind": "video"}))
                .collect();
            Ok(Value::String(
                json!({"items": items, "failed": []}).to_string(),
            ))
        }
    }

    struct Setup {
        _dir: tempfile::TempDir,
        work: PathBuf,
        doc: PathBuf,
        data: PathBuf,
        outside: PathBuf,
        editor: Arc<Editor>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Setup {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = canonical(dir.path());
            let work = root.join("work");
            let data = root.join("data");
            let outside = root.join("elsewhere");
            for folder in [&work, &work.join("media"), &data, &outside] {
                std::fs::create_dir_all(folder).unwrap();
            }
            let doc = work.join("clip.fcproj");
            std::fs::write(&doc, b"{}").unwrap();
            std::fs::write(work.join("a.jpg"), b"a").unwrap();
            std::fs::write(work.join("media/b.mp4"), b"b").unwrap();
            std::fs::write(outside.join("c.mov"), b"c").unwrap();
            std::fs::write(data.join("chat.json"), b"{}").unwrap();
            Self {
                _dir: dir,
                work,
                doc,
                data,
                outside,
                editor: Editor::new(),
                asked: Arc::default(),
            }
        }

        fn tools(&self, answer: Option<Decision>) -> ImportTools {
            let asked = self.asked.clone();
            let asker: Option<Asker> = answer.map(|decision| {
                Arc::new(move |ask: ImportAsk| {
                    asked.lock().unwrap().push(ask.title());
                    decision
                }) as Asker
            });
            ImportTools::new(
                self.editor.clone(),
                ImportSpec {
                    tool: "media_import".into(),
                    into: Some("A bin.".into()),
                },
                self.doc.clone(),
                Arc::new(AtomicBool::new(false)),
                DataDir::new(&self.data),
                asker,
            )
        }
    }

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn the_tool_is_listed_for_the_agent_and_changes_the_document() {
        let s = Setup::new();
        let tools = s.tools(None).tools();
        let tool = tools.iter().find(|t| t["name"] == IMPORT_FILES).unwrap();
        assert_eq!(tool["agent"], true);
        assert!(!is_read_only(tool));
        assert!(hidden_reason(tool).is_none());
        assert_eq!(tool["inputSchema"]["required"], json!(["paths"]));
        assert_eq!(tool["inputSchema"]["properties"]["paths"]["type"], "array");
        assert_eq!(
            tool["inputSchema"]["properties"]["into"]["description"],
            "A bin."
        );
        assert!(tools.iter().any(|t| t["name"] == "list_items"));
    }

    #[test]
    fn an_editor_without_imports_gets_no_tool() {
        let plain = wrap_plain(Editor::new());
        assert!(plain.tools().iter().all(|t| t["name"] != IMPORT_FILES));
    }

    fn wrap_plain(inner: Arc<Editor>) -> Arc<dyn EditorTools> {
        // `wrap` takes the editor's manifest entry; without `imports` it returns the tools.
        let tools: Arc<dyn EditorTools> = inner;
        let editor = bare_editor();
        wrap(
            tools,
            &editor,
            Path::new("/x/a.x"),
            &Arc::new(AtomicBool::new(false)),
            &DataDir::new("/x/data"),
            None,
        )
    }

    fn bare_editor() -> FileEditor {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/x"), b"").unwrap();
        std::fs::write(
            ext.join("margin-extension.json"),
            format!(
                r#"{{"id":"x","marginApi":1,"contributes":{{"fileEditors":[{{"id":"e",
                "label":"E","selector":["*.x"],"executable":{{"{}":"bin/x"}}}}]}}}}"#,
                crate::extensions::manifest::PLATFORM
            ),
        )
        .unwrap();
        crate::extensions::manifest::load_extension(&ext)
            .unwrap()
            .remove(0)
    }

    #[test]
    fn files_in_the_documents_folder_import_without_asking() {
        let s = Setup::new();
        let tools = s.tools(None);
        let answer = tools
            .call(
                IMPORT_FILES,
                json!({"paths": ["a.jpg", text(&s.work.join("media/b.mp4"))], "into": "Shots"}),
            )
            .unwrap();
        let calls = s.editor.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "media_import");
        assert_eq!(
            calls[0].1,
            json!({"paths": [text(&s.work.join("a.jpg")), text(&s.work.join("media/b.mp4"))],
                "into": "Shots"})
        );
        assert!(s.asked.lock().unwrap().is_empty());
        assert_eq!(answer["items"].as_array().unwrap().len(), 2);
        assert_eq!(answer["failed"], json!([]));
    }

    #[test]
    fn missing_paths_and_folders_fail_beside_the_valid_file() {
        let s = Setup::new();
        let tools = s.tools(None);
        *s.editor.reply.lock().unwrap() = Value::String(
            json!({"items": [], "failed": [{"path": "x", "reason": "unreadable"}], "extra": 7})
                .to_string(),
        );
        let answer = tools
            .call(
                IMPORT_FILES,
                json!({"paths": ["a.jpg", "gone.mp4", "media"]}),
            )
            .unwrap();
        let calls = s.editor.calls();
        assert_eq!(calls[0].1, json!({"paths": [text(&s.work.join("a.jpg"))]}));
        let failed = answer["failed"].as_array().unwrap();
        assert_eq!(failed.len(), 3);
        assert_eq!(
            failed[0],
            json!({"path": "gone.mp4", "reason": "does not exist"})
        );
        assert_eq!(
            failed[1],
            json!({"path": "media", "reason": "is a folder, not a file"})
        );
        assert_eq!(failed[2]["reason"], "unreadable");
        assert_eq!(answer["extra"], 7);
    }

    #[test]
    fn only_invalid_paths_do_not_call_the_editor() {
        let s = Setup::new();
        let answer = s
            .tools(None)
            .call(IMPORT_FILES, json!({"paths": ["gone.mp4", "media"]}))
            .unwrap();
        assert!(s.editor.calls().is_empty());
        assert_eq!(answer["items"], json!([]));
        assert_eq!(answer["failed"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn an_outside_file_asks_once_and_allow_imports_both() {
        let s = Setup::new();
        let tools = s.tools(Some(Decision::Allow));
        let outside = text(&s.outside.join("c.mov"));
        tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg", outside]}))
            .unwrap();
        let asked = s.asked.lock().unwrap().clone();
        assert_eq!(
            asked,
            vec!["Import 1 file from outside this file's folder: c.mov".to_string()]
        );
        let calls = s.editor.calls();
        assert_eq!(calls[0].1["paths"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn the_prompt_names_the_count_and_the_names() {
        let ask = ImportAsk {
            outside: vec!["/x/a.jpg".into(), "/y/b.mp4".into()],
        };
        assert_eq!(
            ask.title(),
            "Import 2 files from outside this file's folder: a.jpg, b.mp4"
        );
    }

    #[test]
    fn deny_cancel_and_no_chat_refuse_the_whole_call() {
        for answer in [Some(Decision::Reject), Some(Decision::Cancel), None] {
            let s = Setup::new();
            let tools = s.tools(answer);
            let outside = text(&s.outside.join("c.mov"));
            let error = tools
                .call(IMPORT_FILES, json!({"paths": ["a.jpg", outside.clone()]}))
                .unwrap_err();
            assert!(error.0.contains(&outside), "{error}");
            assert!(error.0.contains("did not allow"), "{error}");
            assert!(s.editor.calls().is_empty());
        }
    }

    #[test]
    fn the_documents_own_file_and_the_data_folder_are_refused_without_asking() {
        let s = Setup::new();
        let tools = s.tools(Some(Decision::Allow));
        let own = tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg", "clip.fcproj"]}))
            .unwrap_err();
        assert!(own.0.contains(&text(&s.doc)), "{own}");
        let chat = text(&s.data.join("chat.json"));
        let data = tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg", chat.clone()]}))
            .unwrap_err();
        assert!(
            data.0.contains(&chat) && data.0.contains("data folder"),
            "{data}"
        );
        assert!(s.asked.lock().unwrap().is_empty());
        assert!(s.editor.calls().is_empty());
    }

    #[test]
    fn dot_dot_and_symlinks_that_leave_the_folder_count_as_outside() {
        let s = Setup::new();
        let tools = s.tools(Some(Decision::Reject));
        let up = "../elsewhere/c.mov";
        assert!(tools.call(IMPORT_FILES, json!({"paths": [up]})).is_err());
        // Making a symlink needs extra rights on Windows, so that half runs on Unix only.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(s.outside.join("c.mov"), s.work.join("link.mov")).unwrap();
            assert!(
                tools
                    .call(IMPORT_FILES, json!({"paths": ["link.mov"]}))
                    .is_err()
            );
        }
        let asked = if cfg!(unix) { 2 } else { 1 };
        assert_eq!(s.asked.lock().unwrap().len(), asked);
        assert!(s.editor.calls().is_empty());
    }

    #[test]
    fn an_untitled_tab_needs_absolute_paths() {
        let s = Setup::new();
        let tools = s.tools(Some(Decision::Allow));
        tools.untitled.store(true, Ordering::SeqCst);
        let error = tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg"]}))
            .unwrap_err();
        assert!(error.0.starts_with("bad_path"), "{error}");
        // Absolute paths work, and every one counts as outside a folder that does not exist.
        tools
            .call(
                IMPORT_FILES,
                json!({"paths": [text(&s.work.join("a.jpg"))]}),
            )
            .unwrap();
        assert_eq!(s.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_editors_import_tool_is_not_reachable_through_the_filter() {
        let s = Setup::new();
        let tools = Arc::new(s.tools(None));
        let filtered = FilteredTools::new(tools, "doc");
        let names: Vec<String> = filtered
            .visible_tools()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert!(names.contains(&IMPORT_FILES.to_string()));
        assert!(!names.contains(&"media_import".to_string()));
        let error = filtered
            .call("media_import", json!({"paths": ["/x"]}))
            .unwrap_err();
        assert!(error.0.contains("unknown tool"), "{error}");
        assert!(s.editor.calls().is_empty());
        filtered
            .call(IMPORT_FILES, json!({"paths": ["a.jpg"]}))
            .unwrap();
        assert_eq!(s.editor.calls().len(), 1);
    }

    #[test]
    fn an_answer_that_is_not_an_object_comes_back_unchanged() {
        let s = Setup::new();
        *s.editor.reply.lock().unwrap() = Value::String("imported 1".into());
        let tools = s.tools(None);
        let answer = tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg"]}))
            .unwrap();
        assert_eq!(answer, Value::String("imported 1".into()));
        let answer = tools
            .call(IMPORT_FILES, json!({"paths": ["a.jpg", "gone"]}))
            .unwrap();
        assert_eq!(answer["editor"], "imported 1");
        assert_eq!(answer["failed"][0]["reason"], "does not exist");
    }
}
