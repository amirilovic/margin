//! Settings › Extensions: every extension in the catalog, with Install, Update and Remove, the
//! built-in editors, and which editor opens a file type that more than one can open.
//!
//! The rows come from [`ExtensionHost`]: what is installed, what the catalog lists, and the
//! installs running. Removing an extension that open tabs use goes through the window, which
//! knows the tabs: the dialog emits [`SettingsDialogEvent::RemoveExtension`], and the window
//! either removes it or asks back with [`SettingsDialog::ask_remove`].

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::{
    SettingsDialog, SettingsDialogEvent, dropdown_button, error_box, hint, primary_button,
    secondary_button,
};
use crate::editors::{EditorKind, EditorRegistry, TextKind};
use crate::extensions::catalog::human_size;
use crate::extensions::{ExtensionHost, InstallStatus};
use crate::icons;
use crate::settings;
use crate::theme::{self, Tokens};

/// The section's own state in the dialog.
#[derive(Default)]
pub struct ExtensionsState {
    /// The remove prompt, while it is open.
    remove: Option<RemovePrompt>,
    /// Why the last remove failed, by extension id.
    errors: BTreeMap<String, String>,
    /// Redraws the rows while a download runs.
    _poll: Option<Task<()>>,
}

/// "Remove WordCraft?": the extension and the tabs that show files in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovePrompt {
    pub id: String,
    pub name: String,
    pub tabs: Vec<String>,
}

/// One extension row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionRow {
    pub id: String,
    pub name: String,
    /// The installed version, or the catalog's for one not installed.
    pub version: String,
    /// File extensions it opens, without the dot.
    pub types: Vec<String>,
    /// Bytes on disk when installed, the download's size when not.
    pub size: Option<u64>,
    pub installed: bool,
    /// From the development folder (`MARGIN_EXTENSIONS_DIR`): it can't be changed here.
    pub dev: bool,
    /// The catalog's newer version, when there is one.
    pub update: Option<String>,
    /// A default extension: it ships in the app, so Remove is not offered.
    pub included: bool,
    /// An editor still built into the core, listed until it moves to an extension. It has no
    /// actions.
    pub core: bool,
    /// Why the newer version in the support folder did not load, when the version in the app
    /// runs instead.
    pub error: Option<String>,
}

/// One editor that can open a file type, for "Opens with".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpensWithChoice {
    /// The editor id saved in `opens_with`.
    pub editor: String,
    pub label: String,
}

/// A file type more than one editor opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpensWithRow {
    /// Lowercase, without the dot.
    pub ext: String,
    pub choices: Vec<OpensWithChoice>,
    /// The editor that opens the type now: the saved choice, or the default.
    pub current: String,
}

