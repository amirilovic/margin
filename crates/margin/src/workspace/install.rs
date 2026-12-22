//! Extensions installed on demand: the install card a tab shows when only a catalog extension
//! opens its file, the tabs following installs and removals, and "Remove extension…".

use std::path::Path;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    PromptLevel, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};

use super::{MarginWindow, TabEditor, file_name, read_head};
use crate::editors::EditorKind;
use crate::extensions::catalog::{CatalogEntry, human_size};
use crate::extensions::{ExtensionHost, InstallStatus};
use crate::icons;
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
            crate::editors::EditorRegistry::builtin().with_extensions(&ExtensionHost::editors(cx));
        let stale: Vec<usize> = (0..self.tabs.len())
            .filter(|ix| self.tab_is_stale(*ix, cx))
            .collect();
        for ix in stale {
            self.reopen_tab(ix, window, cx);
        }
        cx.notify();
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
            TabEditor::Unsupported => {
                let spec = self.resolve(path, read_head(path).ok().as_deref(), cx);
                spec.kind != EditorKind::Unsupported
            }
        }
    }

    /// Opens the tab's file again in the same place, with the editor it gets now, and a new
    /// chat for it. The tab that was active stays active.
    fn reopen_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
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
                    .w(px(440.))
                    .p(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_strong)
                    .rounded(px(8.))
                    .child(card_header(&entry, install, t))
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

    /// "Remove extension…": asks which installed extension to remove, then removes it.
    pub(super) fn prompt_remove_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let installed = ExtensionHost::installed(cx);
        if installed.is_empty() {
            drop(window.prompt(
                PromptLevel::Info,
                "No extensions are installed.",
                Some("Extensions from the development folder (MARGIN_EXTENSIONS_DIR) can't be removed here."),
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
        let rx = window.prompt(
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
        let dirty: Vec<String> = self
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
        let result = if dirty.is_empty() {
            ExtensionHost::remove(id, cx)
        } else {
            Err(anyhow::anyhow!(
                "{} has unsaved changes or an agent turn running. Save it, or wait for the turn \
                 to end, and try again.",
                dirty.join(", ")
            ))
        };
        if let Err(err) = result {
            log::warn!("cannot remove {id}: {err:#}");
            let detail = format!("{err:#}");
            drop(window.prompt(
                PromptLevel::Warning,
                "Margin can't remove the extension.",
                Some(&detail),
                &["OK"],
                cx,
            ));
            return;
        }
        // The observer runs after this update; bring the tabs along now so callers see them.
        self.extensions_changed(window, cx);
    }
}

fn card_header(entry: &CatalogEntry, install: impl IntoElement, t: &Tokens) -> impl IntoElement {
    let first = entry.extensions().into_iter().next().unwrap_or_default();
    let badge = icons::badge_for(Path::new(&format!("x.{first}")));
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
    let chips = entry.extensions().into_iter().map(|ext| {
        div()
            .px(px(5.))
            .rounded(px(4.))
            .bg(t.fill)
            .font_family(t.mono_font.clone())
            .text_size(px(12.))
            .text_color(t.text)
            .child(format!(".{ext}"))
    });
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .child(div().w(px(56.)).text_color(t.text_2).child("Opens"))
        .children(chips)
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
