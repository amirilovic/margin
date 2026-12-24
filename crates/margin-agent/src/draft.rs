//! The `save_draft` tool: how the agent saves an untitled draft.
//!
//! The tool belongs to Margin, not to the editor, so it does not go through
//! [`crate::tools::FilteredTools`]. That filter hides every tool whose name has the word `save`.
//! The MCP server lists it only while the document is an untitled draft, and calls a
//! [`DraftSaver`] that the app provides. After a save the chat moves to the new path in place,
//! through the relocation channel of [`crate::file_chat::FileChat`].

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::mpsc;

/// The tool's name, as the agent calls it.
pub const SAVE_DRAFT: &str = "save_draft";

/// Sentence the MCP server's instructions gain while the document is an untitled draft.
pub const DRAFT_INSTRUCTIONS: &str = "This document is an untitled draft. To save it, call \
     save_draft with the absolute path to save it at. Never write a copy with other tools: \
     save_draft moves the draft itself, and the tab, the chat and this session continue on the \
     saved file. The draft's file may not exist on disk yet, so read and change the document \
     only with the tools of this server.";

/// The text that stands in for a link to the document while its file is not on disk yet.
pub fn not_on_disk(name: &str) -> String {
    format!(
        "The document {name} is not on disk yet. Read and change it only with the tools of \
         Margin's MCP server; do not look for its file."
    )
}

/// What the app does when the agent saves the draft.
pub trait DraftSaver: Send + Sync {
    /// Where the draft was saved, or `None` while it is still a draft.
    fn saved_at(&self) -> Option<PathBuf>;

    /// Save the draft at `path`, and return the path it was saved at. The error text goes back
    /// to the agent. Blocks until the app has moved the draft, so call it off the async threads.
    fn save(&self, path: &str) -> Result<PathBuf, String>;
}

/// What a per-file MCP server needs for the draft tool.
#[derive(Clone)]
pub struct DraftTools {
    pub saver: Arc<dyn DraftSaver>,
    /// Told the new path after each successful save, so the chat can move.
    pub relocated: mpsc::UnboundedSender<PathBuf>,
}

/// The tool definition, as MCP JSON.
pub fn save_draft_tool() -> Value {
    json!({
        "name": SAVE_DRAFT,
        "description": "Save this untitled draft at `path` (absolute; a missing extension is \
            added). Creates missing folders. Refuses an existing file. The tab, the chat and \
            this session continue on the saved file. Use this to save the draft; never write a \
            copy with other tools.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Absolute path of the file to create, for example /Users/me/Documents/Weekly notes.md."
                }
            },
            "required": ["path"]
        },
        "annotations": {"title": "Save draft", "readOnlyHint": false, "destructiveHint": false}
    })
}

impl DraftTools {
    /// Runs the tool. The result text names the final path.
    pub fn call(&self, args: Value) -> Result<String, String> {
        if let Some(saved) = self.saver.saved_at() {
            return Err(already_saved(&saved));
        }
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.trim().is_empty())
            .ok_or_else(|| {
                "save_draft needs a `path`: the absolute path to save at.".to_string()
            })?;
        let saved = self.saver.save(path)?;
        let _ = self.relocated.send(saved.clone());
        Ok(format!(
            "Saved the draft at {}. The tab, the chat and this session continue on that file.",
            saved.display()
        ))
    }
}

/// The error for a call after the draft was saved.
pub fn already_saved(path: &std::path::Path) -> String {
    format!(
        "This document is already saved at {}. save_draft only saves an untitled draft.",
        path.display()
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        saved: Mutex<Option<PathBuf>>,
        result: Result<PathBuf, String>,
    }

    impl DraftSaver for Fake {
        fn saved_at(&self) -> Option<PathBuf> {
            self.saved.lock().unwrap().clone()
        }
        fn save(&self, _path: &str) -> Result<PathBuf, String> {
            let result = self.result.clone();
            if let Ok(path) = &result {
                *self.saved.lock().unwrap() = Some(path.clone());
            }
            result
        }
    }

    fn tools(result: Result<PathBuf, String>) -> (DraftTools, mpsc::UnboundedReceiver<PathBuf>) {
        let (relocated, rx) = mpsc::unbounded_channel();
        let saver = Arc::new(Fake {
            saved: Mutex::new(None),
            result,
        });
        (DraftTools { saver, relocated }, rx)
    }

    #[test]
    fn a_save_names_the_final_path_and_tells_the_chat_to_move() {
        let (tools, mut rx) = tools(Ok(PathBuf::from("/notes/Weekly notes.md")));
        let text = tools.call(json!({"path": "/notes/Weekly notes"})).unwrap();
        assert!(text.contains("/notes/Weekly notes.md"), "{text}");
        assert_eq!(
            rx.try_recv().unwrap(),
            PathBuf::from("/notes/Weekly notes.md")
        );
    }

    #[test]
    fn a_refused_save_moves_nothing() {
        let (tools, mut rx) = tools(Err("a.md already exists.".into()));
        let err = tools.call(json!({"path": "/a.md"})).unwrap_err();
        assert_eq!(err, "a.md already exists.");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_call_after_the_save_says_where_the_file_is() {
        let (tools, _rx) = tools(Ok(PathBuf::from("/notes/a.md")));
        tools.call(json!({"path": "/notes/a.md"})).unwrap();
        let err = tools.call(json!({"path": "/notes/b.md"})).unwrap_err();
        assert!(err.contains("already saved at /notes/a.md"), "{err}");
    }

    #[test]
    fn a_call_without_a_path_is_an_error() {
        let (tools, _rx) = tools(Ok(PathBuf::from("/a.md")));
        assert!(tools.call(json!({})).is_err());
        assert!(tools.call(json!({"path": " "})).is_err());
    }
}