/// Every extension, installed, included and from the catalog, sorted by name ignoring case.
pub fn extension_rows(cx: &App) -> Vec<ExtensionRow> {
    let catalog = ExtensionHost::catalog(cx);
    let editors = ExtensionHost::loaded_editors(cx);
    let types_of = |id: &str| -> Vec<String> {
        let mut types: Vec<String> = Vec::new();
        for editor in editors.iter().filter(|e| e.extension == id) {
            for ext in &editor.extensions {
                if !types.contains(ext) {
                    types.push(ext.clone());
                }
            }
        }
        if types.is_empty()
            && let Some(entry) = catalog.as_ref().and_then(|c| c.get(id))
        {
            types = entry.extensions();
        }
        types
    };
    let mut rows: Vec<ExtensionRow> = Vec::new();
    for ext in ExtensionHost::installed(cx) {
        let update = catalog
            .as_ref()
            .and_then(|c| c.get(&ext.id))
            .filter(|entry| crate::extensions::catalog::is_newer(&entry.version, &ext.version))
            .map(|entry| entry.version.clone());
        rows.push(ExtensionRow {
            types: types_of(&ext.id),
            dev: ExtensionHost::is_dev(&ext.id, cx),
            error: ExtensionHost::load_error(&ext.id, cx),
            id: ext.id,
            name: ext.name,
            version: ext.version,
            size: Some(ext.size),
            installed: true,
            update,
            included: ext.bundled,
            core: false,
        });
    }
    // Extensions from the development folder, which are not installed but run.
    let mut dev_ids: Vec<String> = editors
        .iter()
        .filter(|e| ExtensionHost::is_dev(&e.extension, cx))
        .map(|e| e.extension.clone())
        .collect();
    dev_ids.dedup();
    for id in dev_ids {
        if rows.iter().any(|r| r.id == id) {
            continue;
        }
        let entry = catalog.as_ref().and_then(|c| c.get(&id));
        rows.push(ExtensionRow {
            name: entry.map_or_else(|| id.clone(), |e| e.name.clone()),
            version: String::new(),
            types: types_of(&id),
            size: None,
            installed: true,
            dev: true,
            update: None,
            included: false,
            core: false,
            error: None,
            id,
        });
    }
    // The editors built into the core, listed as included.
    for (id, name, types) in core_editors() {
        if rows.iter().any(|r| r.id == id) || ExtensionHost::has_extension(id, cx) {
            continue;
        }
        rows.push(ExtensionRow {
            id: id.to_string(),
            name: name.to_string(),
            version: String::new(),
            types,
            size: None,
            installed: true,
            dev: false,
            update: None,
            included: true,
            core: true,
            error: None,
        });
    }
    if let Some(catalog) = &catalog {
        for entry in &catalog.extensions {
            if rows.iter().any(|r| r.id == entry.id) {
                continue;
            }
            rows.push(ExtensionRow {
                id: entry.id.clone(),
                name: entry.name.clone(),
                version: entry.version.clone(),
                types: entry.extensions(),
                size: entry.archive().and_then(|a| a.size),
                installed: false,
                dev: false,
                update: None,
                included: false,
                core: false,
                error: None,
            });
        }
    }
    sort_rows(&mut rows);
    rows
}

/// The version shown next to a name: the version, "old → new" when an update is available, or
/// nothing when the version is empty.
fn version_text(row: &ExtensionRow) -> String {
    match (&row.update, row.version.is_empty()) {
        (_, true) => String::new(),
        (Some(new), false) => format!("{} → {new}", row.version),
        (None, false) => row.version.clone(),
    }
}

/// Sorts rows by name ignoring case. The sort is stable, so equal names keep their order.
fn sort_rows(rows: &mut [ExtensionRow]) {
    rows.sort_by_cached_key(|r| r.name.to_lowercase());
}

/// The editors built into the core: id, name and the file types. Plain text stays, as the
/// core's fallback for any text file. Every other editor is an extension, and its row comes
/// from its manifest like any extension's.
fn core_editors() -> Vec<(&'static str, &'static str, Vec<String>)> {
    vec![("plain", "Plain text", vec!["txt".to_string()])]
}

