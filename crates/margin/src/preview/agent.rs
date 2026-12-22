//! What the agent core sees of a preview: no document to read or edit. The agent changes the
//! file with its own tools, and the core neither saves it nor records history for it.

use anyhow::{Result, anyhow};
use margin_agent::tools::{EditorTools, ToolError};
use margin_agent::{Selection, TextBuffer};
use serde_json::Value;

use crate::editors::MediaKind;

pub struct PreviewBuffer {
    description: String,
}

impl PreviewBuffer {
    pub fn new(kind: MediaKind) -> Self {
        Self {
            description: format!(
                "This file is {} that Margin shows in a preview. Margin has no editor for it, \
                 so there is no document to read or edit here: read and change the file on disk \
                 with your own tools.",
                match kind {
                    MediaKind::Image => "an image",
                    MediaKind::Video => "a video",
                    MediaKind::Audio => "an audio file",
                }
            ),
        }
    }
}

impl TextBuffer for PreviewBuffer {
    fn text(&self) -> String {
        self.description.clone()
    }

    fn replace(&self, _range: std::ops::Range<usize>, _text: &str) -> Result<()> {
        Err(anyhow!("{}", self.description))
    }

    fn selection(&self) -> Option<Selection> {
        None
    }

    fn bytes(&self) -> Result<Vec<u8>> {
        Ok(Vec::new())
    }

    fn can_hold(&self, _bytes: &[u8]) -> bool {
        false
    }

    fn set_bytes(&self, _bytes: &[u8]) -> Result<()> {
        Err(anyhow!("{}", self.description))
    }

    fn tracks_document(&self) -> bool {
        false
    }
}

/// A preview gives the agent no editor tools.
pub struct NoTools;

impl EditorTools for NoTools {
    fn tools(&self) -> Vec<Value> {
        Vec::new()
    }

    fn call(&self, name: &str, _args: Value) -> Result<Value, ToolError> {
        Err(ToolError(format!(
            "{name}: a preview has no editor tools; change the file with your own tools"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_has_no_document() {
        let buffer = PreviewBuffer::new(MediaKind::Video);
        assert!(!buffer.tracks_document());
        assert!(buffer.text().contains("a video"));
        assert!(buffer.replace(0..0, "x").is_err());
        assert!(buffer.selection().is_none());
        assert!(NoTools.tools().is_empty());
    }
}
