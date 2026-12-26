//! WordCraft's clipboard on Linux: text goes through Margin.
//!
//! The editor has no window, and on Wayland only a process with a window may read or set the
//! clipboard. So the craft clipboard's backend here asks Margin for the text (`clipboard/read`)
//! and gives it text to set (`clipboard/write`), as `margin_editor::clipboard` does for the
//! editors that read egui's paste event. Pictures, HTML and file lists do not cross: a copy keeps
//! every flavour WordCraft offers in this process (so a copy and paste inside one document keeps
//! its formatting), and Margin gets the text flavour.

use std::path::PathBuf;

use craft::platform::clipboard::{
    ClipboardBackend, ClipboardError, ClipboardImage, Flavor, HTML, TEXT,
};
use margin_editor::clipboard::system;

/// The text Margin's clipboard held after our last write, with the flavours that went with it.
#[derive(Default)]
pub struct MarginClipboard {
    held: Vec<Flavor>,
    held_text: Option<String>,
}

impl MarginClipboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// The clipboard's text, from Margin.
    fn text() -> Option<String> {
        system().read_text()
    }
}

impl ClipboardBackend for MarginClipboard {
    fn write(&mut self, flavors: &[Flavor]) -> Result<usize, ClipboardError> {
        self.held = flavors.to_vec();
        self.held_text = None;
        let Some((index, text)) = flavors
            .iter()
            .enumerate()
            .find(|(_, f)| f.mime == TEXT)
            .and_then(|(i, f)| Some((i, String::from_utf8(f.data.clone()).ok()?)))
        else {
            return Ok(0);
        };
        system()
            .write_text(&text)
            .map_err(|_| ClipboardError::Unavailable)?;
        self.held_text = Some(text);
        Ok(index)
    }

    fn read(&mut self, mimes: &[&str], limit: u64) -> Result<Option<Flavor>, ClipboardError> {
        let wants_text = mimes.iter().any(|m| *m == TEXT);
        let text = if wants_text || mimes.iter().any(|m| self.held.iter().any(|f| f.mime == *m)) {
            Self::text()
        } else {
            None
        };
        // Our own copy is still what Margin holds: answer with the richer flavour it came with.
        if text.is_some()
            && text == self.held_text
            && let Some(flavor) = mimes
                .iter()
                .find_map(|m| self.held.iter().find(|f| f.mime == *m))
        {
            return Ok(Some(flavor.clone()));
        }
        match text {
            Some(text) if wants_text => {
                if text.len() as u64 > limit {
                    return Err(ClipboardError::TooLarge { limit });
                }
                Ok(Some(Flavor::new(TEXT, text.into_bytes())))
            }
            _ => Ok(None),
        }
    }

    fn read_image(&mut self, _limit: u64) -> Result<Option<ClipboardImage>, ClipboardError> {
        Ok(None)
    }

    fn read_files(&mut self, _limit: usize) -> Result<Option<Vec<PathBuf>>, ClipboardError> {
        Ok(None)
    }

    /// Asked a few times a second, so it does not ask Margin: text is assumed to be there, and a
    /// paste of nothing does nothing.
    fn has(&mut self, mimes: &[&str]) -> bool {
        mimes
            .iter()
            .any(|m| *m == TEXT || self.held.iter().any(|f| f.mime == *m))
    }

    fn formats(&mut self) -> Vec<String> {
        let mut formats = vec![TEXT.to_string()];
        if self.held.iter().any(|f| f.mime == HTML) {
            formats.push(HTML.to_string());
        }
        formats
    }
}
