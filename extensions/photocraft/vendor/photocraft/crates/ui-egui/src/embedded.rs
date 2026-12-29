//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
//! host's own window, tabs and file handling. [`PhotocraftApp::embedded`] turns it on. The window
//! then has no title bar (menus, search, workspace switcher), no document tab strip and no Home
//! screen, and every command that creates, opens, closes, switches, saves, exports or prints
//! documents, opens a window of its own, or reaches plug-ins, scripts or the updater is refused by
//! [`PhotocraftApp::run`] and `run_command`, so a menu, a shortcut, the command palette, a panel,
//! a dialog and a control request are all refused in the one place. The host hands the app its
//! document's bytes and writes the file itself.
//!
//! [`PhotocraftApp::embedded`]: crate::PhotocraftApp::embedded
//! [`PhotocraftApp::run`]: crate::PhotocraftApp::run

use craft::ui::dialog::{PromptAnswer, PromptChoice, StandardPrompt};
use serde_json::Value;

use crate::PhotocraftApp;

/// `file.*` commands that keep working: they read or change the open document only. Every other
/// `file.*` command (new, open, save, close, export, print, package, recent files, batch and
/// scripts that reach files) is refused. `file.placeEmbedded` stays so Place works through the
/// host's file panels; a caller that names a file on disk is refused by [`blocked_call`].
/// `file.export.exportAs` stays for the person: its screen asks where to save through the host's
/// Save panel and writes through the host's file service. The agent has the host's export instead
/// ([`blocked_for_agent`]).
const FILE_ALLOWED: &[&str] = &[
    "file.fileInfo",
    "file.placeEmbedded",
    "file.export.exportAs",
    "file.automate.conditionalModeChange",
    "file.automate.cropAndStraightenPhotos",
    "file.automate.fitImage",
    "file.automate.lensCorrection",
    "file.scripts.deleteAllEmptyLayers",
    "file.scripts.flattenAllLayerEffects",
    "file.scripts.flattenAllMasks",
];

/// Commands outside `file.*` that open, create or switch documents or windows, or reach the app's
/// own files, settings pages, plug-ins, scripts or updates.
const BLOCKED: &[&str] = &[
    "app.home",
    "app.quit",
    "app.open",
    "app.save",
    "help.checkForUpdates",
    "help.discord",
    "window.newWindowForDocument",
    "window.nextDocument",
    "window.previousDocument",
    "prefs.import",
    "prefs.export",
];

/// Prefixes of commands that are refused whole.
const BLOCKED_PREFIXES: &[&str] = &[
    "window.arrange.",
    "window.workspace.",
    "workspace.",
    "plugin.",
    "script.",
    "recovery.",
    "app.",
    "ui.window.",
];

/// Parameters that name a file on disk to read or write.
const PATH_PARAMS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];

/// Whether a parameter value names a file: a string, or a list holding one. An object id, which
/// some commands take as `path`, is a number.
fn is_file_name(value: &Value) -> bool {
    match value {
        Value::String(_) => true,
        Value::Array(items) => items.iter().any(is_file_name),
        _ => false,
    }
}

/// Whether embedded mode refuses command `id`.
pub fn blocked(id: &str) -> bool {
    if id.starts_with("file.") {
        return !FILE_ALLOWED.contains(&id);
    }
    BLOCKED.contains(&id) || BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p))
}

/// Commands the person keeps and an agent may not run: they write a file through a dialog.
const AGENT_BLOCKED: &[&str] = &["file.export.exportAs", "layer.exportAs", "layer.quickExportAsPng"];

/// Whether embedded mode refuses command `id` for a caller that is not the person at the keyboard
/// (an agent, or a step of a played action): everything [`blocked`] refuses, and the commands
/// the person keeps that write a file.
pub fn blocked_for_agent(id: &str) -> bool {
    blocked(id) || AGENT_BLOCKED.contains(&id)
}

/// Whether embedded mode refuses this call of command `id` from a caller that is not the person
/// at the keyboard (an agent): a refused command, or a call that names a file on disk.
pub fn blocked_call(id: &str, params: &Value) -> bool {
    let names_a_file = PATH_PARAMS.iter().any(|k| params.get(*k).is_some_and(is_file_name));
    blocked_for_agent(id) || names_a_file
}