/// The file types more than one editor opens, with the editors that can and the one that does
/// now. Built-in editors, the media preview and loaded extension editors count.
pub fn opens_with_rows(cx: &App) -> Vec<OpensWithRow> {
    let host_editors = ExtensionHost::editors(cx);
    let registry = EditorRegistry::builtin().with_extensions(&host_editors);
    let names: BTreeMap<String, String> = ExtensionHost::installed(cx)
        .into_iter()
        .map(|i| (i.id, i.name))
        .chain(
            ExtensionHost::catalog(cx)
                .map(|c| {
                    c.extensions
                        .iter()
                        .map(|e| (e.id.clone(), e.name.clone()))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
        )
        .collect();
    let mut by_type: BTreeMap<String, Vec<OpensWithChoice>> = BTreeMap::new();
    let mut add = |ext: &str, editor: &str, label: String| {
        let choices = by_type.entry(ext.to_string()).or_default();
        if !choices.iter().any(|c| c.editor == editor) {
            choices.push(OpensWithChoice {
                editor: editor.to_string(),
                label,
            });
        }
    };
    for (id, exts, kind) in registry.claims() {
        let label = match kind {
            EditorKind::Text(TextKind::Markdown) => "Markdown".to_string(),
            EditorKind::Text(TextKind::Html) => "HTML".to_string(),
            EditorKind::Text(_) => "Code".to_string(),
            EditorKind::Extension(index) => match ExtensionHost::editor(index, cx) {
                Some(editor) => names
                    .get(&editor.extension)
                    .cloned()
                    .unwrap_or_else(|| editor.label.clone()),
                None => continue,
            },
            // The media preview is an extension editor like the others, with its manifest's name.
            EditorKind::Preview(_) => {
                match host_editors.iter().find(|(_, e)| e.id == id.as_ref()) {
                    Some((_, editor)) => names
                        .get(&editor.extension)
                        .cloned()
                        .unwrap_or_else(|| editor.label.clone()),
                    None => continue,
                }
            }
            _ => continue,
        };
        for ext in exts {
            add(&ext, &id, label.clone());
        }
    }
    let saved = settings::get(cx);
    by_type
        .into_iter()
        .filter(|(_, choices)| choices.len() > 1)
        .map(|(ext, choices)| {
            let path = format!("file.{ext}");
            let default = registry
                .default_editor_id(Path::new(&path))
                .map_or_else(String::new, |id| id.to_string());
            let current = saved
                .opens_with(&ext)
                .and_then(|chosen| {
                    choices
                        .iter()
                        .find(|c| crate::editors::same_editor(&c.editor, chosen))
                        .map(|c| c.editor.clone())
                })
                .unwrap_or(default);
            OpensWithRow {
                ext,
                choices,
                current,
            }
        })
        .collect()
}

/// "Downloading 12 of 58 MB".
pub fn progress_label(done: u64, total: Option<u64>) -> String {
    let mb = |b: u64| b as f64 / 1_000_000.0;
    match total {
        Some(total) if done >= total => "Installing…".to_string(),
        Some(total) if total >= 1_000_000 => {
            format!("Downloading {:.0} of {:.0} MB", mb(done), mb(total))
        }
        Some(total) => format!(
            "Downloading {} of {} KB",
            done.div_ceil(1000),
            total.div_ceil(1000)
        ),
        None => format!("Downloading {}", human_size(done)),
    }
}

impl SettingsDialog {
    /// Redraws when the extensions or the catalog change, and reads the catalog again, so the
    /// section shows updates published since Margin started.
    pub(super) fn watch_extensions(cx: &mut Context<Self>) {
        cx.observe_global::<ExtensionHost>(|_, cx| cx.notify())
            .detach();
        ExtensionHost::check_catalog(cx);
    }

    /// Installs catalog extension `id`, or updates it to the catalog's version when it is
    /// installed. The row shows progress until it ends.
    pub fn install_extension(&mut self, id: &str, cx: &mut Context<Self>) {
        self.extensions.errors.remove(id);
        ExtensionHost::clear_failure(id, cx);
        drop(ExtensionHost::install(id, cx));
        self.poll_progress(cx);
        cx.notify();
    }

    /// Updates every installed extension the catalog has a newer version of.
    pub fn update_all_extensions(&mut self, cx: &mut Context<Self>) {
        for (installed, _) in ExtensionHost::updates(cx) {
            if ExtensionHost::install_status(&installed.id, cx) != Some(InstallStatus::Installing) {
                self.install_extension(&installed.id, cx);
            }
        }
    }

    pub fn cancel_extension_install(&mut self, id: &str, cx: &mut Context<Self>) {
        ExtensionHost::cancel_install(id, cx);
        cx.notify();
    }

    /// Asks the window to remove extension `id`. It removes it at once when no tab uses it,
    /// and otherwise calls [`Self::ask_remove`].
    pub fn request_remove_extension(&mut self, id: &str, cx: &mut Context<Self>) {
        self.extensions.errors.remove(id);
        cx.emit(SettingsDialogEvent::RemoveExtension {
            id: id.to_string(),
            confirmed: false,
        });
    }

    /// Shows the remove prompt for extension `id`, which the tabs `tabs` use.
    pub fn ask_remove(&mut self, id: &str, tabs: Vec<String>, cx: &mut Context<Self>) {
        let name = extension_rows(cx)
            .into_iter()
            .find(|r| r.id == id)
            .map_or_else(|| id.to_string(), |r| r.name);
        self.extensions.remove = Some(RemovePrompt {
            id: id.to_string(),
            name,
            tabs,
        });
        cx.notify();
    }

    pub fn remove_prompt(&self) -> Option<&RemovePrompt> {
        self.extensions.remove.as_ref()
    }

    /// "Remove" in the prompt.
    pub fn confirm_remove(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.extensions.remove.take() {
            cx.emit(SettingsDialogEvent::RemoveExtension {
                id: prompt.id,
                confirmed: true,
            });
        }
        cx.notify();
    }

    pub(super) fn cancel_remove(&mut self, cx: &mut Context<Self>) -> bool {
        let open = self.extensions.remove.take().is_some();
        cx.notify();
        open
    }

    /// The window could not remove extension `id`; the row says why.
    pub fn remove_failed(&mut self, id: &str, message: String, cx: &mut Context<Self>) {
        self.extensions.errors.insert(id.to_string(), message);
        cx.notify();
    }

    /// Opens files of type `ext` with `editor` from now on.
    pub fn set_opens_with(&mut self, ext: &str, editor: &str, cx: &mut Context<Self>) {
        let (ext, editor) = (ext.to_ascii_lowercase(), editor.to_string());
        settings::update(cx, |s| {
            s.opens_with.insert(ext, editor);
        });
        cx.notify();
    }

    /// Redraws while any download runs, so the rows show its progress.
    fn poll_progress(&mut self, cx: &mut Context<Self>) {
        if self
            .extensions
            ._poll
            .as_ref()
            .is_some_and(|_| ExtensionHost::any_installing(cx))
        {
            return;
        }
        self.extensions._poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let Ok(running) = this.update(cx, |_, cx| {
                    cx.notify();
                    ExtensionHost::any_installing(cx)
                }) else {
                    return;
                };
                if !running {
                    return;
                }
            }
        }));
    }

    pub(super) fn render_extensions(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let rows = extension_rows(cx);
        let updates = rows.iter().filter(|r| r.update.is_some()).count();
        let (checking, catalog_error) = ExtensionHost::catalog_state(cx);
        let row_elements: Vec<AnyElement> = rows
            .into_iter()
            .enumerate()
            .map(|(ix, row)| self.render_extension_row(ix, row, t, cx))
            .collect();
        let empty = row_elements.is_empty();
        let opens_with = opens_with_rows(cx);
        let view = cx.entity().downgrade();
        let opens_with_rows: Vec<AnyElement> = opens_with
            .into_iter()
            .enumerate()
            .map(|(ix, row)| {
                let current_label: SharedString = row
                    .choices
                    .iter()
                    .find(|c| c.editor == row.current)
                    .map_or_else(|| row.current.clone(), |c| c.label.clone())
                    .into();
                let choices = row.choices.clone();
                let current = row.current.clone();
                let ext = row.ext.clone();
                let view = view.clone();
                let button = dropdown_button(("opens-with", ix), None, current_label, t)
                    .min_w(px(180.))
                    .dropdown_menu(move |mut menu, _, _| {
                        for choice in &choices {
                            let view = view.clone();
                            let ext = ext.clone();
                            let editor = choice.editor.clone();
                            menu = menu.item(
                                PopupMenuItem::new(choice.label.clone())
                                    .checked(choice.editor == current)
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |this, cx| {
                                            this.set_opens_with(&ext, &editor, cx)
                                        })
                                        .ok();
                                    }),
                            );
                        }
                        menu.min_w(px(180.))
                    });
                let badge = icons::badge_for(Path::new(&format!("x.{}", row.ext)), cx);
                div()
                    .id(("opens-with-row", ix))
                    .h(px(40.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(ix > 0, |this| this.border_t_1().border_color(t.border))
                    .child(type_tile(badge.letter, badge.color, 18.))
                    .child(
                        div()
                            .flex_1()
                            .font_family(t.mono_font.clone())
                            .text_size(px(12.))
                            .child(format!(".{}", row.ext)),
                    )
                    .child(button)
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .pt(px(6.))
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(hint(
                        "Editors for more file types. Margin checks for updates when Settings opens and once a day, and updates only when you ask.",
                        t,
                    )))
                    .when(checking, |this| {
                        this.child(div().text_size(px(12.)).text_color(t.text_3).child("Checking…"))
                    })
                    .when(updates > 0, |this| {
                        this.child(
                            primary_button("update-all", "Update all", true, t)
                                .h(px(22.))
                                .px(px(8.))
                                .text_size(px(12.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_all_extensions(cx)
                                })),
                        )
                    }),
            )
            .when_some(catalog_error, |this, error| {
                this.child(
                    div()
                        .pb(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().child(error_box(error, t)))
                        .when(!checking, |this| {
                            this.child(
                                primary_button("retry-catalog", "Retry", true, t)
                                    .debug_selector(|| "retry-catalog-settings".into())
                                    .h(px(22.))
                                    .px(px(8.))
                                    .text_size(px(12.))
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        ExtensionHost::check_catalog(cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
            .child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.bg_editor)
                    .overflow_hidden()
                    .when(empty, |this| {
                        this.child(
                            div()
                                .px(px(10.))
                                .py(px(12.))
                                .text_size(px(12.))
                                .text_color(t.text_2)
                                .child("The catalog lists no extensions for this Mac."),
                        )
                    })
                    .children(row_elements),
            )
            .when(!opens_with_rows.is_empty(), |this| {
                this.child(
                    div()
                        .pt(px(16.))
                        .pb(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_2)
                                .child("Opens with"),
                        )
                        .child(hint(
                            "More than one editor opens these types. New tabs open in the one chosen here.",
                            t,
                        )),
                )
                .child(
                    div()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.bg_editor)
                        .overflow_hidden()
                        .children(opens_with_rows),
                )
            })
            .into_any_element()
    }

    fn render_extension_row(
        &self,
        ix: usize,
        row: ExtensionRow,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let first = row.types.first().cloned().unwrap_or_default();
        let badge = icons::badge_for(Path::new(&format!("x.{first}")), cx);
        let status = ExtensionHost::install_status(&row.id, cx);
        let installing = status == Some(InstallStatus::Installing);
        let progress = ExtensionHost::install_progress(&row.id, cx);
        let error = match &status {
            Some(InstallStatus::Failed(message)) => Some(message.clone()),
            _ => self.extensions.errors.get(&row.id).cloned().or_else(|| {
                row.error.as_ref().map(|e| {
                    format!("The newer version did not load, so the included one runs: {e}")
                })
            }),
        };
        let types = row
            .types
            .iter()
            .map(|e| format!(".{e}"))
            .collect::<Vec<_>>()
            .join(" ");
        let detail = match (row.dev, row.installed, row.size) {
            (true, _, _) => format!("{types} · development folder"),
            (false, true, _) if row.core && row.id == "plain" => {
                format!("{types} and any other text file")
            }
            (false, true, _) if row.core => types,
            (false, true, Some(size)) => format!("{types} · {} on disk", human_size(size)),
            (false, false, Some(size)) => format!("{types} · {} download", human_size(size)),
            _ => types,
        };
        let mut actions: Vec<AnyElement> = Vec::new();
        if installing {
            let id = row.id.clone();
            actions.push(
                icon_button(
                    ("ext-cancel", ix),
                    crate::assets::CLOSE,
                    "Cancel".into(),
                    t.text_2,
                    t,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.cancel_extension_install(&id, cx)))
                .into_any_element(),
            );
        } else if !row.dev && !row.core {
            if !row.installed {
                let id = row.id.clone();
                let tip = if error.is_some() {
                    "Try the install again"
                } else {
                    "Install"
                };
                actions.push(
                    icon_button(
                        ("ext-install", ix),
                        crate::assets::DOWNLOAD,
                        tip.into(),
                        t.accent,
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.install_extension(&id, cx)))
                    .into_any_element(),
                );
            }
            if let Some(version) = &row.update {
                let id = row.id.clone();
                actions.push(
                    icon_button(
                        ("ext-update", ix),
                        crate::assets::UPDATE,
                        format!("Update to {version}").into(),
                        t.accent,
                        t,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.install_extension(&id, cx)))
                    .into_any_element(),
                );
            }
            if row.installed && !row.included {
                let id = row.id.clone();
                actions.push(
                    icon_button(
                        ("ext-remove", ix),
                        crate::assets::TRASH,
                        "Remove".into(),
                        t.danger,
                        t,
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.request_remove_extension(&id, cx)),
                    )
                    .into_any_element(),
                );
            }
        }
        let version = version_text(&row);
        div()
            .id(("ext-row", ix))
            .px(px(10.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .when(ix > 0, |this| this.border_t_1().border_color(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(type_tile(badge.letter, badge.color, 26.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(row.name.clone()),
                                    )
                                    .when(!version.is_empty(), |this| {
                                        this.child(
                                            div()
                                                .text_size(px(12.))
                                                .text_color(t.text_2)
                                                .child(version),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .line_height(px(16.))
                                    .text_color(t.text_2)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(detail),
                            ),
                    )
                    .child(div().flex().flex_none().gap(px(2.)).children(actions)),
            )
            .when_some(progress.filter(|_| installing), |this, (done, total)| {
                let fraction = total
                    .filter(|t| *t > 0)
                    .map(|total| (done as f32 / total as f32).clamp(0., 1.));
                this.child(
                    div()
                        .pl(px(36.))
                        .pr(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .id(("ext-progress", ix))
                                .h(px(3.))
                                .w_full()
                                .rounded(px(2.))
                                .bg(t.fill_strong)
                                .overflow_hidden()
                                .child(div().h_full().rounded(px(2.)).bg(t.accent).map(|this| {
                                    match fraction {
                                        Some(f) => this.w(gpui::relative(f)),
                                        None => this.w(px(40.)),
                                    }
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(t.text_2)
                                .child(progress_label(done, total)),
                        ),
                )
            })
            .when_some(error.filter(|_| !installing), |this, message| {
                this.child(
                    div()
                        .pl(px(36.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(t.danger)
                        .child(message),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_remove_sheet(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let prompt = self.extensions.remove.as_ref()?;
        let (files, after) = match prompt.tabs.len() {
            1 => (
                format!("{} is open in it.", prompt.tabs[0]),
                "Its tab stays open and shows the install card instead of the editor. The file on disk does not change.",
            ),
            _ => (
                format!("{} are open in it.", prompt.tabs.join(", ")),
                "Their tabs stay open and show the install card instead of the editor. The files on disk do not change.",
            ),
        };
        let card = div()
            .id("remove-sheet")
            .occlude()
            .w(px(420.))
            .p(px(20.))
            .pt(px(18.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(12.))
            .shadow(theme::popover_shadow(t))
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Remove {}?", prompt.name)),
            )
            .child(div().text_size(px(13.)).line_height(px(18.)).child(files))
            .child(hint(after, t))
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        secondary_button("remove-cancel", "Cancel", true, t).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.cancel_remove(cx);
                            },
                        )),
                    )
                    .child(
                        primary_button("remove-confirm", "Remove", true, t)
                            .bg(t.danger)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_remove(cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(if t.is_dark() { 0.30 } else { 0.12 }))
                .flex()
                .items_start()
                .justify_center()
                .pt(px(36.))
                .child(card)
                .into_any_element(),
        )
    }
}

/// A file-type tile: the badge letter on its colour.
fn type_tile(letter: impl Into<SharedString>, color: Hsla, size: f32) -> impl IntoElement {
    let letter: SharedString = letter.into();
    div()
        .size(px(size))
        .flex_none()
        .rounded(px(size / 4.5))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(size * 0.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(gpui::white())
        .child(letter)
}

/// A square button with an icon and a tooltip that can say more than a fixed string.
fn icon_button(
    id: (&'static str, usize),
    icon: &'static str,
    tip: SharedString,
    color: Hsla,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.fill))
        .child(gpui::svg().path(icon).size(px(15.)).text_color(color))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn progress_reads_plainly() {
        assert_eq!(
            progress_label(12_000_000, Some(58_000_000)),
            "Downloading 12 of 58 MB"
        );
        assert_eq!(progress_label(58_000_000, Some(58_000_000)), "Installing…");
        assert_eq!(progress_label(1_500, Some(9_000)), "Downloading 2 of 9 KB");
        assert_eq!(progress_label(4_800_000, None), "Downloading 4.8 MB");
    }

    #[test]
    fn core_editors_list_their_types() {
        let core = core_editors();
        let ids: Vec<&str> = core.iter().map(|c| c.0).collect();
        assert_eq!(ids, ["plain"]);
        assert_eq!(core[0].2, ["txt"]);
    }

    fn test_row(id: &str, name: &str, installed: bool, included: bool, core: bool) -> ExtensionRow {
        ExtensionRow {
            id: id.to_string(),
            name: name.to_string(),
            version: String::new(),
            types: Vec::new(),
            size: None,
            installed,
            dev: false,
            update: None,
            included,
            core,
            error: None,
        }
    }

    #[test]
    fn rows_sort_by_name_ignoring_case() {
        let mut rows = vec![
            test_row("wordcraft", "WordCraft", false, false, false),
            test_row("pdfcraft", "PdfCraft", true, false, false),
            test_row("deckcraft", "deckCraft", false, false, false),
            test_row("markdown", "Markdown", true, true, false),
            test_row("code", "Code", true, true, true),
        ];
        sort_rows(&mut rows);
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            ["code", "deckcraft", "markdown", "pdfcraft", "wordcraft"]
        );
    }

    #[test]
    fn row_keeps_its_place_when_installed_or_removed() {
        let position = |installed: bool, included: bool, core: bool| {
            let mut rows = vec![
                test_row("wordcraft", "WordCraft", false, false, false),
                test_row("pdfcraft", "PdfCraft", installed, included, core),
                test_row("deckcraft", "deckCraft", false, false, false),
                test_row("code", "Code", true, true, true),
            ];
            sort_rows(&mut rows);
            rows.iter().position(|r| r.id == "pdfcraft")
        };
        assert_eq!(position(true, false, false), Some(2));
        assert_eq!(position(false, false, false), position(true, false, false));
        assert_eq!(position(true, true, true), position(true, false, false));
    }

    #[test]
    fn version_text_shows_the_update() {
        let mut row = test_row("pdfcraft", "PdfCraft", true, false, false);
        assert_eq!(version_text(&row), "");
        row.version = "1.0.0".to_string();
        assert_eq!(version_text(&row), "1.0.0");
        row.update = Some("1.1.0".to_string());
        assert_eq!(version_text(&row), "1.0.0 → 1.1.0");
        row.version = String::new();
        assert_eq!(version_text(&row), "");
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[gpui::test]
    fn rows_for_the_default_extensions_list_the_types_the_core_rows_listed(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| crate::extensions::init_fixtures(&crate::extensions::BUNDLED_FIXTURES, cx));
        let rows = cx.update(|cx| extension_rows(cx));
        let types = |id: &str| {
            rows.iter()
                .find(|r| r.id == id)
                .map(|r| r.types.clone())
                .unwrap_or_default()
        };
        // What `core_editors` listed on main, row by row.
        assert_eq!(types("markdown"), strs(&["md", "markdown"]));
        assert_eq!(types("html"), strs(&["html", "htm"]));
        assert_eq!(
            types("code"),
            strs(&[
                "rs", "toml", "json", "jsonc", "js", "mjs", "cjs", "jsx", "ts", "mts", "cts",
                "tsx", "py", "pyi", "css", "sh", "bash", "zsh"
            ])
        );
        assert_eq!(
            types("media"),
            strs(&[
                "png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff", "ico", "svg", "heic",
                "heif", "mp4", "m4v", "mov", "m4a", "mp3", "aac", "wav", "aif", "aiff", "aifc",
                "flac", "caf"
            ])
        );
        assert_eq!(types("plain"), strs(&["txt"]));
        // One row each, and Plain text is the only row the core still makes.
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["code", "html", "markdown", "media", "plain"]);
        assert_eq!(
            rows.iter()
                .filter(|r| r.core)
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["plain"]
        );
        // The badge each row draws is its first type's.
        let badge = |id: &str| {
            let first = types(id).into_iter().next().unwrap();
            let b = cx.update(|cx| icons::badge_for(Path::new(&format!("x.{first}")), cx));
            b.letter.to_string()
        };
        assert_eq!(
            ["markdown", "html", "code", "media", "plain"].map(badge),
            ["M", "H", "R", "I", "T"]
        );
    }

    #[gpui::test]
    fn made_up_formats_get_rows_with_the_types_and_badges_of_their_manifests(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| crate::extensions::init_fixtures(&["zine", "webdoc"], cx));
        let rows = cx.update(|cx| extension_rows(cx));
        let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
        assert_eq!(row("zine").types, strs(&["zine"]));
        assert_eq!(row("webdoc").types, strs(&["webdoc"]));
        let letters: Vec<String> = ["a.zine", "a.webdoc"]
            .iter()
            .map(|name| {
                cx.update(|cx| icons::badge_for(Path::new(name), cx))
                    .letter
                    .to_string()
            })
            .collect();
        assert_eq!(letters, ["Z", "Wd"]);
    }

    #[gpui::test]
    fn rows_for_the_surface_extensions_come_from_their_manifests(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::extensions::init_fixtures(
                &["figcraft", "wordcraft", "gridcraft", "pdfcraft"],
                cx,
            )
        });
        let rows = cx.update(|cx| extension_rows(cx));
        let types = |id: &str| rows.iter().find(|r| r.id == id).unwrap().types.clone();
        assert_eq!(types("figcraft"), strs(&["figcraft", "jam", "fig"]));
        assert_eq!(types("gridcraft"), strs(&["xlsx", "csv"]));
        assert_eq!(types("pdfcraft"), strs(&["pdf"]));
        assert_eq!(types("wordcraft")[0], "docx");
    }

    #[gpui::test]
    fn the_media_preview_is_a_choice_under_its_manifest_name(cx: &mut gpui::TestAppContext) {
        let mut editors = crate::extensions::fixture_editors(&["media"]);
        editors.push(crate::extensions::manifest::FileEditor {
            id: "photocraft.editor".into(),
            extension: "photocraft".into(),
            label: "Photos".into(),
            extensions: vec!["png".into()],
            ..Default::default()
        });
        cx.update(|cx| ExtensionHost::init_with(editors, cx));
        let rows = cx.update(|cx| opens_with_rows(cx));
        // The preview opens 24 types, and only png has a second editor here.
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.ext, "png");
        let choice = |editor: &str| row.choices.iter().find(|c| c.editor == editor);
        assert_eq!(
            choice("media.viewer").map(|c| c.label.as_str()),
            Some("Media preview")
        );
        assert!(choice("photocraft.editor").is_some());
        assert_eq!(row.current, "photocraft.editor");
    }
}
