//! Single-document mode, for a host application that has its own tabs and files and shows
//! GridCraft as the editor of one workbook it opened (`SheetApp::set_single_document`).
//!
//! The host opens and replaces the workbook itself with [`SheetApp::host_run`]. Everything else
//! that would make, open, switch or close a workbook or a window, or save it anywhere but through
//! the host, is refused in `SheetApp::run_command`, so shortcuts (Ctrl/Cmd+N, O, W, F4), key tips,
//! the command palette, links to other workbooks and control-channel or MCP calls cannot reach
//! it. The View tab's Window group and the Automate tab's Agent Control and Check for Updates are
//! not drawn. Combine it with `Chrome { title_bar: false, file_tab: false }`, which takes away the
//! title bar and the Backstage view.

use serde_json::Value as Json;

use crate::SheetApp;

/// Commands refused by id.
pub const REFUSED: &[&str] = &[
    "file.new",
    "file.open",
    "file.close",
    "file.saveAs",
    "file.revert",
    "view.newWindow",
    "view.arrangeAll",
    "view.hideWindow",
    "view.unhideWindow",
    "app.quit",
    "app.checkForUpdates",
    "help.checkForUpdates",
];

/// Command families refused by prefix: every window command.
pub const REFUSED_FAMILIES: &[&str] = &["window."];

/// Why `id` is refused in single-document mode, or `None` when it may run.
pub fn refused(id: &str, params: &Json) -> Option<String> {
    let switches = id == "view.switchWindows" && ["window", "doc"].iter().any(|k| params.get(*k).is_some_and(|v| !v.is_null()));
    // `file.save` with a path writes a copy somewhere else; without one it is the host's save.
    let writes_elsewhere = id.starts_with("file.") && params.get("path").is_some_and(|p| !p.is_null());
    let listed = REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|f| id.starts_with(f));
    (listed || switches || writes_elsewhere)
        .then(|| format!("{id} is not available here: this window edits one workbook, and the application around it opens, saves and closes files."))
}

impl SheetApp {
    /// Turns single-document mode on or off.
    pub fn set_single_document(&mut self, on: bool) {
        self.single_document = on;
    }

    /// Whether single-document mode is on.
    pub fn single_document(&self) -> bool {
        self.single_document
    }

    /// Runs a command for the host, which single-document mode lets through: the host's own
    /// `file.open` and `file.close` of the workbook it shows.
    pub fn host_run(&mut self, id: &str, params: Json) -> Result<Json, String> {
        let was = std::mem::replace(&mut self.host_command, true);
        let result = self.run(id, params);
        self.host_command = was;
        result
    }
}
