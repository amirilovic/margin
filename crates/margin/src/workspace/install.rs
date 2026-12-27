//! Extensions installed on demand: the install card a tab shows when only a catalog extension
//! opens its file, the tabs following installs and removals, and "Remove extension…".

use std::path::Path;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PromptLevel, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use super::{MarginWindow, TabEditor, file_name, read_head};
use crate::editors::EditorKind;
use crate::extensions::catalog::{CatalogEntry, human_size};
use crate::extensions::{ExtensionHost, InstallStatus};
use crate::icons;
use crate::preview::MediaView;
use crate::theme::Tokens;

impl MarginWindow {
    /// The extension host changed: an install finished or failed, an extension was removed, or
    /// the catalog arrived. Rebuild the registry and reopen the tabs whose editor changed.
    pub(super) fn extensions_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generation = ExtensionHost::generation(cx);
        if generation == self.extensions_seen {
            return;
        }
        self.extensions_seen = generation;
        self.registry =
            crate::editors::EditorRegistry::empty().with_extensions(&ExtensionHost::editors(cx));
        let stale: Vec<usize> = (0..self.tabs.len())
            .filter(|ix| self.tab_is_stale(*ix, cx))
            .collect();
        for ix in stale {
            self.reopen_tab(ix, window, cx);
        }
        self.restart_outdated_tabs(window, cx);
        cx.notify();
    }

    /// Tabs whose extension was updated move to the new version's editor at their next idle
    /// moment: with nothing unsaved, no save waiting and no agent turn running. The file is read
    /// again from disk, so no edit is lost; a busy tab waits, and this runs again when one of its
    /// editor's or chat's events says it may be idle.
    pub(super) fn restart_outdated_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            let tab = &self.tabs[ix];
            // A blocks tab runs its guest in the text editor. The core holds the text, the
            // selection and the undo history, so a new version starts on them at once.
            if let TabEditor::Text(editor) = &tab.editor {
                let Some(blocks) = editor.read(cx).blocks_view().cloned() else {
                    continue;
                };
                let Some(rendered) = editor.read(cx).rendered_editor().cloned() else {
                    continue;
                };
                let running = blocks.read(cx).guest_version().map(str::to_string);
                let current = ExtensionHost::current_editor(&rendered.id, cx)
                    .and_then(|e| crate::editors::blocks::BlocksEnv::from_editor(&e));
                if let Some(env) = current
                    && running.as_deref() != Some(env.env.version.as_str())
                {
                    blocks.update(cx, |view, cx| view.set_guest(env, window, cx));
                }
                continue;
            }
            let TabEditor::Extension(view) = &tab.editor else {
                continue;
            };
            let old = view.read(cx).editor().clone();
            if ExtensionHost::is_current(&old, cx) {
                continue;
            }
            // A removed extension's tabs go back to the install card instead.
            let Some(new) = ExtensionHost::current_editor(&old.id, cx) else {
                continue;
            };
            if tab.is_dirty(cx) || !tab.pending_saves.is_empty() || tab.chat.read(cx).is_running() {
                log::info!(
                    "{} waits to restart with the new {} until it is idle",
                    tab.name(),
                    old.extension
                );
                continue;
            }
            log::info!(
                "restarting {} with {}",
                tab.name(),
                new.executable.display()
            );
            let view = view.clone();
            let spec = new.clone();
            view.update(cx, |view, cx| view.switch_editor(new, window, cx));
            let tab = &mut self.tabs[ix];
            let bytes = tab
                .path
                .as_deref()
                .and_then(|p| super::read_known(&spec, p));
            tab.set_known(bytes);
        }
    }

    /// The names of the open tabs whose file extension `id`'s editors show.
    pub fn tabs_using_extension(&self, id: &str, cx: &App) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|tab| match &tab.editor {
                TabEditor::Extension(view) => view.read(cx).editor().extension == id,
                _ => false,
            })
            .map(|tab| tab.name())
            .collect()
    }

    /// Whether the tab at `ix` would open with another editor now.
    fn tab_is_stale(&self, ix: usize, cx: &App) -> bool {
        let tab = &self.tabs[ix];
        let Some(path) = tab.path.as_deref() else {
            return false;
        };
        match &tab.editor {
            TabEditor::Text(_) => false,
            TabEditor::Extension(view) => !ExtensionHost::is_live(&view.read(cx).editor().id, cx),
            TabEditor::Install(id) => {
                let spec = self.resolve(path, read_head(path).ok().as_deref(), cx);
                !(spec.kind == EditorKind::Install && spec.id.as_ref() == id)
            }
            TabEditor::Preview(preview) => {
                let spec = self.resolve(path, read_head(path).ok().as_deref(), cx);
                spec.kind != EditorKind::Preview(preview.read(cx).kind())
            }
            TabEditor::Unsupported => {
                let spec = self.resolve(path, read_head(path).ok().as_deref(), cx);
                spec.kind != EditorKind::Unsupported
            }
        }
    }

    /// Opens the tab's file again in the same place, with the editor it gets now, and a new
    /// chat for it. The tab that was active stays active.
    pub(super) fn reopen_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.tabs.get(ix).and_then(|t| t.path.clone()) else {
            return;
        };
        let (spec, text) = match self.editor_for(&path, cx) {
            Ok(found) => found,
            Err(err) => {
                log::warn!("cannot reopen {}: {err:#}", path.display());
                return;
            }
        };
        log::info!("reopening {} with {}", path.display(), spec.id);
        let active = self.active;
        self.push_tab(Some(path), String::new(), spec, text, window, cx);
        let Some(tab) = self.tabs.pop() else { return };
        // Dropping the old tab drops its editor and chat.
        drop(std::mem::replace(&mut self.tabs[ix], tab));
        self.active = active;
        if let Some(active) = active {
            self.activate(active, window, cx);
        }
    }

    /// The card in place of the editor for a file only catalog extension `id` opens.
    pub(super) fn render_install_card(
        &self,
        ix: usize,
        id: &str,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[ix];
        let file = tab.path.as_deref().map(file_name).unwrap_or_default();
        let entry = ExtensionHost::catalog(cx).and_then(|c| c.get(id).cloned());
        let Some(entry) = entry else {
            return div().size_full().bg(t.bg_editor).into_any_element();
        };
        let status = ExtensionHost::install_status(id, cx);
        let installing = status == Some(InstallStatus::Installing);
        let error = match &status {
            Some(InstallStatus::Failed(message)) => Some(message.clone()),
            _ => None,
        };
        let id = id.to_string();
        let label = match (&error, installing) {
            (_, true) => "Installing…",
            (Some(_), false) => "Retry",
            (None, false) => "Install",
        };
        let install =
            primary_button("install-extension", label, installing, t).when(!installing, |this| {
                this.on_click(cx.listener(move |_, _, _, cx| {
                    // The task lives in the host; the tab follows through `extensions_changed`.
                    drop(ExtensionHost::install(&id, cx));
                    cx.notify();
                }))
            });
        div()
            .size_full()
            .bg(t.bg_editor)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .child(div().text_size(px(13.)).text_color(t.text_2).child(format!(
                "No editor for {file} is installed. {} opens it.",
                entry.name
            )))
            .child(
                div()
                    .id("install-card")
                    .debug_selector(|| "install-card".into())
                    .w(px(440.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_strong)
                    .rounded(px(8.))
                    .child(card_header(&entry, install, t, cx))
                    .when(!entry.description.is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .text_color(t.text)
                                .child(entry.description.clone()),
                        )
                    })
                    .child(facts(&entry, t))
                    .children(error.map(|message| {
                        div()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(t.danger)
                            .child(message)
                    })),
            )
            .into_any_element()
    }

    /// The card for a file no editor opens. When the catalog could not be loaded and none is
    /// loaded, it says so under the text and offers Retry, so the person can tell "no extension
    /// opens this" from "Margin could not look".
    pub(super) fn render_no_editor(
        &self,
        ix: usize,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = &self.tabs[ix];
        let path = tab.path.clone().unwrap_or_default();
        let detail = tab
            .path
            .as_deref()
            .and_then(|path| ExtensionHost::file_types(cx).no_editor_detail(path));
        let (checking, error) = ExtensionHost::catalog_state(cx);
        let error = error.filter(|_| ExtensionHost::catalog(cx).is_none());
        let extra = error.map(|message| {
            div()
                .mt(px(10.))
                .max_w(px(440.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(t.danger)
                        .child(message),
                )
                .child(
                    primary_button("retry-catalog", "Retry", checking, t)
                        .debug_selector(|| "retry-catalog-card".into())
                        .when(!checking, |this| {
                            this.on_click(cx.listener(|_, _, _, cx| {
                                ExtensionHost::check_catalog(cx);
                                cx.notify();
                            }))
                        }),
                )
                .into_any_element()
        });
        crate::preview::no_editor_card_with(&path, detail, extra, t).into_any_element()
    }

    /// A media view, with the "Edit with" bar above it when a catalog extension that is not
    /// installed edits the file. Install runs the same flow as the install card, and the tab
    /// reopens in the editor once it is installed.
    pub(super) fn render_preview(
        &self,
        ix: usize,
        preview: Entity<MediaView>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = self.tabs[ix]
            .path
            .as_deref()
            .and_then(|path| ExtensionHost::catalog_entry_for(path, cx));
        let Some(entry) = entry else {
            return preview.into_any_element();
        };
        let status = ExtensionHost::install_status(&entry.id, cx);
        let installing = status == Some(InstallStatus::Installing);
        let error = match &status {
            Some(InstallStatus::Failed(message)) => Some(message.clone()),
            _ => None,
        };
        let label = match (&error, installing) {
            (_, true) => "Installing…",
            (Some(_), false) => "Retry",
            (None, false) => "Install",
        };
        let id = entry.id.clone();
        let install = primary_button("edit-with-install", label, installing, t)
            .h(px(22.))
            .px(px(8.))
            .text_size(px(12.))
            .when(!installing, |this| {
                this.on_click(cx.listener(move |_, _, _, cx| {
                    // The task lives in the host; the tab follows through `extensions_changed`.
                    drop(ExtensionHost::install(&id, cx));
                    cx.notify();
                }))
            });
        let first = entry.extensions().into_iter().next().unwrap_or_default();
        let badge = icons::badge_for(Path::new(&format!("x.{first}")), cx);
        let bar = div()
            .id("edit-with-bar")
            .h(px(34.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(10.))
            .bg(t.bg_panel)
            .border_b_1()
            .border_color(t.border)
            .text_size(px(12.5))
            .child(
                div()
                    .size(px(16.))
                    .flex_none()
                    .rounded(px(4.))
                    .bg(badge.color)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(8.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(gpui::white())
                    .child(badge.letter),
            )
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .child(format!("Edit with {}", entry.name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if error.is_some() { t.danger } else { t.text_2 })
                    .child(error.unwrap_or_else(|| entry.description.clone())),
            )
            .child(install);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .child(div().flex_1().min_h_0().child(preview))
            .into_any_element()
    }

    /// "Remove extension…": asks which installed extension to remove, then removes it.
    pub(super) fn prompt_remove_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let installed = ExtensionHost::installed(cx);
        if installed.is_empty() {
            drop(crate::alert::prompt(
                window,
                PromptLevel::Info,
                "No extensions are installed.",
                Some(
                    "Extensions from the development folder (MARGIN_EXTENSIONS_DIR) can't be removed here.",
                ),
                &["OK"],
                cx,
            ));
            return;
        }
        let mut answers: Vec<String> = installed
            .iter()
            .map(|ext| format!("{} {}", ext.name, ext.version))
            .collect();
        answers.push("Cancel".into());
        let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
        let rx = crate::alert::prompt(
            window,
            PromptLevel::Info,
            "Remove which extension?",
            Some("Its files show the install card again, and its files on disk stay as they are."),
            &answers,
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = rx.await else { return };
            let Some(ext) = installed.get(choice) else {
                return;
            };
            let id = ext.id.clone();
            this.update_in(cx, |this, window, cx| {
                this.remove_extension(&id, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Removes the installed extension `id`, unless one of its tabs has unsaved changes. The
    /// capture steps call this directly, as the alert can't be driven from there.
    pub fn remove_extension(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = self.try_remove_extension(id, window, cx) {
            let detail = format!("{err:#}");
            drop(crate::alert::prompt(
                window,
                PromptLevel::Warning,
                "Margin can't remove the extension.",
                Some(&detail),
                &["OK"],
                cx,
            ));
        }
    }

    /// Settings › Extensions asked to remove `id`. When open tabs use it and the person has
    /// not confirmed yet, the dialog asks first; a failure shows in the extension's row.
    pub(super) fn remove_extension_from_settings(
        &mut self,
        id: &str,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.settings_dialog.clone() else {
            return;
        };
        let tabs = self.tabs_using_extension(id, cx);
        if !confirmed && !tabs.is_empty() {
            dialog.update(cx, |dialog, cx| dialog.ask_remove(id, tabs, cx));
            return;
        }
        if let Err(err) = self.try_remove_extension(id, window, cx) {
            let message = format!("{err:#}");
            dialog.update(cx, |dialog, cx| dialog.remove_failed(id, message, cx));
        }
    }

    /// Removes the installed extension `id` and brings its tabs back to the install card,
    /// unless one of them has unsaved changes, a save waiting or an agent turn running.
    pub fn try_remove_extension(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let busy: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| match &tab.editor {
                TabEditor::Extension(view) => view.read(cx).editor().extension == id,
                _ => false,
            })
            .filter(|tab| {
                tab.is_dirty(cx) || !tab.pending_saves.is_empty() || tab.chat.read(cx).is_running()
            })
            .map(|tab| tab.name())
            .collect();
        let result = if busy.is_empty() {
            ExtensionHost::remove(id, cx)
        } else {
            Err(anyhow::anyhow!(
                "{} has unsaved changes or an agent turn running. Save it, or wait for the turn \
                 to end, and try again.",
                busy.join(", ")
            ))
        };
        if let Err(err) = &result {
            log::warn!("cannot remove {id}: {err:#}");
            return result;
        }
        // The observer runs after this update; bring the tabs along now so callers see them.
        self.extensions_changed(window, cx);
        Ok(())
    }
}

fn card_header(
    entry: &CatalogEntry,
    install: impl IntoElement,
    t: &Tokens,
    cx: &App,
) -> impl IntoElement {
    let first = entry.extensions().into_iter().next().unwrap_or_default();
    let badge = icons::badge_for(Path::new(&format!("x.{first}")), cx);
    let size = entry.archive().and_then(|a| a.size).map(human_size);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .size(px(44.))
                .flex_none()
                .rounded(px(8.))
                .bg(badge.color)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(gpui::white())
                .child(badge.letter),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(entry.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(t.text_2)
                        .child(match size {
                            Some(size) => format!("v{} · {size}", entry.version),
                            None => format!("v{}", entry.version),
                        }),
                ),
        )
        .child(install)
}

/// "Opens" with the file types as chips.
fn facts(entry: &CatalogEntry, t: &Tokens) -> impl IntoElement {
    let chips = entry.extensions().into_iter().enumerate().map(|(ix, ext)| {
        div()
            .debug_selector(|| format!("install-chip-{ix}"))
            .px(px(5.))
            .rounded(px(4.))
            .bg(t.fill)
            .font_family(t.mono_font.clone())
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(t.text)
            .child(format!(".{ext}"))
    });
    div()
        .debug_selector(|| "install-facts".into())
        .flex()
        .flex_row()
        .items_start()
        .gap(px(6.))
        .text_size(px(12.))
        .child(
            div()
                .debug_selector(|| "install-opens-label".into())
                .flex_none()
                .w(px(56.))
                .line_height(px(16.))
                .text_color(t.text_2)
                .child("Opens"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_x(px(6.))
                .gap_y(px(4.))
                .children(chips),
        )
}

fn primary_button(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    let accent = t.accent;
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(accent)
        .text_color(gpui::white())
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .child(label)
        .when(disabled, |this| this.opacity(0.6))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(move |s| s.bg(accent.opacity(0.85)))
        })
}
