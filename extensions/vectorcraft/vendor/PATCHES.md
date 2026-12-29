# Patches to VectorCraft

`vendor/vectorcraft/crates/ui-egui` is VectorCraft's egui front end (`vectorcraft-ui-egui`) at the v0.27.0 release, rev `afcec8a0331eda50a9f2fd5063b6bf8b846bb099`, with the changes below. The extension workspace swaps it in with `[patch."https://github.com/storytold/vectorcraft.git"]`. Everything else of VectorCraft comes from that rev unchanged.

`vendor/vectorcraft/Cargo.toml` is VectorCraft's workspace root cut to this one crate, with the sibling crates as git dependencies at the same rev, so the crate inherits VectorCraft's versions and lints. `assets/` (icons, cursors, fonts and the 128 pixel app icon), `docs/control-protocol.md`, `docs/mcp.md`, `contributors/` and `packaging/macos/` are the files the crate includes from outside its folder. The crate's own `tests/` folder is left out, because only `cfg(test)` code reads it and nothing here runs the crate's tests.

## Embedded mode

A new public field `VectorcraftApp::embedded`, off by default, for a host that owns the file and the window. When it is on:

- the title bar is not drawn (brand mark, Home, menus, Discord, search, workspace switcher);
- the document tab strip is not drawn, not even while a file opens;
- the Home screen never shows (`menus::home_showing` is false);
- `VectorcraftApp::run`, the one place every menu, shortcut, command palette entry, panel, control request and agent call runs a command through, refuses the commands listed in `src/embedded.rs`: every `file.*` command except `file.info`, `file.documentColorMode`, `file.documentSetup`, `file.place` and `file.place.info`, the `document.*` commands that open, save, export or switch documents, `window.newWindow`, `window.nextDocument`, `window.previousDocument`, `window.arrange.*`, the workspace import and export, `app.home`, `app.quit`, `app.language`, `help.checkForUpdates`, `help.discord`, `help.safeMode`, `prefs.agents`, `prefs.import`, `prefs.export`, and every `script.*` and `recovery.*` command.

The person's Export As route is the exception: `file.exportAs`, `file.export.svg` and `file.export.pdf`, which the Export As screen, its SVG options and its Save PDF dialog run, are allowed for the person. `embedded::blocked_for_agent` still refuses them with every other blocked command, and `VectorcraftApp::run` also refuses them while automation asked for the command. Export for Screens, Export Selection and the other exports stay refused for everyone. An embedded app never opens an exported file in the system viewer (`view_file`).

`embedded::blocked_call` adds a check for callers that are not the person at the keyboard: `blocked_for_agent`, and a call that names a file on disk (`path`, `paths`, `file`, `files`, `folder`, `directory`). The extension's MCP wrapper uses it.

VectorCraft's own AI agent link needs no patch. `VectorcraftApp::with_agents` and `with_control` are never called, so no settings are read, no control port opens and no `agent-connection.json` is written. The update check at start is switched on only by VectorCraft's desktop app, and it is off here.

The change could go upstream as is: with `embedded` off the app behaves exactly as before.

## The host's file panels

`VectorcraftApp::with_files(files)` swaps the host's `craft::host::Files` into the app's host, so its pickers are the host's panels.

## Diff

`vendor/gen-patches.sh` regenerates it.

