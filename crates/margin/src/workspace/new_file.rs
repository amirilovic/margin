//! The "+" after the last tab and ⌘N: a menu of every file type Margin can create. Choosing one
//! shows the Save panel, writes the new file (empty, or the extension's template) and opens it in
//! a tab of its own, so a tab is always a file on disk. Types of catalog extensions that are not
//! installed yet sit under "More"; choosing one installs the extension first.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Point, PromptLevel, SharedString, StatefulInteractiveElement,
    Styled, Window, anchored, deferred, div, prelude::FluentBuilder, px,
};

use super::{MarginWindow, absolute, file_name, write_atomically};
use crate::extensions::ExtensionHost;
use crate::icons;
use crate::theme::{self, TITLEBAR_HEIGHT, Tokens};

/// The submenu the built-in code languages sit in.
const CODE_GROUP: &str = "Code file";

/// The submenu with the types of catalog extensions that are not installed.
pub const MORE_GROUP: &str = "More";

/// One file type the menu offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFileType {
    pub label: SharedString,
    /// Lowercase, without the dot.
    pub extension: String,
    /// The file a new one is a copy of; `None` starts it empty.
    pub template: Option<PathBuf>,
    /// The submenu it is in, if any.
    pub group: Option<&'static str>,
    /// The catalog extension to install before the file can be made, by id.
    pub install: Option<String>,
}

impl NewFileType {
    fn builtin(label: &'static str, extension: &str, group: Option<&'static str>) -> Self {
        Self {
            label: label.into(),
            extension: extension.into(),
            template: None,
            group,
            install: None,
        }
    }

    /// The bytes a new file of this type starts with.
    fn initial_bytes(&self) -> Result<Vec<u8>> {
        match &self.template {
            Some(template) => std::fs::read(template)
                .with_context(|| format!("reading the template {}", template.display())),
            None => Ok(Vec::new()),
        }
    }
}

/// Every type the menu offers, in its order: the built-in ones, each loaded extension's `create`
/// entries, then under "More" those of catalog extensions not installed yet.
pub fn new_file_types(cx: &App) -> Vec<NewFileType> {
    let code = Some(CODE_GROUP);
    let mut types = vec![
        NewFileType::builtin("Markdown", "md", None),
        NewFileType::builtin("Plain text", "txt", None),
        NewFileType::builtin("Rust", "rs", code),
        NewFileType::builtin("TOML", "toml", code),
        NewFileType::builtin("JSON", "json", code),
        NewFileType::builtin("JavaScript", "js", code),
        NewFileType::builtin("TypeScript", "ts", code),
        NewFileType::builtin("Python", "py", code),
        NewFileType::builtin("Shell", "sh", code),
    ];
    for (_, editor) in ExtensionHost::editors(cx) {
        for entry in &editor.create {
            types.push(NewFileType {
                label: entry.label.clone().into(),
                extension: entry.extension.clone(),
                template: entry.template.clone(),
                group: None,
                install: None,
            });
        }
    }
    for extension in ExtensionHost::not_installed(cx) {
        for entry in &extension.create {
            types.push(NewFileType {
                label: entry.label.clone().into(),
                extension: entry.extension.trim_start_matches('.').to_ascii_lowercase(),
                template: None,
                group: Some(MORE_GROUP),
                install: Some(extension.id.clone()),
            });
        }
    }
    types
}

/// The open menu.
#[derive(Default)]
pub(super) struct NewFileMenu {
    /// The submenu that is open: "Code file" or "More".
    open_group: Option<&'static str>,
}

