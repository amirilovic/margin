//! What Paste puts into a Markdown document.

use gpui::App;

/// The clipboard as Markdown: text as it is.
pub fn clipboard_markdown(cx: &App) -> Option<String> {
    cx.read_from_clipboard()?.text()
}