```diff
diff --git a/crates/ui-egui/src/app/commands.rs b/crates/ui-egui/src/app/commands.rs
index 27417796..8ec21bbd 100644
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -295,6 +295,13 @@ impl VectorcraftApp {
     }
 
     fn run_command(&mut self, id: &str, params: Value, for_download: bool) -> Result<Value, String> {
+        // Margin's patch: the one place every menu, shortcut, palette entry, panel, drop and control
+        // request runs a command through. An embedded app refuses the commands that open, create,
+        // close, switch or save documents ([`crate::embedded`]).
+        // The person's Export As route runs; a caller that is automation is refused it as well.
+        if self.embedded && (crate::embedded::blocked(id) || (self.automation_asked() && crate::embedded::blocked_for_agent(id))) {
+            return Err(crate::embedded::refusal(id));
+        }
         if self.font_preview_owner.is_some() {
             let dismiss = match id {
                 "document.find" => params.get("select").and_then(Value::as_bool) == Some(true),
diff --git a/crates/ui-egui/src/app.rs b/crates/ui-egui/src/app.rs
index 3463e314..a7c7456a 100644
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -121,6 +121,7 @@ impl VectorcraftApp {
         // PLAN: the hosts (hub-w3) replace `host` with the one they build (files, settings, jobs); every frame installs it through `frame_input`.
         let host = Arc::new(Host::builder(app_info()).i18n(i18n::shared()).build());
         Self {
+            embedded: false,
             session,
             ui: UiState::default(),
             views,
@@ -357,6 +358,13 @@ impl VectorcraftApp {
         }
     }
 
+    /// Margin's patch: the app with `files` as its file service and the rest of its host as it was.
+    /// An embedding host shows its own file panels this way.
+    pub fn with_files(mut self, files: Arc<dyn craft::host::Files>) -> Self {
+        self.host = Arc::new(self.host.with_files(files));
+        self
+    }
+
     /// Answers the control channel whose requests arrive on `rx`.
     pub fn with_control(mut self, rx: Receiver<ControlRequest>) -> Self {
         self.channel = Some(ControlChannel::new(rx));
@@ -843,15 +851,20 @@ impl VectorcraftApp {
         let large_tabs = self.session.prefs.large_tabs;
         // The tab strip and the document are two closures of one panel: they take the app in
         // turn, and a borrow that fails (a closure re-entered) skips its part.
+        // Margin's patch: an embedded app shows no document tab strip, not even while a file opens.
+        let embedded = self.embedded;
         let app = std::cell::RefCell::new(self);
-        CanvasPanel::new()
-            .opening(opening)
-            .large_tabs(large_tabs)
-            .tabs(|ui, _cx| {
+        let panel = CanvasPanel::new().opening(opening && !embedded).large_tabs(large_tabs);
+        let panel = if embedded {
+            panel
+        } else {
+            panel.tabs(|ui, _cx| {
                 if !presenting && let Ok(mut app) = app.try_borrow_mut() {
                     chrome::doc_tabs(&mut app, ui);
                 }
             })
+        };
+        panel
             .show(ui, |ui, _cx| {
                 let Ok(mut app) = app.try_borrow_mut() else { return };
                 let app: &mut VectorcraftApp = &mut app;
@@ -973,7 +986,7 @@ impl VectorcraftApp {
         // PLAN: assumed `chrome::window_title(&VectorcraftApp) -> String` (shell-01 A1 names the call, no row gives its signature; shell-w9).
         let window_title = chrome::window_title(self);
         let shell = AppShell::new(WindowKey::main())
-            .title_bar_if(true, |app| chrome::title_version(app, &ctx), chrome::app_bar)
+            .title_bar_if(!self.embedded, |app| chrome::title_version(app, &ctx), chrome::app_bar)
             .options_bar(
                 self.ui.control_bar,
                 |app| chrome::control_version(app, &ctx),
diff --git a/crates/ui-egui/src/embedded.rs b/crates/ui-egui/src/embedded.rs
new file mode 100644
index 00000000..93eaa262
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,142 @@
+//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
+//! host's own window, tabs and file handling. [`VectorcraftApp::embedded`] turns it on. The window
+//! then has no title bar (menus, Home, Discord, search, workspace switcher), no document tab strip
+//! and no Home screen, and every command that creates, opens, closes, switches, saves, exports or
+//! prints documents, opens a window of its own or reaches the updater, scripts or the agent
+//! settings is refused by [`VectorcraftApp::run`], so a menu, a shortcut, the command palette, a
+//! panel and a control request are all refused in the one place. The host hands the app its
+//! document's bytes and writes the file itself.
+//!
+//! [`VectorcraftApp::embedded`]: crate::VectorcraftApp::embedded
+
+/// `file.*` commands that keep working: they read or change the open document only. Every other
+/// `file.*` command (new, open, save, close, export, print, package, recent files, recovery) is
+/// refused. `file.place` stays so Place works through the host's file panels; a caller that names
+/// a file on disk is refused by [`blocked_call`].
+const FILE_ALLOWED: &[&str] = &["file.info", "file.documentColorMode", "file.documentSetup", "file.place", "file.place.info"];
+
+/// `document.*` commands that leave the open document, open or save one, or switch to another.
+const DOCUMENT_BLOCKED: &[&str] =
+    &["document.activate", "document.move", "document.open", "document.save", "document.setSaved", "document.export"];
+
+/// Commands outside `file.*` and `document.*` that open, create or switch documents or windows,
+/// or reach the app's own files, settings pages, scripts or updates.
+const BLOCKED: &[&str] = &[
+    "app.home",
+    "app.quit",
+    "app.language",
+    "edit.newDocumentFromState",
+    "help.checkForUpdates",
+    "help.discord",
+    "help.safeMode",
+    "prefs.agents",
+    "prefs.import",
+    "prefs.export",
+    "window.newWindow",
+    "window.nextDocument",
+    "window.previousDocument",
+    "window.workspace.import",
+    "window.workspace.export",
+];
+
+/// Prefixes of commands that are refused whole.
+const BLOCKED_PREFIXES: &[&str] = &["window.arrange.", "script.", "recovery.", "file.recovery."];
+
+/// Parameters that name a file on disk to read or write.
+const PATH_PARAMS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];
+
+/// Whether a parameter value names a file: a string, or a list holding one. An object id, which
+/// some commands take as `path`, is a number.
+fn is_file_name(value: &serde_json::Value) -> bool {
+    match value {
+        serde_json::Value::String(_) => true,
+        serde_json::Value::Array(items) => items.iter().any(is_file_name),
+        _ => false,
+    }
+}
+
+/// Export commands the person at the keyboard runs through Export As: the screen itself, the
+/// options dialogs that run a command on OK (Save as PDF, Export As SVG) and the retry after the
+/// replace-files question. Each writes one file through the host's save panel. [`blocked`] lets
+/// them through; [`blocked_for_agent`] and [`blocked_call`] still refuse them.
+const PERSON_EXPORT: &[&str] = &["file.exportAs", "file.export.svg", "file.export.pdf"];
+
+/// Whether embedded mode refuses command `id` for the person at the keyboard. Their Export As
+/// route ([`PERSON_EXPORT`]) runs; everything [`blocked_for_agent`] refuses otherwise stays refused.
+pub fn blocked(id: &str) -> bool {
+    !PERSON_EXPORT.contains(&id) && blocked_for_agent(id)
+}
+
+/// Whether embedded mode refuses command `id` for a caller that is not the person (an agent):
+/// everything [`blocked`] refuses, and the person's export commands too.
+pub fn blocked_for_agent(id: &str) -> bool {
+    if id.starts_with("file.") {
+        return !FILE_ALLOWED.contains(&id);
+    }
+    if id.starts_with("document.export") {
+        return true;
+    }
+    DOCUMENT_BLOCKED.contains(&id) || BLOCKED.contains(&id) || BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p))
+}
+
+/// Whether embedded mode refuses this call of command `id` from a caller that is not the person
+/// at the keyboard (an agent): a refused command, or a call that names a file on disk.
+pub fn blocked_call(id: &str, params: &serde_json::Value) -> bool {
+    let names_a_file = PATH_PARAMS.iter().any(|k| params.get(*k).is_some_and(is_file_name));
+    blocked_for_agent(id) || names_a_file
+}
+
+/// The refusal for a blocked command.
+pub(crate) fn refusal(id: &str) -> String {
+    format!("{id} is not available here: the host owns the file and its window")
+}
+
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn blocks_document_lifecycle_but_not_editing() {
+        for id in [
+            "file.new",
+            "file.open",
+            "file.save",
+            "file.saveAs",
+            "file.close",
+            "file.exportForScreens",
+            "file.export.png",
+            "document.export",
+            "file.print",
+            "document.open",
+            "document.activate",
+            "window.newWindow",
+            "window.nextDocument",
+            "app.home",
+        ] {
+            assert!(super::blocked(id), "{id}");
+        }
+        for id in ["edit.undo", "paint.setFill", "file.info", "file.place", "view.fitArtboard", "document.inspect", "document.setup"] {
+            assert!(!super::blocked(id), "{id}");
+        }
+    }
+
+    #[test]
+    fn lets_the_person_export_but_not_the_agent() {
+        use serde_json::json;
+        for id in super::PERSON_EXPORT {
+            assert!(!super::blocked(id), "{id}");
+            assert!(super::blocked_for_agent(id), "{id}");
+            assert!(super::blocked_call(id, &json!({})), "{id}");
+        }
+        for id in ["file.exportForScreens", "file.export.png", "document.export", "document.exportSelection", "file.save"] {
+            assert!(super::blocked(id), "{id}");
+            assert!(super::blocked_for_agent(id), "{id}");
+        }
+        assert!(!super::blocked_for_agent("edit.undo"));
+    }
+
+    #[test]
+    fn refuses_calls_that_name_a_file() {
+        use serde_json::json;
+        assert!(super::blocked_call("file.place", &json!({"path": "/tmp/x.png"})));
+        assert!(!super::blocked_call("file.place", &json!({"dataBase64": "iVBOR"})));
+    }
+}
diff --git a/crates/ui-egui/src/io/save.rs b/crates/ui-egui/src/io/save.rs
index 1f40f121..e9666c3d 100644
--- a/crates/ui-egui/src/io/save.rs
+++ b/crates/ui-egui/src/io/save.rs
@@ -2037,7 +2037,8 @@ pub(crate) fn save_pdf_with(app: &mut VectorcraftApp, mode: SaveMode, mut params
 pub(super) fn view_file(app: &mut VectorcraftApp, path: &str) {
     // The viewer is another app: an export automation asked for is written but not opened, also
     // when it goes on from a save panel automation opened.
-    if !is_web(app) && !app.automation_asked() {
+    // Margin's patch: an embedded app never opens a file; the host owns what is shown.
+    if !is_web(app) && !app.automation_asked() && !app.embedded {
         app.open_url(&file_url(path));
     }
 }
diff --git a/crates/ui-egui/src/lib.rs b/crates/ui-egui/src/lib.rs
index 279f1548..82ab27ee 100644
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -41,6 +41,7 @@ mod custom_toolbars;
 pub mod dialogs;
 pub mod display_profile;
 pub mod doc_windows;
+pub mod embedded;
 pub mod dock;
 mod edit_toolbar;
 mod edits;
@@ -141,6 +142,9 @@ pub use services::{DownloadFn, ExistsFn, Inbox, ReadFn, SaveStreamFn, SaveWriteF
 pub use ui_fonts::{configure_ui_fonts, ui_fonts};
 
 pub struct VectorcraftApp {
+    /// Margin's patch: the app edits the one document a host gave it, inside the host's own window,
+    /// tabs and file handling (see [`embedded`]). Off by default.
+    pub embedded: bool,
     pub session: Session,
     pub ui: UiState,
     pub views: Vec<View>,
diff --git a/crates/ui-egui/src/menus/model.rs b/crates/ui-egui/src/menus/model.rs
index a69d08f6..1ef91abf 100644
--- a/crates/ui-egui/src/menus/model.rs
+++ b/crates/ui-egui/src/menus/model.rs
@@ -95,7 +95,8 @@ pub(crate) fn home_key(app: &VectorcraftApp) -> (Option<u64>, usize) {
 /// and Preferences › General › Show The Home Screen When No Documents Are Open is on (#394). Off,
 /// an app with no document shows an empty window, and the Home button still opens the screen.
 pub(crate) fn home_showing(app: &VectorcraftApp) -> bool {
-    app.ui.home == Some(home_key(app)) || (app.session.active().is_none() && app.session.prefs.show_home_screen)
+    // Margin's patch: an embedded app has its one document and no Home screen.
+    !app.embedded && (app.ui.home == Some(home_key(app)) || (app.session.active().is_none() && app.session.prefs.show_home_screen))
 }
 
 /// A label the layout writes itself, in the UI language: `{app}` is filled in before the lookup
```
