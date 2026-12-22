//! The edits a view applies to its text: replacements in source bytes and where the caret goes.

use std::ops::Range;

use crate::Spot;

/// One replacement in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
}

/// Replacements that do not overlap, and the caret's source offset after them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub changes: Vec<Change>,
    pub caret: usize,
    /// Text to select after the edit, from the caret back, in bytes.
    pub select_back: usize,
}

impl Edit {
    pub fn one(range: Range<usize>, text: impl Into<String>, caret: usize) -> Self {
        Self {
            changes: vec![Change {
                range,
                text: text.into(),
            }],
            caret,
            select_back: 0,
        }
    }

    /// The changes from the last to the first, the order to apply them in.
    pub fn ordered(&self) -> Vec<Change> {
        let mut changes = self.changes.clone();
        changes.sort_by_key(|c| std::cmp::Reverse(c.range.start));
        changes
    }

    /// The source after the edit.
    pub fn apply(&self, src: &str) -> String {
        let mut out = src.to_string();
        for change in self.ordered() {
            out.replace_range(change.range, &change.text);
        }
        out
    }
}

/// What a key does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Edit(Edit),
    /// Only moves the caret, to a source offset in `Spot`.
    Move(Spot, usize),
    None,
}

/// Where the caret is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub spot: Spot,
    /// Shown offset in the spot's field.
    pub at: usize,
}
