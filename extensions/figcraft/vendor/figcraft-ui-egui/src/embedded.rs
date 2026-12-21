//! The embedded editor: FigCraft as the editor of one file inside a host application (Margin)
//! that has its own tabs, files and agent.
//!
//! [`FigApp::set_embedded`] turns it on. A board then shows the canvas and the bottom toolbar
//! with the canvas's own floating controls, and nothing else. A design file also keeps the Layers
//! panel and the Design panel (with its Prototype and Inspect tabs). Neither has the tab strip,
//! home screen, rail, Share, presence, help button or built-in agent. Commands that create, open, switch or
//! close files or windows are refused however they are asked for (shortcuts, menus, Actions,
//! drops), so the app always holds the one file the host gave it. The host itself still opens
//! that file through the control channel (`engine.execute`), which this does not check.

use crate::FigApp;

/// Commands an embedded editor refuses: they would create, open, switch or close a file or a
/// window, reach the built-in agent, share the file or open a panel the editor does not show.
const REFUSED: &[&str] = &[
    "file.new",
    "file.newBoard",
    "file.newFromTemplate",
    "file.open",
    "file.openRecent",
    "file.close",
    "file.reopenClosed",
    "file.duplicate",
    "file.moveTab",
    "file.saveAs",
    "file.recover",
    "file.revert",
    "file.versionHistory",
    "doc.switch",
    "doc.nextTab",
    "doc.previousTab",
    "doc.home",
    "window.new",
    "window.focus",
    "app.preferences",
    "app.quit",
    "app.checkForUpdates",
    "view.toggleUi",
    "view.minimize",
    "view.layers",
    "view.assets",
    "libraries.open",
    "vector.generate",
    "object.renameFromContent",
];

/// Command families an embedded editor refuses as a whole: the built-in agent, the home screen
/// and tabs, and live sessions and sharing (which need FigCraft's servers and its people panel).
const REFUSED_FAMILIES: &[&str] = &["agent.", "home.", "tab.", "live.", "share.", "collab."];

/// Whether an embedded editor refuses command `id`.
pub fn refuses(id: &str) -> bool {
    REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|family| id.starts_with(family))
}

impl FigApp {
    /// Make this app the editor of one file inside a host ([`crate::embedded`]), or not.
    pub fn set_embedded(&mut self, on: bool) {
        self.embedded = on;
        if on {
            self.ui.home = false;
            self.ui.board_panel = false;
            self.ui.mobile_panel = None;
            #[cfg(not(target_arch = "wasm32"))]
            self.disable_updates();
        }
    }

    /// The error for a command an embedded editor refuses, if `id` is one.
    pub(crate) fn embedded_refusal(&self, id: &str) -> Option<figcraft_engine::EngineError> {
        (self.embedded && refuses(id)).then(|| {
            figcraft_engine::EngineError::Disabled(id.into(), "this editor shows one file: the app around it opens, closes and switches files".into())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::refuses;

    #[test]
    fn file_and_tab_commands_are_refused_and_board_edits_are_not() {
        for id in ["file.new", "file.open", "file.close", "doc.switch", "doc.nextTab", "window.new", "agent.renameLayers", "live.start", "tab.close"]
        {
            assert!(refuses(id), "{id}");
        }
        for id in ["file.save", "file.import", "edit.undo", "board.timer", "board.vote", "tool.sticky", "view.zoomFit"] {
            assert!(!refuses(id), "{id}");
        }
    }
}
