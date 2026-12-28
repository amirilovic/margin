//! The "+" after the last tab and ⌘N: a menu of every file type Margin can create. Choosing one
//! opens an untitled tab of that type at once (empty, or the extension's template); the Save
//! panel shows on its first save (see `untitled`). Types of catalog extensions that are not
//! installed yet sit under "More"; choosing one installs the extension first.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui::{
    AnyElement, App, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, Point, PromptLevel, SharedString, StatefulInteractiveElement,
    Styled, Window, anchored, deferred, div, prelude::FluentBuilder, px,
};

use super::MarginWindow;
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::DEFAULT_CREATE_ORDER;
use crate::icons;
use crate::theme::{self, TITLEBAR_HEIGHT, Tokens};

/// The submenu with the types of catalog extensions that are not installed.
pub const MORE_GROUP: &str = "More";

/// Where "Plain text" goes among the entries the extensions' manifests order (`order` of a
/// `create` entry). It is the one entry the core itself offers.
const PLAIN_TEXT_ORDER: i32 = 20;

/// One file type the menu offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFileType {
    pub label: SharedString,
    /// Lowercase, without the dot.
    pub extension: String,
    /// The file a new one is a copy of; `None` starts it empty.
    pub template: Option<PathBuf>,
    /// The submenu it is in, if any.
    pub group: Option<SharedString>,
    /// The catalog extension to install before the file can be made, by id.
    pub install: Option<String>,
    /// Where the entry sits among the others, lower first. Entries that gave none sort after
    /// every entry that did, behind a separator.
    pub order: i32,
}

impl NewFileType {
    /// The bytes a new file of this type starts with.
    pub(super) fn initial_bytes(&self) -> Result<Vec<u8>> {
        match &self.template {
            Some(template) => std::fs::read(template)
                .with_context(|| format!("reading the template {}", template.display())),
            None => Ok(Vec::new()),
        }
    }

    /// Whether the entry's manifest gave it an order.
    fn ordered(&self) -> bool {
        self.order < DEFAULT_CREATE_ORDER
    }
}

/// Every type the menu offers, in its order: "Plain text" and each loaded extension's `create`
/// entries, sorted by their `order` and then by the order the extensions loaded in, then under
/// "More" those of catalog extensions not installed yet.
pub fn new_file_types(cx: &App) -> Vec<NewFileType> {
    let mut types = vec![NewFileType {
        label: "Plain text".into(),
        extension: "txt".into(),
        template: None,
        group: None,
        install: None,
        order: PLAIN_TEXT_ORDER,
    }];
    for (_, editor) in ExtensionHost::editors(cx) {
        for entry in &editor.create {
            types.push(NewFileType {
                label: entry.label.clone().into(),
                extension: entry.extension.clone(),
                template: entry.template.clone(),
                group: entry.group.clone().map(Into::into),
                install: None,
                order: entry.order,
            });
        }
    }
    // A stable sort: entries with the same order keep the order the extensions loaded in.
    types.sort_by_key(|kind| kind.order);
    for extension in ExtensionHost::not_installed(cx) {
        for entry in &extension.create {
            types.push(NewFileType {
                label: entry.label.clone().into(),
                extension: entry.extension.trim_start_matches('.').to_ascii_lowercase(),
                template: None,
                group: Some(MORE_GROUP.into()),
                install: Some(extension.id.clone()),
                order: entry.order.unwrap_or(DEFAULT_CREATE_ORDER),
            });
        }
    }
    types
}

/// The submenus of `types`, in the order they first appear, with "More" last. A submenu's
/// number is its place here, and its rows' ids start at that number times 100.
fn group_names(types: &[NewFileType]) -> Vec<SharedString> {
    let mut names: Vec<SharedString> = Vec::new();
    for group in types.iter().filter_map(|k| k.group.as_ref()) {
        if group.as_ref() != MORE_GROUP && !names.contains(group) {
            names.push(group.clone());
        }
    }
    if types.iter().any(|k| k.group.as_deref() == Some(MORE_GROUP)) {
        names.push(MORE_GROUP.into());
    }
    names
}