impl MarginWindow {
    /// ⌘N, the File menu and the "+" button: open the menu, or close it when it is open.
    pub(super) fn toggle_new_file_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_file_menu.is_some() {
            self.close_new_file_menu(window, cx);
        } else {
            self.new_file_menu = Some(NewFileMenu::default());
            self.new_file_focus.focus(window, cx);
            cx.notify();
        }
    }

    pub fn new_file_menu_open(&self) -> bool {
        self.new_file_menu.is_some()
    }

    /// Opens the "Code file" submenu of the open menu, as hovering its row does.
    pub fn open_code_submenu(&mut self, cx: &mut Context<Self>) {
        self.open_submenu(CODE_GROUP, cx);
    }

    /// Opens the "More" submenu of the open menu, as hovering its row does.
    pub fn open_more_submenu(&mut self, cx: &mut Context<Self>) {
        self.open_submenu(MORE_GROUP, cx);
    }

    fn open_submenu(&mut self, group: &'static str, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.new_file_menu {
            menu.open_group = Some(group);
            cx.notify();
        }
    }

    fn close_new_file_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_file_menu = None;
        match self.active.and_then(|ix| self.tabs[ix].focus_handle(cx)) {
            Some(handle) => handle.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    /// The person chose `kind`: ask where to put it with the Save panel.
    pub(super) fn choose_new_file_type(
        &mut self,
        kind: NewFileType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_new_file_menu(window, cx);
        if kind.install.is_some() {
            self.install_for_new_file(kind, window, cx, |this, kind, window, cx| {
                this.choose_new_file_type(kind, window, cx)
            });
            return;
        }
        let directory = self
            .active
            .and_then(|ix| self.tabs[ix].path.as_ref())
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents")))
            .unwrap_or_else(|| PathBuf::from("/"));
        let name = format!("Untitled.{}", kind.extension);
        let rx = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let chosen = match rx.await {
                Ok(Ok(path)) => path,
                _ => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.new_file_chosen(&kind, chosen, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// The Save panel answered: `None` when it was cancelled, which creates nothing. Otherwise
    /// the file is written and opened in a new tab. The capture steps call this directly.
    pub fn new_file_chosen(
        &mut self,
        kind: &NewFileType,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = path else { return };
        if kind.install.is_some() {
            self.install_for_new_file(kind.clone(), window, cx, move |this, kind, window, cx| {
                this.new_file_chosen(&kind, Some(path), window, cx)
            });
            return;
        }
        if let Err(err) = self.create_file(kind, &path, window, cx) {
            log::warn!("cannot create {}: {err:#}", path.display());
            let message = format!("Margin can't create {}.", file_name(&path));
            let detail = format!("{err:#}");
            drop(window.prompt(PromptLevel::Warning, &message, Some(&detail), &["OK"], cx));
        }
    }

    /// Installs the extension `kind` comes from, then calls `then` with the installed
    /// extension's own entry for the type. A failure shows in an alert.
    fn install_for_new_file(
        &mut self,
        kind: NewFileType,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, NewFileType, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(id) = kind.install.clone() else {
            then(self, kind, window, cx);
            return;
        };
        let name = ExtensionHost::catalog(cx)
            .and_then(|c| c.get(&id).map(|e| e.name.clone()))
            .unwrap_or_else(|| id.clone());
        self.installing_for_new_file = Some(name.clone());
        cx.notify();
        let task = ExtensionHost::install(&id, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.installing_for_new_file = None;
                cx.notify();
                let installed = result.map(|()| {
                    new_file_types(cx).into_iter().find(|k| {
                        k.install.is_none()
                            && k.label == kind.label
                            && k.extension == kind.extension
                    })
                });
                let (message, detail) = match installed {
                    Ok(Some(kind)) => return then(this, kind, window, cx),
                    Ok(None) => (
                        format!(
                            "{name} is installed, but it doesn't create {} files.",
                            kind.label
                        ),
                        None,
                    ),
                    Err(err) => (format!("Margin can't install {name}."), Some(err)),
                };
                drop(window.prompt(
                    PromptLevel::Warning,
                    &message,
                    detail.as_deref(),
                    &["OK"],
                    cx,
                ));
            })
            .ok();
        })
        .detach();
    }

    fn create_file(
        &mut self,
        kind: &NewFileType,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let chosen = absolute(path)?;
        // A name typed without the type's extension gets it ("plan" or "plan.v2" becomes
        // "plan.figcraft" or "plan.v2.figcraft"). The Save panel asked about replacing only the
        // name as typed, so a file at the new name is never replaced.
        let has_extension = chosen
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(&kind.extension));
        let path = if has_extension {
            chosen
        } else {
            let mut name = chosen.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".{}", kind.extension));
            let path = chosen.with_file_name(name);
            if path.exists() {
                anyhow::bail!("{} already exists. Choose another name.", file_name(&path));
            }
            path
        };
        if self.tab_for_path(&path).is_some() {
            anyhow::bail!(
                "{} is open in a tab. Close it first, or choose another name.",
                file_name(&path)
            );
        }
        let bytes = kind.initial_bytes()?;
        write_atomically(&path, &bytes).with_context(|| format!("writing {}", path.display()))?;
        self.open_path(&path, window, cx)
    }

    /// The "+" button after the last tab, with the menu under it while it is open.
    pub(super) fn render_new_file_button(
        &mut self,
        t: &Tokens,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill_strong = t.fill_strong;
        let open = self.new_file_menu.is_some();
        let _ = window;
        let menu = self.new_file_menu_at(TITLEBAR_HEIGHT, t, cx);
        div()
            .id("new-file")
            .relative()
            .flex_none()
            .h_full()
            .px(px(6.))
            .flex()
            .items_center()
            .child(
                div()
                    .id("new-file-button")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(16.))
                    .text_color(t.text_2)
                    .when(open, |this| this.bg(fill_strong))
                    .hover(move |s| s.bg(fill_strong))
                    .child("+")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.press_new_file(event, window, cx)
                        }),
                    ),
            )
            .children(menu)
            .children(self.installing_for_new_file.as_ref().map(|name| {
                div()
                    .ml(px(4.))
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .child(format!("Installing {name}…"))
            }))
            .into_any_element()
    }

    /// A press on "+" or the first-launch screen's New file entry.
    pub(super) fn press_new_file(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        // The press that just closed the menu from outside does not open it again.
        if self.new_file_closed_at.take() == Some(event.position) {
            return;
        }
        self.toggle_new_file_menu(window, cx);
    }

    /// The open menu, `top` below the top of the element it is a child of.
    pub(super) fn new_file_menu_at(
        &self,
        top: gpui::Pixels,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open_group = self.new_file_menu.as_ref()?.open_group;
        Some(self.render_new_file_menu(open_group, top, t, cx))
    }

    fn render_new_file_menu(
        &self,
        open_group: Option<&'static str>,
        top: gpui::Pixels,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let types = new_file_types(cx);
        let group = |name: &str| -> Vec<NewFileType> {
            types
                .iter()
                .filter(|k| k.group == Some(name))
                .cloned()
                .collect()
        };
        let code = group(CODE_GROUP);
        let more = group(MORE_GROUP);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (ix, kind) in types.iter().enumerate() {
            if kind.group.is_some() {
                continue;
            }
            // The code languages come after Plain text, as one row with a submenu.
            if ix > 0 && types[ix - 1].group == Some(CODE_GROUP) {
                rows.push(separator(t));
            }
            rows.push(self.type_row(ix, kind, t, cx));
            if kind.extension == "txt" && !code.is_empty() {
                rows.push(self.group_row(CODE_GROUP, open_group, &code, 100, t, cx));
            }
        }
        // Types of extensions that are not installed yet come last, under "More".
        if !more.is_empty() {
            rows.push(separator(t));
            rows.push(self.group_row(MORE_GROUP, open_group, &more, 200, t, cx));
        }
        // Last, opening an existing file, as File › Open does.
        rows.push(separator(t));
        rows.push(self.open_file_row(t, cx));
        let panel = menu_panel("new-file-menu", t)
            .track_focus(&self.new_file_focus)
            .key_context("NewFileMenu")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_new_file_menu(window, cx);
                }
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.new_file_closed_at = Some(event.position);
                this.close_new_file_menu(window, cx);
            }))
            .children(rows);
        deferred(
            anchored()
                .position(Point::new(px(0.), top))
                .position_mode(gpui::AnchoredPositionMode::Local)
                .child(panel),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn type_row(
        &self,
        ix: usize,
        kind: &NewFileType,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = kind.clone();
        // Chosen on the press: the Code file submenu sits outside the panel, so a press there
        // also closes the menu from outside, and a click would never finish on its row.
        menu_row(("new-file-type", ix), kind, t)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.choose_new_file_type(chosen.clone(), window, cx)
                }),
            )
            .into_any_element()
    }

    /// "Open file…" with its ⌘O hint: closes the menu and shows the Open panel.
    fn open_file_row(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let fill = t.fill;
        div()
            .id("new-file-open")
            .debug_selector(|| "new-file-open".into())
            .mx(px(4.))
            .px(px(8.))
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .child(badge("↗", t.text_2, t))
            .child(div().flex_1().child("Open file…"))
            .child(div().text_size(px(12.)).text_color(t.text_3).child("⌘O"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_new_file_menu(window, cx);
                    this.prompt_open(window, cx);
                }),
            )
            .into_any_element()
    }

    /// A row that opens a submenu with `kinds`: "Code file" or "More".
    fn group_row(
        &self,
        group: &'static str,
        open_group: Option<&'static str>,
        kinds: &[NewFileType],
        first_ix: usize,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill = t.fill;
        let open = open_group == Some(group);
        let submenu = open.then(|| {
            let rows: Vec<AnyElement> = kinds
                .iter()
                .enumerate()
                .map(|(ix, kind)| self.type_row(first_ix + ix, kind, t, cx))
                .collect();
            div()
                .absolute()
                .left(px(MENU_WIDTH - 8.))
                .top(px(-5.))
                .child(menu_panel(("new-file-submenu", first_ix), t).children(rows))
        });
        let icon = if group == CODE_GROUP { "{}" } else { "…" };
        div()
            .id(("new-file-group", first_ix))
            .relative()
            .mx(px(4.))
            .px(px(8.))
            .h(px(28.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(5.))
            .cursor_pointer()
            .when(open, |this| this.bg(fill))
            .hover(move |s| s.bg(fill))
            .child(badge(icon, t.text_2, t))
            .child(div().flex_1().child(group))
            .child(div().text_color(t.text_3).child("›"))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if let Some(menu) = &mut this.new_file_menu
                    && *hovered
                {
                    menu.open_group = Some(group);
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(menu) = &mut this.new_file_menu {
                    menu.open_group = if menu.open_group == Some(group) {
                        None
                    } else {
                        Some(group)
                    };
                    cx.notify();
                }
            }))
            .children(submenu)
            .into_any_element()
    }
}

