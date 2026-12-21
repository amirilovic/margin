//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
//! host's own window, tabs and file handling. [`WordApp::embedded`] turns it on. The window then
//! has no title bar, no File tab or Backstage, and no Share button, and every command that
//! creates, opens, closes, saves, prints, exports or switches documents or windows is disabled
//! and refused, from the ribbon, from shortcuts and from the control channel alike.
//!
//! [`WordApp::embedded`]: crate::WordApp::embedded

/// `file.*` commands that keep working: they read or change the open document only.
const FILE_ALLOWED: &[&str] = &[
    "file.properties",
    "file.setAuthor",
    "file.inspect",
    "file.accessibility",
    "file.compatibility",
    "file.strictReport",
    "file.listTemplates",
    "file.privacy",
    "file.privacyOptions",
];

/// Other commands that leave the document, open another one or a window, or reach the app's own
/// files, settings pages, printing or updates.
const BLOCKED: &[&str] = &[
    "ui.backstage",
    "ui.quit",
    "ui.closeWindow",
    "ui.openFileDialog",
    "ui.fileBrowser",
    "ui.startScreen",
    "ui.makeDefaultApp",
    "ui.checkForUpdates",
    "ui.discord",
    "ui.saveChanges",
    "ui.saveAsTemplate",
    "ui.print",
    "ui.printPage",
    "ui.printSubmit",
    "ui.printSettings",
    "ui.recentRemove",
    "ui.recentClear",
    "ui.recoveryDiscard",
    "ui.openRecipientList",
    "ui.displayServer",
    "view.newWindow",
    "view.switchWindows",
    "view.arrangeAll",
    "view.sideBySide",
    "view.syncScroll",
];

/// How long the caret blinks after it last moved, in milliseconds: ten blink phases. Then it stays
/// on and the editor asks for no more frames until something changes.
pub const BLINK_TIMEOUT_MS: f64 = 5300.0;

/// Whether embedded mode refuses command `id`.
pub fn blocked(id: &str) -> bool {
    if id.starts_with("file.") {
        return !FILE_ALLOWED.contains(&id);
    }
    BLOCKED.contains(&id)
}

/// The refusal for a blocked command.
pub(crate) fn refusal(id: &str) -> String {
    format!("{id} is not available here: the host owns the file and its window")
}

impl crate::WordApp {
    /// Where `rect`, in points on page `page` (zero-based) of the active document, showed in the
    /// last pass, in egui points; `None` when that page was not on screen. A host uses it to place
    /// its own outline over the selection.
    pub fn page_rect_on_screen(&self, page: usize, rect: egui::Rect) -> Option<egui::Rect> {
        let placed = self.canvas.shown.pages.iter().find(|placed| placed.page == page)?;
        let point = |p: egui::Pos2| placed.to_screen(craft::behavior::kurbo::Point::new(f64::from(p.x), f64::from(p.y)));
        Some(egui::Rect::from_two_pos(point(rect.min), point(rect.max)))
    }

    /// The canvas body on screen in the last pass, where the pages show.
    pub fn canvas_rect_on_screen(&self) -> egui::Rect {
        self.canvas.shown.view
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn blocks_document_lifecycle_but_not_editing() {
        for id in ["file.new", "file.open", "file.save", "file.saveAs", "file.close", "file.exportPdf", "ui.backstage", "view.newWindow"] {
            assert!(super::blocked(id), "{id}");
        }
        for id in ["text.insert", "edit.undo", "file.properties", "view.zoom", "format.bold"] {
            assert!(!super::blocked(id), "{id}");
        }
    }
}
