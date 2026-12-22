//! T3a's [`TextBuffer`] for a tab's live editor.
//!
//! The agent core calls the buffer from tokio threads, but the editor lives
//! on the GPUI thread. Each call becomes a [`BufferOp`] sent to the tab's
//! [`super::ChatPanel`], which applies it to the editor and answers. The
//! calling thread waits for the answer. The GPUI thread never waits for
//! tokio, so the two cannot deadlock.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use margin_agent::{Selection, TextBuffer};

/// How long a tokio thread waits for the GPUI thread before giving up.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

/// Set when the caller stopped waiting, so a late edit is not applied after
/// the agent core was told it failed.
pub type Withdrawn = Arc<AtomicBool>;

/// One request from the agent core to the editor. Edits answer with the
/// editor's whole text afterwards.
pub enum BufferOp {
    Text(std_mpsc::Sender<String>),
    Replace {
        range: Range<usize>,
        text: String,
        withdrawn: Withdrawn,
        reply: std_mpsc::Sender<anyhow::Result<String>>,
    },
    /// Replace the whole text in one step on the GPUI thread.
    SetText {
        text: String,
        withdrawn: Withdrawn,
        reply: std_mpsc::Sender<anyhow::Result<String>>,
    },
    Selection(std_mpsc::Sender<Option<Selection>>),
    /// The agent core wrote this text to disk.
    Saved(String),
    /// A PNG of the rendered page (the HTML editor).
    RenderPage(std_mpsc::Sender<anyhow::Result<Vec<u8>>>),
}

pub struct EditorBuffer {
    ops: UnboundedSender<BufferOp>,
    /// Whether the editor has a rendered page, for the `render_page` tool.
    renders: bool,
    /// The text as last read or written. It is what `saved()` reports, and
    /// the answer when the GPUI thread is gone.
    last_text: Mutex<String>,
}

impl EditorBuffer {
    pub fn new(ops: UnboundedSender<BufferOp>, text: String) -> Self {
        Self {
            ops,
            renders: false,
            last_text: Mutex::new(text),
        }
    }

    /// The editor shows a rendered page the agent can capture.
    pub fn with_rendered_page(mut self) -> Self {
        self.renders = true;
        self
    }

    fn ask<T>(&self, op: impl FnOnce(std_mpsc::Sender<T>) -> BufferOp) -> Option<T> {
        let (tx, rx) = std_mpsc::channel();
        self.ops.unbounded_send(op(tx)).ok()?;
        rx.recv_timeout(ANSWER_TIMEOUT).ok()
    }

    /// Runs an edit and records the text it left.
    fn edit(
        &self,
        op: impl FnOnce(Withdrawn, std_mpsc::Sender<anyhow::Result<String>>) -> BufferOp,
    ) -> anyhow::Result<()> {
        let withdrawn: Withdrawn = Arc::new(AtomicBool::new(false));
        let flag = withdrawn.clone();
        match self.ask(|reply| op(flag, reply)) {
            Some(Ok(text)) => {
                *lock(&self.last_text) = text;
                Ok(())
            }
            Some(Err(err)) => Err(err),
            None => {
                withdrawn.store(true, Ordering::SeqCst);
                Err(anyhow::anyhow!(
                    "the editor for this file did not answer; it may be closed"
                ))
            }
        }
    }
}

impl TextBuffer for EditorBuffer {
    fn text(&self) -> String {
        match self.ask(BufferOp::Text) {
            Some(text) => {
                *lock(&self.last_text) = text.clone();
                text
            }
            None => lock(&self.last_text).clone(),
        }
    }

    fn replace(&self, range: Range<usize>, text: &str) -> anyhow::Result<()> {
        let text = text.to_string();
        self.edit(|withdrawn, reply| BufferOp::Replace {
            range,
            text,
            withdrawn,
            reply,
        })
    }

    fn set_text(&self, text: &str) -> anyhow::Result<()> {
        let text = text.to_string();
        self.edit(|withdrawn, reply| BufferOp::SetText {
            text,
            withdrawn,
            reply,
        })
    }

    fn selection(&self) -> Option<Selection> {
        self.ask(BufferOp::Selection).flatten()
    }

    fn renders_page(&self) -> bool {
        self.renders
    }

    fn render_page(&self) -> anyhow::Result<Vec<u8>> {
        self.ask(BufferOp::RenderPage).unwrap_or_else(|| {
            Err(anyhow::anyhow!(
                "the editor for this file did not answer; it may be closed"
            ))
        })
    }

    fn saved(&self) {
        // The agent core reads or sets the text right before it writes, so
        // `last_text` is exactly what is on disk now.
        let text = lock(&self.last_text).clone();
        let _ = self.ops.unbounded_send(BufferOp::Saved(text));
    }
}

/// Narrow a replacement to the part that differs, so a whole-text write
/// (`fs/write_text_file`, undo) only touches what changed and the person's
/// caret elsewhere stays put. Returns `None` when nothing changes.
pub fn narrow_edit(
    current: &str,
    range: Range<usize>,
    new: &str,
) -> Option<(Range<usize>, String)> {
    let old = current.get(range.clone())?;
    if old == new {
        return None;
    }
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let max_suffix = old.len().min(new.len()) - prefix;
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    let start = range.start + prefix;
    let end = range.end - suffix;
    Some((start..end, new[prefix..new.len() - suffix].to_string()))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrows_to_the_changed_part() {
        let doc = "# A\n\nbody\n";
        // A whole-text write that inserts a line in the middle.
        assert_eq!(
            narrow_edit(doc, 0..doc.len(), "# A\n\n## Summary\n\nbody\n"),
            Some((5..5, "## Summary\n\n".to_string()))
        );
        assert_eq!(narrow_edit(doc, 0..doc.len(), doc), None);
        assert_eq!(
            narrow_edit("aéb", 0..4, "aüb"),
            Some((1..3, "ü".to_string()))
        );
        assert_eq!(narrow_edit("abc", 0..3, ""), Some((0..3, String::new())));
        assert_eq!(
            narrow_edit("aa", 0..2, "aaa"),
            Some((2..2, "a".to_string()))
        );
        assert_eq!(narrow_edit("abc", 1..9, "x"), None);
    }
}
