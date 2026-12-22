# GridCraft patches

Margin carries one GridCraft crate with a change, `gridcraft-ui-egui`, vendored from GridCraft v0.20.0 (rev `fc9fd456b700`, `crates/ui-egui`). The extension workspace swaps it in with `[patch."https://github.com/storytold/gridcraft.git"]`. Every other GridCraft crate is the git dependency at that rev. This file is the change, written so it can go upstream to storytold.

## What the patch does

GridCraft already has `Chrome { title_bar, file_tab }` for a host that embeds the sheet and owns the files, which takes away the title bar and the Backstage view. It has no switch for the rest of what makes, opens, switches or closes workbooks, so the patch adds single-document mode, `SheetApp::set_single_document(true)`, in a new module `single_document.rs`. When it is on:

- `SheetApp::run_command` refuses `file.new`, `file.open`, `file.close`, `file.saveAs`, `file.revert`, every `window.*` command, `view.newWindow`, `view.arrangeAll`, `view.hideWindow`, `view.unhideWindow`, `view.switchWindows` with a target, `app.quit`, the update check, and any `file.*` command with a `path`. Because every route goes through `run_command`, this covers the shortcuts (Ctrl/Cmd+N, O, W, Ctrl+F4, F12), key tips, the command palette, the Recent list, links to other workbooks, and control-channel and MCP calls. The refusal message says the application around GridCraft opens, saves and closes files.
- `file.save` without a path still works: it reaches the host's save through `Services::download`.
- The View tab's New Window, Arrange All and Switch Windows, and the Automate tab's Agent Control and Check for Updates, are not drawn.
- The host opens and replaces its workbook with `SheetApp::host_run`, which runs one command past the refusal.

GridCraft has no built-in AI agent or AI panel at this rev; Agent Control is a page describing the command-line control channel, hidden because it does not apply inside a host.

## Vendoring notes

- `Cargo.toml` lists GridCraft's workspace dependencies explicitly, at the same versions and revisions, because the crate is no longer inside GridCraft's workspace. It has no `[lints]` table, so the extension's lints do not apply to GridCraft's code. `tests/` and `examples/` are not copied.
- The app icon and `contributors/` are copied into the crate, and `include_bytes!` and `build.rs` point at the copies. In the diff, the changes to `build.rs`, `framework.rs` and the icon line in `lib.rs` are these paths only. They are not part of the change for upstream.
- `rustfmt.toml` is GridCraft's. Format the vendored files with `rustfmt --edition 2024 --config-path rustfmt.toml`.
- `gen-patches.sh` regenerates the diff below from the cargo checkout.

## The diff

