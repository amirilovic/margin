//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
//! host's own window, tabs and file handling. [`VectorcraftApp::embedded`] turns it on. The window
//! then has no title bar (menus, Home, Discord, search, workspace switcher), no document tab strip
//! and no Home screen, and every command that creates, opens, closes, switches, saves, exports or
//! prints documents, opens a window of its own or reaches the updater, scripts or the agent
//! settings is refused by [`VectorcraftApp::run`], so a menu, a shortcut, the command palette, a
//! panel and a control request are all refused in the one place. The host hands the app its
//! document's bytes and writes the file itself.
//!
//! [`VectorcraftApp::embedded`]: crate::VectorcraftApp::embedded

/// `file.*` commands that keep working: they read or change the open document only. Every other
/// `file.*` command (new, open, save, close, export, print, package, recent files, recovery) is
/// refused. `file.place` stays so Place works through the host's file panels; a caller that names
/// a file on disk is refused by [`blocked_call`].
const FILE_ALLOWED: &[&str] = &["file.info", "file.documentColorMode", "file.documentSetup", "file.place", "file.place.info"];

/// `document.*` commands that leave the open document, open or save one, or switch to another.
const DOCUMENT_BLOCKED: &[&str] =
    &["document.activate", "document.move", "document.open", "document.save", "document.setSaved", "document.export"];

/// Commands outside `file.*` and `document.*` that open, create or switch documents or windows,
/// or reach the app's own files, settings pages, scripts or updates.
const BLOCKED: &[&str] = &[
    "app.home",
    "app.quit",
    "app.language",
    "edit.newDocumentFromState",
    "help.checkForUpdates",
    "help.discord",
    "help.safeMode",
    "prefs.agents",
    "prefs.import",
    "prefs.export",
    "window.newWindow",
    "window.nextDocument",
    "window.previousDocument",
    "window.workspace.import",
    "window.workspace.export",
];

/// Prefixes of commands that are refused whole.
const BLOCKED_PREFIXES: &[&str] = &["window.arrange.", "script.", "recovery.", "file.recovery."];

/// Parameters that name a file on disk to read or write.
const PATH_PARAMS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];

/// Whether a parameter value names a file: a string, or a list holding one. An object id, which
/// some commands take as `path`, is a number.
fn is_file_name(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(_) => true,
        serde_json::Value::Array(items) => items.iter().any(is_file_name),
        _ => false,
    }
}

/// Export commands the person at the keyboard runs through Export As: the screen itself, the
/// options dialogs that run a command on OK (Save as PDF, Export As SVG) and the retry after the
/// replace-files question. Each writes one file through the host's save panel. [`blocked`] lets
/// them through; [`blocked_for_agent`] and [`blocked_call`] still refuse them.
const PERSON_EXPORT: &[&str] = &["file.exportAs", "file.export.svg", "file.export.pdf"];

/// Whether embedded mode refuses command `id` for the person at the keyboard. Their Export As
/// route ([`PERSON_EXPORT`]) runs; everything [`blocked_for_agent`] refuses otherwise stays refused.
pub fn blocked(id: &str) -> bool {
    !PERSON_EXPORT.contains(&id) && blocked_for_agent(id)
}

/// Whether embedded mode refuses command `id` for a caller that is not the person (an agent):
/// everything [`blocked`] refuses, and the person's export commands too.
pub fn blocked_for_agent(id: &str) -> bool {
    if id.starts_with("file.") {
        return !FILE_ALLOWED.contains(&id);
    }
    if id.starts_with("document.export") {
        return true;
    }
    DOCUMENT_BLOCKED.contains(&id) || BLOCKED.contains(&id) || BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p))
}

/// Whether embedded mode refuses this call of command `id` from a caller that is not the person
/// at the keyboard (an agent): a refused command, or a call that names a file on disk.
pub fn blocked_call(id: &str, params: &serde_json::Value) -> bool {
    let names_a_file = PATH_PARAMS.iter().any(|k| params.get(*k).is_some_and(is_file_name));
    blocked_for_agent(id) || names_a_file
}

/// The refusal for a blocked command.
pub(crate) fn refusal(id: &str) -> String {
    format!("{id} is not available here: the host owns the file and its window")
}

#[cfg(test)]
mod tests {
    #[test]
    fn blocks_document_lifecycle_but_not_editing() {
        for id in [
            "file.new",
            "file.open",
            "file.save",
            "file.saveAs",
            "file.close",
            "file.exportForScreens",
            "file.export.png",
            "document.export",
            "file.print",
            "document.open",
            "document.activate",
            "window.newWindow",
            "window.nextDocument",
            "app.home",
        ] {
            assert!(super::blocked(id), "{id}");
        }
        for id in ["edit.undo", "paint.setFill", "file.info", "file.place", "view.fitArtboard", "document.inspect", "document.setup"] {
            assert!(!super::blocked(id), "{id}");
        }
    }

    #[test]
    fn lets_the_person_export_but_not_the_agent() {
        use serde_json::json;
        for id in super::PERSON_EXPORT {
            assert!(!super::blocked(id), "{id}");
            assert!(super::blocked_for_agent(id), "{id}");
            assert!(super::blocked_call(id, &json!({})), "{id}");
        }
        for id in ["file.exportForScreens", "file.export.png", "document.export", "document.exportSelection", "file.save"] {
            assert!(super::blocked(id), "{id}");
            assert!(super::blocked_for_agent(id), "{id}");
        }
        assert!(!super::blocked_for_agent("edit.undo"));
    }

    #[test]
    fn refuses_calls_that_name_a_file() {
        use serde_json::json;
        assert!(super::blocked_call("file.place", &json!({"path": "/tmp/x.png"})));
        assert!(!super::blocked_call("file.place", &json!({"dataBase64": "iVBOR"})));
    }
}
