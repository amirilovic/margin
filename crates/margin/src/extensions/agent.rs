//! The agent core's way into an extension editor: its MCP tools, proxied over the control
//! channel, and its document as bytes for history snapshots, saves after a turn and undo.
//!
//! Both run on tokio threads and talk to the extension process directly. They follow the tab's
//! current document through a [`DocLink`], which the tab's view updates when the editor starts,
//! restarts or stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, anyhow};
use futures::channel::mpsc::UnboundedSender;
use margin_agent::tools::{EditorTools, ToolError, content_result};
use margin_agent::{Selection, TextBuffer};
use margin_editor_protocol::protocol::HostMessage;
use serde_json::{Value, json};

use super::process::ExtensionProcess;

/// How long a tool call may take.
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long encoding the document may take.
const ENCODE_TIMEOUT: Duration = Duration::from_secs(30);

/// A running process and the id of a document it serves.
type Running = (Arc<ExtensionProcess>, String);

/// How long a caller that needs the running editor waits for one that is starting.
pub const START_WAIT: Duration = Duration::from_secs(30);

/// How often [`DocLink::wait_running`] looks again.
const POLL: Duration = Duration::from_millis(20);

/// The process and document id a tab's editor runs as, or `None` while it is not running. It
/// also says whether the editor is opening its document, so a caller knows whether waiting can
/// help.
#[derive(Clone, Default)]
pub struct DocLink {
    link: Arc<Mutex<Option<Running>>>,
    opening: Arc<AtomicBool>,
    /// The view has not started its editor ([`super::view::Status::Idle`]).
    idle: Arc<AtomicBool>,
    /// Where a caller asks the tab to start an idle editor. Set for a tab with a Preview.
    wake: Arc<Mutex<Option<UnboundedSender<Wake>>>>,
}

/// What a caller needs from a tab whose editor has not started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    /// The editor starts in the tab's window and the tab shows it: the agent is about to change
    /// the document.
    Edit,
    /// The editor starts without a window and the tab keeps its Preview: an export needs it.
    Background,
}

impl DocLink {
    pub fn set(&self, link: Option<Running>) {
        *self.lock() = link;
    }

    /// The tab's editor is starting and will open its document without further help.
    pub fn set_opening(&self, opening: bool) {
        self.opening.store(opening, Ordering::SeqCst);
    }

    pub fn is_opening(&self) -> bool {
        self.opening.load(Ordering::SeqCst)
    }

    /// The view has not started its editor.
    pub fn set_idle(&self, idle: bool) {
        self.idle.store(idle, Ordering::SeqCst);
    }

    pub fn is_idle(&self) -> bool {
        self.idle.load(Ordering::SeqCst)
    }

    /// Sets where [`Self::wake`] sends its requests.
    pub fn set_wake(&self, wake: Option<UnboundedSender<Wake>>) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = wake;
    }

    /// Asks the tab to start its editor as `wake` says. Answers whether the tab can be asked.
    pub fn wake(&self, wake: Wake) -> bool {
        self.wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|tx| tx.unbounded_send(wake).is_ok())
    }

    /// The editor runs or is starting: a frame may still come.
    pub fn is_opening_or_running(&self) -> bool {
        self.is_opening() || self.get().is_some()
    }

    /// The link once the editor runs. Answers at once when it runs, or when it is not starting
    /// and so will not run by itself. Otherwise polls until it runs, stops starting, or
    /// `timeout` passes. Blocks: never call it on an executor thread.
    pub fn wait_running(&self, timeout: Duration) -> Option<Running> {
        self.wait_running_after(Wake::Background, timeout)
    }

    /// [`Self::wait_running`], and an idle editor is first asked to start as `wake` says.
    fn wait_running_after(&self, wake: Wake, timeout: Duration) -> Option<Running> {
        let started = std::time::Instant::now();
        let mut asked = false;
        loop {
            if let Some(link) = self.get() {
                return Some(link);
            }
            if self.is_idle() && !asked {
                asked = self.wake(wake);
            }
            // After the request the tab starts the editor on the UI thread; until it does the
            // link is still idle, which counts as opening.
            let coming = self.is_opening() || (asked && self.is_idle());
            if !coming || started.elapsed() >= timeout {
                // `Ready` may have set the link between the two reads above.
                return self.get();
            }
            std::thread::sleep(POLL);
        }
    }

    pub fn get(&self) -> Option<Running> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.link
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The link once the editor runs, waiting while it is starting. For the agent core's own
    /// threads only: it blocks.
    fn running_after_start(&self) -> Result<Running> {
        self.wait_running_after(Wake::Edit, START_WAIT);
        self.running()
    }

    fn running(&self) -> Result<Running> {
        self.get()
            .filter(|(process, _)| process.is_alive())
            .ok_or_else(|| anyhow!("the editor is not running; restart it from the tab"))
    }
}

/// The extension's tools from its `tools.json`, called over MCP on the tab's document.
pub struct ExtensionTools {
    tools: Vec<Value>,
    link: DocLink,
}

impl ExtensionTools {
    pub fn new(tools: Vec<Value>, link: DocLink) -> Self {
        Self { tools, link }
    }
}