/// The open menu.
#[derive(Default)]
pub(super) struct NewFileMenu {
    /// The submenu that is open: "Code file" or "More".
    open_group: Option<SharedString>,
    /// What the person typed; a non-empty filter shows one flat list of matching types.
    pub(super) query: String,
    /// The highlighted row of the main list, for the arrow keys and Return.
    pub(super) highlight: usize,
    /// The highlighted row of the open submenu, when the keys are in it.
    pub(super) sub_highlight: Option<usize>,
}

/// One row of the main list that the keys can move to.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    /// A file type, by its index in [`new_file_types`].
    Type(usize),
    /// "Code file" or "More".
    Group(SharedString),
    Open,
}

/// The rows of the main list in order, with `true` where a separator goes before a row.
fn entries(types: &[NewFileType], query: &str) -> Vec<(Entry, bool)> {
    let query = query.trim().to_lowercase();
    if !query.is_empty() {
        // One flat list of every type, submenus included; prefix matches first.
        let mut hits: Vec<(bool, usize)> = types
            .iter()
            .enumerate()
            .filter_map(|(ix, k)| {
                let label = k.label.to_lowercase();
                let prefix = label.starts_with(&query)
                    || label.split_whitespace().any(|w| w.starts_with(&query))
                    || k.extension.starts_with(&query);
                // One letter matches word starts only; more also match inside a word.
                let inside = query.chars().count() > 1 && label.contains(&query);
                (prefix || inside).then_some((!prefix, ix))
            })
            .collect();
        hits.sort();
        return hits
            .into_iter()
            .map(|(_, ix)| (Entry::Type(ix), false))
            .collect();
    }
    let names = group_names(types);
    let mut out = Vec::new();
    let mut listed: Vec<&SharedString> = Vec::new();
    // The first entry with no order of its own comes after a separator.
    let mut crossed = false;
    for (ix, kind) in types.iter().enumerate() {
        match &kind.group {
            // A submenu is one row, where its first entry would be.
            Some(group) if group.as_ref() != MORE_GROUP => {
                if !listed.contains(&group) {
                    listed.push(group);
                    out.push((Entry::Group(group.clone()), false));
                }
            }
            Some(_) => {}
            None => {
                let separated = !kind.ordered() && !crossed && !out.is_empty();
                crossed = crossed || !kind.ordered();
                out.push((Entry::Type(ix), separated));
            }
        }
    }
    // Types of extensions that are not installed yet come last, under "More".
    if names.iter().any(|n| n.as_ref() == MORE_GROUP) {
        out.push((Entry::Group(MORE_GROUP.into()), true));
    }
    // Last, opening an existing file, as File › Open does.
    out.push((Entry::Open, true));
    out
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

    /// Opens the first submenu the extensions declare ("Code file" with the bundled ones), as
    /// hovering its row does.
    pub fn open_code_submenu(&mut self, cx: &mut Context<Self>) {
        let types = new_file_types(cx);
        if let Some(group) = group_names(&types)
            .into_iter()
            .find(|g| g.as_ref() != MORE_GROUP)
        {
            self.open_submenu(group, cx);
        }
    }

    /// Opens the "More" submenu of the open menu, as hovering its row does.
    pub fn open_more_submenu(&mut self, cx: &mut Context<Self>) {
        self.open_submenu(MORE_GROUP.into(), cx);
    }

    fn open_submenu(&mut self, group: SharedString, cx: &mut Context<Self>) {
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

    /// The pointer moved onto a row: highlight it, so the keys go on from there.
    fn hover_new_file_row(&mut self, row: Option<usize>, ix: usize, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.new_file_menu else {
            return;
        };
        match row {
            Some(row) => {
                menu.highlight = row;
                menu.sub_highlight = None;
                if menu.query.is_empty() {
                    menu.open_group = None;
                }
            }
            // A submenu row: its index is offset by the group's first id (100 or 200).
            None => menu.sub_highlight = Some(ix % 100),
        }
        cx.notify();
    }

    /// Arrows move, Return chooses, → and ← enter and leave a submenu, typing filters, and
    /// Escape clears the filter, then closes.
    fn new_file_menu_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let types = new_file_types(cx);
        let Some(menu) = &mut self.new_file_menu else {
            return;
        };
        let list = entries(&types, &menu.query);
        let sub: Vec<usize> = menu
            .open_group
            .as_ref()
            .map(|g| {
                (0..types.len())
                    .filter(|&i| types[i].group.as_ref() == Some(g))
                    .collect()
            })
            .unwrap_or_default();
        let keys = &event.keystroke;
        let step = |at: usize, len: usize, down: bool| match (len, down) {
            (0, _) => 0,
            (_, true) => (at + 1) % len,
            (_, false) => (at + len - 1) % len,
        };
        let mut choose: Option<Entry> = None;
        match keys.key.as_str() {
            "down" | "up" => {
                let down = keys.key == "down";
                match menu.sub_highlight {
                    Some(at) => menu.sub_highlight = Some(step(at, sub.len(), down)),
                    None => {
                        menu.highlight = step(menu.highlight, list.len(), down);
                        menu.open_group = None;
                    }
                }
            }
            "right" => {
                if menu.sub_highlight.is_none()
                    && let Some((Entry::Group(g), _)) = list.get(menu.highlight)
                {
                    menu.open_group = Some(g.clone());
                    menu.sub_highlight = Some(0);
                }
            }
            "left" => {
                if menu.sub_highlight.take().is_some() {
                    menu.open_group = None;
                }
            }
            "enter" => match menu.sub_highlight {
                Some(at) => choose = sub.get(at).map(|&ix| Entry::Type(ix)),
                None => match list.get(menu.highlight) {
                    Some((Entry::Group(g), _)) => {
                        menu.open_group = Some(g.clone());
                        menu.sub_highlight = Some(0);
                    }
                    Some((entry, _)) => choose = Some(entry.clone()),
                    None => {}
                },
            },
            "escape" => {
                if menu.sub_highlight.take().is_some() {
                    menu.open_group = None;
                } else if !menu.query.is_empty() {
                    menu.query.clear();
                    menu.highlight = 0;
                } else {
                    self.close_new_file_menu(window, cx);
                    return;
                }
            }
            "backspace" => {
                menu.query.pop();
                menu.highlight = 0;
                menu.sub_highlight = None;
                menu.open_group = None;
            }
            _ => {
                // A key with no character attached (as synthetic input sends) types its name
                // when that is one character.
                let fallback = (keys.key.chars().count() == 1).then_some(keys.key.as_str());
                let typed = keys
                    .key_char
                    .as_deref()
                    .or(fallback)
                    .filter(|_| !keys.modifiers.platform && !keys.modifiers.control)
                    .filter(|c| !c.chars().any(char::is_control));
                match typed {
                    Some(text) => {
                        menu.query.push_str(text);
                        menu.highlight = 0;
                        menu.sub_highlight = None;
                        menu.open_group = None;
                    }
                    None => return,
                }
            }
        }
        cx.stop_propagation();
        match choose {
            Some(Entry::Type(ix)) => {
                if let Some(kind) = types.get(ix).cloned() {
                    self.choose_new_file_type(kind, window, cx);
                }
            }
            Some(Entry::Open) => {
                self.close_new_file_menu(window, cx);
                self.prompt_open(window, cx);
            }
            _ => cx.notify(),
        }
    }

    /// The person chose `kind`: open an untitled tab of it at once. The capture steps call this
    /// directly.
    pub fn choose_new_file_type(
        &mut self,
        kind: NewFileType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_file_menu.is_some() {
            self.close_new_file_menu(window, cx);
        }
        if kind.install.is_some() {
            self.install_for_new_file(kind, window, cx, |this, kind, window, cx| {
                this.choose_new_file_type(kind, window, cx)
            });
            return;
        }
        if let Err(err) = self.new_untitled(&kind, window, cx) {
            log::warn!("cannot create a new {} file: {err:#}", kind.label);
            let message = format!("Margin can't create a new {} file.", kind.label);
            let detail = format!("{err:#}");
            drop(crate::alert::prompt(
                window,
                PromptLevel::Warning,
                &message,
                Some(&detail),
                &["OK"],
                cx,
            ));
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
                drop(crate::alert::prompt(
                    window,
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
        let open_group = self.new_file_menu.as_ref()?.open_group.clone();
        Some(self.render_new_file_menu(open_group, top, t, cx))
    }

    fn render_new_file_menu(
        &self,
        open_group: Option<SharedString>,
        top: gpui::Pixels,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let types = new_file_types(cx);
        let group = |name: &str| -> Vec<NewFileType> {
            types
                .iter()
                .filter(|k| k.group.as_deref() == Some(name))
                .cloned()
                .collect()
        };
        let names = group_names(&types);
        let (query, highlight, sub_highlight) = self
            .new_file_menu
            .as_ref()
            .map(|m| (m.query.clone(), m.highlight, m.sub_highlight))
            .unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        if !query.is_empty() {
            rows.push(filter_row(&query, t));
            rows.push(separator(t));
        }
        let list = entries(&types, &query);
        if list.is_empty() {
            rows.push(
                div()
                    .mx(px(4.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .text_color(t.text_3)
                    .child("No matching file type")
                    .into_any_element(),
            );
        }
        for (row, (entry, separated)) in list.iter().enumerate() {
            if *separated {
                rows.push(separator(t));
            }
            let lit = row == highlight && sub_highlight.is_none();
            rows.push(match entry {
                Entry::Type(ix) => self.type_row(*ix, row, &types[*ix], lit, t, cx),
                Entry::Group(name) => {
                    let place = names.iter().position(|n| n == name).unwrap_or(0);
                    let first = 100 * (place + 1);
                    let open = open_group.as_ref() == Some(name);
                    self.group_row(
                        name,
                        open,
                        row,
                        &group(name),
                        first,
                        lit || open,
                        sub_highlight.filter(|_| open),
                        t,
                        cx,
                    )
                }
                Entry::Open => self.open_file_row(row, lit, t, cx),
            });
        }
        let panel = menu_panel("new-file-menu", t)
            .track_focus(&self.new_file_focus)
            .key_context("NewFileMenu")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.new_file_menu_key(event, window, cx)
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

    /// A file type's row. `row` is its place in the main list, or `None` in a submenu.
    fn type_row(
        &self,
        ix: usize,
        row: impl Into<Option<usize>>,
        kind: &NewFileType,
        lit: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let chosen = kind.clone();
        let row = row.into();
        // Chosen on the press: the Code file submenu sits outside the panel, so a press there
        // also closes the menu from outside, and a click would never finish on its row.
        menu_row(("new-file-type", ix), kind, t, cx)
            .when(lit, |this| this.bg(t.fill))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hover_new_file_row(row, ix, cx);
                }
            }))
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
    fn open_file_row(
        &self,
        row: usize,
        lit: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill = t.fill;
        div()
            .id("new-file-open")
            .when(lit, |this| this.bg(fill))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hover_new_file_row(Some(row), 0, cx);
                }
            }))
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
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(t.text_3)
                    .child(crate::keys::hint("⌘O")),
            )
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
    #[allow(clippy::too_many_arguments)]
    fn group_row(
        &self,
        group: &SharedString,
        open: bool,
        row: usize,
        kinds: &[NewFileType],
        first_ix: usize,
        lit: bool,
        sub_highlight: Option<usize>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill = t.fill;
        let submenu = open.then(|| {
            let rows: Vec<AnyElement> = kinds
                .iter()
                .enumerate()
                .map(|(ix, kind)| {
                    let lit = sub_highlight == Some(ix);
                    self.type_row(first_ix + ix, None, kind, lit, t, cx)
                })
                .collect();
            div()
                .absolute()
                .left(px(MENU_WIDTH - 8.))
                .top(px(-5.))
                .child(menu_panel(("new-file-submenu", first_ix), t).children(rows))
        });
        // The submenus the manifests name are for code languages, as "Code file" is; "More"
        // holds the extensions not installed yet.
        let icon = if group.as_ref() == MORE_GROUP {
            "…"
        } else {
            "{}"
        };
        let (hover_group, click_group) = (group.clone(), group.clone());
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
            .when(lit, |this| this.bg(fill))
            .hover(move |s| s.bg(fill))
            .child(badge(icon, t.text_2, t))
            .child(div().flex_1().child(group.clone()))
            .child(div().text_color(t.text_3).child("›"))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if let Some(menu) = &mut this.new_file_menu
                    && *hovered
                {
                    menu.open_group = Some(hover_group.clone());
                    menu.highlight = row;
                    menu.sub_highlight = None;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(menu) = &mut this.new_file_menu {
                    menu.open_group = if menu.open_group.as_ref() == Some(&click_group) {
                        None
                    } else {
                        Some(click_group.clone())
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
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let fill = t.fill;
    let b = icons::badge_for(Path::new(&format!("new.{}", kind.extension)), cx);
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

fn badge(letter: impl Into<SharedString>, color: gpui::Hsla, _: &Tokens) -> impl IntoElement {
    let letter: SharedString = letter.into();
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

/// What the person typed, with a caret, above the matching types.
fn filter_row(query: &str, t: &Tokens) -> AnyElement {
    div()
        .mx(px(4.))
        .px(px(8.))
        .h(px(28.))
        .flex()
        .items_center()
        .gap(px(2.))
        .child(div().child(query.to_string()))
        .child(div().w(px(1.)).h(px(15.)).bg(t.accent))
        .into_any_element()
}

fn separator(t: &Tokens) -> AnyElement {
    div().my(px(4.)).h(px(1.)).bg(t.border).into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::extensions::{ExtensionHost, init_fixtures};
    use gpui::TestAppContext;
    use std::path::Path;

    /// The four default extensions, then the surface ones in the order they load.
    const ALL: [&str; 9] = [
        "markdown",
        "html",
        "code",
        "media",
        "figcraft",
        "wordcraft",
        "gridcraft",
        "deckcraft",
        "pdfcraft",
    ];

    fn summary(types: &[NewFileType]) -> Vec<(String, String, Option<String>)> {
        types
            .iter()
            .map(|k| {
                (
                    k.label.to_string(),
                    k.extension.clone(),
                    k.group.as_ref().map(|g| g.to_string()),
                )
            })
            .collect()
    }

    fn row(entry: &Entry, types: &[NewFileType]) -> String {
        match entry {
            Entry::Type(ix) => types[*ix].label.to_string(),
            Entry::Group(name) => format!("{name} ›"),
            Entry::Open => "Open file".to_string(),
        }
    }

    #[gpui::test]
    fn the_menu_lists_what_it_listed_when_the_core_held_the_entries(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&ALL, cx));
        let types = cx.update(|cx| new_file_types(cx));
        let code = Some("Code file".to_string());
        let entry = |label: &str, ext: &str, group: &Option<String>| {
            (label.to_string(), ext.to_string(), group.clone())
        };
        // Sorted by order: Markdown 10, Plain text 20, the code languages 40 to 46, Web page 50,
        // then each surface extension's entries, which give none, in load order.
        assert_eq!(
            summary(&types),
            [
                entry("Markdown", "md", &None),
                entry("Plain text", "txt", &None),
                entry("Rust", "rs", &code),
                entry("TOML", "toml", &code),
                entry("JSON", "json", &code),
                entry("JavaScript", "js", &code),
                entry("TypeScript", "ts", &code),
                entry("Python", "py", &code),
                entry("Shell", "sh", &code),
                entry("Web page", "html", &None),
                entry("Board", "figcraft", &None),
                entry("Design file", "figcraft", &None),
                entry("Document", "docx", &None),
                entry("Spreadsheet", "xlsx", &None),
                entry("Presentation", "pptx", &None),
            ]
        );
        // The rows of the main list: Plain text, then the Code file submenu, then Web page, a
        // separator, the extensions' entries, and Open file last.
        let rows: Vec<(String, bool)> = entries(&types, "")
            .iter()
            .map(|(e, separated)| (row(e, &types), *separated))
            .collect();
        let row = |name: &str, separated: bool| (name.to_string(), separated);
        assert_eq!(
            rows,
            [
                row("Markdown", false),
                row("Plain text", false),
                row("Code file ›", false),
                row("Web page", false),
                row("Board", true),
                row("Design file", false),
                row("Document", false),
                row("Spreadsheet", false),
                row("Presentation", false),
                row("Open file", true),
            ]
        );
        assert_eq!(group_names(&types), ["Code file"]);
    }

    #[gpui::test]
    fn new_files_start_from_their_templates_or_empty(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&["html", "markdown", "figcraft"], cx));
        let types = cx.update(|cx| new_file_types(cx));
        let by_label = |label: &str| types.iter().find(|k| k.label == label).unwrap();
        assert!(by_label("Markdown").initial_bytes().unwrap().is_empty());
        assert!(by_label("Plain text").initial_bytes().unwrap().is_empty());
        assert_eq!(
            by_label("Web page").initial_bytes().unwrap(),
            b"<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>Untitled</title>\n</head>\n<body>\n\n</body>\n</html>\n"
        );
        assert_eq!(by_label("Board").initial_bytes().unwrap(), b"template");
    }

    #[gpui::test]
    fn with_no_extension_loaded_the_menu_has_plain_text_alone(cx: &mut TestAppContext) {
        let types = cx.update(|cx| new_file_types(cx));
        assert_eq!(
            summary(&types),
            [("Plain text".to_string(), "txt".to_string(), None)]
        );
        cx.update(|cx| init_fixtures(&[], cx));
        assert_eq!(cx.update(|cx| new_file_types(cx)).len(), 1);
    }

    #[gpui::test]
    fn made_up_formats_add_the_entries_their_manifests_declare(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&["markdown", "zine", "webdoc"], cx));
        let types = cx.update(|cx| new_file_types(cx));
        assert_eq!(
            summary(&types),
            [
                ("Markdown".to_string(), "md".to_string(), None),
                ("Plain text".to_string(), "txt".to_string(), None),
                ("Zine".to_string(), "zine".to_string(), None),
                ("Web doc".to_string(), "webdoc".to_string(), None),
            ]
        );
        assert_eq!(types[2].template, None);
        assert!(
            types[3]
                .template
                .as_ref()
                .is_some_and(|t| t.ends_with("templates/blank.webdoc"))
        );
        // Entries that give an order have no separator before them; only Open file has.
        let rows: Vec<bool> = entries(&types, "").iter().map(|(_, s)| *s).collect();
        assert_eq!(rows, [false, false, false, false, true]);
    }

    #[gpui::test]
    fn an_extension_with_no_order_comes_after_the_others_in_load_order(cx: &mut TestAppContext) {
        use crate::extensions::manifest::{CreateEntry, DEFAULT_CREATE_ORDER, FileEditor};
        let editor = |id: &str, label: &str, order: i32| FileEditor {
            id: format!("{id}.e"),
            extension: id.into(),
            create: vec![CreateEntry {
                label: label.into(),
                extension: "x".into(),
                template: None,
                group: None,
                order,
            }],
            ..Default::default()
        };
        cx.update(|cx| {
            ExtensionHost::init_with(
                vec![
                    editor("a", "Late A", DEFAULT_CREATE_ORDER),
                    editor("b", "Early", 5),
                    editor("c", "Late C", DEFAULT_CREATE_ORDER),
                ],
                cx,
            )
        });
        let labels: Vec<String> = cx
            .update(|cx| new_file_types(cx))
            .iter()
            .map(|k| k.label.to_string())
            .collect();
        assert_eq!(labels, ["Early", "Plain text", "Late A", "Late C"]);
    }

    /// Every extension of the catalog that has a create entry, in the order `load_all` sorts them
    /// by id, behind the three default ones.
    const WITH_CREATE: [&str; 11] = [
        "markdown",
        "html",
        "code",
        "deckcraft",
        "drawio",
        "excalidraw",
        "figcraft",
        "filmcraft",
        "gridcraft",
        "photocraft",
        "wordcraft",
    ];

    /// The template of the real extension `id`, from its own folder.
    fn real_template(id: &str, file: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions")
            .join(id)
            .join("templates")
            .join(file);
        std::fs::read(&path).unwrap()
    }

    #[gpui::test]
    fn the_drawing_and_diagram_entries_come_last_below_the_separator(cx: &mut TestAppContext) {
        cx.update(|cx| init_fixtures(&WITH_CREATE, cx));
        let types = cx.update(|cx| new_file_types(cx));
        let rows: Vec<(String, bool)> = entries(&types, "")
            .iter()
            .map(|(e, separated)| (row(e, &types), *separated))
            .collect();
        let tail: Vec<(&str, bool)> = rows
            .iter()
            .skip_while(|(name, _)| name != "Web page")
            .skip(1)
            .map(|(name, separated)| (name.as_str(), *separated))
            .collect();
        // The separator comes before Presentation, not before the new rows.
        assert_eq!(
            tail,
            [
                ("Presentation", true),
                ("Board", false),
                ("Design file", false),
                ("Spreadsheet", false),
                ("Document", false),
                ("Excalidraw drawing", false),
                ("Diagram", false),
                ("Image", false),
                ("Video project", false),
                ("Open file", true),
            ]
        );
    }

    #[gpui::test]
    fn a_new_image_and_a_new_video_project_start_from_the_extensions_templates(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| init_fixtures(&WITH_CREATE, cx));
        let types = cx.update(|cx| new_file_types(cx));
        let editors = cx.update(|cx| ExtensionHost::editors(cx));
        for (label, extension, order, id) in [
            ("Image", "psd", 1030, "photocraft.image"),
            ("Video project", "fcproj", 1040, "filmcraft.video"),
        ] {
            let kind = types.iter().find(|k| k.label == label).unwrap();
            assert_eq!(kind.extension, extension);
            assert!(kind.group.is_none() && kind.install.is_none());
            assert_eq!(kind.initial_bytes().unwrap(), b"template");
            let editor = editors.iter().find(|(_, e)| e.id == id).unwrap();
            let entry = editor
                .1
                .create
                .iter()
                .find(|c| c.extension == extension)
                .unwrap();
            assert_eq!((entry.label.as_str(), entry.order), (label, order));
        }
    }

    #[gpui::test]
    fn a_new_drawing_and_a_new_diagram_start_from_the_extensions_templates(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| init_fixtures(&WITH_CREATE, cx));
        let types = cx.update(|cx| new_file_types(cx));
        let by_label = |label: &str| types.iter().find(|k| k.label == label).unwrap();
        let drawing = by_label("Excalidraw drawing");
        assert_eq!(drawing.extension, "excalidraw");
        assert!(drawing.group.is_none() && drawing.install.is_none());
        assert_eq!(
            drawing.initial_bytes().unwrap(),
            real_template("excalidraw", "drawing.excalidraw")
        );
        let diagram = by_label("Diagram");
        assert_eq!(diagram.extension, "drawio");
        assert!(diagram.group.is_none() && diagram.install.is_none());
        assert_eq!(
            diagram.initial_bytes().unwrap(),
            real_template("drawio", "diagram.drawio")
        );
        // Each type opens in its own editor.
        let editors = cx.update(|cx| ExtensionHost::editors(cx));
        for (extension, id) in [
            ("excalidraw", "excalidraw.editor"),
            ("drawio", "drawio.editor"),
        ] {
            let editor = editors.iter().find(|(_, e)| e.id == id).unwrap();
            assert!(editor.1.create.iter().any(|c| c.extension == extension));
        }
    }

    #[gpui::test]
    fn the_diagram_extensions_are_under_more_until_installed(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let catalog: crate::extensions::catalog::Catalog = serde_json::from_value(
            serde_json::json!({"extensions": [
                {"id": "excalidraw", "name": "Excalidraw", "version": "0.2.0",
                 "selector": ["*.excalidraw"],
                 "create": [{"label": "Excalidraw drawing", "extension": "excalidraw", "order": 1010}]},
                {"id": "drawio", "name": ".drawio diagrams", "version": "0.2.0",
                 "selector": ["*.drawio"],
                 "create": [{"label": "Diagram", "extension": "drawio", "order": 1020}]}]}),
        )
        .unwrap();
        cx.update(|cx| {
            init_fixtures(&["markdown", "code"], cx);
            ExtensionHost::set_catalog_for_tests(catalog, dir.path().to_path_buf(), cx);
        });
        let types = cx.update(|cx| new_file_types(cx));
        let rows: Vec<String> = entries(&types, "")
            .iter()
            .map(|(e, _)| row(e, &types))
            .collect();
        // Not installed: no entry of their own in the main list, only the "More" submenu.
        assert_eq!(
            rows,
            [
                "Markdown",
                "Plain text",
                "Code file ›",
                "More ›",
                "Open file"
            ]
        );
        let more: Vec<(&str, Option<&str>)> = types
            .iter()
            .filter(|k| k.group.as_deref() == Some(MORE_GROUP))
            .map(|k| (k.label.as_ref(), k.install.as_deref()))
            .collect();
        assert_eq!(
            more,
            [
                ("Excalidraw drawing", Some("excalidraw")),
                ("Diagram", Some("drawio"))
            ]
        );
    }

    #[gpui::test]
    fn an_installed_0_1_0_is_offered_the_update_and_the_entry_comes_with_it(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let installs = dir.path().join("installs");
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/extensions");
        // 0.1.0 as it was published: the same manifest without a create entry.
        let old = installs.join("excalidraw/0.1.0");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::copy(
            fixtures.join("excalidraw/index.html"),
            old.join("index.html"),
        )
        .unwrap();
        let mut manifest: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixtures.join("excalidraw/margin-extension.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["version"], "0.2.0");
        manifest["version"] = "0.1.0".into();
        manifest["contributes"]["fileEditors"][0]
            .as_object_mut()
            .unwrap()
            .remove("create");
        std::fs::write(
            old.join("margin-extension.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let catalog: crate::extensions::catalog::Catalog = serde_json::from_value(
            serde_json::json!({"extensions": [{"id": "excalidraw", "name": "Excalidraw",
                "version": "0.2.0", "selector": ["*.excalidraw"],
                "create": [{"label": "Excalidraw drawing", "extension": "excalidraw", "order": 1010}]}]}),
        )
        .unwrap();
        cx.update(|cx| {
            ExtensionHost::init_installed_for_tests(catalog.clone(), installs.clone(), cx)
        });
        let offered: Vec<(String, String)> = cx.update(|cx| {
            ExtensionHost::updates(cx)
                .into_iter()
                .map(|(installed, entry)| (installed.version, entry.version))
                .collect()
        });
        assert_eq!(offered, [("0.1.0".to_string(), "0.2.0".to_string())]);
        let labels = |cx: &mut TestAppContext| -> Vec<String> {
            cx.update(|cx| new_file_types(cx))
                .iter()
                .map(|k| k.label.to_string())
                .collect()
        };
        assert!(!labels(cx).contains(&"Excalidraw drawing".to_string()));

        // The update replaces the folder with 0.2.0 and the host loads it again.
        std::fs::remove_dir_all(installs.join("excalidraw/0.1.0")).unwrap();
        let new = installs.join("excalidraw/0.2.0");
        std::fs::create_dir_all(new.join("templates")).unwrap();
        for file in [
            "index.html",
            "margin-extension.json",
            "templates/drawing.excalidraw",
        ] {
            std::fs::copy(fixtures.join("excalidraw").join(file), new.join(file)).unwrap();
        }
        cx.update(|cx| ExtensionHost::init_installed_for_tests(catalog, installs.clone(), cx));
        assert!(cx.update(|cx| ExtensionHost::updates(cx)).is_empty());
        assert!(labels(cx).contains(&"Excalidraw drawing".to_string()));
    }

    #[gpui::test]
    fn catalog_types_not_installed_sit_under_more_after_the_rest(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let catalog: crate::extensions::catalog::Catalog = serde_json::from_value(
            serde_json::json!({"extensions": [{"id": "orbit", "name": "Orbit", "version": "1.0.0",
                "selector": ["*.orbit"],
                "create": [{"label": "Orbit", "extension": "orbit"}]}]}),
        )
        .unwrap();
        cx.update(|cx| {
            init_fixtures(&["markdown", "code"], cx);
            ExtensionHost::set_catalog_for_tests(catalog, dir.path().to_path_buf(), cx);
        });
        let types = cx.update(|cx| new_file_types(cx));
        let rows: Vec<String> = entries(&types, "")
            .iter()
            .map(|(e, _)| row(e, &types))
            .collect();
        assert_eq!(
            rows,
            [
                "Markdown",
                "Plain text",
                "Code file ›",
                "More ›",
                "Open file"
            ]
        );
        assert_eq!(group_names(&types), ["Code file", "More"]);
        let more = types.last().unwrap();
        assert_eq!(more.install.as_deref(), Some("orbit"));
        assert_eq!(more.group.as_deref(), Some(MORE_GROUP));
    }
}