/// Whether `doc` is one plain raster layer, which a flat file (PNG, JPEG, WebP, TIFF) keeps as it
/// is. Anything else (several layers, a hidden or translucent layer, a mask, effects) would be
/// flattened by a flat file's encoder.
pub fn is_plain_raster(doc: &photocraft_doc::Document) -> bool {
    crate::services::plain_raster(doc).is_some()
}

/// The refusal for a blocked command.
pub(crate) fn refusal(id: &str) -> String {
    format!("{id} is not available here: the host owns the file and its window")
}

/// What the Flatten and Save alert holds on to: nothing but its kind.
struct FlattenAndSave;

impl PhotocraftApp {
    /// Margin's patch: asks whether to flatten the document so it can be saved in a flat format,
    /// with `message` as the question. Flatten and Save flattens as one undo step and asks the host
    /// to save ([`Self::take_embedded_save`]); Cancel leaves the document as it is.
    pub fn ask_flatten_and_save(&mut self, message: &str) {
        let prompt = StandardPrompt::custom(message.to_owned())
            .title("PhotoCraft")
            .button(PromptChoice::Proceed, tl!("Flatten and Save").to_owned())
            .button(PromptChoice::Cancel, tl!("Cancel").to_owned())
            .tag(FlattenAndSave);
        let _ = crate::dialogs::alerts::open_prompt(self, prompt);
    }

    /// Whether a dialog (an alert or a prompt) is open over the document.
    pub fn framework_dialog_open(&self) -> bool {
        self.dialog_open()
    }

    /// Margin's patch: runs command `id` the way a menu or shortcut does, through the app's own
    /// entry. For tests.
    pub fn run_command_by_id_for_tests(&mut self, id: &str, params: Value) -> Result<Value, String> {
        self.run_command_for_host(id, params)
    }

    /// Margin's patch: runs command `id` for the person, through the entry a menu, shortcut or
    /// palette entry uses ([`crate::menus::invoke`]). The host calls it for File > Export, which
    /// opens Export As. A command embedded mode refuses is refused here too.
    pub fn run_command_for_host(&mut self, id: &str, params: Value) -> Result<Value, String> {
        if self.embedded && blocked(id) {
            return Err(refusal(id));
        }
        let ctx = self.ctx().clone();
        crate::menus::invoke(self, &ctx, id, params)
    }

    /// Margin's patch: whether the person answered Flatten and Save since the last call, so the
    /// host should save the (now flat) document. Reading it clears it.
    pub fn take_embedded_save(&mut self) -> bool {
        std::mem::take(&mut self.embedded_save)
    }
}

/// The `PROMPTS` entry of the Flatten and Save alert. `false` when the answer is another family's.
pub(crate) fn answer(app: &mut PhotocraftApp, _ctx: &egui::Context, answer: &mut PromptAnswer) -> bool {
    if answer.take_tag::<FlattenAndSave>().is_none() {
        return false;
    }
    if answer.choice == PromptChoice::Proceed {
        match app.run("layer.flattenImage", serde_json::json!({})) {
            Ok(_) => app.embedded_save = true,
            Err(error) => crate::dialogs::alerts::report_error(app, error),
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn blocks_document_lifecycle_but_not_editing() {
        for id in [
            "file.new",
            "file.open",
            "file.save",
            "file.saveAs",
            "file.close",
            "file.export.quickExportAsPng",
            "file.print",
            "window.nextDocument",
            "window.arrange.tile",
            "app.home",
            "workspace.new",
        ] {
            assert!(super::blocked(id), "{id}");
        }
        for id in ["edit.undo", "layer.flattenImage", "file.fileInfo", "file.placeEmbedded", "window.panel.layers", "image.crop"] {
            assert!(!super::blocked(id), "{id}");
        }
    }

    #[test]
    fn export_as_is_the_persons_and_not_the_agents() {
        assert!(!super::blocked("file.export.exportAs"));
        assert!(super::blocked_for_agent("file.export.exportAs"));
        assert!(super::blocked_call("file.export.exportAs", &json!({})));
        assert!(super::blocked_for_agent("file.saveAs"));
        assert!(!super::blocked_for_agent("edit.undo"));
    }

    #[test]
    fn refuses_calls_that_name_a_file() {
        assert!(super::blocked_call("file.placeEmbedded", &json!({"path": "/tmp/x.png"})));
        assert!(!super::blocked_call("layer.setOpacity", &json!({"layer": 3})));
    }
}