impl EditorTools for ExtensionTools {
    fn tools(&self) -> Vec<Value> {
        self.tools.clone()
    }

    fn call(&self, name: &str, args: Value) -> Result<Value, ToolError> {
        // A tool call runs on the agent's own thread, so it may wait for an editor that is
        // opening its document. A tab that shows its Preview switches to Edit, whether or not
        // an export already started the editor behind it.
        if !self.link.is_idle() {
            self.link.wake(Wake::Edit);
        }
        let (process, doc) = self
            .link
            .running_after_start()
            .map_err(|e| ToolError::new(e.to_string()))?;
        let mut args = match args {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        // The filter fills these with Margin's document id. The editor serves one document per
        // id already, and `document` means a file inside the editor, so they go.
        args.remove("doc");
        args.remove("document");
        let request = json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "tools/call",
            "params": {"name": name, "arguments": args},
        });
        let reply = process
            .mcp(&doc, request, TOOL_TIMEOUT)
            .map_err(|e| ToolError::new(format!("{name}: {e:#}")))?;
        tool_result(&reply)
    }
}

/// The agent-facing result of an MCP `tools/call` reply: its text blocks joined, or an error.
/// A reply with an image is a list of content blocks in the order the extension sent them, so
/// the image reaches the agent. An error keeps its text and drops any image.
fn tool_result(reply: &Value) -> Result<Value, ToolError> {
    if let Some(error) = reply.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the tool failed");
        return Err(ToolError::new(message));
    }
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    let mut text = Vec::new();
    let mut blocks = Vec::new();
    let mut has_image = false;
    for block in result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let kind = block.get("type").and_then(Value::as_str);
        let note = match kind {
            Some("text") => block
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string),
            // An error keeps its text only.
            Some("image") if is_error => None,
            Some("image") if block.get("data").and_then(Value::as_str).is_some() => {
                has_image = true;
                blocks.push(block.clone());
                continue;
            }
            Some(other) => Some(format!("({other} content left out)")),
            None => None,
        };
        if let Some(note) = note {
            blocks.push(json!({"type": "text", "text": note}));
            text.push(note);
        }
    }
    if has_image {
        return Ok(content_result(blocks));
    }
    let text = if text.is_empty() {
        result
            .get("structuredContent")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        text.join("\n")
    };
    if is_error {
        return Err(ToolError::new(text));
    }
    Ok(Value::String(text))
}

/// The tab's document as the agent core sees it: bytes, not text. A turn reads the document
/// when it starts, right after `margin send` opened the tab, so each call waits for an editor
/// that is still starting. The wait is bounded by [`START_WAIT`] and ends at once for an editor
/// that is not starting.
pub struct ExtensionBuffer {
    link: DocLink,
    /// What the agent reads when it asks for the file as text.
    description: String,
    /// The agent core took bytes to save and has not said how the write went.
    save_pending: AtomicBool,
    /// The tab's file, which is the document while its editor has not started.
    file: Option<std::path::PathBuf>,
    /// The editor, to tell a file it opens by path from one it reads as bytes.
    editor: Option<std::sync::Arc<super::manifest::FileEditor>>,
}

impl ExtensionBuffer {
    pub fn new(link: DocLink, editor_label: &str) -> Self {
        Self {
            link,
            description: format!(
                "This file is not text. It is open in Margin's {editor_label} editor: read and change it with that editor's MCP tools, not with file reads and writes."
            ),
            save_pending: AtomicBool::new(false),
            file: None,
            editor: None,
        }
    }

    /// Tells the buffer which editor it belongs to, so it knows a file opened by path.
    pub fn with_editor(mut self, editor: std::sync::Arc<super::manifest::FileEditor>) -> Self {
        self.editor = Some(editor);
        self
    }

    /// Reads `file` when the editor has not started, so a turn on a tab that shows its Preview
    /// does not start the editor just to snapshot the document.
    pub fn with_file(mut self, file: std::path::PathBuf) -> Self {
        self.file = Some(file);
        self
    }
}

impl ExtensionBuffer {
    fn file_is_not_the_document(&self, path: &std::path::Path) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|editor| editor.opens_by_path(path))
    }
}

impl TextBuffer for ExtensionBuffer {
    fn text(&self) -> String {
        self.description.clone()
    }

    fn replace(&self, _range: std::ops::Range<usize>, _text: &str) -> Result<()> {
        Err(anyhow!("{}", self.description))
    }

    /// A text range means nothing here; the board's selection goes with the prompt instead.
    fn selection(&self) -> Option<Selection> {
        None
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        // A file the editor opens by path is not the document: the editor starts and encodes it.
        if self.link.is_idle()
            && let Some(file) = &self.file
            && !self.file_is_not_the_document(file)
        {
            return std::fs::read(file).map_err(|e| anyhow!("reading {}: {e}", file.display()));
        }
        let (process, doc) = self.link.running_after_start()?;
        process.encode(&doc, ENCODE_TIMEOUT)
    }

    fn can_hold(&self, _bytes: &[u8]) -> bool {
        true
    }

