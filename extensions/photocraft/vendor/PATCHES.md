# Patches to PhotoCraft

`vendor/photocraft/crates/ui-egui` is PhotoCraft's egui front end (`photocraft-ui-egui`) at the v0.24.6 release, rev `3d66f4ef4448acd3ff969884df052d4b8cacf2f7`, with the changes below. The extension workspace swaps it in with `[patch."https://github.com/storytold/photocraft.git"]`. Everything else of PhotoCraft (engine, formats, renderer, craft framework) comes from that rev unchanged.

`vendor/photocraft/Cargo.toml` is PhotoCraft's workspace root cut to this one crate, with the sibling crates as git dependencies at the same rev, so the crate inherits PhotoCraft's versions and lints. `assets/icons`, the 128 pixel app icon, `ATTRIBUTION.md`, `contributors/`, `licenses/`, `NOTICE` and the two licence files are what the crate includes from outside its own folder. Left out: the crate's own `tests/` and `examples/` folders, because only `cfg(test)` code and one example read them and nothing here runs the crate's tests, and the `[[example]]` entry of its manifest that named the example.

## Embedded mode

A new public field `PhotocraftApp::embedded`, off by default, for a host that owns the file and the window. When it is on:

- the title bar (menus, search, workspace switcher) is not drawn;
- the document tab strip is not drawn, not even while a file opens, and a double click on the empty workspace opens no file dialog;
- the Home screen never shows (`home_screen_up` is false), and the options bar has no Home button;
- `PhotocraftApp::run` and `run_command`, the two places every menu, shortcut, command palette entry, panel, dialog, control request and agent call runs a command through, refuse the commands listed in `src/embedded.rs`: every `file.*` command except `file.fileInfo`, `file.placeEmbedded`, `file.export.exportAs`, the four `file.automate.*` and three `file.scripts.*` commands that edit the open document, `window.newWindowForDocument`, `window.nextDocument`, `window.previousDocument`, `window.arrange.*`, `window.workspace.*`, `workspace.*`, `plugin.*`, `script.*`, `recovery.*`, `app.*`, `prefs.import`, `prefs.export`, `help.checkForUpdates` and `help.discord`.

`embedded::blocked_call` adds a check for callers that are not the person at the keyboard: a call that names a file on disk (`path`, `paths`, `file`, `files`, `folder`, `directory`), and a command `embedded::blocked_for_agent` refuses. That list is everything `blocked` refuses plus `file.export.exportAs`, `layer.exportAs` and `layer.quickExportAsPng`, which write a file and which the person keeps: Export As asks where to save through the host's Save panel (`Services::files`) and writes through `Services::write`, so the host decides the path. The extension's MCP host and the gate of a played action use it. `embedded::is_plain_raster` tells whether a document is the one plain raster layer a flat file keeps.

PhotoCraft's own agent link needs no patch. `with_control` is never called and `Services` leaves the agent link, the update check and the settings store out, so no settings are read, no control port opens and no connection file is written.

The change could go upstream as is: with `embedded` off the app behaves exactly as before.

## Flatten and Save

`PhotocraftApp::ask_flatten_and_save(message)` opens PhotoCraft's own prompt (`StandardPrompt`) with the host's sentence and the buttons Flatten and Save and Cancel. Flatten and Save runs `layer.flattenImage` as one undo step and sets a flag that the host reads with `take_embedded_save`, so the host saves the flat document. A new `PROMPTS` row (`embedded::answer`) takes the answer.

## Test hooks

`framework_dialog_open` and `run_command_by_id_for_tests` let the extension's tests check that an alert is up and that the app's own command entry refuses a blocked command. `run_command_for_host` runs a command for the person through `menus::invoke`, the entry a menu, shortcut or palette entry uses. The host calls it for File > Export, which opens Export As.

## Diff

`vendor/gen-patches.sh` regenerates it.

