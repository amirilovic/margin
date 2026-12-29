//! The export service against a real extension process: `margin-test-editor`, which opens
//! `.xtest` text files and exports them as `text` and `page`. It needs the Mach check-in, so
//! these tests run on macOS.

#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use futures::channel::mpsc::UnboundedReceiver;
use margin::export::surface::SurfaceProducer;
use margin::export::{ErrorKind, export, page};
use margin::extensions::agent::DocLink;
use margin::extensions::manifest::{FileEditor, load_extension};
use margin::extensions::process::{DocEvent, ExportError, ExtensionProcess};
use margin_editor_protocol::protocol::{EditorMessage, FileInfo, HostMessage, ThemeMode, View};
use serde_json::json;
use sha2::Digest as _;

const VIEWER_SCRIPT: &str = "document.documentElement.setAttribute('data-viewer','ran');";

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
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap();
        // The extension's folder, as it ships: its files plus the binary where the manifest says.
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../margin-test-editor/extension");
        let extension = folder.join("extensions/xtest");
        std::fs::create_dir_all(extension.join("bin")).unwrap();
        for name in ["margin-extension.json", "tools.json"] {
            std::fs::copy(source.join(name), extension.join(name)).unwrap();
        }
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

    fn producer(&self) -> SurfaceProducer {
        SurfaceProducer::new(
            self.editor.exports.clone(),
            self.link.clone(),
            Some(self.file.clone()),
        )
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

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn viewer_hash() -> String {
    let digest = sha2::Sha256::digest(VIEWER_SCRIPT.as_bytes());
    format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(digest)
    )
}

#[test]
fn the_manifest_gives_the_two_formats_in_order() {
    let open = Open::new("x");
    let ids: Vec<_> = open.editor.exports.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, vec!["text", "page"]);
    assert_eq!(open.editor.exports[0].extension, "txt");
    assert_eq!(open.editor.exports[1].media_type, "text/html");
}

#[test]
fn an_export_holds_the_unsaved_text_and_changes_nothing_in_the_document() {
    let mut open = Open::new("first line\n");
    open.append("added later\n");
    open.drain();
    let target = open.folder.join("out.txt");
    let done = export(
        &open.producer(),
        "text",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "first line\nadded later\n"
    );
    assert_eq!(done.bytes, "first line\nadded later\n".len());
    assert!(done.warnings.is_empty());
    // The file on disk is the one the person opened.
    assert_eq!(std::fs::read_to_string(&open.file).unwrap(), "first line\n");
    // The editor said nothing more: no `dirty: false` and no `save`.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(open.drain(), Vec::new());
    // The editor does answer a `requestSave`, so the silence above means none was sent.
    open.process.send(
        HostMessage::RequestSave {
            doc: open.doc.clone(),
            id: None,
        },
        None,
    );
    open.wait_for(|m| matches!(m, EditorMessage::Save { .. }));
}

#[test]
fn a_page_export_has_the_policy_first_in_the_head_and_the_editors_bytes_after_it() {
    let mut open = Open::new("");
    let text = "<script>fetch('http://127.0.0.1:1/script')</script>\
                <img src=\"http://127.0.0.1:1/x.png\" onerror=\"x()\">\n";
    open.append(text);
    let target = open.folder.join("out.html");
    export(
        &open.producer(),
        "page",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(20),
    )
    .unwrap();
    let written = std::fs::read_to_string(&target).unwrap();
    let meta = page::policy_meta(&[viewer_hash()]).unwrap();
    let editors = format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Test export</title>\
         <script>{VIEWER_SCRIPT}</script></head>\n<body>{text}</body></html>\n"
    );
    let head = "<!doctype html>\n<html><head>";
    assert!(written.starts_with(&format!("{head}{meta}")), "{written}");
    assert_eq!(
        written.replacen(&format!("{meta}{}", page::VIEWPORT_META), "", 1),
        editors,
        "the bytes after the policy and the viewport are the editor's"
    );
    assert!(meta.contains(&format!("script-src '{}';", viewer_hash())));
    assert_eq!(meta.matches("sha256-").count(), 1);
}

#[test]
fn warnings_reach_the_result_unchanged() {
    let open = Open::new("a\n#warn The font Zapfino is missing.\nb\n");
    let target = open.folder.join("out.txt");
    let done = export(
        &open.producer(),
        "text",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(20),
    )
    .unwrap();
    assert_eq!(done.warnings, vec!["The font Zapfino is missing."]);
}

#[test]
fn a_failing_editor_and_a_hanging_one_leave_no_file() {
    let open = Open::new("#fail broken");
    let target = open.folder.join("out.txt");
    std::fs::write(&target, b"old").unwrap();
    let before = std::fs::metadata(&target).unwrap().modified().unwrap();
    let error = export(
        &open.producer(),
        "text",
        &Default::default(),
        &target,
        true,
        Duration::from_secs(20),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::ExportFailed);
    assert_eq!(error.message, "broken");
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_eq!(
        std::fs::metadata(&target).unwrap().modified().unwrap(),
        before
    );
    assert_eq!(
        names(&open.folder),
        vec!["extensions", "note.xtest", "out.txt"]
    );

    let open = Open::new("#hang");
    let target = open.folder.join("out.txt");
    let started = Instant::now();
    let error = export(
        &open.producer(),
        "text",
        &Default::default(),
        &target,
        false,
        Duration::from_millis(500),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(names(&open.folder), vec!["extensions", "note.xtest"]);
}

#[test]
fn the_documents_own_file_is_refused_before_the_editor_is_asked() {
    let open = Open::new("mine");
    let error = export(
        &open.producer(),
        "text",
        &Default::default(),
        &open.file,
        true,
        Duration::from_secs(20),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadPath);
    assert_eq!(std::fs::read_to_string(&open.file).unwrap(), "mine");
}

#[test]
fn a_stopped_editor_is_not_running() {
    let open = Open::new("x");
    open.process.kill();
    let deadline = Instant::now() + Duration::from_secs(10);
    while open.process.is_alive() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let target = open.folder.join("out.txt");
    let error = export(
        &open.producer(),
        "text",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(5),
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotRunning);
    assert!(!target.exists());
}

/// An editor that did not declare `export` is never sent an `export` message. The stand-in is a
/// shell script that stays alive, says no hello, and records every byte Margin writes to the
/// control channel (file descriptor 3).
#[test]
fn an_editor_without_the_capability_is_sent_no_export_message() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("silent-editor");
    let received = dir.path().join("received");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ncat <&3 > '{}' &\nsleep 8\n", received.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let process = ExtensionProcess::spawn(&script).unwrap();
    assert!(!process.has_capability("export"));
    let error = process
        .export("doc-1", "text", &Default::default(), Duration::from_secs(1))
        .unwrap_err();
    assert_eq!(error, ExportError::NotDeclared);
    // The script's `cat` writes what arrives as it arrives. Under a loaded test run the shell
    // can start late, so wait for the hello rather than a fixed time; everything queued before
    // the refused export is written in order, so once the hello is there, give the writer a
    // moment longer and read what arrived.
    let deadline = std::time::Instant::now() + Duration::from_secs(7);
    while !std::fs::read_to_string(&received)
        .unwrap_or_default()
        .contains("\"hello\"")
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(500));
    process.kill();
    let wire = std::fs::read_to_string(&received).unwrap_or_default();
    assert!(
        wire.contains("\"hello\""),
        "the script saw nothing: {wire:?}"
    );
    assert!(!wire.contains("\"export\""), "{wire}");
}