    fn file_holds_document(&self, path: &std::path::Path) -> bool {
        !self.file_is_not_the_document(path)
    }

    fn set_bytes(&self, bytes: &[u8]) -> Result<()> {
        let (process, doc) = self.link.running_after_start()?;
        process.send(HostMessage::Reload { doc }, Some(bytes.to_vec()));
        Ok(())
    }

    fn bytes_to_save(&self) -> Result<Vec<u8>> {
        let (process, doc) = self.link.running_after_start()?;
        let bytes = process.save_for_agent(&doc, ENCODE_TIMEOUT)?;
        self.save_pending.store(true, Ordering::SeqCst);
        Ok(bytes)
    }

    fn saved(&self) {
        if self.save_pending.swap(false, Ordering::SeqCst)
            && let Some((process, doc)) = self.link.get()
        {
            process.send(HostMessage::Saved { doc }, None);
        }
    }

    fn save_failed(&self, error: &str) {
        if self.save_pending.swap(false, Ordering::SeqCst)
            && let Some((process, doc)) = self.link.get()
        {
            process.send(
                HostMessage::SaveFailed {
                    doc,
                    error: error.to_string(),
                },
                None,
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn text_replies_stay_plain_text_and_errors_stay_errors() {
        let ok = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [
            {"type": "text", "text": "created 3 stickies"},
            {"type": "audio", "data": "...", "mimeType": "audio/wav"},
            {"type": "text", "text": "done"}]}});
        assert_eq!(
            tool_result(&ok).unwrap(),
            Value::String("created 3 stickies\n(audio content left out)\ndone".into())
        );
        let structured = json!({"result": {"structuredContent": {"n": 1}}});
        assert_eq!(
            tool_result(&structured).unwrap(),
            Value::String("{\"n\":1}".into())
        );
        let failed = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [
            {"type": "text", "text": "no node 9:9"}], "isError": true}});
        assert_eq!(tool_result(&failed).unwrap_err().0, "no node 9:9");
        let error = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": "unknown tool"}});
        assert_eq!(tool_result(&error).unwrap_err().0, "unknown tool");
    }

    #[test]
    fn an_image_reply_keeps_its_blocks_in_order() {
        let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [
            {"type": "text", "text": "frame 12"},
            {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"},
            {"type": "resource_link", "uri": "file:///x"},
            {"type": "text", "text": "1280x720"}]}});
        assert_eq!(
            tool_result(&reply).unwrap(),
            json!({"$margin_content": [
                {"type": "text", "text": "frame 12"},
                {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"},
                {"type": "text", "text": "(resource_link content left out)"},
                {"type": "text", "text": "1280x720"}]})
        );
    }

    #[test]
    fn an_error_reply_drops_its_image() {
        let reply = json!({"result": {"isError": true, "content": [
            {"type": "text", "text": "no frame"},
            {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}]}});
        assert_eq!(tool_result(&reply).unwrap_err().0, "no frame");
    }

    #[test]
    fn waiting_ends_when_the_editor_is_not_opening() {
        let link = DocLink::default();
        let started = std::time::Instant::now();
        assert!(link.wait_running(Duration::from_secs(20)).is_none());
        assert!(started.elapsed() < Duration::from_secs(1));
        link.set_opening(true);
        let started = std::time::Instant::now();
        assert!(link.wait_running(Duration::from_millis(100)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(100));
        let other = link.clone();
        let stop = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            other.set_opening(false);
        });
        let started = std::time::Instant::now();
        assert!(link.wait_running(Duration::from_secs(20)).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
        stop.join().unwrap();
    }

    #[test]
    fn a_file_the_editor_opens_by_path_is_never_the_documents_bytes() {
        use super::super::manifest::FileEditor;
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("clip.vid");
        std::fs::write(&video, b"not a document").unwrap();
        let editor = std::sync::Arc::new(FileEditor {
            opens_path: true,
            writes: vec!["proj".into()],
            ..FileEditor::default()
        });
        let link = DocLink::default();
        link.set_idle(true);
        let by_path = ExtensionBuffer::new(link.clone(), "Films")
            .with_editor(editor.clone())
            .with_file(video.clone());
        assert!(!by_path.file_holds_document(&video));
        assert!(by_path.file_holds_document(&dir.path().join("clip.proj")));
        // An idle editor is not asked to give the file's bytes as the document.
        assert!(by_path.bytes().is_err());
        // Another editor's idle tab reads its file, as before.
        let other = ExtensionBuffer::new(link, "Pictures").with_file(video.clone());
        assert!(other.file_holds_document(&video));
        assert_eq!(other.bytes().unwrap(), b"not a document");
    }

    #[test]
    fn a_stopped_editor_refuses_politely() {
        let buffer = ExtensionBuffer::new(DocLink::default(), "Boards");
        assert!(buffer.bytes().is_err());
        assert!(buffer.text().contains("Boards"));
        assert!(buffer.replace(0..0, "x").is_err());
        let tools = ExtensionTools::new(vec![json!({"name": "get_node"})], DocLink::default());
        assert!(tools.call("get_node", json!({})).is_err());
    }
}
