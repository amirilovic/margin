# FigCraft patches

Margin carries two FigCraft crates with changes, vendored from FigCraft v0.21.0 (rev `8484515ecdaa`): `figcraft-ui-egui` (`crates/ui-egui`) and `figcraft-svg` (`crates/svg`). The extension workspace swaps them in with `[patch."https://github.com/storytold/figcraft.git"]`. Every other FigCraft crate is the git dependency at that rev. This file is the change, written so it can go upstream to storytold.

## figcraft-ui-egui: the embedded editor option

It adds an embedded editor option, `FigApp::set_embedded(true)`, for a host application that has its own tabs, files and agent and shows FigCraft as the editor of one file. When it is on:

- The window draws the canvas and the bottom toolbar, with the canvas's floating controls (the colour and size bar over a selection, selection handles, the "+" handles). The tab strip, the home screen, the left rail and both side panels, the Expand button and the narrow window's panel buttons, the Motion timeline, the Design panel button at the end of a board's toolbar, the "?" help button, and the people and Share at the end of a board's timer and vote pill are not drawn.
- Commands that create, open, switch or close files or windows are refused, without a message (only a log line), in `FigApp::run_command`, so shortcuts (⌘N, ⌘O, ⌘W, ⇧⌘T, Ctrl+Tab), menus and the Actions palette cannot reach them, and the palette lists none of them. The list is `embedded::REFUSED` and `REFUSED_FAMILIES`: `file.new*`, `file.open*`, `file.close`, `file.reopenClosed`, `file.duplicate`, `file.moveTab`, `file.saveAs`, `file.recover`, `file.revert`, `file.versionHistory`, `doc.switch`, `doc.nextTab`, `doc.previousTab`, `doc.home`, `window.new`, `window.focus`, `app.preferences`, `app.quit`, `app.checkForUpdates`, the panel toggles, and every `agent.*`, `home.*`, `tab.*`, `live.*`, `share.*` and `collab.*` command.
- A file dropped on the canvas that FigCraft would open as a document shows a notice instead. Images and other imports still land on the canvas.
- The built-in agent is off: its settings are never read, ⌘⇧M does nothing, the canvas context menu has no Agent entries, `vector.generate` and `object.renameFromContent` are refused, and the session reports no agent model, so nothing calls a provider.
- The update check is off (`disable_updates`).

Separately from the embedded option, it lets a host say that a clipboard write failed. `Services::clipboard_write_failed` returns why the last text, SVG or image write failed, once, and the default returns `None`. `FigApp::clipboard_set_text`, `clipboard_set_svg` and `clipboard_set_png` ask for it after each write and toast "Couldn't copy to the clipboard." on a failure. They return whether the copy happened, and a write skipped on purpose for control-channel input counts as done, so no failure is reported for it. The copy commands (Copy as SVG, CSS, SwiftUI, Compose, PNG and text, Copy link, Copy file ID) and the other places that toast after a write ("Join code copied", "Copied comments for AI" and the like) toast their success line only when the write worked.

The host still opens its file through the control channel (`engine.execute` with `file.close` and `file.open`), which the option does not check. The board's timer and voting stay: both are popovers on the pill and need no panel.

## Vendoring notes

- `Cargo.toml` lists FigCraft's workspace dependencies explicitly, at the same versions and revisions, because the crate is no longer inside FigCraft's workspace. It has no `[lints]` table, so the extension's lints do not apply to FigCraft's code.
- The app icons and `contributors/` are copied into the crate, and `include_bytes!` and `build.rs` point at the copies.
- `rustfmt.toml` is FigCraft's. Format the vendored files with `rustfmt --edition 2024 --config-path rustfmt.toml`.
- In the diff, the changes to `build.rs`, `framework.rs`, `theme.rs` and the icon line in `lib.rs` are these paths only. They are not part of the change for upstream.
- `gen-patches.sh` regenerates the diff below from the cargo checkout.

## figcraft-svg: exports draw two cases as pixels

Without this patch, an SVG export of an angular or diamond gradient has the wrong colours, and a colour emoji in text is dropped. SVG has no angular or diamond gradient, so the writer falls back to the first stop. Text is written as outlines, and no font has outlines for a colour emoji. The canvas draws both correctly, so an SVG opened in a browser differed from the canvas.

`SvgWriter::raster_whole` already draws some layers with FigCraft's renderer and embeds the result as a PNG `<image>` at the same place in the layer order (textures, shaders, progressive blur). The patch adds two cases to it, only when `SvgOptions::clipboard_name` is `None`:

- A node with a visible fill or stroke paint whose gradient kind is `Angular` or `Diamond`.
- A text node with a colour emoji in its characters: a code point from U+1F000 to U+1FAFF (this includes the flags, U+1F1E6 to U+1F1FF), or one from U+2300 to U+23FF, U+2600 to U+27BF or U+2B00 to U+2BFF followed by U+FE0F.

The clipboard path (Copy as SVG, `clipboard_name` is `Some`) is unchanged, so a paste into another editor keeps gradients and text editable. The raster uses the writer's `RASTER_SCALE` (2x), so those layers get soft when zoomed far in. Every other layer stays vector.

The change is in `src/lib.rs` (`has_angular_or_diamond_paint`, `has_colour_emoji` and one condition in `raster_whole`). `src/margin_tests.rs` is new and tests it.

The vendoring notes for `figcraft-ui-egui` apply here too. `Cargo.toml` lists the workspace dependencies explicitly and has no `[lints]` table, and `rustfmt.toml` is FigCraft's. In the diff, nothing outside `src/lib.rs` and `src/margin_tests.rs` changed.

## The diff

### figcraft-ui-egui