```diff
diff --git a/crates/ui-egui/src/app.rs b/crates/ui-egui/src/app.rs
index 29e37574..c47aa529 100644
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -259,6 +259,8 @@ impl PhotocraftApp {
             autosave: craft::platform::autosave::Autosave::new(None),
             // The feed the runtime was installed with: each pointer the canvas takes carries the pen's reading.
             stylus: stylus::Stylus::over(pen_feed),
+            embedded: false,
+            embedded_save: false,
             background_jobs: false,
             min_frame_ms: None,
             last_frame_start_ms: 0.0,
diff --git a/crates/ui-egui/src/app/commands.rs b/crates/ui-egui/src/app/commands.rs
index 1ad02cf7..8f323fa5 100644
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -6,6 +6,10 @@ use super::{
 impl PhotocraftApp {
     /// Run an engine command, reporting errors in the status bar.
     pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        // Margin's patch: refuse before any prompt or intercept below can act on the command.
+        if self.embedded && crate::embedded::blocked(id) {
+            return Err(crate::embedded::refusal(id));
+        }
         let params = if id == "select.findLayers" { crate::layer_filter_ui::find::params_for_run(self, params) } else { params };
         let library_change = matches!(id, "actions.clearAll" | "actions.reset" | "actions.replace" | "actions.undoLibrary");
         if library_change && let Err(error) = actions::library::idle(self, id) {
@@ -87,6 +91,12 @@ impl PhotocraftApp {
     }
 
     pub(crate) fn run_command(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        // Margin's patch: the one place every menu, shortcut, palette entry, panel, dialog and
+        // control request ends up. An embedded app refuses the commands that open, create, close,
+        // switch, save, export or print documents ([`crate::embedded`]).
+        if self.embedded && crate::embedded::blocked(id) {
+            return Err(crate::embedded::refusal(id));
+        }
         let selected = crate::tool_feedback::has_selection(self);
         self.run_depth += 1;
         let r = self.run_command_at_depth(id, params);
diff --git a/crates/ui-egui/src/app/frame.rs b/crates/ui-egui/src/app/frame.rs
index 6cb562bd..c08fbe68 100644
--- a/crates/ui-egui/src/app/frame.rs
+++ b/crates/ui-egui/src/app/frame.rs
@@ -46,6 +46,10 @@ impl PhotocraftApp {
     /// draws no tool strip, options bar, status bar or docks under Home, and the canvas area
     /// draws Home itself; both ask here so they cannot disagree.
     pub(crate) fn home_screen_up(&mut self) -> bool {
+        // Margin's patch: an embedded app never shows Home.
+        if self.embedded {
+            return false;
+        }
         let opening = !self.jobs.opens.is_empty();
         let n = self.session.documents().len();
         !opening && self.ui.chrome.shows_home(n, self.session.prefs().general.auto_show_home_screen)
@@ -233,6 +237,8 @@ impl PhotocraftApp {
         let home = self.home_screen_up();
         let panels_on = &self.ui.panels;
         let (menu_bar, options_bar, status_bar) = (panels_on.menu_bar, panels_on.options_bar, panels_on.status_bar);
+        // Margin's patch: an embedded app has no title bar and menus.
+        let menu_bar = menu_bar && !self.embedded;
         // The tool preset picker hangs from the options bar's tool icon: with the bar not drawn nothing could show or
         // close it, so it is closed rather than reopening unasked when the bar returns.
         if home || !options_bar {
diff --git a/crates/ui-egui/src/canvas/document_area.rs b/crates/ui-egui/src/canvas/document_area.rs
index 2ef10be8..e82ffed3 100644
--- a/crates/ui-egui/src/canvas/document_area.rs
+++ b/crates/ui-egui/src/canvas/document_area.rs
@@ -211,18 +211,20 @@ fn documents(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
     app.dock_drop_rect = Some(Rect::from_min_size(area.min, egui::vec2(area.width(), DOCK_BAND.min(area.height()))));
     // Files opening in the background (#210) have tabs before they have documents.
     let opening = !app.jobs.opens.is_empty();
-    let has_tabs = opening || app.ui.document_windows.docked.iter().any(|group| !group.documents.is_empty());
+    // Margin's patch: an embedded app shows no document tab strip, not even while a file opens.
+    let has_tabs = !app.embedded && (opening || app.ui.document_windows.docked.iter().any(|group| !group.documents.is_empty()));
     // The tabs region and the document run one after the other inside `show`, each with the app to itself.
+    let embedded = app.embedded;
     let out = {
         let shared = RefCell::new(&mut *app);
-        let mut panel = CanvasPanel::new().opening(opening);
+        let mut panel = CanvasPanel::new().opening(opening && !embedded);
         if has_tabs {
             panel = panel.tabs(|ui, cx| tabs::strip(&mut shared.borrow_mut(), ui, cx));
         }
         panel.show(ui, |ui, cx| document(&mut shared.borrow_mut(), ui, cx.rect))
     };
     // Auto Show the Home Screen off: double-clicking the empty workspace shows File › Open, as in Photoshop (#5367).
-    if out.empty_double && app.session.documents().is_empty() && app.jobs.opens.is_empty() {
+    if out.empty_double && app.session.documents().is_empty() && app.jobs.opens.is_empty() && !app.embedded {
         let _ = app.open_dialog_file();
     }
 }
diff --git a/crates/ui-egui/src/dialogs.rs b/crates/ui-egui/src/dialogs.rs
index 1bb477b7..3ee1e20a 100644
--- a/crates/ui-egui/src/dialogs.rs
+++ b/crates/ui-egui/src/dialogs.rs
@@ -568,6 +568,7 @@ pub(crate) const PROMPTS: &[PromptRow] = &[
     crate::jobs_ui::answer,
     crate::gpu_status::answer,
     crate::actions::library::answer,
+    crate::embedded::answer,
 ];
 
 /// [`prompts_take`] over the rows `rows`.
diff --git a/crates/ui-egui/src/embedded.rs b/crates/ui-egui/src/embedded.rs
new file mode 100644
index 00000000..abd77d26
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,215 @@
+//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
+//! host's own window, tabs and file handling. [`PhotocraftApp::embedded`] turns it on. The window
+//! then has no title bar (menus, search, workspace switcher), no document tab strip and no Home
+//! screen, and every command that creates, opens, closes, switches, saves, exports or prints
+//! documents, opens a window of its own, or reaches plug-ins, scripts or the updater is refused by
+//! [`PhotocraftApp::run`] and `run_command`, so a menu, a shortcut, the command palette, a panel,
+//! a dialog and a control request are all refused in the one place. The host hands the app its
+//! document's bytes and writes the file itself.
+//!
+//! [`PhotocraftApp::embedded`]: crate::PhotocraftApp::embedded
+//! [`PhotocraftApp::run`]: crate::PhotocraftApp::run
+
+use craft::ui::dialog::{PromptAnswer, PromptChoice, StandardPrompt};
+use serde_json::Value;
+
+use crate::PhotocraftApp;
+
+/// `file.*` commands that keep working: they read or change the open document only. Every other
+/// `file.*` command (new, open, save, close, export, print, package, recent files, batch and
+/// scripts that reach files) is refused. `file.placeEmbedded` stays so Place works through the
+/// host's file panels; a caller that names a file on disk is refused by [`blocked_call`].
+/// `file.export.exportAs` stays for the person: its screen asks where to save through the host's
+/// Save panel and writes through the host's file service. The agent has the host's export instead
+/// ([`blocked_for_agent`]).
+const FILE_ALLOWED: &[&str] = &[
+    "file.fileInfo",
+    "file.placeEmbedded",
+    "file.export.exportAs",
+    "file.automate.conditionalModeChange",
+    "file.automate.cropAndStraightenPhotos",
+    "file.automate.fitImage",
+    "file.automate.lensCorrection",
+    "file.scripts.deleteAllEmptyLayers",
+    "file.scripts.flattenAllLayerEffects",
+    "file.scripts.flattenAllMasks",
+];
+
+/// Commands outside `file.*` that open, create or switch documents or windows, or reach the app's
+/// own files, settings pages, plug-ins, scripts or updates.
+const BLOCKED: &[&str] = &[
+    "app.home",
+    "app.quit",
+    "app.open",
+    "app.save",
+    "help.checkForUpdates",
+    "help.discord",
+    "window.newWindowForDocument",
+    "window.nextDocument",
+    "window.previousDocument",
+    "prefs.import",
+    "prefs.export",
+];
+
+/// Prefixes of commands that are refused whole.
+const BLOCKED_PREFIXES: &[&str] = &[
+    "window.arrange.",
+    "window.workspace.",
+    "workspace.",
+    "plugin.",
+    "script.",
+    "recovery.",
+    "app.",
+    "ui.window.",
+];
+
+/// Parameters that name a file on disk to read or write.
+const PATH_PARAMS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];
+
+/// Whether a parameter value names a file: a string, or a list holding one. An object id, which
+/// some commands take as `path`, is a number.
+fn is_file_name(value: &Value) -> bool {
+    match value {
+        Value::String(_) => true,
+        Value::Array(items) => items.iter().any(is_file_name),
+        _ => false,
+    }
+}
+
+/// Whether embedded mode refuses command `id`.
+pub fn blocked(id: &str) -> bool {
+    if id.starts_with("file.") {
+        return !FILE_ALLOWED.contains(&id);
+    }
+    BLOCKED.contains(&id) || BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p))
+}
+
+/// Commands the person keeps and an agent may not run: they write a file through a dialog.
+const AGENT_BLOCKED: &[&str] = &["file.export.exportAs", "layer.exportAs", "layer.quickExportAsPng"];
+
+/// Whether embedded mode refuses command `id` for a caller that is not the person at the keyboard
+/// (an agent, or a step of a played action): everything [`blocked`] refuses, and the commands
+/// the person keeps that write a file.
+pub fn blocked_for_agent(id: &str) -> bool {
+    blocked(id) || AGENT_BLOCKED.contains(&id)
+}
+
+/// Whether embedded mode refuses this call of command `id` from a caller that is not the person
+/// at the keyboard (an agent): a refused command, or a call that names a file on disk.
+pub fn blocked_call(id: &str, params: &Value) -> bool {
+    let names_a_file = PATH_PARAMS.iter().any(|k| params.get(*k).is_some_and(is_file_name));
+    blocked_for_agent(id) || names_a_file
+}
+
+/// Whether `doc` is one plain raster layer, which a flat file (PNG, JPEG, WebP, TIFF) keeps as it
+/// is. Anything else (several layers, a hidden or translucent layer, a mask, effects) would be
+/// flattened by a flat file's encoder.
+pub fn is_plain_raster(doc: &photocraft_doc::Document) -> bool {
+    crate::services::plain_raster(doc).is_some()
+}
+
+/// The refusal for a blocked command.
+pub(crate) fn refusal(id: &str) -> String {
+    format!("{id} is not available here: the host owns the file and its window")
+}
+
+/// What the Flatten and Save alert holds on to: nothing but its kind.
+struct FlattenAndSave;
+
+impl PhotocraftApp {
+    /// Margin's patch: asks whether to flatten the document so it can be saved in a flat format,
+    /// with `message` as the question. Flatten and Save flattens as one undo step and asks the host
+    /// to save ([`Self::take_embedded_save`]); Cancel leaves the document as it is.
+    pub fn ask_flatten_and_save(&mut self, message: &str) {
+        let prompt = StandardPrompt::custom(message.to_owned())
+            .title("PhotoCraft")
+            .button(PromptChoice::Proceed, tl!("Flatten and Save").to_owned())
+            .button(PromptChoice::Cancel, tl!("Cancel").to_owned())
+            .tag(FlattenAndSave);
+        let _ = crate::dialogs::alerts::open_prompt(self, prompt);
+    }
+
+    /// Whether a dialog (an alert or a prompt) is open over the document.
+    pub fn framework_dialog_open(&self) -> bool {
+        self.dialog_open()
+    }
+
+    /// Margin's patch: runs command `id` the way a menu or shortcut does, through the app's own
+    /// entry. For tests.
+    pub fn run_command_by_id_for_tests(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        self.run_command_for_host(id, params)
+    }
+
+    /// Margin's patch: runs command `id` for the person, through the entry a menu, shortcut or
+    /// palette entry uses ([`crate::menus::invoke`]). The host calls it for File > Export, which
+    /// opens Export As. A command embedded mode refuses is refused here too.
+    pub fn run_command_for_host(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        if self.embedded && blocked(id) {
+            return Err(refusal(id));
+        }
+        let ctx = self.ctx().clone();
+        crate::menus::invoke(self, &ctx, id, params)
+    }
+
+    /// Margin's patch: whether the person answered Flatten and Save since the last call, so the
+    /// host should save the (now flat) document. Reading it clears it.
+    pub fn take_embedded_save(&mut self) -> bool {
+        std::mem::take(&mut self.embedded_save)
+    }
+}
+
+/// The `PROMPTS` entry of the Flatten and Save alert. `false` when the answer is another family's.
+pub(crate) fn answer(app: &mut PhotocraftApp, _ctx: &egui::Context, answer: &mut PromptAnswer) -> bool {
+    if answer.take_tag::<FlattenAndSave>().is_none() {
+        return false;
+    }
+    if answer.choice == PromptChoice::Proceed {
+        match app.run("layer.flattenImage", serde_json::json!({})) {
+            Ok(_) => app.embedded_save = true,
+            Err(error) => crate::dialogs::alerts::report_error(app, error),
+        }
+    }
+    true
+}
+
+#[cfg(test)]
+mod tests {
+    use serde_json::json;
+
+    #[test]
+    fn blocks_document_lifecycle_but_not_editing() {
+        for id in [
+            "file.new",
+            "file.open",
+            "file.save",
+            "file.saveAs",
+            "file.close",
+            "file.export.quickExportAsPng",
+            "file.print",
+            "window.nextDocument",
+            "window.arrange.tile",
+            "app.home",
+            "workspace.new",
+        ] {
+            assert!(super::blocked(id), "{id}");
+        }
+        for id in ["edit.undo", "layer.flattenImage", "file.fileInfo", "file.placeEmbedded", "window.panel.layers", "image.crop"] {
+            assert!(!super::blocked(id), "{id}");
+        }
+    }
+
+    #[test]
+    fn export_as_is_the_persons_and_not_the_agents() {
+        assert!(!super::blocked("file.export.exportAs"));
+        assert!(super::blocked_for_agent("file.export.exportAs"));
+        assert!(super::blocked_call("file.export.exportAs", &json!({})));
+        assert!(super::blocked_for_agent("file.saveAs"));
+        assert!(!super::blocked_for_agent("edit.undo"));
+    }
+
+    #[test]
+    fn refuses_calls_that_name_a_file() {
+        assert!(super::blocked_call("file.placeEmbedded", &json!({"path": "/tmp/x.png"})));
+        assert!(!super::blocked_call("layer.setOpacity", &json!({"layer": 3})));
+    }
+}
diff --git a/crates/ui-egui/src/lib.rs b/crates/ui-egui/src/lib.rs
index fdf98ca3..4d3fe4b9 100644
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -30,6 +30,7 @@ mod channel_titles;
 #[cfg(not(target_arch = "wasm32"))]
 pub mod control;
 pub mod dialogs;
+pub mod embedded;
 pub mod dock;
 pub(crate) mod edit_session;
 pub mod file_dialog;
@@ -323,6 +324,12 @@ pub use tools::vector_ui;
 type InfoSampleKey = (DocId, i32, i32, u64, u32, u32);
 
 pub struct PhotocraftApp {
+    /// Margin's patch: the app edits the one document a host gave it, inside the host's window,
+    /// tabs and file handling (see [`embedded`]). Off by default.
+    pub embedded: bool,
+    /// Margin's patch: the person answered Flatten and Save, so the host should save now
+    /// ([`PhotocraftApp::take_embedded_save`]).
+    embedded_save: bool,
     pub session: Session,
     pub ui: UiState,
     pub services: Services,
diff --git a/crates/ui-egui/src/panels/options_bar.rs b/crates/ui-egui/src/panels/options_bar.rs
index 2aa37dd9..6e858230 100644
--- a/crates/ui-egui/src/panels/options_bar.rs
+++ b/crates/ui-egui/src/panels/options_bar.rs
@@ -289,6 +289,8 @@ fn body(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
 struct LeadProps<'a> {
     home_on: bool,
     home_enabled: bool,
+    /// Margin's patch: an embedded app has no Home screen, so the bar shows no Home button.
+    embedded: bool,
     tool: Tool,
     /// The tool picker is greyed while warping, as in the reference.
     warping: bool,
@@ -317,6 +319,7 @@ fn lead(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
         home_on: on,
         // Escape can reveal an empty workspace even while auto-show remains on.
         home_enabled: documents > 0 || !on,
+        embedded: app.embedded,
         tool: app.ui.tool,
         warping: app.ui.transform.as_ref().is_some_and(|t| t.session.warp().is_some()),
         picker: tool_preset_picker::PickerProps::of(app),
@@ -340,9 +343,11 @@ fn lead(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
 /// line, so without the row they would stand at the top of the view, the small arrow above the icon's middle (#17946).
 fn lead_view(props: &mut LeadProps<'_>, ui: &mut egui::Ui) {
     let _ = Row::new().gap(Gap::Item).show(ui, |ui, _| {
-        let home = BarHome::new(tl!("Home").to_owned(), Bind::given(props.home_on)).enabled(props.home_enabled).show(ui);
-        if home.events.value().is_some() {
-            props.out.send(LeadEvent::Home);
+        if !props.embedded {
+            let home = BarHome::new(tl!("Home").to_owned(), Bind::given(props.home_on)).enabled(props.home_enabled).show(ui);
+            if home.events.value().is_some() {
+                props.out.send(LeadEvent::Home);
+            }
         }
         let tool = BarTool::new(icons::tool_icon(props.tool), tl!(props.tool.label()).to_owned()).enabled(!props.warping).show(ui);
         // Photoshop: right-click the tool icon for Reset Tool / Reset All Tools.
```