const MENU_WIDTH: f32 = 230.;

fn menu_panel(id: impl Into<gpui::ElementId>, t: &Tokens) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .occlude()
        .w(px(MENU_WIDTH))
        .py(px(4.))
        .flex()
        .flex_col()
        .bg(t.bg_elevated)
        .border_1()
        .border_color(t.border_strong)
        .rounded(px(8.))
        .shadow(theme::popover_shadow(t))
        .text_size(px(13.))
        .text_color(t.text)
        .font_family(t.ui_font.clone())
}

fn menu_row(
    id: impl Into<gpui::ElementId>,
    kind: &NewFileType,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    let fill = t.fill;
    let b = icons::badge_for(Path::new(&format!("new.{}", kind.extension)));
    div()
        .id(id)
        .mx(px(4.))
        .px(px(8.))
        .h(px(28.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(5.))
        .cursor_pointer()
        .hover(move |s| s.bg(fill))
        .child(badge(b.letter, b.color, t))
        .child(div().flex_1().child(kind.label.clone()))
        .child(
            div()
                .text_size(px(12.))
                .text_color(t.text_3)
                .child(format!(".{}", kind.extension)),
        )
}

fn badge(letter: &'static str, color: gpui::Hsla, _: &Tokens) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex_none()
        .rounded(px(3.))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.5))
        .text_color(gpui::white())
        .child(letter)
}

fn separator(t: &Tokens) -> AnyElement {
    div().my(px(4.)).h(px(1.)).bg(t.border).into_any_element()
}