```diff
--- a/crates/ui-egui/build.rs
+++ b/crates/ui-egui/build.rs
@@ -15,7 +15,7 @@
 use serde_json::Value;
 
 fn main() {
-    let dir = std::path::Path::new("../../contributors");
+    let dir = std::path::Path::new("contributors");
     let json = read(&dir.join("contributors.json"), "the About window shows no contributors", |t| {
         serde_json::from_str::<Value>(t).map_err(|e| e.to_string())
     })
--- a/crates/ui-egui/src/app.rs
+++ b/crates/ui-egui/src/app.rs
@@ -69,6 +69,7 @@
             agents: None,
             control_input_doc: None,
             control_synthetic: false,
+            embedded: false,
             input_acks: Vec::new(),
             applied_acks: Vec::new(),
             applied_input: None,
@@ -312,8 +313,9 @@
         let t = theme::Tokens::get(&ctx);
         // The agent's settings are read once, before the first frame lays out the panels: a
         // window last left on the Agent tab opens on it.
+        // An embedded editor has no built-in agent (crate::embedded): its settings are never read.
         #[cfg(not(target_arch = "wasm32"))]
-        if !self.chat.is_loaded() {
+        if !self.embedded && !self.chat.is_loaded() {
             let path = self.services.agent_config_path();
             self.chat.ensure_loaded(path);
             if self.chat.agents.panel {
@@ -322,9 +324,10 @@
             }
         }
         #[cfg(not(target_arch = "wasm32"))]
-        crate::chat::publish_model(self);
-        #[cfg(not(target_arch = "wasm32"))]
-        crate::chat::shortcut(self, &ctx);
+        if !self.embedded {
+            crate::chat::publish_model(self);
+            crate::chat::shortcut(self, &ctx);
+        }
         // A field that had the keyboard when the frame began keeps its keys from the shortcuts
         // even if it lets go during the frame (Enter commits it), or as it began (egui drops the
         // focus on Escape before the frame, which cancels the field's edit and nothing else).
@@ -371,7 +374,8 @@
         let embed_canvas = view_only && crate::view_only::canvas(self);
         // A presentation in a window of its own plays on whatever this window shows.
         present::show_window(self, &ctx);
-        if !view_only {
+        // An embedded editor's host draws the tabs (crate::embedded).
+        if !view_only && !self.embedded {
             tabs::tab_bar(self, ui);
         }
         // Control/window work and this pass's physical tab click may have replaced the owner.
@@ -405,12 +409,20 @@
             self.leave_return_to_instance();
             let docs = &self.session.docs;
             self.canvas.drop_closed(|uid| docs.iter().any(|d| d.uid == uid));
-            home::show(self, ui);
+            // An embedded editor has no home screen: between closing its file and opening the next
+            // (the host replacing it), it shows the empty canvas (crate::embedded).
+            if self.embedded {
+                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |_| {});
+            } else {
+                home::show(self, ui);
+            }
             // The shortcuts panel belongs to the canvas; it doesn't hang over the home screen
             // (cleared after the home widgets, which may have just asked for it).
             self.ui.shortcuts_panel = false;
             // The keymap runs with the canvas; here only the shortcuts that still apply are read.
-            shortcuts::home_keys(self, &ctx);
+            if !self.embedded {
+                shortcuts::home_keys(self, &ctx);
+            }
             dialogs::keys(self, &ctx);
             dialogs::show(self, &ctx);
             updates_ui::show(self, ui);
@@ -426,15 +438,25 @@
         // panels are minimized, the left sidebar remains minimized while the right sidebar expands
         // [...] Once all objects are deselected, the right panel minimizes again" (Explore the
         // navigation bar and left sidebar). The toolbar stays; Hide UI takes everything.
-        let narrow = !hidden && ui.available_width() < NARROW_WIDTH;
+        // An embedded editor keeps the minimized layout at every width, without the buttons that
+        // bring the panels back (crate::embedded).
+        let narrow = !hidden && !self.embedded && ui.available_width() < NARROW_WIDTH;
         // A narrow window has no sidebars beside the canvas to take: its panels open from their
         // buttons as before, and the interface is minimized again once the window is wide.
-        let minimized = !hidden && !narrow && self.session.ds().is_ok_and(|d| d.view.ui_minimized);
+        // An embedded board shows only the canvas and the toolbar; an embedded design file the
+        // Layers panel and the Design panel too, whatever the file's own Minimize UI says.
+        let embedded_design = self.embedded && !self.session.doc().is_ok_and(figcraft_engine::board::is_board);
+        if embedded_design {
+            self.ui.left_tab = LeftTab::File;
+            self.ui.versions.open = false;
+        }
+        let minimized = !hidden && !narrow && if self.embedded { !embedded_design } else { self.session.ds().is_ok_and(|d| d.view.ui_minimized) };
         let right_minimized = minimized && self.session.selection().is_empty();
         let mobile = self.ui.mobile_panel.filter(|_| narrow);
         self.ui.narrow = narrow;
         // A narrow window shows the right panel when its button asks for it, a board's too.
-        let right_open = (self.right_panel_shown(hidden) && !narrow && !right_minimized) || mobile == Some(MobilePanel::Right);
+        let right_open = (!self.embedded || embedded_design)
+            && ((self.right_panel_shown(hidden) && !narrow && !right_minimized) || mobile == Some(MobilePanel::Right));
         // A field left for the canvas commits as the panels draw, before the canvas takes the press.
         canvas::release_fields_for_press(&ctx);
         // A highlighted fill, stroke or effect row goes with the panel it's in, before it draws.
@@ -444,7 +466,7 @@
         let mirrored = self.ui.mirrored;
         let side = |start: bool, id: &'static str| if start != mirrored { egui::Panel::left(id) } else { egui::Panel::right(id) };
         // The Motion timeline docks at the bottom of the window, full width, above both side panels.
-        if !hidden && !narrow && self.ui.motion_open {
+        if !hidden && !narrow && !self.embedded && self.ui.motion_open {
             // The panel takes an exact size and its own top edge drags it. A shrunken window keeps
             // a strip of canvas rather than eating it whole.
             let tallest = (ui.available_height() - 160.0).max(motion::timeline::MIN_H);
@@ -456,7 +478,9 @@
                 .frame(egui::Frame::NONE.fill(t.panel))
                 .show(ui, |ui| motion::timeline::panel(self, ui));
         }
-        let rail_shown = !hidden && !minimized && (!narrow || mobile == Some(MobilePanel::Left));
+        // The rail's other tabs (Assets and its libraries, Icons, the agent) reach outside the one
+        // file an embedded editor shows.
+        let rail_shown = !hidden && !minimized && !self.embedded && (!narrow || mobile == Some(MobilePanel::Left));
         if rail_shown && self.session.prefs.nav_bar_auto_hide {
             self.nav_bar_peek(&ctx, ui.available_rect_before_wrap(), mirrored);
         } else {
@@ -473,7 +497,7 @@
                 });
         }
         // The panels are as wide as asked, less in a window too small for them and the canvas.
-        let left_open = !hidden && !minimized && if narrow { mobile == Some(MobilePanel::Left) } else { !self.ui.left_collapsed };
+        let left_open = !hidden && !minimized && if narrow { mobile == Some(MobilePanel::Left) } else { embedded_design || !self.ui.left_collapsed };
         // The buttons floating at the canvas's top left sit inside the corner the rulers leave, not
         // on them; a narrow window's strip beside the open panel grows by the left ruler to hold them.
         let ruler = self.ruler_inset();
@@ -572,7 +596,7 @@
             let at_right = (mobile == Some(MobilePanel::Left)) != mirrored;
             let x = if at_right { ctx.content_rect().max.x - strip } else { ctx.content_rect().min.x } + ruler + 4.0;
             self.mobile_buttons(&ctx, egui::pos2(x, rows.min + ruler + 8.0));
-        } else if minimized {
+        } else if minimized && !self.embedded {
             // Where the navigation bar was: on the right in a mirrored window.
             let x = if mirrored { ctx.content_rect().max.x - 40.0 } else { ctx.content_rect().min.x + ruler + 8.0 };
             self.expand_button(&ctx, egui::pos2(x, rows.min + ruler + 8.0));
--- a/crates/ui-egui/src/app/clipboard.rs
+++ b/crates/ui-egui/src/app/clipboard.rs
@@ -1,27 +1,44 @@
 use super::FigApp;
+use crate::i18n::tr;
 
 impl FigApp {
     /// Put `text` on the system clipboard. Input injected through the control channel never
-    /// replaces what the user copied: this also applies to images and named SVG below.
-    pub(crate) fn clipboard_set_text(&mut self, text: &str) {
+    /// replaces what the user copied: this also applies to images and named SVG below. Returns
+    /// whether the copy happened or was left out on purpose, so a caller may say "copied"; a write
+    /// the clipboard refused is told to the user here and returns false.
+    pub(crate) fn clipboard_set_text(&mut self, text: &str) -> bool {
         if self.control_synthetic {
-            return;
+            return true;
         }
         self.services.clipboard_set_text(text);
+        self.clipboard_written()
     }
 
     /// Mirror a design selection with its suggested file name.
-    pub(crate) fn clipboard_set_svg(&mut self, svg: &str, name: &str) {
-        if !self.control_synthetic {
-            self.services.clipboard_set_svg(svg, name);
+    pub(crate) fn clipboard_set_svg(&mut self, svg: &str, name: &str) -> bool {
+        if self.control_synthetic {
+            return true;
         }
+        self.services.clipboard_set_svg(svg, name);
+        self.clipboard_written()
     }
 
     /// [`Self::clipboard_set_text`] for an image (straight RGBA).
-    pub(crate) fn clipboard_set_png(&mut self, width: u32, height: u32, rgba: &[u8]) {
+    pub(crate) fn clipboard_set_png(&mut self, width: u32, height: u32, rgba: &[u8]) -> bool {
         if self.control_synthetic {
-            return;
+            return true;
         }
         self.services.clipboard_set_png(width, height, rgba);
+        self.clipboard_written()
     }
+
+    /// Asks the services whether the write just made failed, and says so if it did.
+    fn clipboard_written(&mut self) -> bool {
+        let Some(why) = self.services.clipboard_write_failed() else {
+            return true;
+        };
+        log::warn!("clipboard write failed: {why}");
+        self.toast(tr("Couldn't copy to the clipboard."));
+        false
+    }
 }
--- a/crates/ui-egui/src/app/commands.rs
+++ b/crates/ui-egui/src/app/commands.rs
@@ -31,10 +31,19 @@
 
     /// Run a command, surfacing errors as a toast. Returns the result.
     pub fn run(&mut self, id: &str, params: Value) -> Option<Value> {
+        if self.embedded_refusal(id).is_some() {
+            return self.run_command(id, &params).ok();
+        }
         self.run_command(id, &params).map_err(|e| self.failed(id, &e)).ok()
     }
 
     fn run_command(&mut self, id: &str, params: &Value) -> figcraft_engine::Result<Value> {
+        if let Some(refused) = self.embedded_refusal(id) {
+            // A key or menu item the person used: nothing to say in the editor, the app around
+            // it has its own (crate::embedded).
+            log::info!("{refused}");
+            return Err(refused);
+        }
         let layers_generation = self.session.clipboard.layers_generation;
         let r = self.session.execute(id, params);
         self.clear_comment_draft_after_tool_set(id, r.is_ok());
@@ -107,6 +116,9 @@
     /// [`run`](Self::run) for something the user did (a dialog, a drop, a paste, a recent file):
     /// a file it imports shows its import report. Programmatic calls use `run` and never open one.
     pub fn run_user(&mut self, id: &str, params: Value) -> Option<Value> {
+        if self.embedded_refusal(id).is_some() {
+            return self.run_command(id, &params).ok();
+        }
         match self.run_command(id, &params) {
             Ok(result) => {
                 self.user_ran(id, params, &result);
--- a/crates/ui-egui/src/canvas/board_facilitate.rs
+++ b/crates/ui-egui/src/canvas/board_facilitate.rs
@@ -79,7 +79,8 @@
                         // for (and while the interface is minimized with nothing selected): they
                         // show here whenever it isn't drawn (it draws before the canvas), but not
                         // while the whole interface is hidden.
-                        if !hidden && app.ui.right_panel_rect.is_none() {
+                        // An embedded editor has no people or Share (crate::embedded).
+                        if !hidden && !app.embedded && app.ui.right_panel_rect.is_none() {
                             ui.add_space(4.0);
                             ui.separator();
                             ui.add_space(4.0);
--- a/crates/ui-egui/src/canvas/comments.rs
+++ b/crates/ui-egui/src/canvas/comments.rs
@@ -1109,8 +1109,9 @@
         }
         Some(Act::CopyLink) => {
             if let Some(link) = app.run("comment.link", json!({"id": id})).and_then(|v| v.get("link").and_then(Value::as_str).map(str::to_string)) {
-                app.clipboard_set_text(&link);
-                app.toast(tr("Link copied"));
+                if app.clipboard_set_text(&link) {
+                    app.toast(tr("Link copied"));
+                }
             }
         }
         Some(Act::CopyForAi) => copy_for_ai(app, Some(id)),
@@ -1197,8 +1198,9 @@
         return;
     }
     if let Some(text) = r.get("text").and_then(Value::as_str) {
-        app.clipboard_set_text(text);
-        app.toast(tr("Copied comments for AI"));
+        if app.clipboard_set_text(text) {
+            app.toast(tr("Copied comments for AI"));
+        }
     }
 }
 
--- a/crates/ui-egui/src/canvas/input.rs
+++ b/crates/ui-egui/src/canvas/input.rs
@@ -129,7 +129,12 @@
     for f in dropped {
         let path = f.path().to_path_buf();
         if crate::is_document(&path) {
-            crate::pending_open::open_dropped(app, &f);
+            // An embedded editor shows one file: another file is the host's to open.
+            if app.embedded {
+                app.toast(crate::i18n::tr("This editor shows one file. Open other files from the app around it."));
+            } else {
+                crate::pending_open::open_dropped(app, &f);
+            }
             continue;
         }
         if refused || crate::menus::dev_mode_refuses(app, "file.import") {
--- a/crates/ui-egui/src/framework.rs
+++ b/crates/ui-egui/src/framework.rs
@@ -82,7 +82,7 @@
 pub(crate) fn host() -> Arc<Host> {
     let builder = Host::builder(AppInfo { id: "figcraft", name: "FigCraft", version: env!("CARGO_PKG_VERSION") });
     #[cfg(not(target_arch = "wasm32"))]
-    let builder = builder.icon_png(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.figcraft.png"));
+    let builder = builder.icon_png(include_bytes!("../assets/ai.storyteller.figcraft.png"));
     Arc::new(builder.build())
 }
 
--- a/crates/ui-egui/src/home/online.rs
+++ b/crates/ui-egui/src/home/online.rs
@@ -217,15 +217,17 @@
         if let Some(code) = shared.and_then(|s| s.edit.code.as_deref())
             && item(ui, tr("Copy code"), true)
         {
-            app.clipboard_set_text(&figcraft_engine::figcraft_collab::code::grouped(code));
-            app.toast(tr("Join code copied"));
+            if app.clipboard_set_text(&figcraft_engine::figcraft_collab::code::grouped(code)) {
+                app.toast(tr("Join code copied"));
+            }
             ui.close();
         }
         if let Some(s) = shared
             && item(ui, tr("Copy link"), true)
         {
-            app.clipboard_set_text(&s.edit.link);
-            app.toast(tr("Invite link copied"));
+            if app.clipboard_set_text(&s.edit.link) {
+                app.toast(tr("Invite link copied"));
+            }
             ui.close();
         }
         widgets::separator(ui);
@@ -321,13 +323,15 @@
             ui.close();
         }
         if crate::right::menu_item(ui, tr("Copy link"), "") {
-            app.clipboard_set_text(&team_link(server, &f.file));
-            app.toast(tr("Link copied: it opens the file in FigCraft"));
+            if app.clipboard_set_text(&team_link(server, &f.file)) {
+                app.toast(tr("Link copied: it opens the file in FigCraft"));
+            }
             ui.close();
         }
         if !web.is_empty() && crate::right::menu_item(ui, tr("Copy browser link"), "") {
-            app.clipboard_set_text(&web_link(web, server, &f.file));
-            app.toast(tr("Link copied: it opens the file in the browser"));
+            if app.clipboard_set_text(&web_link(web, server, &f.file)) {
+                app.toast(tr("Link copied: it opens the file in the browser"));
+            }
             ui.close();
         }
     });
--- a/crates/ui-egui/src/lib.rs
+++ b/crates/ui-egui/src/lib.rs
@@ -9,7 +9,7 @@
 /// prompt shows both, and an AppImage's menu entry gets the icon.
 #[cfg(not(target_arch = "wasm32"))]
 pub const UPDATE_APP: craft_update::app::App = craft_update::app::App {
-    icon_png: Some(include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.figcraft.png")),
+    icon_png: Some(include_bytes!("../assets/ai.storyteller.figcraft.png")),
     accent: Some([0x02, 0xda, 0x96]),
     ..craft_update::suite::FIGCRAFT
 };
@@ -29,6 +29,7 @@
 mod control_async;
 mod design_paste;
 pub mod dialogs;
+pub mod embedded;
 pub mod framework;
 #[cfg(not(target_arch = "wasm32"))]
 pub(crate) mod generate_vector;
@@ -1185,6 +1186,11 @@
 /// The whole FigCraft UI.
 pub struct FigApp {
     pub session: Session,
+    /// An editor for one file inside a host application that has its own tabs, files and agent
+    /// ([`FigApp::set_embedded`]): no tab strip, home screen, rail, Share, presence, help or
+    /// built-in agent (a board has no side panels either), and no command that creates, opens,
+    /// switches or closes a file.
+    pub embedded: bool,
     pub ui: UiState,
     pub canvas: canvas::CanvasState,
     pub services: Box<dyn Services>,
--- a/crates/ui-egui/src/live.rs
+++ b/crates/ui-egui/src/live.rs
@@ -1339,12 +1339,14 @@
             });
             ui.horizontal(|ui| {
                 if widgets::button(ui, tr("Copy code"), true, true).clicked() {
-                    app.clipboard_set_text(&code);
-                    app.toast(tr("Join code copied"));
+                    if app.clipboard_set_text(&code) {
+                        app.toast(tr("Join code copied"));
+                    }
                 }
                 if widgets::button(ui, tr("Copy link"), false, true).on_hover_text(tr("An invite link that opens FigCraft and joins")).clicked() {
-                    app.clipboard_set_text(&link);
-                    app.toast(tr("Invite link copied"));
+                    if app.clipboard_set_text(&link) {
+                        app.toast(tr("Invite link copied"));
+                    }
                 }
             });
         }
@@ -1410,8 +1412,9 @@
             json!({"target": target}),
             Box::new(|app, _, v| {
                 if let Some(code) = v["code"].as_str() {
-                    app.clipboard_set_text(code);
-                    app.toast(tr("Embed code copied"));
+                    if app.clipboard_set_text(code) {
+                        app.toast(tr("Embed code copied"));
+                    }
                 }
             }),
         );
@@ -1558,8 +1561,9 @@
                 ui.label(egui::RichText::new(widgets::elide(ui, value, w)).font(regular(10.5)).monospace());
             });
             if widgets::button(ui, tr("Copy"), false, true).on_hover_text(trf("Copy the {label}", &[("label", &label.to_lowercase())])).clicked() {
-                app.clipboard_set_text(value);
-                app.toast(*what);
+                if app.clipboard_set_text(value) {
+                    app.toast(*what);
+                }
             }
         });
     }
--- a/crates/ui-egui/src/menus.rs
+++ b/crates/ui-egui/src/menus.rs
@@ -85,15 +85,17 @@
 /// control-channel fence (`clipboard_set_text`): a synthetic gesture never replaces the user's
 /// clipboard.
 pub(crate) fn copy_link(app: &mut FigApp, id: figcraft_doc::NodeId) {
-    app.clipboard_set_text(&id.link());
-    app.toast(tr("Link copied"));
+    if app.clipboard_set_text(&id.link()) {
+        app.toast(tr("Link copied"));
+    }
 }
 
 /// Put open file `uid`'s link ([`figcraft_engine::Session::file_link`]), which an agent's call
 /// takes as its `document`, on the clipboard and say so (File ▸ Copy file ID, a file tab's menu).
 pub(crate) fn copy_file_id(app: &mut FigApp, uid: u64) {
-    app.clipboard_set_text(&figcraft_engine::Session::file_link(uid));
-    app.toast(tr("File ID copied"));
+    if app.clipboard_set_text(&figcraft_engine::Session::file_link(uid)) {
+        app.toast(tr("File ID copied"));
+    }
 }
 
 /// Run a menu, shortcut or palette action by id: actions that need the UI (dialogs, panels, the
@@ -102,6 +104,12 @@
     if dev_mode_refuses(app, id) {
         return;
     }
+    // Some menu items (Open, Save as, Open recent) are handled here before any command runs: an
+    // embedded editor refuses them here too (crate::embedded).
+    if let Some(refused) = app.embedded_refusal(id) {
+        log::info!("{refused}");
+        return;
+    }
     match id {
         // Edit ▸ Delete (and the Delete binding) with an interaction open in the Prototype tab
         // removes that interaction, not the layer (#767).
@@ -177,8 +185,9 @@
             let ids = app.session.selection();
             if let (Some(first), Ok(doc)) = (ids.first(), app.session.doc()) {
                 let code = figcraft_engine::codegen::code_for(doc, *first, lang);
-                app.clipboard_set_text(&code);
-                app.toast(done);
+                if app.clipboard_set_text(&code) {
+                    app.toast(done);
+                }
             }
         }
         "edit.copyAsSvg" => {
@@ -187,8 +196,9 @@
                 && let Some(svg) = copy_svg(doc, &ids)
             {
                 let name = clipboard_selection_name(doc, &ids).to_owned();
-                app.clipboard_set_svg(&svg, &name);
-                app.toast(tr("Copied as SVG"));
+                if app.clipboard_set_svg(&svg, &name) {
+                    app.toast(tr("Copied as SVG"));
+                }
             }
         }
         "edit.copyAsPng" => {
@@ -199,8 +209,9 @@
                 // Clipboard images are read as sRGB.
                 figcraft_render::to_srgb(&mut pix, profile);
                 let rgba = figcraft_render::to_rgba8(&pix);
-                app.clipboard_set_png(pix.width(), pix.height(), &rgba);
-                app.toast(tr("Copied as PNG"));
+                if app.clipboard_set_png(pix.width(), pix.height(), &rgba) {
+                    app.toast(tr("Copied as PNG"));
+                }
             }
         }
         "edit.copyAsText" => {
@@ -211,8 +222,9 @@
                 .iter()
                 .filter_map(|i| doc.and_then(|d| d.node(*i)).and_then(|n| n.kind.text().map(|t| t.characters.clone())))
                 .collect();
-            app.clipboard_set_text(&text.join("\n"));
-            app.toast(tr("Copied as text"));
+            if app.clipboard_set_text(&text.join("\n")) {
+                app.toast(tr("Copied as text"));
+            }
         }
         "edit.copyLink" => {
             // The selected layer's link, else the page's (#2507).
@@ -245,7 +257,11 @@
         "motion.fromStates" => app.ui.menu_input = Some(crate::dialogs::MenuInput::MotionFromStates),
         // The description is typed in the Agent tab's composer.
         #[cfg(not(target_arch = "wasm32"))]
-        "vector.generate" => crate::chat::describe_vector(app),
+        "vector.generate" => {
+            if !app.embedded {
+                crate::chat::describe_vector(app);
+            }
+        }
         "object.batchRename" => {
             let ids = app.session.selection();
             if !ids.is_empty() {
@@ -777,7 +793,7 @@
                 let has_sel = !ids.is_empty();
                 // The agent, first for a selection: ask about it, or one of the quick requests.
                 #[cfg(not(target_arch = "wasm32"))]
-                if has_sel && crate::chat::context_menu(app, ui, &t, &ids) {
+                if has_sel && !app.embedded && crate::chat::context_menu(app, ui, &t, &ids) {
                     close = true;
                 }
                 // Sections in the selection add a contents toggle naming what it will do.
--- a/crates/ui-egui/src/menus/palette.rs
+++ b/crates/ui-egui/src/menus/palette.rs
@@ -203,6 +203,12 @@
     if tab != PaletteTab::Assets && super::PLUGINS_RUN {
         out.push((tr("Plugins").to_string(), plugin_rows(app, q)));
         out.push((tr("Widgets").to_string(), widget_rows(app, q)));
+    }
+    // An embedded editor offers no row for a command it refuses (crate::embedded).
+    if app.embedded {
+        for (_, rows) in &mut out {
+            rows.retain(|r| !r.key.strip_prefix("command:").is_some_and(crate::embedded::refuses));
+        }
     }
     out.retain(|(_, rows)| !rows.is_empty());
     out
--- a/crates/ui-egui/src/panels/right.rs
+++ b/crates/ui-egui/src/panels/right.rs
@@ -180,7 +180,10 @@
     // As wide as its label needs (longer in some languages).
     let sw = share_width(ui);
     let share = Rect::from_min_size(pos2(top.max.x - 14.0 - sw, top.center().y - 16.0), vec2(sw, 32.0));
-    share_button(app, ui, share);
+    // An embedded editor has no Share or people (crate::embedded); Play stays where it was.
+    if !app.embedded {
+        share_button(app, ui, share);
+    }
     // Play presents; its chevron opens the play menu (present, or preview in a pane).
     let play = Rect::from_min_size(pos2(share.min.x - 50.0, top.center().y - 14.0), vec2(42.0, 28.0));
     let (tri_r, chev_r) =
@@ -195,7 +198,9 @@
     let c = tri.center();
     ui.painter().add(egui::Shape::closed_line(vec![c + vec2(-5.0, -7.0), c + vec2(7.0, 0.0), c + vec2(-5.0, 7.0)], Stroke::new(1.4, t.icon)));
     icons::paint(ui.painter(), Rect::from_center_size(play.center() + vec2(12.0, 0.0), vec2(10.0, 10.0)), Icon::Chevron, t.icon_secondary);
-    crate::live::people_bar(app, ui, Rect::from_min_max(pos2(top.min.x + 12.0, top.min.y), pos2(play.min.x - 6.0, top.max.y)));
+    if !app.embedded {
+        crate::live::people_bar(app, ui, Rect::from_min_max(pos2(top.min.x + 12.0, top.min.y), pos2(play.min.x - 6.0, top.max.y)));
+    }
     if presp.clicked() {
         app.run("proto.present", json!({}));
     }
--- a/crates/ui-egui/src/panels/right/inspect.rs
+++ b/crates/ui-egui/src/panels/right/inspect.rs
@@ -77,8 +77,9 @@
         if matches!(p.label.as_str(), "Font" | "Style" | "Font style" | "Content") { p.value.clone() } else { crate::i18n::local_numbers(&p.value) };
     painter.with_clip_rect(value_r).text(pos2(x, r.center().y), Align2::LEFT_CENTER, shown, regular(11.0), t.text);
     if resp.clicked() {
-        app.clipboard_set_text(&p.value);
-        app.toast(trf("Copied {value}", &[("value", &label.to_lowercase())]));
+        if app.clipboard_set_text(&p.value) {
+            app.toast(trf("Copied {value}", &[("value", &label.to_lowercase())]));
+        }
     }
 }
 
@@ -382,8 +383,9 @@
         }
     });
     if copy_clicked {
-        app.clipboard_set_text(&code);
-        app.toast(trf("Copied {value}", &[("value", &label)]));
+        if app.clipboard_set_text(&code) {
+            app.toast(trf("Copied {value}", &[("value", &label)]));
+        }
     }
     if export_clicked {
         export_uno(app, first);
--- a/crates/ui-egui/src/present/chrome.rs
+++ b/crates/ui-egui/src/present/chrome.rs
@@ -244,8 +244,9 @@
     }
     // Cmd/Ctrl+L copies a link to the prototype from the frame on screen.
     if !typing && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L)) {
-        app.clipboard_set_text(&figcraft_engine::cmd::proto::present_link(pres.current));
-        app.toast(tr("Link copied"));
+        if app.clipboard_set_text(&figcraft_engine::cmd::proto::present_link(pres.current)) {
+            app.toast(tr("Link copied"));
+        }
     }
     // The comment mode shows the comments sidebar: the threads on the flow's screens. Picking one
     // on another screen goes there first. The prototype keeps out of its room. A tab lists the
@@ -951,12 +952,13 @@
             });
     }
     if let Some(shown) = copy_link {
-        app.clipboard_set_text(&figcraft_engine::cmd::proto::present_link(shown));
-        if windowed {
-            // Shown in the preview's window; the notices keep it, as they keep every toast.
-            app.ui.notices.push(tr("Link copied"), figcraft_engine::cmd::comment::now_secs());
-        } else {
-            app.toast(tr("Link copied"));
+        if app.clipboard_set_text(&figcraft_engine::cmd::proto::present_link(shown)) {
+            if windowed {
+                // Shown in the preview's window; the notices keep it, as they keep every toast.
+                app.ui.notices.push(tr("Link copied"), figcraft_engine::cmd::comment::now_secs());
+            } else {
+                app.toast(tr("Link copied"));
+            }
         }
     }
     finish(app, ctx, &mut pane.player);
--- a/crates/ui-egui/src/services.rs
+++ b/crates/ui-egui/src/services.rs
@@ -72,6 +72,12 @@
         Box::pin(std::future::ready(None))
     }
     fn clipboard_set_text(&mut self, _s: &str) {}
+    /// Why the last clipboard write (text, SVG or image) failed, once, or `None` when it worked.
+    /// The app asks right after each write and tells the user. Services that cannot fail keep
+    /// the default.
+    fn clipboard_write_failed(&mut self) -> Option<String> {
+        None
+    }
     /// A layer copy. A desktop may offer a named SVG file alongside the same inline markup.
     fn clipboard_set_svg(&mut self, svg: &str, _name: &str) {
         self.clipboard_set_text(svg);
--- a/crates/ui-egui/src/theme.rs
+++ b/crates/ui-egui/src/theme.rs
@@ -821,7 +821,7 @@
 pub fn paint_app_icon(ui: &egui::Ui, rect: egui::Rect) {
     static ICON: OnceLock<Option<egui::ColorImage>> = OnceLock::new();
     let image = ICON.get_or_init(|| {
-        let rgba = image::load_from_memory(include_bytes!("../../../assets/app-icon/figcraft-64.png")).ok()?.to_rgba8();
+        let rgba = image::load_from_memory(include_bytes!("../assets/figcraft-64.png")).ok()?.to_rgba8();
         Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
     });
     let Some(image) = image else {
--- a/crates/ui-egui/src/toolbar.rs
+++ b/crates/ui-egui/src/toolbar.rs
@@ -236,7 +236,7 @@
         }
         Kind::Edit(_) => edit_width(),
         Kind::Builder => builder_width(builder_hint(ctx, app).size().x),
-        Kind::Main(groups, board) => main_width(groups, board),
+        Kind::Main(groups, board) => main_width(groups, board, app.embedded),
     }
 }
 
@@ -284,23 +284,27 @@
 /// read as one bar.
 pub(crate) fn bar_width(app: &FigApp) -> f32 {
     let board = app.session.doc().is_ok_and(figcraft_engine::board::is_board);
-    main_width(groups_for(app, board), board)
+    main_width(groups_for(app, board), board, app.embedded)
 }
 
 /// The main toolbar pill's width: the tool groups with their flyout carets, Actions and the mode
 /// switcher (boards: the templates and the Design panel's buttons instead).
-fn main_width(groups: &[Group], board: bool) -> f32 {
+fn main_width(groups: &[Group], board: bool, embedded: bool) -> f32 {
     let tools: f32 = groups.iter().map(|g| TOOL_CELL + if g.has_flyout() { FLYOUT_GAP + FLYOUT_W } else { 0.0 }).sum();
     // The end, and the gaps that aren't a group's own: after Actions (and between a board's two
-    // buttons, which the end counts as one item).
-    let (end, gaps) = if board { (2.0 * TOOL_CELL, 2.0) } else { (5.0 * TOOL_CELL, 1.0) };
+    // buttons, which the end counts as one item). An embedded board has only the templates.
+    let (end, gaps) = match (board, embedded) {
+        (true, true) => (TOOL_CELL, 1.0),
+        (true, false) => (2.0 * TOOL_CELL, 2.0),
+        _ => (5.0 * TOOL_CELL, 1.0),
+    };
     PAD * 2.0 + tools + (groups.len() as f32 + gaps) * GAP + TOOL_CELL + end
 }
 
 /// The main toolbar pill: the tool groups with their flyouts, Actions, then the
 /// Draw · Design · Prototype · Animation · Inspect mode switcher (on a board, its two buttons).
 fn main_toolbar(app: &mut FigApp, ui: &mut Ui, canvas: Rect, t: &Tokens, groups: &'static [Group], board: bool) {
-    let width = main_width(groups, board);
+    let width = main_width(groups, board, app.embedded);
     let rect = pill(ui, &mut app.ui.nav, canvas, width, t);
     let row = Row::new(app, rect);
     let cy = rect.center().y;
@@ -319,10 +323,13 @@
         let templates = row.place(Rect::from_min_size(pos2(x, cy - TOOL_CELL / 2.0), vec2(TOOL_CELL, TOOL_CELL)));
         crate::board_picker::button(app, ui, pos2(templates.min.x, cy), rect.min.y, t);
         x += TOOL_CELL + GAP;
-        let r = row.place(Rect::from_center_size(pos2(x + TOOL_CELL / 2.0, cy), vec2(TOOL_CELL, TOOL_CELL)));
-        let tip = crate::shortcuts::tip(tr("Design panel"), "view.design");
-        if tool_cell(ui, t, r, "board_panel", Icon::Panels, app.ui.board_panel, tip).clicked() {
-            app.run("view.design", json!({}));
+        // An embedded editor shows no Design panel (crate::embedded).
+        if !app.embedded {
+            let r = row.place(Rect::from_center_size(pos2(x + TOOL_CELL / 2.0, cy), vec2(TOOL_CELL, TOOL_CELL)));
+            let tip = crate::shortcuts::tip(tr("Design panel"), "view.design");
+            if tool_cell(ui, t, r, "board_panel", Icon::Panels, app.ui.board_panel, tip).clicked() {
+                app.run("view.design", json!({}));
+            }
         }
     } else {
         mode_switcher(app, ui, x, cy, row, t);
@@ -333,7 +340,10 @@
     let above = if stands { stand_rect(rect) } else { rect };
     crate::canvas::ink_bar::show(app, ui, above);
     return_button(app, ui, above, t);
-    help_button(app, ui, canvas, above, t);
+    // Its help links and update check are FigCraft's own; an embedded editor leaves them out.
+    if !app.embedded {
+        help_button(app, ui, canvas, above, t);
+    }
 }
 
 /// "Return to instance" above the toolbar pill at `pill`, after Go to main component while the main
@@ -1065,7 +1075,7 @@
 
     #[test]
     fn pill_never_outgrows_a_phone_canvas() {
-        let full = main_width(GROUPS, false);
+        let full = main_width(GROUPS, false, false);
         let phone = Rect::from_min_size(pos2(0.0, 0.0), vec2(375.0, 700.0));
         let pill = pill_rect(phone, phone, full);
         assert!(pill.width() <= phone.width() - 16.0 && pill.min.x >= 8.0 && pill.max.x <= phone.max.x - 8.0, "{pill:?}");
@@ -1082,7 +1092,7 @@
     /// them, centred on the canvas, and is moved along only as far as keeps it inside the window.
     #[test]
     fn the_pill_reaches_over_the_sidebars() {
-        let full = main_width(GROUPS, false);
+        let full = main_width(GROUPS, false, false);
         let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(full + 100.0, 800.0));
         let between = Rect::from_x_y_ranges(300.0..=full - 100.0, 40.0..=800.0);
         assert!(between.width() < full, "the canvas is narrower than the pill");
@@ -1102,7 +1112,7 @@
     fn the_pill_is_as_wide_as_its_items() {
         let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 800.0));
         for (groups, board) in [(GROUPS, false), (DEV_GROUPS, false), (BOARD_GROUPS, true)] {
-            let pill = pill_rect(canvas, canvas, main_width(groups, board));
+            let pill = pill_rect(canvas, canvas, main_width(groups, board, false));
             let mut x = pill.min.x + PAD;
             for g in groups {
                 x += TOOL_CELL + if g.has_flyout() { FLYOUT_GAP + FLYOUT_W } else { 0.0 } + GAP;
--- /dev/null
+++ b/crates/ui-egui/src/embedded.rs
@@ -0,0 +1,92 @@
+//! The embedded editor: FigCraft as the editor of one file inside a host application (Margin)
+//! that has its own tabs, files and agent.
+//!
+//! [`FigApp::set_embedded`] turns it on. A board then shows the canvas and the bottom toolbar
+//! with the canvas's own floating controls, and nothing else. A design file also keeps the Layers
+//! panel and the Design panel (with its Prototype and Inspect tabs). Neither has the tab strip,
+//! home screen, rail, Share, presence, help button or built-in agent. Commands that create, open, switch or
+//! close files or windows are refused however they are asked for (shortcuts, menus, Actions,
+//! drops), so the app always holds the one file the host gave it. The host itself still opens
+//! that file through the control channel (`engine.execute`), which this does not check.
+
+use crate::FigApp;
+
+/// Commands an embedded editor refuses: they would create, open, switch or close a file or a
+/// window, reach the built-in agent, share the file or open a panel the editor does not show.
+const REFUSED: &[&str] = &[
+    "file.new",
+    "file.newBoard",
+    "file.newFromTemplate",
+    "file.open",
+    "file.openRecent",
+    "file.close",
+    "file.reopenClosed",
+    "file.duplicate",
+    "file.moveTab",
+    "file.saveAs",
+    "file.recover",
+    "file.revert",
+    "file.versionHistory",
+    "doc.switch",
+    "doc.nextTab",
+    "doc.previousTab",
+    "doc.home",
+    "window.new",
+    "window.focus",
+    "app.preferences",
+    "app.quit",
+    "app.checkForUpdates",
+    "view.toggleUi",
+    "view.minimize",
+    "view.layers",
+    "view.assets",
+    "libraries.open",
+    "vector.generate",
+    "object.renameFromContent",
+];
+
+/// Command families an embedded editor refuses as a whole: the built-in agent, the home screen
+/// and tabs, and live sessions and sharing (which need FigCraft's servers and its people panel).
+const REFUSED_FAMILIES: &[&str] = &["agent.", "home.", "tab.", "live.", "share.", "collab."];
+
+/// Whether an embedded editor refuses command `id`.
+pub fn refuses(id: &str) -> bool {
+    REFUSED.contains(&id) || REFUSED_FAMILIES.iter().any(|family| id.starts_with(family))
+}
+
+impl FigApp {
+    /// Make this app the editor of one file inside a host ([`crate::embedded`]), or not.
+    pub fn set_embedded(&mut self, on: bool) {
+        self.embedded = on;
+        if on {
+            self.ui.home = false;
+            self.ui.board_panel = false;
+            self.ui.mobile_panel = None;
+            #[cfg(not(target_arch = "wasm32"))]
+            self.disable_updates();
+        }
+    }
+
+    /// The error for a command an embedded editor refuses, if `id` is one.
+    pub(crate) fn embedded_refusal(&self, id: &str) -> Option<figcraft_engine::EngineError> {
+        (self.embedded && refuses(id)).then(|| {
+            figcraft_engine::EngineError::Disabled(id.into(), "this editor shows one file: the app around it opens, closes and switches files".into())
+        })
+    }
+}
+
+#[cfg(test)]
+mod tests {
+    use super::refuses;
+
+    #[test]
+    fn file_and_tab_commands_are_refused_and_board_edits_are_not() {
+        for id in ["file.new", "file.open", "file.close", "doc.switch", "doc.nextTab", "window.new", "agent.renameLayers", "live.start", "tab.close"]
+        {
+            assert!(refuses(id), "{id}");
+        }
+        for id in ["file.save", "file.import", "edit.undo", "board.timer", "board.vote", "tool.sticky", "view.zoomFit"] {
+            assert!(!refuses(id), "{id}");
+        }
+    }
+}
```

