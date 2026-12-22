# Patches to WordCraft

`vendor/wordcraft/crates/ui-egui` is WordCraft's egui front end (`wordcraft-ui-egui`) at the v0.21.0 release, rev `261c6192c03d90fe6de6ca2ccd4beae37f865159`, with the change below. The extension workspace swaps it in with `[patch."https://github.com/storytold/wordcraft.git"]`. Everything else of WordCraft comes from that rev unchanged.

`vendor/wordcraft/Cargo.toml` is WordCraft's workspace root cut to this one crate, with the sibling crates as git dependencies at the same rev, so the crate inherits WordCraft's versions and lints. `assets/`, `docs/control-protocol.md` and `contributors/` are the files the crate includes from outside its folder.

## Embedded mode

A new public field `WordApp::embedded`, off by default, for a host that owns the file and the window. When it is on:

- the title bar is not drawn (AutoSave, the Quick Access Toolbar, the document title, search and account), and neither is Backstage;
- the ribbon has no File tab and no Share button (Share opens Backstage's Export page);
- every command that creates, opens, closes, saves, prints, exports or switches documents or windows is disabled in the ribbon and refused by `WordApp::run` and by the control channel: every `file.*` command except the few that only read or change the open document, and the `ui.*` and `view.*` commands listed in `src/embedded.rs`.
- the Mailings commands that make a new document (Finish & Merge, Print Documents, Labels, and Envelopes unless added to this document) are refused too, and so is any command call that names a file on disk with `path` or `original` (Insert Picture from a path, Compare with a file, recipients from a file, Finish & Merge to a file). The forms that pass the content itself (`data`, `text`) keep working.

- the caret blinks for 5.3 seconds after it last moved, then stays on, so an editor nobody touches asks for no frames (`src/canvas/caret.rs`).

`WordApp::flush_drafts` writes comment text still being typed into the document, and `WordApp::has_unsaved_changes` counts it, so a host's save matches WordCraft's own.

Two public helpers let a host place an outline over the selection: `WordApp::page_rect_on_screen` maps a rectangle on a page to egui points, and `WordApp::canvas_rect_on_screen` is the area the pages show in.

The change could go upstream as is: with `embedded` off the app behaves exactly as before.

## The host's file panels

`WordApp::with_files(files)` swaps the host's `craft::host::Files` into the app's host, so its pickers are the host's panels. Embedded, a picture chosen for Insert › Picture goes in as its bytes, read through that service, because embedded mode refuses a call that names a file on disk.

## Diff

`vendor/gen-patches.sh` regenerates it.

```diff
diff --git a/crates/ui-egui/src/app.rs b/crates/ui-egui/src/app.rs
index 498beb9..bf40799 100644
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -149,6 +149,7 @@ impl WordApp {
             font_catalog: None,
             recovery_seen: false,
             no_document: None,
+            embedded: false,
             parked: Default::default(),
             windows: windows::Windows::new(shown_document),
             closing: None,
@@ -200,6 +201,13 @@ impl WordApp {
         self
     }
 
+    /// Margin's patch: the app with `files` as its file service and the rest of its host as it
+    /// was. An embedding host shows its own file panels this way.
+    pub fn with_files(mut self, files: std::sync::Arc<dyn craft::host::Files>) -> Self {
+        self.host = std::sync::Arc::new(self.host.with_files(files));
+        self
+    }
+
     /// Whether saving is a download: the browser keeps the files, so there is no path to write to.
     pub(crate) fn browser_saves(&self) -> bool {
         self.host.files().browser_saves()
diff --git a/crates/ui-egui/src/app/command_board.rs b/crates/ui-egui/src/app/command_board.rs
index 49026db..644b002 100644
--- a/crates/ui-egui/src/app/command_board.rs
+++ b/crates/ui-egui/src/app/command_board.rs
@@ -34,6 +34,9 @@ impl RibbonPainterRelease {
 /// settings; engine commands answer for themselves; the interface commands that depend on state
 /// (Zotero, link text box, crop) say so; every other `ui.*` command is enabled.
 fn gate(app: &WordApp, id: &str) -> (bool, Option<&'static str>) {
+    if app.embedded && crate::embedded::blocked(id) {
+        return (false, None);
+    }
     if !app.has_document() && !super::commands::works_without_document(id) {
         return (false, None);
     }
@@ -150,6 +153,9 @@ impl CommandStatesCache {
 
 /// Gate check for a command known to live in `app.session.registry` (skips the extra registry lookup).
 fn gate_registered(app: &WordApp, id: &str) -> (bool, Option<&'static str>) {
+    if app.embedded && crate::embedded::blocked(id) {
+        return (false, None);
+    }
     if !app.has_document() && !super::commands::works_without_document(id) {
         return (false, None);
     }
diff --git a/crates/ui-egui/src/app/commands.rs b/crates/ui-egui/src/app/commands.rs
index b882e80..8101a9e 100644
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -39,6 +39,9 @@ impl WordApp {
     /// Close, Envelopes, Labels and Finish & Merge on a document with unsaved changes first ask
     /// Save / Don't Save / Cancel, and the command runs once that is answered (`ui.saveChanges`).
     pub fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
+        if self.embedded && crate::embedded::blocked_call(id, &params) {
+            return Err(crate::embedded::refusal(id));
+        }
         if id == "file.close"
             && let Some(result) = self.raise_closing()
         {
@@ -238,6 +241,9 @@ impl WordApp {
     }
 
     fn execute_command(&mut self, id: &str, params: Value, bitmap_if_empty: bool) -> Result<Value, String> {
+        if self.embedded && crate::embedded::blocked_call(id, &params) {
+            return Err(crate::embedded::refusal(id));
+        }
         self.clear_command_targets(id);
         if let Some(error) = self.document_required_error(id) {
             return Err(error);
diff --git a/crates/ui-egui/src/app/frame.rs b/crates/ui-egui/src/app/frame.rs
index 0242d08..c9e699a 100644
--- a/crates/ui-egui/src/app/frame.rs
+++ b/crates/ui-egui/src/app/frame.rs
@@ -100,8 +100,9 @@ impl WordApp {
             .screen_mode(Bind::given(mode))
             .dropped(Bind::given(dropped))
             .window_title(self.window_title())
-            .page(self.ui.backstage, crate::backstage::scope(), |_| None, crate::backstage::show)
-            .title_bar(WordApp::title_bar_slot_version, chrome::title_bar::show)
+            // Margin's patch: embedded, there is no Backstage and no title bar.
+            .page(self.ui.backstage && !self.embedded, crate::backstage::scope(), |_| None, crate::backstage::show)
+            .title_bar_if(!self.embedded, WordApp::title_bar_slot_version, chrome::title_bar::show)
             .top(Slot::new("screenBar").screen_bar(), WordApp::screen_bar_slot_version, chrome::screen_bar::show)
             // The ribbon is a tab strip over a group row: its slots are as tall as it is and stack it. A slot of the
             // default size is one options bar high and lays its content in one line, which put the groups beside the
diff --git a/crates/ui-egui/src/canvas/caret.rs b/crates/ui-egui/src/canvas/caret.rs
index 5b79d9c..ad94802 100644
--- a/crates/ui-egui/src/canvas/caret.rs
+++ b/crates/ui-egui/src/canvas/caret.rs
@@ -157,6 +157,10 @@ pub(crate) fn paint_caret(app: &mut WordApp, ui: &mut Ui, pass: &ToolPass, body:
     let content_origin = body.view.to_screen(Point::ZERO);
     let now = craft::ui::runtime::pointer::frame(&ctx).time;
     let since_ms = app.canvas.glide.since_restart_ms(craft::platform::clock::monotonic_ms());
+    // Margin's patch: embedded, the caret stops blinking a while after it last moved and stays on,
+    // so an editor nobody touches draws nothing.
+    let steady = app.embedded && since_ms >= crate::embedded::BLINK_TIMEOUT_MS;
+    let since_ms = if steady { 0.0 } else { since_ms };
     let on = ((since_ms / 530.0) as u64).is_multiple_of(2);
     let dim_body = dims_body(app, &doc);
     let frame_nr = ctx.cumulative_frame_nr();
@@ -214,7 +218,7 @@ pub(crate) fn paint_caret(app: &mut WordApp, ui: &mut Ui, pass: &ToolPass, body:
             ctx.request_repaint();
         } else if shown && animates(app, motion) && blink_fading(since_ms / 1000.0, app.canvas.glide.secs()) {
             ctx.request_repaint_after(std::time::Duration::from_millis(16));
-        } else if shown {
+        } else if shown && !steady {
             ctx.request_repaint_after(std::time::Duration::from_millis(530 - (since_ms as u64 % 530)));
         }
     }
diff --git a/crates/ui-egui/src/embedded.rs b/crates/ui-egui/src/embedded.rs
new file mode 100644
index 0000000..bf527db
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,135 @@
+//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
+//! host's own window, tabs and file handling. [`WordApp::embedded`] turns it on. The window then
+//! has no title bar, no File tab or Backstage, and no Share button, and every command that
+//! creates, opens, closes, saves, prints, exports or switches documents or windows is disabled
+//! and refused, from the ribbon, from shortcuts and from the control channel alike. So is every
+//! command call that names a file on disk (`path`, `original`): the host hands the app its
+//! document's bytes, and the app reads and writes no other file.
+//!
+//! [`WordApp::embedded`]: crate::WordApp::embedded
+
+/// `file.*` commands that keep working: they read or change the open document only.
+const FILE_ALLOWED: &[&str] = &[
+    "file.properties",
+    "file.setAuthor",
+    "file.inspect",
+    "file.accessibility",
+    "file.compatibility",
+    "file.strictReport",
+    "file.listTemplates",
+    "file.privacy",
+    "file.privacyOptions",
+];
+
+/// Other commands that leave the document, open another one or a window, or reach the app's own
+/// files, settings pages, printing or updates.
+const BLOCKED: &[&str] = &[
+    "ui.backstage",
+    "ui.quit",
+    "ui.closeWindow",
+    "ui.openFileDialog",
+    "ui.fileBrowser",
+    "ui.startScreen",
+    "ui.makeDefaultApp",
+    "ui.checkForUpdates",
+    "ui.discord",
+    "ui.saveChanges",
+    "ui.saveAsTemplate",
+    "ui.print",
+    "ui.printPage",
+    "ui.printSubmit",
+    "ui.printSettings",
+    "ui.recentRemove",
+    "ui.recentClear",
+    "ui.recoveryDiscard",
+    "ui.openRecipientList",
+    "ui.displayServer",
+    "view.newWindow",
+    "view.switchWindows",
+    "view.arrangeAll",
+    "view.sideBySide",
+    "view.syncScroll",
+    // These make a new document and show it in place of the open one.
+    "mailings.finish",
+    "mailings.printDocuments",
+    "mailings.labels",
+];
+
+/// Parameters that name a file on disk to read or write.
+const PATH_PARAMS: &[&str] = &["path", "original"];
+
+/// How long the caret blinks after it last moved, in milliseconds: ten blink phases. Then it stays
+/// on and the editor asks for no more frames until something changes.
+pub const BLINK_TIMEOUT_MS: f64 = 5300.0;
+
+/// Whether embedded mode refuses command `id`.
+pub fn blocked(id: &str) -> bool {
+    if id.starts_with("file.") {
+        return !FILE_ALLOWED.contains(&id);
+    }
+    BLOCKED.contains(&id)
+}
+
+/// Whether embedded mode refuses this call of command `id`: a refused command, a call that names
+/// a file on disk, or Envelopes made as a new document rather than added to this one.
+pub fn blocked_call(id: &str, params: &serde_json::Value) -> bool {
+    let names_a_file = PATH_PARAMS.iter().any(|k| params.get(*k).is_some_and(|v| !v.is_null()));
+    let new_envelope = id == "mailings.envelopes" && params.get("add").and_then(serde_json::Value::as_bool) != Some(true);
+    blocked(id) || names_a_file || new_envelope
+}
+
+/// The refusal for a blocked command.
+pub(crate) fn refusal(id: &str) -> String {
+    format!("{id} is not available here: the host owns the file and its window")
+}
+
+impl crate::WordApp {
+    /// Where `rect`, in points on page `page` (zero-based) of the active document, showed in the
+    /// last pass, in egui points; `None` when that page was not on screen. A host uses it to place
+    /// its own outline over the selection.
+    pub fn page_rect_on_screen(&self, page: usize, rect: egui::Rect) -> Option<egui::Rect> {
+        let placed = self.canvas.shown.pages.iter().find(|placed| placed.page == page)?;
+        let point = |p: egui::Pos2| placed.to_screen(craft::behavior::kurbo::Point::new(f64::from(p.x), f64::from(p.y)));
+        Some(egui::Rect::from_two_pos(point(rect.min), point(rect.max)))
+    }
+
+    /// Writes comment text still being typed into the document, as a save does first. An error
+    /// means the document refused a draft; the rest is written.
+    pub fn flush_drafts(&mut self) -> Result<(), String> {
+        crate::panes::flush_comment_drafts(self)
+    }
+
+    /// Whether the document or a comment still being typed has unsaved changes.
+    pub fn has_unsaved_changes(&self) -> bool {
+        self.session.dirty || crate::panes::has_comment_drafts(self)
+    }
+
+    /// The canvas body on screen in the last pass, where the pages show.
+    pub fn canvas_rect_on_screen(&self) -> egui::Rect {
+        self.canvas.shown.view
+    }
+}
+
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn blocks_document_lifecycle_but_not_editing() {
+        for id in ["file.new", "file.open", "file.save", "file.saveAs", "file.close", "file.exportPdf", "ui.backstage", "view.newWindow"] {
+            assert!(super::blocked(id), "{id}");
+        }
+        for id in ["text.insert", "edit.undo", "file.properties", "view.zoom", "format.bold"] {
+            assert!(!super::blocked(id), "{id}");
+        }
+    }
+
+    #[test]
+    fn refuses_calls_that_name_a_file_or_make_a_document() {
+        use serde_json::json;
+        assert!(super::blocked_call("insert.picture", &json!({"path": "/tmp/x.png"})));
+        assert!(super::blocked_call("review.compare", &json!({"original": "/tmp/a.docx", "text": "b"})));
+        assert!(super::blocked_call("mailings.envelopes", &json!({"address": "A"})));
+        assert!(!super::blocked_call("mailings.envelopes", &json!({"address": "A", "add": true})));
+        assert!(!super::blocked_call("review.compare", &json!({"text": "revised"})));
+        assert!(!super::blocked_call("insert.picture", &json!({"data": "iVBOR"})));
+    }
+}
diff --git a/crates/ui-egui/src/file_dialogs.rs b/crates/ui-egui/src/file_dialogs.rs
index 53bc110..a9a94fc 100644
--- a/crates/ui-egui/src/file_dialogs.rs
+++ b/crates/ui-egui/src/file_dialogs.rs
@@ -426,6 +426,13 @@ impl WordApp {
                     self.change_picture_target = None;
                     return Ok(json!({"cancelled": true}));
                 };
+                // Margin's patch: embedded, a call that names a file is refused, so the picked
+                // picture goes in as its bytes, read through the host's file service.
+                if self.embedded {
+                    let bytes = self.host.files().read(std::path::Path::new(&path)).map_err(|e| e.to_string())?;
+                    let data = wordcraft_engine::cmd::insert::base64_encode(&bytes);
+                    return self.insert_or_change_picture(json!({"data": data}));
+                }
                 self.insert_or_change_picture(json!({"path": path}))
             }
             #[cfg(not(target_arch = "wasm32"))]
diff --git a/crates/ui-egui/src/lib.rs b/crates/ui-egui/src/lib.rs
index 856fcab..597206f 100644
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -39,6 +39,8 @@ pub mod control;
 pub mod credits;
 pub mod crop;
 pub mod dialogs;
+/// Margin's patch: one document inside a host's window, with no app chrome.
+pub mod embedded;
 pub mod documents;
 pub mod equation_tab;
 pub mod file_dialogs;
@@ -429,6 +431,8 @@ pub struct WordApp {
     /// so a window can tell a new result from one it already said even when the text is the same.
     print_gen: u64,
     pub canvas: canvas::CanvasState,
+    /// Margin's patch: the app is embedded in a host that owns the file and the window ([`embedded`]).
+    pub embedded: bool,
     /// The Restrict Editing pane (#412).
     pub(crate) restrict: restrict_pane::RestrictPane,
     /// The language-aware spelling and grammar task pane.
diff --git a/crates/ui-egui/src/ribbon.rs b/crates/ui-egui/src/ribbon.rs
index 6bbbf26..e6fb72c 100644
--- a/crates/ui-egui/src/ribbon.rs
+++ b/crates/ui-egui/src/ribbon.rs
@@ -119,11 +119,12 @@ pub fn show(app: &mut WordApp, ui: &mut Ui) -> RibbonOutput<String> {
     // contextual ones (the Outlining tab right after File). A contextual tab (Table, Picture
     // Format) may be stored while the selection moved away, and a tab may have been hidden.
     let user_tabs = app.session.ribbon.tabs().into_owned();
-    let mut names: Vec<(String, bool)> = vec![("File".to_string(), false)];
+    // Margin's patch: embedded, there is no File tab.
+    let mut names: Vec<(String, bool)> = if app.embedded { Vec::new() } else { vec![("File".to_string(), false)] };
     names.extend(user_tabs.iter().filter(|e| !e.hidden).map(|e| (e.name.clone(), e.custom)));
     for ct in contextual_tabs(&app.session) {
         if ct == "Outlining" {
-            names.insert(1.min(names.len()), (ct.to_string(), false));
+            names.insert(usize::from(!app.embedded).min(names.len()), (ct.to_string(), false));
         } else if !names.iter().any(|(n, _)| n == ct) {
             names.push((ct.to_string(), false));
         }
@@ -167,6 +168,8 @@ pub fn show(app: &mut WordApp, ui: &mut Ui) -> RibbonOutput<String> {
         )
         .variant(Variant::PRIMARY),
     ];
+    // Margin's patch: embedded, there is no Share (it opens Backstage's Export page).
+    let ends = if app.embedded { &ends[..2] } else { &ends[..] };
     // The context menu's body captures these, never `app`, which the row body borrows.
     let qat: Vec<String> = app.session.ribbon.qat().into_iter().map(str::to_string).collect();
     let qat_shown = app.ui.quick_access_toolbar;
@@ -174,7 +177,7 @@ pub fn show(app: &mut WordApp, ui: &mut Ui) -> RibbonOutput<String> {
     let mut collapsed = app.ui.ribbon_collapsed;
     let context_open = std::cell::Cell::new(false);
     let out = Ribbon::new(tl!("Ribbon").to_string(), &tabs, Bind::given(app.ui.tab.clone()))
-        .trailing(&ends)
+        .trailing(ends)
         .minimised(Bind::bound(&mut collapsed))
         .context_menu(&mut |ui, request, _| {
             context_open.set(true);
diff --git a/crates/ui-egui/src/window_ui.rs b/crates/ui-egui/src/window_ui.rs
index 8cd1b7b..2aeceee 100644
--- a/crates/ui-egui/src/window_ui.rs
+++ b/crates/ui-egui/src/window_ui.rs
@@ -142,6 +142,8 @@ impl WordApp {
             // App-wide.
             // A close operation walks every window's documents, so it outlives a window swap.
             closing: _,
+            // Margin's patch: embedded is app-wide.
+            embedded: _,
             session: _,
             services: _,
             host: _,
```
