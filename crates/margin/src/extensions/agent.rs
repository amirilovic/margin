//! The agent core's way into an extension editor: its MCP tools, proxied over the control
//! channel, and its document as bytes for history snapshots, saves after a turn and undo.
//!
//! Both run on tokio threads and talk to the extension process directly. They follow the tab's
//! current document through a [`DocLink`], which the tab's view updates when the editor starts,
//! restarts or stops.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow};
use margin_agent::tools::{EditorTools, ToolError};
use margin_agent::{Selection, TextBuffer};
use margin_editor_protocol::protocol::HostMessage;
use serde_json::{Value, json};

use super::process::ExtensionProcess;

/// How long a tool call may take.
const TOOL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long encoding the document may take.
const ENCODE_TIMEOUT: Duration = Duration::from_secs(30);

/// The process and document id a tab's editor runs as, or `None` while it is not running.
#[derive(Clone, Default)]
pub struct DocLink(Arc<Mutex<Option<(Arc<ExtensionProcess>, String)>>>);

impl DocLink {
    pub fn set(&self, link: Option<(Arc<ExtensionProcess>, String)>) {
        *self.lock() = link;
    }

    pub fn get(&self) -> Option<(Arc<ExtensionProcess>, String)> {
        self.lock().clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(Arc<ExtensionProcess>, String)>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn running(&self) -> Result<(Arc<ExtensionProcess>, String)> {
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
        let (process, doc) = self
            .link
            .running()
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
fn tool_result(reply: &Value) -> Result<Value, ToolError> {
    if let Some(error) = reply.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("the tool failed");
        return Err(ToolError::new(message));
    }
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    let mut text = Vec::new();
    for block in result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(Value::as_str) {
                    text.push(t.to_string());
                }
            }
            Some(other) => text.push(format!("({other} content left out)")),
            None => {}
        }
    }
    let text = if text.is_empty() {
        result
            .get("structuredContent")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        text.join("\n")
    };
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(ToolError::new(text));
    }
    Ok(Value::String(text))
}

/// The tab's document as the agent core sees it: bytes, not text.
pub struct ExtensionBuffer {
    link: DocLink,
    /// What the agent reads when it asks for the file as text.
    description: String,
    /// The agent core took bytes to save and has not said how the write went.
    save_pending: AtomicBool,
}

impl ExtensionBuffer {
    pub fn new(link: DocLink, editor_label: &str) -> Self {
        Self {
            link,
            description: format!(
                "This file is not text. It is open in Margin's {editor_label} editor: read and change it with that editor's MCP tools, not with file reads and writes."
            ),
            save_pending: AtomicBool::new(false),
        }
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
        let (process, doc) = self.link.running()?;
        process.encode(&doc, ENCODE_TIMEOUT)
    }

    fn can_hold(&self, _bytes: &[u8]) -> bool {
        true
    }

    fn set_bytes(&self, bytes: &[u8]) -> Result<()> {
        let (process, doc) = self.link.running()?;
        process.send(HostMessage::Reload { doc }, Some(bytes.to_vec()));
        Ok(())
    }

    fn bytes_to_save(&self) -> Result<Vec<u8>> {
        let (process, doc) = self.link.running()?;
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
    fn tool_results_become_text_or_errors() {
        let ok = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [
            {"type": "text", "text": "created 3 stickies"},
            {"type": "image", "data": "...", "mimeType": "image/png"}]}});
        assert_eq!(
            tool_result(&ok).unwrap(),
            Value::String("created 3 stickies\n(image content left out)".into())
        );
        let failed = json!({"jsonrpc": "2.0", "id": 1, "result": {"content": [
            {"type": "text", "text": "no node 9:9"}], "isError": true}});
        assert_eq!(tool_result(&failed).unwrap_err().0, "no node 9:9");
        let error = json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32601, "message": "unknown tool"}});
        assert_eq!(tool_result(&error).unwrap_err().0, "unknown tool");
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