```diff
--- a/crates/ui-egui/build.rs
+++ b/crates/ui-egui/build.rs
@@ -19,7 +19,7 @@
     // Read when the script runs: `env!` would keep the path from when the script was compiled,
     // which goes stale if the checkout moves (and a missing file reruns the script every build).
     let manifest = std::env::var_os("CARGO_MANIFEST_DIR").map(std::path::PathBuf::from).unwrap_or_default();
-    let dir = manifest.join("../../contributors");
+    let dir = manifest.join("contributors");
     let json = read(&dir.join("contributors.json"), "the About window shows no contributors", |t| {
         serde_json::from_str::<Value>(t).map_err(|e| e.to_string())
     })
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -91,6 +91,8 @@
             updates_rt: Default::default(),
             framework_dialogs: Default::default(),
             framework_host: crate::framework::host(),
+            single_document: false,
+            host_command: false,
         }
     }
 
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -17,6 +17,12 @@
     }
 
     pub(super) fn run_command(&mut self, id: &str, params: Json) -> Result<Json, String> {
+        if self.single_document
+            && !self.host_command
+            && let Some(refused) = crate::single_document::refused(id, &params)
+        {
+            return Err(refused);
+        }
         let switches_window = id.starts_with("window.")
             || matches!(id, "view.newWindow" | "view.hideWindow" | "view.unhideWindow")
             || (id == "view.switchWindows" && ["window", "doc"].iter().any(|k| params.get(*k).is_some_and(|d| !d.is_null())));
--- a/crates/ui-egui/src/framework.rs
+++ b/crates/ui-egui/src/framework.rs
@@ -67,7 +67,7 @@
 pub(crate) fn host() -> Arc<Host> {
     Arc::new(
         Host::builder(AppInfo { id: "gridcraft", name: "GridCraft", version: env!("CARGO_PKG_VERSION") })
-            .icon_png(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.gridcraft.png"))
+            .icon_png(include_bytes!("../assets/ai.storyteller.gridcraft.png"))
             .build(),
     )
 }
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -10,7 +10,7 @@
 /// prompt shows both, and an AppImage's menu entry gets the icon.
 #[cfg(not(target_arch = "wasm32"))]
 pub const UPDATE_APP: craft_update::app::App = craft_update::app::App {
-    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.gridcraft.png")),
+    icon_png: Some(include_bytes!("../assets/ai.storyteller.gridcraft.png")),
     accent: Some([0x1f, 0x9d, 0x55]),
     ..craft_update::suite::GRIDCRAFT
 };
@@ -58,6 +58,7 @@
 pub mod quick_analysis;
 pub mod ribbon;
 pub mod selection_glide;
+pub mod single_document;
 pub mod tabs;
 pub mod text_box;
 mod text_direction;
@@ -361,6 +362,13 @@
     pub framework_dialogs: craft_ui::dialog::DialogHost,
     /// Who GridCraft is to the framework's dialogs.
     framework_host: std::sync::Arc<craft_host::Host>,
+    /// The app edits one workbook that a host application opened, and the host owns its file
+    /// ([`single_document`]): commands that make, open, switch or close workbooks or windows are
+    /// refused, and the controls for them are not drawn.
+    pub(crate) single_document: bool,
+    /// The host itself is running a command through [`SheetApp::host_run`], which the
+    /// single-document refusal lets through.
+    pub(crate) host_command: bool,
 }
 
 /// Strips the engine's error prefixes for message boxes.
--- a/crates/ui-egui/src/ribbon/automate.rs
+++ b/crates/ui-egui/src/ribbon/automate.rs
@@ -75,20 +75,25 @@
     if __k.clicked() {
         app.open_dialog("commandSearch", json!({}));
     }
-    let __k = big_button(ui, Icon::Script, "Agent\nControl", "How agents drive GridCraft (MCP / control channel)", false);
-    control_keytip(app, ui, &__k, "agents");
-    if __k.clicked() {
-        app.open_dialog("agents", json!({}));
+    // Single-document mode (crate::single_document): the host has its own agent and updates.
+    if !app.single_document {
+        let __k = big_button(ui, Icon::Script, "Agent\nControl", "How agents drive GridCraft (MCP / control channel)", false);
+        control_keytip(app, ui, &__k, "agents");
+        if __k.clicked() {
+            app.open_dialog("agents", json!({}));
+        }
     }
     let __k = big_button(ui, Icon::Script, "Action\nJournal", "Every command run in this session (replayable)", false);
     control_keytip(app, ui, &__k, "journal");
     if __k.clicked() {
         app.open_dialog("journal", json!({}));
     }
-    let __k = big_button(ui, Icon::Script, "Check for\nUpdates…", "Look for a newer GridCraft release", false);
-    control_keytip(app, ui, &__k, "checkForUpdates");
-    if __k.clicked() {
-        app.run_or_alert("app.checkForUpdates", json!({}));
+    if !app.single_document {
+        let __k = big_button(ui, Icon::Script, "Check for\nUpdates…", "Look for a newer GridCraft release", false);
+        control_keytip(app, ui, &__k, "checkForUpdates");
+        if __k.clicked() {
+            app.run_or_alert("app.checkForUpdates", json!({}));
+        }
     }
     let __k = big_button(ui, Icon::Script, "About\nGridCraft", "Version, contributors and the AI models that helped", false);
     control_keytip(app, ui, &__k, "about");
--- a/crates/ui-egui/src/ribbon/view.rs
+++ b/crates/ui-egui/src/ribbon/view.rs
@@ -70,16 +70,19 @@
         act(app, "view.zoomToSelection", json!({"viewWidth": r.width(), "viewHeight": r.height()}));
     }
     sep(ui);
-    let __k = big_button(ui, Icon::NewFile, "New\nWindow", "New Window", false);
-    control_keytip(app, ui, &__k, "view.newWindow");
-    if __k.clicked() {
-        act(app, "view.newWindow", json!({}));
+    // Single-document mode (crate::single_document) has one window: no Window group.
+    if !app.single_document {
+        let __k = big_button(ui, Icon::NewFile, "New\nWindow", "New Window", false);
+        control_keytip(app, ui, &__k, "view.newWindow");
+        if __k.clicked() {
+            act(app, "view.newWindow", json!({}));
+        }
+        let __k = big_button(ui, Icon::Table, "Arrange\nAll", "Arrange All", false);
+        control_keytip(app, ui, &__k, "view.arrangeAll");
+        if __k.clicked() {
+            app.open_dialog("arrangeAll", json!({}));
+        }
     }
-    let __k = big_button(ui, Icon::Table, "Arrange\nAll", "Arrange All", false);
-    control_keytip(app, ui, &__k, "view.arrangeAll");
-    if __k.clicked() {
-        app.open_dialog("arrangeAll", json!({}));
-    }
     let fp = big_button(ui, Icon::Freeze, "Freeze\nPanes", "Freeze Panes", true);
     for sequence in
         keytip_table::group_extension(app.keytips.prefix().unwrap_or_default(), &["view.freezePanes", "view.freezeTopRow", "view.freezeFirstColumn"])
@@ -98,7 +101,9 @@
             ],
         );
     });
-    switch_windows(app, ui);
+    if !app.single_document {
+        switch_windows(app, ui);
+    }
     ui.vertical(|ui| {
         let label_response = ui.label(lang.tr("Display theme"));
         let mode = app.ui.theme_mode();
--- /dev/null
+++ b/crates/ui-egui/src/single_document.rs
@@ -0,0 +1,64 @@
+//! Single-document mode, for a host application that has its own tabs and files and shows
+//! GridCraft as the editor of one workbook it opened (`SheetApp::set_single_document`).
+//!
+//! The host opens and replaces the workbook itself with [`SheetApp::host_run`]. Everything else
+//! that would make, open, switch or close a workbook or a window, or save it anywhere but through
+//! the host, is refused in `SheetApp::run_command`, so shortcuts (Ctrl/Cmd+N, O, W, F4), key tips,
+//! the command palette, links to other workbooks and control-channel or MCP calls cannot reach
+//! it. The View tab's Window group and the Automate tab's Agent Control and Check for Updates are
+//! not drawn. Combine it with `Chrome { title_bar: false, file_tab: false }`, which takes away the
+//! title bar and the Backstage view.
+
+use serde_json::Value as Json;
+
+use crate::SheetApp;
+
+/// Commands refused by id.
+pub const REFUSED: &[&str] = &[
+    "file.new",
+    "file.open",
+    "file.close",
+    "file.saveAs",
+    "file.revert",
+    "view.newWindow",
+    "view.arrangeAll",
+    "view.hideWindow",
+    "view.unhideWindow",
+    "app.quit",
+    "app.checkForUpdates",
+    "help.checkForUpdates",
+];
+
+/// Command families refused by prefix: every window command.
+pub const REFUSED_FAMILIES: &[&str] = &["window."];
+
+/// Why `id` is refused in single-document mode, or `None` when it may run.
+pub fn refused(id: &str, params: &Json) -> Option<String> {
+    let switches = id == "view.switchWindows" && ["window", "doc"].iter().any(|k| params.get(*k).is_some_and(|v| !v.is_null()));
+    // `file.save` with a path writes a copy somewhere else; without one it is the host's save.
+    let writes_elsewhere = id.starts_with("file.") && params.get("path").is_some_and(|p| !p.is_null());
+    let listed = REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|f| id.starts_with(f));
+    (listed || switches || writes_elsewhere)
+        .then(|| format!("{id} is not available here: this window edits one workbook, and the application around it opens, saves and closes files."))
+}
+
+impl SheetApp {
+    /// Turns single-document mode on or off.
+    pub fn set_single_document(&mut self, on: bool) {
+        self.single_document = on;
+    }
+
+    /// Whether single-document mode is on.
+    pub fn single_document(&self) -> bool {
+        self.single_document
+    }
+
+    /// Runs a command for the host, which single-document mode lets through: the host's own
+    /// `file.open` and `file.close` of the workbook it shows.
+    pub fn host_run(&mut self, id: &str, params: Json) -> Result<Json, String> {
+        let was = std::mem::replace(&mut self.host_command, true);
+        let result = self.run(id, params);
+        self.host_command = was;
+        result
+    }
+}
```
