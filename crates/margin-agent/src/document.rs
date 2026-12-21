//! The narrow seam between an editor and the agent core: get the text,
//! replace a range, get the selection.

use std::ops::Range;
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
