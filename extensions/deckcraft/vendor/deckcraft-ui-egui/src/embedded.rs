//! The embedded editor option: a host application that has its own tabs, files and windows shows
//! DeckCraft as the editor of one presentation it opened ([`SlideApp::set_embedded`]).
//!
//! When it is on, the window draws the ribbon (without its File tab), the slide list, the task
//! panes, the canvas, the notes and the status bar. The title bar row (Quick Access Toolbar, title,
//! search, Present, Comments, the appearance toggle) and the File tab's view (Backstage, which is
//! also the start screen) are not drawn. Commands that create, open, switch, close, save as,
//! export or recover files, or open other windows, are refused in [`SlideApp::run`], so shortcuts,
//! the ribbon, menus, the command palette and the control channel cannot reach them, and the
//! palette lists none of them. Save (Cmd+S, `file.save` without a path) becomes a request the host
//! takes with [`SlideApp::take_save_request`]. The host opens its file with the session's
//! `file.openBytes`, which the option does not check.

use crate::SlideApp;

/// Commands an embedded editor refuses.
pub const REFUSED: &[&str] = &[
    "file.new",
    "file.open",
    "file.openBytes",
    "file.adopt",
    "file.close",
    "file.revert",
    "file.saveAs",
    "file.saveTemplate",
    "file.export",
    "window.next",
    "view.newWindow",
    "show.presenter",
    "app.home",
    "app.backstage",
    "app.closePresentation",
    "app.openDialog",
    "app.saveAsDialog",
    "app.exportDialog",
    "app.print",
    "app.checkUpdates",
    "app.preferences",
    "app.links",
];

/// Command families an embedded editor refuses.
pub const REFUSED_FAMILIES: &[&str] = &["file.recovery."];

/// Why an embedded editor refuses `id`, or `None` when it runs.
pub fn refused(id: &str) -> Option<String> {
    (REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|f| id.starts_with(f)))
        .then(|| format!("{id} is not available here: the app this presentation is open in handles files and windows"))
}

impl SlideApp {
    /// Turns the embedded editor option on or off (see the module documentation).
    pub fn set_embedded(&mut self, on: bool) {
        self.embedded = on;
        if on {
            self.backstage = None;
        }
    }

    pub fn is_embedded(&self) -> bool {
        self.embedded
    }

    /// Whether the person asked to save (Cmd+S, `file.save`) since the last call. Only an
    /// embedded editor asks; it leaves saving to the host.
    pub fn take_save_request(&mut self) -> bool {
        std::mem::take(&mut self.embedded_save)
    }
}
