//! The narrow seam between an editor and the agent core: get the text,
//! replace a range, get the selection.

use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;

/// The person's current selection in a text document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Selection {
    /// Byte range into the document text.
    pub range: Range<usize>,
}

/// A text document the agent can read and edit. The built-in editors
/// implement this; [`MemoryDocument`] is the headless version.
///
/// Ranges are byte offsets into [`TextBuffer::text`] and must fall on
/// character boundaries.
pub trait TextBuffer: Send + Sync {
    /// The whole text.
    fn text(&self) -> String;

    /// Replace `range` with `text`.
    fn replace(&self, range: Range<usize>, text: &str) -> anyhow::Result<()>;

    /// The person's selection, if any.
    fn selection(&self) -> Option<Selection>;

    /// Called after the agent core wrote the document's text to disk, so the
    /// editor can clear its dirty mark. The default does nothing.
    fn saved(&self) {}

    /// Replace the whole text.
    fn set_text(&self, text: &str) -> anyhow::Result<()> {
        let len = self.text().len();
        self.replace(0..len, text)
    }

    /// The document as the bytes of its file, without saving it. The agent core compares these
    /// and keeps them as history snapshots. A text document's bytes are its text; an extension
    /// editor encodes its document.
    fn bytes(&self) -> anyhow::Result<Vec<u8>> {
        Ok(self.text().into_bytes())
    }

    /// Whether [`TextBuffer::set_bytes`] can take `bytes`. A text document takes only UTF-8.
    fn can_hold(&self, bytes: &[u8]) -> bool {
        std::str::from_utf8(bytes).is_ok()
    }

    /// Replace the document with the bytes of a file: a reload or an undo.
    fn set_bytes(&self, bytes: &[u8]) -> anyhow::Result<()> {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| anyhow::anyhow!("the version is not UTF-8 text"))?;
        self.set_text(text)
    }

    /// The bytes the agent core writes when it saves after a turn. An extension editor counts
    /// this as a save it waits to hear about, through [`TextBuffer::saved`] or
    /// [`TextBuffer::save_failed`]. The default is [`TextBuffer::bytes`].
    fn bytes_to_save(&self) -> anyhow::Result<Vec<u8>> {
        self.bytes()
    }

    /// The agent core could not write the bytes from [`TextBuffer::bytes_to_save`].
    fn save_failed(&self, _error: &str) {}

    /// Whether the editor shows the document as a rendered page that
    /// [`TextBuffer::render_page`] can capture: a page editor.
    fn renders_page(&self) -> bool {
        false
    }

    /// A PNG of the rendered page as the editor shows it now.
    fn render_page(&self) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("this editor has no rendered page")
    }

    /// Whether the file at `path` holds the document's bytes. An editor that opens a file by
    /// path (a video it edits as a project) says false: the file is a source the core never
    /// reads and never copies into the history, and an outside change to it is not a change of
    /// the document. The default is true.
    fn file_holds_document(&self, _path: &Path) -> bool {
        true
    }

    /// Whether the agent core follows the document: reloads it when the file changes, saves it
    /// after a turn and records each change in the history. A preview that only shows the file
    /// returns false, and the agent changes the file with its own tools. The default is true.
    fn tracks_document(&self) -> bool {
        true
    }
}

/// An in-memory [`TextBuffer`], used by the CLI and tests.
#[derive(Debug, Default)]
pub struct MemoryDocument {
    state: Mutex<MemoryState>,
}

#[derive(Debug, Default)]
struct MemoryState {
    text: String,
    selection: Option<Selection>,
    dirty: bool,
}

impl MemoryDocument {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            state: Mutex::new(MemoryState {
                text: text.into(),
                selection: None,
                dirty: false,
            }),
        }
    }

    /// Set the person's selection. Fails when the range is out of bounds or
    /// not on character boundaries.
    pub fn set_selection(&self, selection: Option<Range<usize>>) -> anyhow::Result<()> {
        let mut state = lock(&self.state);
        if let Some(range) = &selection {
            check_range(&state.text, range)?;
        }
        state.selection = selection.map(|range| Selection { range });
        Ok(())
    }

    /// Whether the text changed since the last [`TextBuffer::saved`].
    pub fn is_dirty(&self) -> bool {
        lock(&self.state).dirty
    }
}

impl TextBuffer for MemoryDocument {
    fn text(&self) -> String {
        lock(&self.state).text.clone()
    }

    fn replace(&self, range: Range<usize>, text: &str) -> anyhow::Result<()> {
        let mut state = lock(&self.state);
        check_range(&state.text, &range)?;
        state.text.replace_range(range, text);
        state.selection = None;
        state.dirty = true;
        Ok(())
    }

    fn selection(&self) -> Option<Selection> {
        lock(&self.state).selection.clone()
    }

    fn saved(&self) {
        lock(&self.state).dirty = false;
    }
}

fn check_range(text: &str, range: &Range<usize>) -> anyhow::Result<()> {
    if range.start > range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        anyhow::bail!(
            "range {}..{} is not valid in a {}-byte document",
            range.start,
            range.end,
            text.len()
        );
    }
    Ok(())
}

/// Lock a mutex, recovering the data if another thread panicked while holding it.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn replace_and_select() {
        let doc = MemoryDocument::new("héllo world");
        doc.replace(0..6, "Hi").unwrap();
        assert_eq!(doc.text(), "Hi world");
        assert!(doc.is_dirty());
        assert!(doc.replace(0..100, "x").is_err());
        doc.set_selection(Some(3..8)).unwrap();
        assert_eq!(doc.selection().unwrap().range, 3..8);
        doc.saved();
        assert!(!doc.is_dirty());
        let doc = MemoryDocument::new("é");
        assert!(doc.replace(1..2, "x").is_err());
    }
}
