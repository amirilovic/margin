# Patches to PdfCraft

`vendor/pdfcraft/crates/ui-egui` (PdfCraft's egui front end, `pdfcraft-ui-egui`) and `vendor/pdfcraft/crates/automation` (its agent tools, `pdfcraft-automation`) are PdfCraft's at the v0.23.2 release, rev `1955e5635f37405e001a086eb00f06762d3296a7`, with the changes below. The extension workspace swaps them in with `[patch."https://github.com/storytold/pdfcraft.git"]`. Everything else of PdfCraft comes from that rev unchanged.

`vendor/pdfcraft/Cargo.toml` is PdfCraft's workspace root cut to these two crates, with the sibling crates as git dependencies at the same rev, so the crates inherit PdfCraft's versions and lints. `assets/`, `docs/brand/`, `packaging/macos/Info.plist.in` and `contributors/` are the files the egui crate includes from outside its folder.

## Embedded mode

A new public field `PdfCraftApp::embedded`, off by default, for a host that owns the file and the window, and `PdfCraftApp::embedded(ctx)`, which makes such an app on the craft runtime with no native windows, no autosave, no update check and preferences kept in memory. When it is on:

- the title bar is not drawn (Home, the document tabs, Discord, shortcuts, theme and Preferences buttons), nor the in-window menu bar, nor the mode bar's Save and Print buttons, nor the page grid's Save pages. The shell is `AppShell::embedded`, so its screen modes never ask the OS window for anything;
- Home is not drawn: until the host's file opens (behind its password prompt), the page area stays empty;
- the tool groups whose every command makes, combines, compares or exports other files (Create, Combine, Export, Compare, Guided actions) and the AI assistant are not listed, and the Convert mode is not offered;
- every command that opens, saves, closes, prints, exports or creates files, switches tabs or windows, or reaches the app's preferences, theme, help pages or updates is disabled in every menu, panel and palette and refused by `PdfCraftApp::execute` and when a key fires it (`src/embedded.rs` lists them). The page grid's Extract and Split and the app's own save flow are refused too;
- once the host's file is open, no other file opens (drops, links to other PDFs, attachments).

The host drives the app with `host_before_input`, `host_logic` and `host_ui` (eframe's `raw_input_hook`, `logic` and `ui` without the native window's work), and owns the file with `host_open`, `host_save_bytes` (what PdfCraft's own Save writes), `host_snapshot_bytes`, `host_saved`, `host_reload`, `host_changed` (refresh the view after the document changed outside it), `host_set_dark` and `host_selection` (the comment, text or sidebar page selected, with its rectangle on screen). Six private methods became `pub(crate)` for this.

With `embedded` off the app behaves exactly as before.

## The host's file panels and drops

`PdfCraftApp::embedded_with_files(ctx, files)` is `embedded` with the host's `craft::host::Files`, so the pickers the tools ask for (Choose photo, Insert image, stamps, Save as image) are the host's panels. `host_takes_drops` says whether dropped files have a place now: a dialog is up, or the page grid shows. Anywhere else a drop would open other documents, which embedded mode refuses, so the host opens them.

## The agent tools on the app's session

`Automation::session_mut` gives the tools' engine session mutably, so a host can swap its own session in for a call and take it back after. The tools and the window then edit one document with one undo history.

## Diff

`vendor/gen-patches.sh` regenerates it.

```diff
diff --git a/crates/automation/src/lib.rs b/crates/automation/src/lib.rs
index 8bdb3f5..8646894 100644
--- a/crates/automation/src/lib.rs
+++ b/crates/automation/src/lib.rs
@@ -165,6 +165,13 @@ impl Automation {
         &self.session
     }
 
+    /// The session the tools act on, to swap in another one (Margin's patch): a host that runs the
+    /// tools on the documents its own window shows puts its session here for each call and takes
+    /// it back after, so the tools and the window edit one document with one undo history.
+    pub fn session_mut(&mut self) -> &mut Session {
+        &mut self.session
+    }
+
     /// Save `bytes` that a caller writes on the session's behalf, such as `pdfcraft-cli run`
     /// saving a rendered page. With a root, it is confined like a tool's own output (a relative
     /// path resolves inside it). Written atomically either way (#2166), except to something
diff --git a/crates/ui-egui/src/app.rs b/crates/ui-egui/src/app.rs
index d5ff9df..7856758 100644
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -249,6 +249,7 @@ impl PdfCraftApp {
             (Vec::new(), Autosave::new(None))
         };
         Self {
+            embedded: false,
             #[cfg(not(target_arch = "wasm32"))]
             // PLAN: assumed open_worker::queue(&Host, Wake) -> JobQueue<u64, ResultKind> (pdf-shell-w13).
             opens: open_worker::queue(&host, wake.clone()),
@@ -782,7 +783,7 @@ impl eframe::App for PdfCraftApp {
 }
 
 impl PdfCraftApp {
-    fn logic_unguarded(&mut self, ctx: &egui::Context) {
+    pub(crate) fn logic_unguarded(&mut self, ctx: &egui::Context) {
         #[cfg(test)]
         self.injected_panic(crate::frame_guard::FramePart::Logic);
         // Files the operating system asked to open reach the intake before this frame opens it.
@@ -876,7 +877,7 @@ impl PdfCraftApp {
         self.sync_titles(ctx);
     }
 
-    fn ui_unguarded(&mut self, ui: &mut egui::Ui) {
+    pub(crate) fn ui_unguarded(&mut self, ui: &mut egui::Ui) {
         #[cfg(test)]
         self.injected_panic(crate::frame_guard::FramePart::Ui);
         let ctx = ui.ctx().clone();
diff --git a/crates/ui-egui/src/app/files.rs b/crates/ui-egui/src/app/files.rs
index fffd09f..de80582 100644
--- a/crates/ui-egui/src/app/files.rs
+++ b/crates/ui-egui/src/app/files.rs
@@ -119,6 +119,12 @@ impl PdfCraftApp {
         bytes: Vec<u8>,
         activate: bool,
     ) -> Result<(), String> {
+        // Margin's patch: embedded, the app shows the one document the host opened.
+        if self.embedded && !self.views.is_empty() {
+            let refused = crate::embedded::refusal("file.open");
+            self.notify(refused.clone());
+            return Err(refused);
+        }
         // Files opened before the first frame (the ones named at startup) are drawn once, in the
         // interface language, rather than in English and again when the frame applies it.
         self.apply_status_captions(i18n::Lang::from_pref(&self.language));
@@ -137,6 +143,12 @@ impl PdfCraftApp {
     /// returned token.
     #[cfg(not(target_arch = "wasm32"))]
     pub(crate) fn schedule_open(&mut self, request: OpenRequest) -> u64 {
+        // Margin's patch: embedded, the app shows the one document the host opened, and nothing else opens once it
+        // has (its password retry goes through here first). The token names no open, so nothing ever answers it.
+        if self.embedded && !self.views.is_empty() {
+            self.notify(crate::embedded::refusal("file.open"));
+            return 0;
+        }
         let token = self.next_open_token.wrapping_add(1);
         self.next_open_token = token;
         // A new document opens with the remembered Highlight fields, which its scripts read; the
@@ -727,6 +739,12 @@ impl PdfCraftApp {
         let _ = ctx;
         let Some(mut p) = self.password_prompt.take() else { return };
         let Some(pw) = password.map(zeroize::Zeroizing::new) else {
+            // Margin's patch: embedded, the tab is the protected file, so the prompt stays until the password is given:
+            // with no Home there is nothing else to show.
+            if self.embedded && self.views.is_empty() {
+                self.password_prompt = Some(p);
+                return;
+            }
             // A cancelled recovery goes back on offer; its snapshot stays in the store and must
             // not attach itself to whatever document is unlocked next (#813).
             if let Some(meta) = p.recovered.take() {
diff --git a/crates/ui-egui/src/app/frame.rs b/crates/ui-egui/src/app/frame.rs
index a273db8..cd1925b 100644
--- a/crates/ui-egui/src/app/frame.rs
+++ b/crates/ui-egui/src/app/frame.rs
@@ -8,7 +8,7 @@ impl PdfCraftApp {
     /// the runtime hands over what it gathered since the last frame (the commands fired) and takes this frame's root values,
     /// command states and host. eframe calls the hook once per frame, before the first pass, so
     /// a second pass of the same frame runs on what this call set and fires nothing twice.
-    pub(super) fn prepare_raw_input(&mut self, ctx: &egui::Context, _raw: &mut egui::RawInput) {
+    pub(crate) fn prepare_raw_input(&mut self, ctx: &egui::Context, _raw: &mut egui::RawInput) {
         // Preferences and the control channel only change `title_bar_choice`; the window follows on the
         // next frame. Asking the policy again when nothing changed would re-read the platform each frame.
         if self.applied_title_bar != Some(self.title_bar_choice) {
diff --git a/crates/ui-egui/src/app/reload.rs b/crates/ui-egui/src/app/reload.rs
index 657cf8a..9c8d396 100644
--- a/crates/ui-egui/src/app/reload.rs
+++ b/crates/ui-egui/src/app/reload.rs
@@ -127,7 +127,7 @@ impl PdfCraftApp {
     /// Open `bytes` in place of tab `i`'s document, keeping the tab and the reader's place. A
     /// version that can't be opened leaves the document as it was, and says so. The one place a
     /// reload resets what the view holds about the old version.
-    fn reload_view(&mut self, ctx: &egui::Context, i: usize, bytes: Arc<Vec<u8>>) {
+    pub(crate) fn reload_view(&mut self, ctx: &egui::Context, i: usize, bytes: Arc<Vec<u8>>) {
         let Some(id) = self.views.get(i).map(|v| v.id) else { return };
         match self.session.reload(id, bytes) {
             Ok(()) => {
diff --git a/crates/ui-egui/src/canvas/organize.rs b/crates/ui-egui/src/canvas/organize.rs
index 0a44b20..8515500 100644
--- a/crates/ui-egui/src/canvas/organize.rs
+++ b/crates/ui-egui/src/canvas/organize.rs
@@ -167,7 +167,10 @@ pub(super) fn organize_grid(view: &mut DocView, doc: &pdfcraft_engine::Document,
             // What the grid shows is what is saved.
             // PLAN: assumed `Props::tooltip(impl Into<Tooltip>)` and `TooltipSpec -> Tooltip`.
             let hint = craft::ui::contract::TooltipSpec::new(tl!("Save these pages as one PDF")).disabled_text(tl!("No changes to save"));
-            save |= Button::new(tl!("Save pages")).variant(Variant::PRIMARY).enabled(dirty).tooltip(hint).show(ui).clicked();
+            // Margin's patch: embedded, the host saves the file.
+            if !crate::embedded::active() {
+                save |= Button::new(tl!("Save pages")).variant(Variant::PRIMARY).enabled(dirty).tooltip(hint).show(ui).clicked();
+            }
             close |= Button::new(tl!("Close")).variant(Variant::GHOST).icon(IconId::new("close")).show(ui).clicked();
         })
         .show(cx.ui, |ui, _| {
diff --git a/crates/ui-egui/src/chrome.rs b/crates/ui-egui/src/chrome.rs
index babb1ef..eac3a53 100644
--- a/crates/ui-egui/src/chrome.rs
+++ b/crates/ui-egui/src/chrome.rs
@@ -32,7 +32,10 @@ pub(crate) fn shell(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
     let modes_visible = !hidden.mode_bar(app.native_menu.is_some());
     let window_ui = !hidden.window_ui;
     let fallback_rail = window_ui && side_panels::rail_anchor(app).is_none();
-    let out = AppShell::new(WindowKey::main())
+    // Margin's patch: embedded, the shell sits inside the host's window, which has the title bar; its screen modes
+    // never ask the OS window for anything.
+    let shell = if app.embedded { AppShell::embedded(WindowKey::main()) } else { AppShell::new(WindowKey::main()) };
+    let out = shell
         .toast_alignment(egui::Align2::CENTER_BOTTOM)
         .screen_mode(Bind::given(app.screen_mode))
         // A presentation shows the page and nothing else, so no reveal brings the bars back.
@@ -40,7 +43,8 @@ pub(crate) fn shell(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
         // macOS with a right-to-left system language puts the traffic lights at the right: the title bar mirrors
         // with them, Home beside the lights and the tabs reading from the right (production 4448ee940).
         .title_follows_lights(true)
-        .title_bar(|ui, _, app: &mut PdfCraftApp| title_bar(app, ui))
+        // Margin's patch: embedded, no title bar (Home, the document tabs, theme and Preferences).
+        .title_bar_if(!app.embedded, |ui, _, app: &mut PdfCraftApp| title_bar(app, ui))
         .top(Slot::new("modes").visible(modes_visible), |ui, _, app: &mut PdfCraftApp| mode_bar::show(app, ui))
         .start(
             Slot::new("view-rail-start").visible(fallback_rail && app.rail_side == craft::behavior::DockSide::Start),
diff --git a/crates/ui-egui/src/chrome/mode_bar.rs b/crates/ui-egui/src/chrome/mode_bar.rs
index c22a375..8939d0e 100644
--- a/crates/ui-egui/src/chrome/mode_bar.rs
+++ b/crates/ui-egui/src/chrome/mode_bar.rs
@@ -20,11 +20,11 @@ use crate::{Mode, PdfCraftApp};
 const MODES: [(Mode, &str); 4] = [(Mode::AllTools, "All tools"), (Mode::Edit, "Edit"), (Mode::Convert, "Convert"), (Mode::Sign, "E-Sign")];
 
 /// The mode labels, keyed by position.
-struct ModeTabs;
+struct ModeTabs<'a>(&'a [(Mode, &'static str)]);
 
-impl DisplayOrder<usize> for ModeTabs {
+impl DisplayOrder<usize> for ModeTabs<'_> {
     fn len(&self) -> usize {
-        MODES.len()
+        self.0.len()
     }
 
     fn key(&self, at: usize) -> usize {
@@ -32,20 +32,22 @@ impl DisplayOrder<usize> for ModeTabs {
     }
 
     fn index_of(&self, key: &usize) -> Option<usize> {
-        (*key < MODES.len()).then_some(*key)
+        (*key < self.0.len()).then_some(*key)
     }
 
     fn text(&self, at: usize) -> Option<Cow<'_, str>> {
-        MODES.get(at).map(|(_, label)| Cow::Borrowed(tl!(*label)))
+        self.0.get(at).map(|(_, label)| Cow::Borrowed(tl!(*label)))
     }
 }
 
-impl ItemSource<usize> for ModeTabs {}
+impl ItemSource<usize> for ModeTabs<'_> {}
 
 /// Draw the menus, the mode strip and the buttons after it, then the command palette over them.
 pub(super) fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
     let hidden = app.hidden_interface();
-    let menus = app.native_menu.is_none() && !hidden.menubar;
+    // Margin's patch: embedded, the host's menu bar is the app's (macOS shows PdfCraft's in the menu bar too).
+    let embedded = app.embedded;
+    let menus = app.native_menu.is_none() && !hidden.menubar && !embedded;
     Row::new().show(ui, |ui, _| {
         if menus {
             // The mode bar insets its controls by the control pad. Give the menu titles the same inset.
@@ -58,7 +60,9 @@ pub(super) fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
         let document_buttons = ui.available_width() >= 200.0;
         // A tab shows its tools panel. With the panel closed, no tab is selected, so the
         // framework can select the same workspace again by pointer, keyboard, or accessibility.
-        let shown = MODES.iter().position(|(mode, _)| app.left_open() && *mode == app.mode);
+        // Margin's patch: embedded, there is no Convert (its tools export to other files).
+        let modes: Vec<(Mode, &'static str)> = MODES.iter().copied().filter(|(mode, _)| !(embedded && *mode == Mode::Convert)).collect();
+        let shown = modes.iter().position(|(mode, _)| app.left_open() && *mode == app.mode);
         Bar::new(tl!("Modes"), BarKind::Tool)
             .trailing(|ui, _| {
                 if hidden.toolbar {
@@ -72,8 +76,11 @@ pub(super) fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
                 // Production puts the search first and the document buttons at the right edge.
                 if document_buttons {
                     IconButton::command(IconId::new("info"), "file.properties").show(ui);
-                    IconButton::command(IconId::new("save"), "file.save").show(ui);
-                    IconButton::command(IconId::new("printer"), "print.dialog").show(ui);
+                    // Margin's patch: embedded, the host saves the file, and nothing prints.
+                    if !embedded {
+                        IconButton::command(IconId::new("save"), "file.save").show(ui);
+                        IconButton::command(IconId::new("printer"), "print.dialog").show(ui);
+                    }
                 }
             })
             .show(ui, |ui, _| {
@@ -87,10 +94,12 @@ pub(super) fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
                     None => strip,
                 };
                 let out = strip
-                    .show_items(ui, &ModeTabs, &mut |key, _| Tab::new(tl!(MODES[*key % MODES.len()].1)).text_role(craft::theme::TypeRole::Label));
+                    .show_items(ui, &ModeTabs(&modes), &mut |key, _| {
+                        Tab::new(tl!(modes[*key % modes.len().max(1)].1)).text_role(craft::theme::TypeRole::Label)
+                    });
                 for event in out.response.events {
                     if let CollectionEvent::Selection(SelectionChange::Set(keys)) = event
-                        && let Some((mode, _)) = keys.last().and_then(|at| MODES.get(*at))
+                        && let Some((mode, _)) = keys.last().and_then(|at| modes.get(*at))
                     {
                         app.switch_mode(ui.ctx(), *mode, true);
                     }
@@ -108,7 +117,8 @@ pub(super) fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
 /// that are not commands of their own.
 fn palette_entries(app: &PdfCraftApp, ctx: &egui::Context) -> Vec<HelpEntry> {
     let mut entries = app.menu_bar(ctx).help_entries(crate::menus::shell_target(ctx), &crate::menus::layout_options());
-    for group in TOOL_GROUPS {
+    // Margin's patch: embedded, the AI assistant's tools are not offered.
+    for group in TOOL_GROUPS.iter().filter(|g| !crate::embedded::hides_group(g.id)) {
         if group.availability == Availability::Ready {
             let select = CommandRef::with_params("tool.group", serde_json::json!({ "group": group.id }));
             entries.push(HelpEntry::new(select, tl!(group.label)).with_path([tl!("Tool")]));
diff --git a/crates/ui-egui/src/commands.rs b/crates/ui-egui/src/commands.rs
index 76729bd..410c30f 100644
--- a/crates/ui-egui/src/commands.rs
+++ b/crates/ui-egui/src/commands.rs
@@ -77,6 +77,10 @@ impl PdfCraftApp {
             self.offer_clip_content(pasted);
         }
         let id = fired.command.id.as_str();
+        // Margin's patch: embedded, commands for files, tabs and windows do nothing.
+        if self.embedded && crate::embedded::blocked(id) {
+            return;
+        }
         // A Save shortcut pressed on one frame fires at the start of the next frame; if another
         // document became active meanwhile, the shortcut belongs to the first document, not the new one.
         if fired.source == craft::ui::runtime::commands::FireSource::Key
@@ -318,6 +322,11 @@ impl PdfCraftApp {
     /// Last-resort guard (app-agents.md rule 13): a command that panics is reported and the app, with its
     /// open documents, keeps running. Edits are applied to a copy, so the document is unchanged.
     pub fn execute(&mut self, ctx: &egui::Context, id: &str) -> bool {
+        // Margin's patch: embedded, commands for files, tabs and windows are refused, whoever asks.
+        if self.embedded && crate::embedded::blocked(id) {
+            self.notify(crate::embedded::refusal(id));
+            return false;
+        }
         let done = match pdfcraft_engine::guard(|| self.execute_unguarded(ctx, id)) {
             Ok(done) => done,
             Err(m) => {
diff --git a/crates/ui-egui/src/commands/catalog.rs b/crates/ui-egui/src/commands/catalog.rs
index d646a5d..6613a9f 100644
--- a/crates/ui-egui/src/commands/catalog.rs
+++ b/crates/ui-egui/src/commands/catalog.rs
@@ -191,6 +191,10 @@ fn has_content(app: &PdfCraftApp, panel: crate::RightPanel) -> bool {
 
 /// Whether a command can run now.
 fn enabled(app: &PdfCraftApp, ctx: &egui::Context, command: &CommandRef) -> bool {
+    // Margin's patch: embedded, commands for files, tabs and windows are off in every menu, panel and key.
+    if app.embedded && crate::embedded::blocked(&command.id) {
+        return false;
+    }
     let view = app.active.and_then(|i| app.views.get(i));
     let organize = view.is_some_and(|v| v.organize);
     let has_doc = view.is_some();
diff --git a/crates/ui-egui/src/editing.rs b/crates/ui-egui/src/editing.rs
index d4dc91f..56b2310 100644
--- a/crates/ui-egui/src/editing.rs
+++ b/crates/ui-egui/src/editing.rs
@@ -528,6 +528,13 @@ impl PdfCraftApp {
             self.insert_dropped(ctx, files, at);
         }
         match self.views.get_mut(i).and_then(|v| v.pending_action.take()) {
+            // Margin's patch: embedded, the grid's Save pages, Extract and Split write no files.
+            Some(
+                crate::canvas::ViewAction::Save
+                | crate::canvas::ViewAction::Extract
+                | crate::canvas::ViewAction::Split
+                | crate::canvas::ViewAction::SplitBeforeSelected,
+            ) if self.embedded => self.notify(crate::embedded::refusal("file.save")),
             Some(crate::canvas::ViewAction::InsertFromFile) => self.insert_from_file_dialog(),
             Some(crate::canvas::ViewAction::InsertFromFileAt(at)) => self.insert_from_file_at(Some(at)),
             Some(crate::canvas::ViewAction::ReplacePages) => self.replace_pages_dialog(),
diff --git a/crates/ui-egui/src/editing/save.rs b/crates/ui-egui/src/editing/save.rs
index ccf5d40..49cb272 100644
--- a/crates/ui-egui/src/editing/save.rs
+++ b/crates/ui-egui/src/editing/save.rs
@@ -113,6 +113,12 @@ impl PdfCraftApp {
         after: impl FnOnce(&mut Self, &egui::Context) + 'static,
         failed: impl FnOnce(&mut Self, &egui::Context) + 'static,
     ) -> bool {
+        // Margin's patch: embedded, the host saves the file; the app's own save flow never runs.
+        if self.embedded {
+            self.notify(crate::embedded::refusal("file.save"));
+            failed(self, ctx);
+            return false;
+        }
         // What's typed in a field is part of what's saved (#166).
         if let Some(id) = self.views.get(index).map(|v| v.id)
             && !self.commit_typing_in(ctx, id)
@@ -522,7 +528,7 @@ impl PdfCraftApp {
     /// The bytes a save of document `id` writes, with the document's name; `None` (with a notice
     /// when something failed) when nothing should be written. Commits what is typed and runs the
     /// document's Will Save actions first. `dest` is the file being written, when known.
-    fn document_bytes(&mut self, ctx: &egui::Context, id: DocId, target: SaveTarget, dest: Option<&str>) -> Option<(String, Arc<Vec<u8>>)> {
+    pub(crate) fn document_bytes(&mut self, ctx: &egui::Context, id: DocId, target: SaveTarget, dest: Option<&str>) -> Option<(String, Arc<Vec<u8>>)> {
         // Save As answers on a later pass: commit what was typed meanwhile, too (#166), even if
         // another tab is active by then.
         if !self.commit_typing_in(ctx, id) || !self.flatten_fill_sign_for_save(ctx, id) {
@@ -555,7 +561,7 @@ impl PdfCraftApp {
 
     /// The document `id` was written as `bytes`: it is saved now, under `path` when it takes a new
     /// file. Returns `true` unless reopening the written bytes failed.
-    fn finish_save(&mut self, ctx: &egui::Context, id: DocId, bytes: Arc<Vec<u8>>, path: Option<String>) -> bool {
+    pub(crate) fn finish_save(&mut self, ctx: &egui::Context, id: DocId, bytes: Arc<Vec<u8>>, path: Option<String>) -> bool {
         match self.session.mark_saved(id, bytes, path) {
             Ok(()) => {
                 self.forget_recovery(id);
diff --git a/crates/ui-egui/src/embedded.rs b/crates/ui-egui/src/embedded.rs
new file mode 100644
index 0000000..805f1ae
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,402 @@
+//! Embedded mode (Margin's patch): the app edits the one document a host gave it, inside the
+//! host's own window, tabs and file handling. [`PdfCraftApp::embedded`] turns it on. The window
+//! then has no title bar (Home, the document tabs, the theme and Preferences buttons), no menu bar
+//! and no Save or Print button, and the AI assistant's tools are not listed. Every command that
+//! creates, opens, closes, saves, prints, exports or switches documents or windows is disabled and
+//! refused, from the menus, the panels, the palette, shortcuts and automation alike, and no other
+//! file opens once the host's has.
+//!
+//! The host drives the app with [`PdfCraftApp::host_before_input`], [`PdfCraftApp::host_logic`]
+//! and [`PdfCraftApp::host_ui`], the parts of `eframe::App` that need no native window, and owns
+//! the file through the other `host_*` methods.
+
+use std::sync::Arc;
+use std::sync::atomic::{AtomicBool, Ordering};
+
+use pdfcraft_engine::DocId;
+use serde_json::{Value, json};
+
+use crate::PdfCraftApp;
+
+/// `file.*` commands that keep working: they read the open document only.
+const FILE_ALLOWED: &[&str] = &["file.properties", "file.word_count"];
+
+/// Prefixes of commands that make, export or print other files, or reach the app's help pages.
+const BLOCKED_PREFIXES: &[&str] = &["create.", "export.", "print.", "help."];
+
+/// Other commands that leave the document, open another one or a window, or reach the app's own
+/// settings, theme or updates.
+const BLOCKED: &[&str] = &[
+    "app.quit",
+    "app.preferences",
+    "app.theme",
+    "view.theme",
+    "view.theme.system",
+    "view.theme.light",
+    "view.theme.dark",
+    "view.next_tab",
+    "view.previous_tab",
+    "view.split",
+    "view.full_screen",
+    "view.full_screen_with_menu_bar",
+    "window.document",
+    // These write other files or read a list of them.
+    "page.combine",
+    "page.extract",
+    "page.split",
+    "comment.export",
+    "form.export_data",
+    "measure.export",
+    // Makes a new document of the comments and shows it in place of the host's.
+    "comment.summarize",
+    "doc.compare",
+    "actions.wizard",
+    "actions.distribution",
+    "actions.optimize_scans",
+    "ocr.recognize_batch",
+];
+
+/// Tool groups an embedded app does not list: the AI assistant, which the host's agent replaces,
+/// and the groups whose every command makes, combines, compares or exports other files.
+const HIDDEN_GROUPS: &[&str] = &["ai", "create", "combine", "export", "compare", "actions"];
+
+/// Set once an embedded app is made: a process is either embedded or not, and code with no app at
+/// hand (the tool lists) reads it here.
+static EMBEDDED: AtomicBool = AtomicBool::new(false);
+
+/// Whether embedded mode refuses command `id`.
+pub fn blocked(id: &str) -> bool {
+    if id.starts_with("file.") {
+        return !FILE_ALLOWED.contains(&id);
+    }
+    BLOCKED_PREFIXES.iter().any(|p| id.starts_with(p)) || BLOCKED.contains(&id)
+}
+
+/// Whether this process runs an embedded app, for code with no app at hand.
+pub fn active() -> bool {
+    EMBEDDED.load(Ordering::Relaxed)
+}
+
+/// Whether tool group `id` is left out of the lists, in an embedded app.
+pub fn hides_group(id: &str) -> bool {
+    EMBEDDED.load(Ordering::Relaxed) && HIDDEN_GROUPS.contains(&id)
+}
+
+/// The refusal for a blocked command.
+pub(crate) fn refusal(id: &str) -> String {
+    format!("{id} is not available here: the host owns the file and its window")
+}
+
+/// What is selected in the document, for a host's chat: a comment, a text selection or pages
+/// picked in the sidebar.
+#[derive(Clone, Debug, PartialEq)]
+pub struct HostSelection {
+    /// What the agent tools take to find it again: `{"page", "index"}` for a comment (1-based, as
+    /// `comment_list` numbers them), `{"page", "find"}` for text, `{"pages"}` for pages.
+    pub address: Value,
+    /// `comment`, `text` or `pages`.
+    pub kind: &'static str,
+    /// `Page 3 · Highlight`, `Page 3 · "first words…"` or `Page 3`.
+    pub label: String,
+    /// The selected text, or a comment's own text.
+    pub text: Option<String>,
+    /// Its first page (0-based) and its rectangle there in page points, top-left origin.
+    pub page_rect: Option<(usize, egui::Rect)>,
+    /// Its bounds on screen in the last pass, in egui points.
+    pub view_rect: Option<egui::Rect>,
+}
+
+/// The longest selected text a chip label shows.
+const LABEL_TEXT: usize = 32;
+
+impl PdfCraftApp {
+    /// The app embedded in a host's window on `ctx`: the framework runtime with no native windows,
+    /// the default host (file pickers answer Cancelled), no autosave, no update check, preferences
+    /// kept in memory, and none of the app chrome.
+    #[cfg(not(target_arch = "wasm32"))]
+    pub fn embedded(ctx: &egui::Context) -> Self {
+        Self::embedded_with_files(ctx, None)
+    }
+
+    /// [`Self::embedded`] with the host's file service: the file pickers the tools ask for (a
+    /// signature photo, an image, a stamp, where an exported image goes) are the host's panels.
+    /// The host decides which picks it shows; the app still opens no other document.
+    #[cfg(not(target_arch = "wasm32"))]
+    pub fn embedded_with_files(ctx: &egui::Context, files: Option<Arc<dyn craft::host::Files>>) -> Self {
+        EMBEDDED.store(true, Ordering::Relaxed);
+        let lang = crate::i18n::Lang::from_pref(crate::i18n::AUTO);
+        let spec = craft::ui::InstallSpec::new(craft::host::target::ShellInfo::current(), Arc::new(craft::window::system::NoWindows)).app_id("pdfcraft");
+        if let Err(error) = craft::ui::shell::embed::install(ctx, spec, &crate::fonts::ui_fonts(lang)) {
+            log::error!("the craft runtime did not install: {error:?}");
+        }
+        let repaint = ctx.clone();
+        let wake = craft::host::Wake::new(move || repaint.request_repaint());
+        let clipboard = craft::platform::clipboard::Clipboard::new(craft::platform::clipboard::SystemClipboard::new());
+        let (intake, _) = craft::platform::open::FileIntake::new(wake.clone());
+        // Nothing is watched: the host owns the file and sends its changes.
+        let watch = craft::platform::watch::FileWatch::new(wake.clone()).inline();
+        let services = crate::AppServices::new(wake, clipboard, None, None, intake, watch);
+        let mut host = craft::host::Host::builder(crate::APP_INFO).i18n(crate::i18n::host_catalogs());
+        if let Some(files) = files {
+            host = host.files(files);
+        }
+        let host = host.build();
+        let mut app = Self::with_host(Arc::new(host), services);
+        app.embedded = true;
+        app.update_check_at_start = false;
+        app
+    }
+
+    /// Before each frame, with the input about to go in: eframe's `raw_input_hook`.
+    pub fn host_before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
+        self.prepare_raw_input(ctx, raw);
+    }
+
+    /// Each frame's work before drawing (opens, jobs, the control channel): eframe's `logic`,
+    /// without the update check. A close request is held: the host closes the document.
+    pub fn host_logic(&mut self, ctx: &egui::Context) {
+        self.begin_logic();
+        self.guarded_frame(ctx, |app| app.logic_unguarded(ctx));
+        let held = pdfcraft_engine::guard(|| craft::ui::shell::embed::logic(ctx, || craft::ui::shell::embed::CloseDecision::Hold));
+        if let Err(e) = held {
+            log::error!("the close path panicked: {e}");
+        }
+    }
+
+    /// Draws the whole view: eframe's `ui`, without the native window's own work.
+    pub fn host_ui(&mut self, ui: &mut egui::Ui) {
+        self.begin_ui();
+        let ctx = ui.ctx().clone();
+        self.guarded_frame(&ctx, |app| app.ui_unguarded(ui));
+        self.end_ui();
+    }
+
+    /// Opens the host's file, `bytes` named `name`. An encrypted file asks for its password inside
+    /// the view; [`Self::host_document`] is `None` until it is given.
+    pub fn host_open(&mut self, ctx: &egui::Context, name: &str, bytes: Vec<u8>) -> Result<(), String> {
+        self.open_bytes(ctx, name, None, bytes)
+    }
+
+    /// The host's document, once it is open.
+    pub fn host_document(&self) -> Option<DocId> {
+        self.views.first().map(|v| v.id).filter(|id| self.session.get(*id).is_some())
+    }
+
+    /// Whether the password prompt for the host's file is up.
+    pub fn host_asks_password(&self) -> bool {
+        self.password_prompt.is_some()
+    }
+
+    /// The document's edit generation: it changes with every edit, undo, redo, save and reload.
+    pub fn host_generation(&self) -> Option<u64> {
+        self.host_document().and_then(|id| self.session.get(id)).map(pdfcraft_engine::Document::edit_generation)
+    }
+
+    /// Whether the document, or typing not yet in it, has unsaved changes.
+    pub fn host_dirty(&self) -> bool {
+        self.views.first().is_some() && self.has_unsaved_work(0)
+    }
+
+    /// The bytes a save writes: what is typed goes into the document first, and the form's save
+    /// scripts run, as the app's own Save does. An incremental update of the file as opened or last
+    /// saved.
+    pub fn host_save_bytes(&mut self, ctx: &egui::Context) -> Result<Arc<Vec<u8>>, String> {
+        let id = self.host_document().ok_or("the document is not open")?;
+        // A failure is shown in the view as a notice, as the app's own Save shows it.
+        self.document_bytes(ctx, id, crate::SaveTarget::InPlace, None)
+            .map(|(_, bytes)| bytes)
+            .ok_or_else(|| "PdfCraft could not save the document; the tab says why".to_string())
+    }
+
+    /// The bytes of the document as it is now, with no save side effects: what is typed but not
+    /// applied and the save scripts are left out. An unchanged document gives the file's bytes.
+    pub fn host_snapshot_bytes(&self) -> Result<Arc<Vec<u8>>, String> {
+        let id = self.host_document().ok_or("the document is not open")?;
+        self.session.save_bytes(id).map_err(|e| e.to_string())
+    }
+
+    /// The host wrote `bytes` from [`Self::host_save_bytes`]: the document is saved as them.
+    pub fn host_saved(&mut self, ctx: &egui::Context, bytes: Arc<Vec<u8>>) -> bool {
+        let Some(id) = self.host_document() else { return false };
+        self.finish_save(ctx, id, bytes, None)
+    }
+
+    /// Replaces the document with `bytes` (an undo, or the file changed on disk), keeping the view's
+    /// place. A version that does not open leaves the document as it was.
+    pub fn host_reload(&mut self, ctx: &egui::Context, bytes: Vec<u8>) -> Result<(), String> {
+        let id = self.host_document().ok_or("the document is not open")?;
+        let generation = self.host_generation();
+        self.reload_view(ctx, 0, Arc::new(bytes));
+        // A reload gives the document a new generation; a failure leaves it and shows a notice.
+        if self.host_generation() == generation {
+            return Err("the new version did not open; the tab says why".to_string());
+        }
+        self.session.get(id).map(|_| ()).ok_or_else(|| "the document is not open".to_string())
+    }
+
+    /// The document changed outside the view (an agent's tool call): the view drops what it drew
+    /// from the old version and keeps its place.
+    pub fn host_changed(&mut self, ctx: &egui::Context) {
+        let Some(id) = self.host_document() else { return };
+        if let Some(doc) = self.session.get(id) {
+            for view in self.views.iter_mut().filter(|v| v.id == id) {
+                view.document_changed(ctx, &doc.info);
+            }
+        }
+        ctx.request_repaint();
+    }
+
+    /// Whether files dropped now have a place in the document: a dialog is up (Fill & Sign's Scan
+    /// takes a photo), or the page grid shows (dropped PDFs and images go in as pages). Anywhere
+    /// else a drop would open other documents, which embedded mode refuses, so the host opens them.
+    pub fn host_takes_drops(&self) -> bool {
+        self.modal_open() || self.active.and_then(|i| self.views.get(i)).is_some_and(|view| view.organize)
+    }
+
+    /// Light or dark, as the host's appearance.
+    pub fn host_set_dark(&mut self, dark: bool) {
+        let mode = if dark { craft::theme::ModeChoice::Dark } else { craft::theme::ModeChoice::Light };
+        self.set_theme_preference(mode);
+    }
+
+    /// What is selected: the comment with the handles, else the text selection, else pages picked
+    /// in the sidebar or the page grid. A page clicked in the Pages sidebar is the current page,
+    /// while the sidebar keeps the keyboard.
+    pub fn host_selection(&self, ctx: &egui::Context) -> Option<HostSelection> {
+        let view = self.views.first()?;
+        let doc = self.session.get(view.id)?;
+        if let Some((page, index)) = view.session.comments.primary() {
+            return comment_selection(view, doc, page, index);
+        }
+        if let Some(selection) = text_selection(view) {
+            return Some(selection);
+        }
+        let sidebar = self.right() == Some(crate::RightPanel::Pages) && view.pages_focus_id.is_some_and(|id| ctx.memory(|m| m.has_focus(id)));
+        page_selection(view, sidebar)
+    }
+}
+
+/// The selected comment: `Page 3 · Highlight`.
+fn comment_selection(view: &crate::DocView, doc: &pdfcraft_engine::Document, page: usize, index: usize) -> Option<HostSelection> {
+    let annot = doc.info.annotations.iter().find(|a| a.page == page && a.index == index)?;
+    let info = doc.info.pages.get(page)?;
+    // The comment's rectangle in view space (top-left origin), from its user-space rect.
+    let [x0, y0, x1, y1] = annot.rect;
+    let a = info.user_to_view(x0, y0);
+    let b = info.user_to_view(x1, y1);
+    let rect = egui::Rect::from_two_pos(egui::pos2(a[0], a[1]), egui::pos2(b[0], b[1]));
+    Some(HostSelection {
+        address: json!({ "page": page + 1, "index": index + 1 }),
+        kind: "comment",
+        label: format!("Page {} · {}", page + 1, comment_kind(&annot.subtype)),
+        text: annot.contents.clone().filter(|c| !c.trim().is_empty()),
+        page_rect: Some((page, rect)),
+        view_rect: on_screen(view, page, rect),
+    })
+}
+
+/// A comment's subtype as people call it: `Highlight`, `Sticky note`, `Text box`.
+fn comment_kind(subtype: &str) -> String {
+    match subtype {
+        "Text" => "Sticky note".to_string(),
+        "FreeText" => "Text box".to_string(),
+        "StrikeOut" => "Strikethrough".to_string(),
+        "Square" => "Rectangle".to_string(),
+        "Circle" => "Oval".to_string(),
+        "Ink" => "Drawing".to_string(),
+        "PolyLine" => "Polyline".to_string(),
+        "FileAttachment" => "Attachment".to_string(),
+        other => other.to_string(),
+    }
+}
+
+/// The text selection: `Page 3 · "first words…"`, outlined on its first page.
+fn text_selection(view: &crate::DocView) -> Option<HostSelection> {
+    let selection = view.session.text.selection?;
+    let text = view.selected_text()?;
+    let page = *selection.pages().start();
+    let texts = view.doc_texts();
+    let rect = texts.app(page).and_then(|app| {
+        selection.rects_on(page, app).into_iter().map(|r| app.view_rect(r)).fold(None, |acc: Option<egui::Rect>, [x0, y0, x1, y1]| {
+            let r = egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1));
+            Some(acc.map_or(r, |a| a.union(r)))
+        })
+    });
+    let words = shorten(&text, LABEL_TEXT);
+    Some(HostSelection {
+        address: json!({ "page": page + 1, "find": text.lines().next().unwrap_or_default().trim() }),
+        kind: "text",
+        label: format!("Page {} · \"{words}\"", page + 1),
+        text: Some(text),
+        page_rect: rect.map(|r| (page, r)),
+        view_rect: rect.and_then(|r| on_screen(view, page, r)),
+    })
+}
+
+/// Pages picked in the sidebar or the page grid: `Page 3`, `Pages 2, 3`.
+fn page_selection(view: &crate::DocView, sidebar: bool) -> Option<HostSelection> {
+    let mut pages = view.selected.items.clone();
+    if pages.is_empty() && sidebar {
+        pages.push(view.view.current);
+    }
+    if pages.is_empty() {
+        return None;
+    }
+    pages.sort_unstable();
+    pages.dedup();
+    let first = *pages.first()?;
+    let numbers: Vec<String> = pages.iter().map(|p| (p + 1).to_string()).collect();
+    let label = match numbers.as_slice() {
+        [one] => format!("Page {one}"),
+        _ if pages.len() > 1 && pages.last().copied() == Some(first + pages.len() - 1) => {
+            format!("Pages {} to {}", first + 1, first + pages.len())
+        }
+        many => format!("Pages {}", many.join(", ")),
+    };
+    let view_rect = view.page_xform(first).map(|xf| xf.rect);
+    Some(HostSelection {
+        address: json!({ "pages": pages.iter().map(|p| p + 1).collect::<Vec<_>>() }),
+        kind: "pages",
+        label,
+        text: None,
+        page_rect: None,
+        view_rect,
+    })
+}
+
+/// Where `rect`, in view space on `page`, showed in the last pass.
+fn on_screen(view: &crate::DocView, page: usize, rect: egui::Rect) -> Option<egui::Rect> {
+    let xf = view.page_xform(page)?;
+    let a = xf.norm_to_screen(rect.min.x / xf.pw, rect.min.y / xf.ph);
+    let b = xf.norm_to_screen(rect.max.x / xf.pw, rect.max.y / xf.ph);
+    Some(egui::Rect::from_two_pos(a, b).intersect(view.viewport_rect())).filter(|r| r.is_positive())
+}
+
+/// `text` on one line, cut to `max` characters with an ellipsis.
+fn shorten(text: &str, max: usize) -> String {
+    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
+    if line.chars().count() <= max {
+        return line;
+    }
+    let cut: String = line.chars().take(max).collect();
+    format!("{}\u{2026}", cut.trim_end())
+}
+
+#[cfg(test)]
+mod tests {
+    #[test]
+    fn blocks_document_lifecycle_but_not_editing() {
+        for id in ["file.open", "file.save", "file.save_as", "file.close", "print.dialog", "export.docx", "create.blank", "page.combine", "view.split", "help.about"] {
+            assert!(super::blocked(id), "{id}");
+        }
+        for id in ["file.properties", "edit.undo", "page.rotate", "comment.highlight", "form.clear", "view.zoom.in", "page.delete"] {
+            assert!(!super::blocked(id), "{id}");
+        }
+    }
+
+    #[test]
+    fn labels_are_short() {
+        assert_eq!(super::shorten("Hello\n  world", 32), "Hello world");
+        assert_eq!(super::shorten("abcdefgh", 4), "abcd\u{2026}");
+    }
+}
diff --git a/crates/ui-egui/src/lib.rs b/crates/ui-egui/src/lib.rs
index 8a35f51..001a331 100644
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -40,6 +40,8 @@ mod chrome;
 pub use combine_ui::{CombineView, Lock as CombineLock, SortKey};
 mod commands;
 pub mod control;
+/// Margin's patch: one document inside a host's window, with no app chrome.
+pub mod embedded;
 mod menus;
 mod properties_session;
 /// Header & footer / watermark / background dialog types (tests and automation).
@@ -217,6 +219,8 @@ struct PendingDestination {
 }
 
 pub struct PdfCraftApp {
+    /// Margin's patch: the app is embedded in a host that owns the file and the window ([`embedded`]).
+    pub embedded: bool,
     /// The app's services: jobs, files, settings sections, commands. Every queue is built from it.
     pub(crate) host: std::sync::Arc<craft::host::Host>,
     host_date_language: Option<String>,
diff --git a/crates/ui-egui/src/panels/all_tools_ui.rs b/crates/ui-egui/src/panels/all_tools_ui.rs
index 3b464f2..928b3b5 100644
--- a/crates/ui-egui/src/panels/all_tools_ui.rs
+++ b/crates/ui-egui/src/panels/all_tools_ui.rs
@@ -98,7 +98,8 @@ pub fn show(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
             let mut spans = Vec::new();
             for category in TOOL_CATEGORIES {
                 let start = shown.len();
-                shown.extend(category.groups.iter().filter_map(|id| catalog::group(id)).filter_map(|g| matches(&matcher, g).map(|m| (g, m))));
+                // Margin's patch: embedded, the AI assistant's tools are not listed.
+                shown.extend(category.groups.iter().filter(|id| !crate::embedded::hides_group(id)).filter_map(|id| catalog::group(id)).filter_map(|g| matches(&matcher, g).map(|m| (g, m))));
                 if shown.len() > start {
                     spans.push((start, shown.len() - start, tl!(category.label).to_owned()));
                 }
diff --git a/crates/ui-egui/src/panels/tools.rs b/crates/ui-egui/src/panels/tools.rs
index 8943e43..ad66f58 100644
--- a/crates/ui-egui/src/panels/tools.rs
+++ b/crates/ui-egui/src/panels/tools.rs
@@ -100,8 +100,10 @@ fn tool_row(g: &'static ToolGroup, pinned: bool) -> ListRow<'static> {
     row.tooltip(tip)
 }
 
-fn visible_tools(expanded: bool) -> &'static [ToolGroup] {
-    if expanded { TOOL_GROUPS } else { &TOOL_GROUPS[..COLLAPSED_TOOLS.min(TOOL_GROUPS.len())] }
+fn visible_tools(expanded: bool) -> Vec<&'static ToolGroup> {
+    let shown = if expanded { TOOL_GROUPS } else { &TOOL_GROUPS[..COLLAPSED_TOOLS.min(TOOL_GROUPS.len())] };
+    // Margin's patch: embedded, the AI assistant's tools are not listed (`crate::embedded::hides_group`).
+    shown.iter().filter(|g| !crate::embedded::hides_group(g.id)).collect()
 }
 
 /// The natural sidebar width of all localized rows, including icons, badges, pins and the dock body's two insets.
@@ -113,7 +115,8 @@ pub(super) fn all_tools_width(ui: &egui::Ui, expanded: bool) -> f32 {
     {
         return width;
     }
-    let rows = visible_tools(expanded).iter().map(|group| tool_row(group, true).measure_in(ui, craft::behavior::Proposal::Ideal).x);
+    let shown = visible_tools(expanded);
+    let rows = shown.iter().map(|group| tool_row(group, true).measure_in(ui, craft::behavior::Proposal::Ideal).x);
     let width = (rows.fold(0.0, f32::max) + 2.0 * env.tokens.space.pad.regular).ceil();
     ui.data_mut(|data| data.insert_temp(cache, (std::sync::Arc::clone(&env.tokens), width)));
     width
@@ -141,12 +144,12 @@ fn all_tools_body(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
     for event in out.events {
         match event {
             CollectionEvent::Activate(at) => {
-                if let Some(g) = TOOL_GROUPS.get(at) {
+                if let Some(g) = shown.get(at) {
                     app.select_tool(ui.ctx(), g.id);
                 }
             }
             CollectionEvent::Item(at, RowEvent::Trailing { part, .. }) if part == PIN => {
-                if let Some(g) = TOOL_GROUPS.get(at) {
+                if let Some(g) = shown.get(at) {
                     app.toggle_pin_tool(g.id);
                 }
             }
diff --git a/crates/ui-egui/src/panes.rs b/crates/ui-egui/src/panes.rs
index 4a817f1..1ffd14b 100644
--- a/crates/ui-egui/src/panes.rs
+++ b/crates/ui-egui/src/panes.rs
@@ -305,6 +305,10 @@ impl PdfCraftApp {
     /// Show tab `index`'s document in `place` too (a second view of it), or bring forward the
     /// view of it already there.
     fn show_twin(&mut self, index: usize, place: Place) {
+        // Margin's patch: embedded, there is no split view.
+        if self.embedded {
+            return;
+        }
         let Some(view) = self.views.get(index) else { return };
         let id = view.id;
         if let Some(there) = self.views.iter().position(|v| v.id == id && v.pane.place == place) {
@@ -527,6 +531,9 @@ pub(crate) fn page_area(app: &mut PdfCraftApp, ui: &mut egui::Ui) {
 fn main_pane(app: &mut PdfCraftApp, main: Option<usize>, ui: &mut egui::Ui) {
     match main {
         None if app.combine_showing() => crate::combine_ui::page(app, ui),
+        // Margin's patch: embedded, there is no Home: the area stays empty until the host's file opens (behind its
+        // password prompt, or when it did not open).
+        None if app.embedded => {}
         None => crate::home::show(app, ui),
         Some(index) => match crate::compare_ui::side_by_side(app, index) {
             Some((old, new)) => crate::compare_ui::compare_area(app, old, new, ui),
diff --git a/crates/ui-egui/src/tools/sign_ui.rs b/crates/ui-egui/src/tools/sign_ui.rs
index cc7bc67..b2af8ae 100644
--- a/crates/ui-egui/src/tools/sign_ui.rs
+++ b/crates/ui-egui/src/tools/sign_ui.rs
@@ -655,6 +655,11 @@ impl PdfCraftApp {
     /// Open saved revision `n` (1 = the oldest) of the active document as a new document.
     /// A repeat reuses the tab: every click used to open another identical one.
     pub fn open_revision(&mut self, n: usize) {
+        // Margin's patch: embedded, the tab shows the host's one document; nothing opens beside it.
+        if self.embedded && !self.views.is_empty() {
+            self.notify(crate::embedded::refusal("file.open"));
+            return;
+        }
         let Some((_, id)) = self.active_ids() else { return };
         let Some(doc) = self.session.get(id) else { return };
         // The revision's byte range, as `Session::open_revision` reads it. An unknown `n`
@@ -711,6 +716,11 @@ impl PdfCraftApp {
     /// Open the signed version of a signature as a new document (View signed version).
     /// A repeat reuses the tab: every click used to open another identical one.
     pub fn view_signed_version(&mut self, len: usize, revision: usize) {
+        // Margin's patch: embedded, the tab shows the host's one document; nothing opens beside it.
+        if self.embedded && !self.views.is_empty() {
+            self.notify(crate::embedded::refusal("file.open"));
+            return;
+        }
         let Some((_, id)) = self.active_ids() else { return };
         let Some(doc) = self.session.get(id) else { return };
         let end = len.min(doc.bytes.len());
diff --git a/crates/ui-egui/src/workflows/create_ui.rs b/crates/ui-egui/src/workflows/create_ui.rs
index 84a685f..933a746 100644
--- a/crates/ui-egui/src/workflows/create_ui.rs
+++ b/crates/ui-egui/src/workflows/create_ui.rs
@@ -110,6 +110,10 @@ impl PdfCraftApp {
 
     /// Open `bytes`, a PDF the app just made, as a new, unsaved tab called `name`.
     pub(crate) fn open_new_document(&mut self, name: &str, bytes: Arc<Vec<u8>>) -> Result<(), String> {
+        // Margin's patch: embedded, the tab shows the host's one document; nothing opens beside it.
+        if self.embedded && !self.views.is_empty() {
+            return Err(crate::embedded::refusal("file.open"));
+        }
         let id = self.session.open_new(name, bytes).map_err(|e| e.to_string())?;
         // The reading-colours preference is app-wide: the newly created document starts with it.
         self.session.set_reading_colors(id, self.reading_colors);
```
