# DeckCraft patches

Margin carries one DeckCraft crate with a change, `deckcraft-ui-egui`, vendored from DeckCraft v0.20.0 (rev `99f845c69138`, `crates/ui-egui`). The extension workspace swaps it in with `[patch."https://github.com/storytold/deckcraft.git"]`. Every other DeckCraft crate is the git dependency at that rev. This file is the change, written so it can go upstream to storytold.

## What the patch does

It adds an embedded editor option, `SlideApp::set_embedded(true)`, for a host application that has its own tabs, files and windows and shows DeckCraft as the editor of one presentation. The new module is `src/embedded.rs`. When the option is on:

- The window draws the ribbon without its File tab, the slide thumbnails, the task panes, the canvas, the notes and the status bar. The title bar row (Quick Access Toolbar, title, search, Present, Comments and the appearance toggle) is not drawn, and the File tab's view (Backstage, also DeckCraft's start screen) never opens.
- `SlideApp::run` refuses the commands in `embedded::REFUSED` and `REFUSED_FAMILIES`: `file.new`, `file.open`, `file.openBytes`, `file.adopt`, `file.close`, `file.revert`, `file.saveAs`, `file.saveTemplate`, `file.export`, `file.recovery.*`, `window.next`, `view.newWindow`, `show.presenter`, `app.home`, `app.backstage`, `app.closePresentation`, `app.openDialog`, `app.saveAsDialog`, `app.exportDialog`, `app.print`, `app.checkUpdates`, `app.preferences` and `app.links`. The ribbon, the command palette and the control channel go through `run`, so none of them reaches these, and the palette does not list them. DeckCraft's own shortcuts go through `run` too, except Cmd+W, which calls `close_presentation` directly; the host must keep Cmd+W, as Margin does.
- Save (Cmd+S, `file.save` without a path, `SlideApp::save`) does not write anything. It sets a flag the host reads with `SlideApp::take_save_request`, and the host saves the file. Save As shows a status message instead of a dialog.

The host opens its file with the session's `file.openBytes` (`app.session.execute`), which the option does not check. DeckCraft has no built-in AI agent, so there is nothing to turn off there. The update check stays off, because only `enable_update_checks` starts it.

## Vendoring notes

- `Cargo.toml` lists DeckCraft's workspace dependencies explicitly, at the same versions and revisions, because the crate is no longer inside DeckCraft's workspace. It has no `[lints]` table, so the extension's lints do not apply to DeckCraft's code, and the crate keeps its own `#![deny]` and `#![forbid(unsafe_code)]`.
- The tests, examples and dev-dependencies are left out (`[lib] test = false`). The test modules inside `src` stay, behind `cfg(test)`.
- The app icon and `contributors/` are copied into the crate, and `include_bytes!` and `build.rs` point at the copies.
- `rustfmt.toml` is DeckCraft's. Format the vendored files with `rustfmt --edition 2024 --config-path rustfmt.toml`.
- In the diff, the changes to `build.rs`, `framework.rs` and the icon line in `lib.rs` are these paths only. They are not part of the change for upstream.
- `gen-patches.sh` regenerates the diff below from a checkout of DeckCraft at v0.20.0.

## The diff

