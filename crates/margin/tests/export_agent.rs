//! The chat's export tools against a real extension process: `margin-test-editor`, which opens
//! `.xtest` text files and exports them as `text` and `page`. It needs the Mach check-in, so
//! the process tests run on macOS.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use margin::export::agent::{EXPORT_DOCUMENT, EXPORT_FORMATS, wrap};
use margin::extensions::agent::DocLink;
use margin::extensions::manifest::FileEditor;
use margin_agent::tools::{EditorTools, FilteredTools, ToolError};
use serde_json::{Value, json};

/// An editor's own tool, to see that other calls pass through.
struct Inner;

impl EditorTools for Inner {
    fn tools(&self) -> Vec<Value> {
        vec![json!({"name": "read_text", "annotations": {"readOnlyHint": true}})]
    }

    fn call(&self, name: &str, _: Value) -> Result<Value, ToolError> {
        match name {
            "read_text" => Ok(json!("inner")),
            _ => Err(ToolError::new(format!("unknown tool {name}"))),
        }
    }
}

fn tool_names(tools: &FilteredTools) -> Vec<String> {
    tools
        .visible_tools()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn an_editor_without_formats_gets_no_export_tools_and_calls_fail_as_unknown() {
    let editor = FileEditor::default();
    let wrapped = wrap(
        Arc::new(Inner),
        &editor,
        &DocLink::default(),
        std::path::Path::new("/tmp/a.md"),
        &Arc::new(AtomicBool::new(false)),
    );
    let tools = FilteredTools::new(wrapped, "doc-1");
    assert_eq!(tool_names(&tools), vec!["read_text"]);
    for name in [EXPORT_FORMATS, EXPORT_DOCUMENT] {
        assert!(tools.visible_tool(name).is_none());
        let error = tools
            .call(name, json!({"format": "x", "path": "a"}))
            .unwrap_err();
        assert!(error.0.contains("unknown tool"), "{error}");
    }
}

#[cfg(target_os = "macos")]
mod with_editor {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use futures::channel::mpsc::UnboundedReceiver;
    use margin::extensions::manifest::load_extension;
    use margin::extensions::process::{DocEvent, ExtensionProcess};
    use margin_editor_protocol::protocol::{EditorMessage, FileInfo, HostMessage, ThemeMode, View};

    /// The test editor's `target/debug` binary. The test binary's own build directory comes first,
    /// because it is the one this run's `cargo build` filled.
    fn test_editor() -> &'static PathBuf {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let status = std::process::Command::new(cargo)
                .args(["build", "-p", "margin-test-editor"])
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .status()
                .unwrap();
            assert!(status.success(), "building margin-test-editor failed");
            let own = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug");
            let exe = std::env::current_exe().unwrap();
            exe.ancestors()
                .chain(std::iter::once(own.as_path()))
                .map(|dir| dir.join("margin-test-editor"))
                .find(|candidate| candidate.is_file())
                .expect("margin-test-editor was built")
        })
    }

    /// An extensions folder with the test extension and a document open in a running editor.
    struct Open {
        _dir: tempfile::TempDir,
        folder: PathBuf,
        file: PathBuf,
        editor: FileEditor,
        process: Arc<ExtensionProcess>,
        doc: String,
        events: UnboundedReceiver<DocEvent>,
        link: DocLink,
    }

    impl Open {
        fn new(text: &str) -> Self {
            Self::with_manifest(text, |manifest| manifest)
        }

        /// [`Open::new`] with the extension's manifest text changed by `edit` first.
        fn with_manifest(text: &str, edit: impl FnOnce(String) -> String) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().canonicalize().unwrap();
            // The extension's folder, as it ships: its files plus the binary where the manifest says.
            let source =
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../margin-test-editor/extension");
            let extension = folder.join("extensions/xtest");
            std::fs::create_dir_all(extension.join("bin")).unwrap();
            std::fs::copy(source.join("tools.json"), extension.join("tools.json")).unwrap();
            let manifest = std::fs::read_to_string(source.join("margin-extension.json")).unwrap();
            std::fs::write(extension.join("margin-extension.json"), edit(manifest)).unwrap();
            std::fs::copy(test_editor(), extension.join("bin/margin-test-editor")).unwrap();
            let editor = load_extension(&extension).unwrap().remove(0);
            let file = folder.join("note.xtest");
            std::fs::write(&file, text).unwrap();

            let process = ExtensionProcess::spawn(&editor.executable).unwrap();
            let doc = "doc-1".to_string();
            let (tx, events) = futures::channel::mpsc::unbounded();
            process.attach(&doc, tx);
            process.send(
                HostMessage::Init {
                    doc: doc.clone(),
                    file: FileInfo {
                        name: "note.xtest".into(),
                        path: Some(file.display().to_string()),
                        read_only: false,
                    },
                    theme: ThemeMode::Light,
                    view: View {
                        width: 100.0,
                        height: 100.0,
                        scale: 1.0,
                    },
                    surfaces: [1, 2],
                },
                Some(text.as_bytes().to_vec()),
            );
            let link = DocLink::default();
            link.set(Some((process.clone(), doc.clone())));
            let mut open = Self {
                _dir: dir,
                folder,
                file,
                editor,
                process,
                doc,
                events,
                link,
            };
            open.wait_for(|m| matches!(m, EditorMessage::Ready { error: None, .. }));
            assert!(open.process.has_capability("export"));
            open
        }

        /// Everything the editor sent for the document since the last call.
        fn drain(&mut self) -> Vec<EditorMessage> {
            let mut out = Vec::new();
            while let Ok(event) = self.events.try_recv() {
                if let DocEvent::Message(message, _) = event {
                    out.push(message);
                }
            }
            out
        }

        fn wait_for(&mut self, wanted: impl Fn(&EditorMessage) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut seen = Vec::new();
            while Instant::now() < deadline {
                let messages = self.drain();
                if messages.iter().any(&wanted) {
                    return;
                }
                seen.extend(messages);
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the editor did not send what the test waits for; it sent {seen:?}");
        }

        fn append(&mut self, text: &str) {
            let reply = self
                .process
                .mcp(
                    &self.doc,
                    json!({"jsonrpc":"2.0","id":0,"method":"tools/call",
                        "params":{"name":"append_text","arguments":{"text":text}}}),
                    Duration::from_secs(10),
                )
                .unwrap();
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            self.wait_for(|m| matches!(m, EditorMessage::Dirty { dirty: true, .. }));
        }
    }

    impl Open {
        fn tools(&self) -> FilteredTools {
            let wrapped = wrap(
                Arc::new(Inner),
                &self.editor,
                &self.link,
                &self.file,
                &Arc::new(AtomicBool::new(false)),
            );
            FilteredTools::new(wrapped, "doc-1")
        }
    }

    fn call(tools: &FilteredTools, args: Value) -> Result<Value, ToolError> {
        tools.call(EXPORT_DOCUMENT, args)
    }

    #[test]
    fn the_formats_come_in_manifest_order_and_both_tools_are_listed() {
        let open = Open::new("x");
        let tools = open.tools();
        assert_eq!(
            tool_names(&tools),
            vec!["read_text", EXPORT_FORMATS, EXPORT_DOCUMENT]
        );
        let formats = tools.call(EXPORT_FORMATS, json!({})).unwrap();
        let ids: Vec<_> = formats
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["text", "page"]);
        assert_eq!(formats[0]["extension"], "txt");
        assert_eq!(formats[1]["label"], "Web page");
        assert_eq!(tools.call("read_text", json!({})).unwrap(), json!("inner"));
    }

    #[test]
    fn both_tools_are_marked_for_the_agent_and_read_only() {
        let open = Open::new("x");
        let wrapped = wrap(
            Arc::new(Inner),
            &open.editor,
            &open.link,
            &open.file,
            &Arc::new(AtomicBool::new(false)),
        );
        for name in [EXPORT_FORMATS, EXPORT_DOCUMENT] {
            let tool = wrapped
                .tools()
                .into_iter()
                .find(|t| t["name"] == name)
                .unwrap();
            assert_eq!(tool["agent"], true, "{name}");
            if name == EXPORT_DOCUMENT {
                assert!(tool["description"].as_str().unwrap().contains("`bytes`"));
            }
            assert!(margin_agent::tools::is_read_only(&tool), "{name}");
            assert!(
                margin_agent::tools::hidden_reason(&tool).is_none(),
                "{name}"
            );
        }
    }

    #[test]
    fn a_format_added_to_the_manifest_alone_is_listed() {
        let open = Open::with_manifest("x", |manifest| {
            manifest.replace(
                r#"{ "id": "page","#,
                r#"{ "id": "slides", "label": "Slides", "extension": "sl", "mediaType": "text/plain" },
          { "id": "page","#,
            )
        });
        let formats = open.tools().call(EXPORT_FORMATS, json!({})).unwrap();
        let ids: Vec<_> = formats
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, vec!["text", "slides", "page"]);
    }

    #[test]
    fn an_export_holds_the_unsaved_text_and_returns_the_path_and_no_warnings() {
        let mut open = Open::new("first\n");
        open.append("unsaved\n");
        open.drain();
        let done = call(&open.tools(), json!({"format": "page", "path": "out.html"})).unwrap();
        let target = open.folder.join("out.html");
        assert_eq!(done["path"], json!(target));
        assert_eq!(done["warnings"], json!([]));
        let written = std::fs::read_to_string(&target).unwrap();
        assert_eq!(done["bytes"], json!(written.len()));
        assert!(written.contains("first\nunsaved\n"), "{written}");
        assert!(written.contains("Content-Security-Policy"), "{written}");
        // The document on disk is unchanged and the editor was told nothing.
        assert_eq!(std::fs::read_to_string(&open.file).unwrap(), "first\n");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(open.drain(), Vec::new());
    }

    #[test]
    fn warnings_reach_the_agent() {
        let open = Open::new("#warn The font Zapfino is missing.\n");
        let done = call(&open.tools(), json!({"format": "text", "path": "out.txt"})).unwrap();
        assert_eq!(done["warnings"], json!(["The font Zapfino is missing."]));
    }

    #[test]
    fn an_existing_file_needs_overwrite_and_is_kept_without_it() {
        let open = Open::new("new\n");
        let target = open.folder.join("out.html");
        std::fs::write(&target, "old").unwrap();
        let tools = open.tools();
        let error = call(&tools, json!({"format": "page", "path": "out.html"})).unwrap_err();
        assert!(error.0.contains("file_exists"), "{error}");
        assert!(error.0.contains("overwrite: true"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
        call(
            &tools,
            json!({"format": "page", "path": "out.html", "overwrite": true}),
        )
        .unwrap();
        assert!(std::fs::read_to_string(&target).unwrap().contains("new"));
    }

    #[test]
    fn the_document_itself_and_an_unknown_format_write_nothing() {
        let open = Open::new("mine");
        let tools = open.tools();
        let error = call(
            &tools,
            json!({"format": "text", "path": "note.xtest", "overwrite": true}),
        )
        .unwrap_err();
        assert!(error.0.contains("bad_path"), "{error}");
        assert_eq!(std::fs::read_to_string(&open.file).unwrap(), "mine");
        let error = call(&tools, json!({"format": "pdf", "path": "out.pdf"})).unwrap_err();
        assert!(error.0.contains("not_supported"), "{error}");
        assert!(error.0.contains("text, page"), "{error}");
        assert!(!open.folder.join("out.pdf").exists());
    }

    #[test]
    fn a_relative_path_on_an_untitled_document_fails_and_an_absolute_one_works() {
        let open = Open::new("draft");
        let wrapped = wrap(
            Arc::new(Inner),
            &open.editor,
            &open.link,
            &open.file,
            &Arc::new(AtomicBool::new(true)),
        );
        let tools = FilteredTools::new(wrapped, "doc-1");
        let error = call(&tools, json!({"format": "text", "path": "out.txt"})).unwrap_err();
        assert!(error.0.contains("absolute"), "{error}");
        assert!(!open.folder.join("out.txt").exists());
        let target = open.folder.join("abs.txt");
        let done = call(&tools, json!({"format": "text", "path": target})).unwrap();
        assert_eq!(done["path"], json!(target));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "draft");
    }
    #[test]
    fn a_format_lists_its_options_and_the_agent_sets_one() {
        let open = Open::new("Hello there");
        let tools = open.tools();
        let formats = tools.call(EXPORT_FORMATS, json!({})).unwrap();
        let option = &formats[0]["options"][0];
        assert_eq!(option["id"], "upper");
        assert_eq!(option["type"], "boolean");
        assert_eq!(option["label"], "Upper case");
        assert_eq!(option["default"], false);
        assert!(
            formats[1].get("options").is_none(),
            "a format without options lists none"
        );
        let schema = tools.visible_tool(EXPORT_DOCUMENT).unwrap();
        assert_eq!(
            schema["inputSchema"]["properties"]["options"]["type"],
            "object"
        );

        call(
            &tools,
            json!({"format": "text", "path": "upper.txt", "options": {"upper": true}}),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(open.folder.join("upper.txt")).unwrap(),
            "HELLO THERE"
        );
        // Without `options` the default applies.
        call(&tools, json!({"format": "text", "path": "plain.txt"})).unwrap();
        assert_eq!(
            std::fs::read_to_string(open.folder.join("plain.txt")).unwrap(),
            "Hello there"
        );
    }

    #[test]
    fn an_unknown_or_wrongly_typed_option_is_refused_and_writes_no_file() {
        let open = Open::new("Hello");
        let tools = open.tools();
        for options in [
            json!({"nope": 1}),
            json!({"upper": "maybe"}),
            json!({"upper": 3}),
        ] {
            let error = call(
                &tools,
                json!({"format": "text", "path": "bad.txt", "options": options}),
            )
            .unwrap_err();
            assert!(error.0.contains("not_supported"), "{error}");
            assert!(error.0.contains("upper"), "names the options: {error}");
            assert!(!open.folder.join("bad.txt").exists());
        }
        let error = call(
            &tools,
            json!({"format": "page", "path": "bad.html", "options": {"upper": true}}),
        )
        .unwrap_err();
        assert!(error.0.contains("takes no options"), "{error}");
        assert!(!open.folder.join("bad.html").exists());
    }

    #[test]
    fn a_file_larger_than_a_control_message_is_written_by_the_editor_and_moved_to_the_target() {
        // 100 MB is more than the 64 MiB a control message may carry, so the bytes cannot have
        // travelled over the channel.
        let open = Open::new("#size 100000000\n");
        let done = call(&open.tools(), json!({"format": "text", "path": "big.txt"})).unwrap();
        let target = open.folder.join("big.txt");
        assert_eq!(done["bytes"], json!(100_000_000u64));
        assert_eq!(std::fs::metadata(&target).unwrap().len(), 100_000_000);
        let mut names: Vec<String> = std::fs::read_dir(&open.folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec!["big.txt", "extensions", "note.xtest"]);
    }
}