### figcraft-svg

```diff
--- a/crates/svg/src/lib.rs
+++ b/crates/svg/src/lib.rs
@@ -140,6 +140,37 @@
     dashoffset: Option<String>,
 }
 
+/// Whether `n` has a visible fill or stroke that is an angular or diamond gradient.
+fn has_angular_or_diamond_paint(n: &Node) -> bool {
+    n.fills
+        .iter()
+        .chain(n.strokes.iter())
+        .any(|p| p.visible && matches!(&p.kind, PaintKind::Gradient(g) if matches!(g.kind, GradientKind::Angular | GradientKind::Diamond)))
+}
+
+/// Whether `c` is drawn as a colour emoji: the pictograph blocks, regional indicators (flags),
+/// and the symbol blocks only with the emoji variation selector `next` after them.
+fn is_colour_emoji(c: char, next: Option<char>) -> bool {
+    match u32::from(c) {
+        // Includes the regional indicators, U+1F1E6 to U+1F1FF.
+        0x1F000..=0x1FAFF => true,
+        0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2300..=0x23FF => next == Some('\u{FE0F}'),
+        _ => false,
+    }
+}
+
+/// Whether `n` is a text layer with a colour emoji in its characters.
+fn has_colour_emoji(n: &Node) -> bool {
+    let NodeKind::Text(text) = &n.kind else { return false };
+    let mut chars = text.characters.chars().peekable();
+    while let Some(c) = chars.next() {
+        if is_colour_emoji(c, chars.peek().copied()) {
+            return true;
+        }
+    }
+    false
+}
+
 /// A stroke's path as `d` values, each with its dash attributes. A dashed one takes a `<path>` for
 /// each subpath, as each fits the pattern to its own length (see
 /// [`figcraft_pathops::width::line_dashes`]), so a viewer draws what the canvas does.
@@ -1072,7 +1103,11 @@
         // sampled pixels of an individual image layer, keeping its siblings and parent editable.
         let image_leaf =
             self.opts.clipboard_name.is_some() && n.children.is_empty() && n.fills.iter().any(|p| p.visible && matches!(p.kind, PaintKind::Image(_)));
-        let whole = image_leaf || has(&|k| matches!(k, EffectKind::Texture(_) | EffectKind::Shader(_)))
+        // Margin: an export (not the clipboard, where the paste stays editable) draws these two
+        // cases as pixels: SVG has no angular or diamond gradient, and no font draws a colour emoji
+        // as an outline.
+        let pixels_only = self.opts.clipboard_name.is_none() && (has_angular_or_diamond_paint(n) || has_colour_emoji(n));
+        let whole = image_leaf || pixels_only || has(&|k| matches!(k, EffectKind::Texture(_) | EffectKind::Shader(_)))
             || has(&|k| matches!(k, EffectKind::LayerBlur(b) if b.is_progressive()))
             || (has(&|k| matches!(k, EffectKind::Noise(_))) && has(&|k| matches!(k, EffectKind::LayerBlur(_))))
             // A group's inner shadows are cast by its layers' pixels, over them; an image fill's by
@@ -1498,6 +1533,8 @@
 #[cfg(test)]
 mod image_shadow_tests;
 #[cfg(test)]
+mod margin_tests;
+#[cfg(test)]
 mod mask_export_tests;
 #[cfg(test)]
 mod pattern_depth_tests;
--- /dev/null
+++ b/crates/svg/src/margin_tests.rs
@@ -0,0 +1,73 @@
+//! Margin's change: an export draws an angular or diamond gradient layer and a colour emoji text
+//! layer as pixels, and the clipboard SVG does not.
+
+use super::*;
+use figcraft_color::{Color, Gradient, GradientKind, Paint};
+use figcraft_doc::{Document, NodeKind, TextData};
+
+fn rect(d: &mut Document, kind: Option<GradientKind>, x: f64) -> NodeId {
+    let page = d.first_page().unwrap();
+    let id = d.create(page, NodeKind::Rectangle, "R", x, 0.0, 100.0, 100.0).unwrap();
+    let red = Color::from_hex("FF0000").unwrap();
+    d.get_mut(id).unwrap().fills = vec![match kind {
+        Some(k) => Paint::gradient(Gradient::default_for(k, red)),
+        None => Paint::solid(red),
+    }];
+    id
+}
+
+fn count(svg: &str, needle: &str) -> usize {
+    svg.matches(needle).count()
+}
+
+#[test]
+fn an_export_embeds_an_angular_gradient_layer_as_an_image_under_the_solid_one() {
+    let mut d = Document::new("t");
+    let angular = rect(&mut d, Some(GradientKind::Angular), 0.0);
+    let solid = rect(&mut d, None, 50.0);
+    let svg = export_svg(&d, &[angular, solid], &SvgOptions::default()).unwrap();
+    assert_eq!(count(&svg, "<image"), 1, "{svg}");
+    let image = svg.find("<image").unwrap();
+    let path = svg.rfind("<path").or_else(|| svg.rfind("<rect")).unwrap();
+    assert!(image < path, "the solid layer comes after the gradient image");
+    assert!(svg.contains("data:image/png;base64,"));
+}
+
+#[test]
+fn a_diamond_gradient_is_an_image_and_a_linear_one_stays_vector() {
+    let mut d = Document::new("t");
+    let diamond = rect(&mut d, Some(GradientKind::Diamond), 0.0);
+    let linear = rect(&mut d, Some(GradientKind::Linear), 200.0);
+    assert_eq!(count(&export_svg(&d, &[diamond], &SvgOptions::default()).unwrap(), "<image"), 1);
+    assert_eq!(count(&export_svg(&d, &[linear], &SvgOptions::default()).unwrap(), "<image"), 0);
+}
+
+#[test]
+fn the_clipboard_svg_keeps_the_angular_gradient_as_vectors() {
+    let mut d = Document::new("t");
+    let angular = rect(&mut d, Some(GradientKind::Angular), 0.0);
+    let opts = SvgOptions { clipboard_name: Some("Selection".into()), ..SvgOptions::default() };
+    assert_eq!(count(&export_svg(&d, &[angular], &opts).unwrap(), "<image"), 0);
+}
+
+fn text(d: &mut Document, characters: &str) -> NodeId {
+    let page = d.first_page().unwrap();
+    d.create(page, NodeKind::Text(TextData::new(characters).into()), "Text", 0.0, 0.0, 200.0, 40.0).unwrap()
+}
+
+#[test]
+fn a_colour_emoji_text_layer_is_an_image_in_an_export_only() {
+    figcraft_text::scan_system_fonts();
+    let mut d = Document::new("t");
+    let emoji = text(&mut d, "Done \u{1F642}");
+    let plain = text(&mut d, "Done");
+    let heart = text(&mut d, "\u{2764}\u{FE0F}");
+    let bare_heart = text(&mut d, "\u{2764}");
+    let opts = SvgOptions::default();
+    assert_eq!(count(&export_svg(&d, &[emoji], &opts).unwrap(), "<image"), 1);
+    assert_eq!(count(&export_svg(&d, &[heart], &opts).unwrap(), "<image"), 1);
+    assert_eq!(count(&export_svg(&d, &[plain], &opts).unwrap(), "<image"), 0);
+    assert_eq!(count(&export_svg(&d, &[bare_heart], &opts).unwrap(), "<image"), 0);
+    let clip = SvgOptions { clipboard_name: Some("Selection".into()), ..SvgOptions::default() };
+    assert_eq!(count(&export_svg(&d, &[emoji], &clip).unwrap(), "<image"), 0);
+}
```