```diff
--- a/crates/ui-egui/build.rs
+++ b/crates/ui-egui/build.rs
@@ -42,7 +42,7 @@
     };
     println!("cargo::rustc-env=DECKCRAFT_BUILT_VERSION={version}");
 
-    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contributors");
+    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("contributors");
     let json = read(&dir.join("contributors.json"), "the About window shows no contributors", |t| {
         serde_json::from_str::<Value>(t).map_err(|e| e.to_string())
     })
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -84,6 +84,8 @@
             canvas_region: None,
             palette: None,
             integrated_titlebar: false,
+            embedded: false,
+            embedded_save: false,
             backstage: None,
             pending_urls: vec![],
             print_previews: files::PrintPreviews::default(),
@@ -186,6 +188,10 @@
 
     /// Opens the File tab's view on `page` (keeping its state when it is already open).
     pub fn open_backstage(&mut self, page: backstage::Page) {
+        // An embedded editor has no File tab or start screen (crate::embedded).
+        if self.embedded {
+            return;
+        }
         let key = self.docs_key();
         match &mut self.backstage {
             Some(b) => b.go(page),
@@ -203,6 +209,10 @@
     /// Keeps the File tab's view in step with the open presentations: it closes when one is
     /// opened, created or closed (the result shows), and it is the start screen when none is open.
     fn sync_backstage(&mut self) {
+        if self.embedded {
+            self.backstage = None;
+            return;
+        }
         let key = self.docs_key();
         let has_doc = self.session.active().is_some();
         let stale = self.backstage.as_ref().is_some_and(|b| b.docs != key);
@@ -315,7 +325,10 @@
         self.sync_backstage();
         self.keyboard(&ctx);
         self.sync_backstage();
-        ribbon::title_bar(self, ui);
+        // An embedded editor's host draws the window's title and controls (crate::embedded).
+        if !self.embedded {
+            ribbon::title_bar(self, ui);
+        }
         if self.backstage.is_none() && self.session.active().is_some() {
             ribbon::show(self, ui);
             status::status_bar(self, ui);
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -18,6 +18,17 @@
     /// Run a command by id (UI commands here, everything else in the engine). Errors show in the
     /// status bar and are returned.
     pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        if self.embedded {
+            // The host handles files and windows (crate::embedded).
+            if let Some(why) = crate::embedded::refused(id) {
+                self.set_status(why.clone());
+                return Err(why);
+            }
+            if id == "file.save" && params.get("path").is_none_or(Value::is_null) {
+                self.embedded_save = true;
+                return Ok(json!({}));
+            }
+        }
         let r = if UI_COMMANDS.iter().any(|c| c.0 == id) {
             self.run_ui(id, &params)
         } else if id == "file.save" && self.services.host_save.is_some() && params.get("path").is_none() {
--- a/crates/ui-egui/src/app/files.rs
+++ b/crates/ui-egui/src/app/files.rs
@@ -455,6 +455,10 @@
     }
 
     pub fn save_as_dialog(&mut self, format: &str) {
+        if self.embedded {
+            self.set_status("Save As is not available here: the app this presentation is open in handles files");
+            return;
+        }
         let name = self.session.active().map(|d| d.title()).unwrap_or_else(|| "Presentation".into());
         let ext = if format == "pptx" { "pptx" } else { "deckcraft" };
         let suggested = format!("{name}.{ext}");
@@ -496,6 +500,11 @@
     }
 
     pub fn save(&mut self) {
+        // An embedded editor's host saves the file (crate::embedded).
+        if self.embedded {
+            self.embedded_save = true;
+            return;
+        }
         if self.services.host_save.is_some() {
             let _ = self.save_to_host(None);
             return;
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,69 @@
+//! The embedded editor option: a host application that has its own tabs, files and windows shows
+//! DeckCraft as the editor of one presentation it opened ([`SlideApp::set_embedded`]).
+//!
+//! When it is on, the window draws the ribbon (without its File tab), the slide list, the task
+//! panes, the canvas, the notes and the status bar. The title bar row (Quick Access Toolbar, title,
+//! search, Present, Comments, the appearance toggle) and the File tab's view (Backstage, which is
+//! also the start screen) are not drawn. Commands that create, open, switch, close, save as,
+//! export or recover files, or open other windows, are refused in [`SlideApp::run`], so shortcuts,
+//! the ribbon, menus, the command palette and the control channel cannot reach them, and the
+//! palette lists none of them. Save (Cmd+S, `file.save` without a path) becomes a request the host
+//! takes with [`SlideApp::take_save_request`]. The host opens its file with the session's
+//! `file.openBytes`, which the option does not check.
+
+use crate::SlideApp;
+
+/// Commands an embedded editor refuses.
+pub const REFUSED: &[&str] = &[
+    "file.new",
+    "file.open",
+    "file.openBytes",
+    "file.adopt",
+    "file.close",
+    "file.revert",
+    "file.saveAs",
+    "file.saveTemplate",
+    "file.export",
+    "window.next",
+    "view.newWindow",
+    "show.presenter",
+    "app.home",
+    "app.backstage",
+    "app.closePresentation",
+    "app.openDialog",
+    "app.saveAsDialog",
+    "app.exportDialog",
+    "app.print",
+    "app.checkUpdates",
+    "app.preferences",
+    "app.links",
+];
+
+/// Command families an embedded editor refuses.
+pub const REFUSED_FAMILIES: &[&str] = &["file.recovery."];
+
+/// Why an embedded editor refuses `id`, or `None` when it runs.
+pub fn refused(id: &str) -> Option<String> {
+    (REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|f| id.starts_with(f)))
+        .then(|| format!("{id} is not available here: the app this presentation is open in handles files and windows"))
+}
+
+impl SlideApp {
+    /// Turns the embedded editor option on or off (see the module documentation).
+    pub fn set_embedded(&mut self, on: bool) {
+        self.embedded = on;
+        if on {
+            self.backstage = None;
+        }
+    }
+
+    pub fn is_embedded(&self) -> bool {
+        self.embedded
+    }
+
+    /// Whether the person asked to save (Cmd+S, `file.save`) since the last call. Only an
+    /// embedded editor asks; it leaves saving to the host.
+    pub fn take_save_request(&mut self) -> bool {
+        std::mem::take(&mut self.embedded_save)
+    }
+}
--- a/crates/ui-egui/src/framework.rs
+++ b/crates/ui-egui/src/framework.rs
@@ -64,7 +64,7 @@
 pub(crate) fn host() -> Arc<Host> {
     Arc::new(
         Host::builder(AppInfo { id: "deckcraft", name: "DeckCraft", version: env!("CARGO_PKG_VERSION") })
-            .icon_png(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.deckcraft.png"))
+            .icon_png(include_bytes!("../assets/ai.storyteller.deckcraft.png"))
             .build(),
     )
 }
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -10,7 +10,7 @@
 /// prompt shows both, and an AppImage's menu entry gets the icon.
 #[cfg(not(target_arch = "wasm32"))]
 pub const UPDATE_APP: craft_update::app::App = craft_update::app::App {
-    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.deckcraft.png")),
+    icon_png: Some(include_bytes!("../assets/ai.storyteller.deckcraft.png")),
     accent: Some([0xf0, 0x7a, 0x1e]),
     ..craft_update::suite::DECKCRAFT
 };
@@ -21,6 +21,7 @@
 pub mod control;
 pub mod dialogs;
 pub mod doc_window;
+pub mod embedded;
 pub mod eyedropper;
 pub mod flavor;
 pub mod framework;
@@ -296,6 +297,10 @@
     pub palette: Option<(String, usize)>,
     /// Integrated title bar (macOS traffic lights over our chrome).
     pub integrated_titlebar: bool,
+    /// The embedded editor option ([`embedded`]).
+    embedded: bool,
+    /// Save was asked for in an embedded editor, for the host to take.
+    embedded_save: bool,
     /// The File tab's full-window view (Backstage). Over a presentation it replaces the ribbon,
     /// slides and status bar until Esc or Back; with nothing open it is the start screen. Opening,
     /// creating or closing a presentation leaves it.
--- a/crates/ui-egui/src/menus.rs
+++ b/crates/ui-egui/src/menus.rs
@@ -127,7 +127,10 @@
             let r = ui.add(egui::TextEdit::singleline(&mut query).hint_text("Search commands…").desired_width(f32::INFINITY).font(theme::font(15.0)));
             r.request_focus();
             let q = query.to_lowercase();
-            let items = palette_items(&app.session, &q);
+            let mut items = palette_items(&app.session, &q);
+            if app.is_embedded() {
+                items.retain(|(id, ..)| crate::embedded::refused(id).is_none());
+            }
             let (down, up, enter) =
                 ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter)));
             let esc = crate::framework::escape_pressed(ui.ctx());
--- a/crates/ui-egui/src/ribbon.rs
+++ b/crates/ui-egui/src/ribbon.rs
@@ -140,7 +140,8 @@
         // PowerPoint.
         let mut x = rect.min.x + 12.0;
         let y = rect.min.y + 2.0;
-        {
+        // An embedded editor has no File tab (crate::embedded).
+        if !app.is_embedded() {
             let w = ui.fonts_mut(|f| f.layout_no_wrap("File".to_string(), theme::font(13.0), t.text).size().x) + 18.0;
             let r = Rect::from_min_size(pos2(x, y), vec2(w, 24.0));
             let resp = ui.interact(r, ui.scope_id().with("tab_file"), Sense::click());
```
