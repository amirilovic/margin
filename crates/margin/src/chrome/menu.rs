//! The app menu a window draws itself where the system gives it no menu bar (Windows).
//!
//! The menu button in the title bar opens a list of the top-level menus from `menus::app_menus`.
//! Pointing at one shows its items beside it. The model (`rows`, `shortcut_label`, [`AltTap`])
//! has no platform code, so it is tested on every system.

use gpui::{
    Action, AnyElement, App, ClickEvent, Context, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, Menu, MenuItem, MouseButton, MouseDownEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, px,
};

use gpui::prelude::FluentBuilder as _;

use crate::menus::{self, MenuState};
use crate::theme::{self, Tokens};

const PANEL_WIDTH: f32 = 220.0;

/// One line of a menu panel.
pub enum Row {
    Item {
        label: String,
        action: Box<dyn Action>,
        shortcut: Option<String>,
        checked: bool,
        disabled: bool,
    },
    /// The name of a submenu, with its items following it as plain rows.
    Heading(String),
    Separator,
}

impl Row {
    fn runs(&self) -> bool {
        matches!(
            self,
            Row::Item {
                disabled: false,
                ..
            }
        )
    }
}

/// Actions that exist only on macOS (hiding the app, the Dock), left out of the Windows menu.
fn mac_only(action: &dyn Action) -> bool {
    [
        &menus::HideMargin as &dyn Action,
        &menus::HideOthers,
        &menus::ShowAll,
        &menus::BringAllToFront,
    ]
    .iter()
    .any(|a| a.partial_eq(action))
}

/// The rows of `menu`: its items, submenus flattened under a heading, and no macOS-only items.
/// Separators never lead, trail or repeat.
pub fn rows(menu: &Menu, shortcut: &dyn Fn(&dyn Action) -> Option<String>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    collect(&menu.items, shortcut, &mut out);
    while matches!(out.last(), Some(Row::Separator)) {
        out.pop();
    }
    out
}

fn collect(
    items: &[MenuItem],
    shortcut: &dyn Fn(&dyn Action) -> Option<String>,
    out: &mut Vec<Row>,
) {
    for item in items {
        match item {
            MenuItem::Separator => {
                if !matches!(out.last(), None | Some(Row::Separator)) {
                    out.push(Row::Separator);
                }
            }
            MenuItem::Action {
                name,
                action,
                checked,
                disabled,
                ..
            } => {
                if mac_only(action.as_ref()) {
                    continue;
                }
                out.push(Row::Item {
                    label: name.to_string(),
                    shortcut: shortcut(action.as_ref()),
                    action: action.boxed_clone(),
                    checked: *checked,
                    disabled: *disabled,
                });
            }
            MenuItem::Submenu(menu) => {
                if !matches!(out.last(), None | Some(Row::Separator)) {
                    out.push(Row::Separator);
                }
                out.push(Row::Heading(menu.name.to_string()));
                collect(&menu.items, shortcut, out);
                if !matches!(out.last(), None | Some(Row::Separator)) {
                    out.push(Row::Separator);
                }
            }
            // The system's own menus (Services on macOS) have no Windows counterpart.
            MenuItem::SystemMenu(_) => {}
        }
    }
    // A leading separator after skipped items.
    if matches!(out.first(), Some(Row::Separator)) {
        out.remove(0);
    }
}

/// `ctrl-shift-s` as Windows writes it: `Ctrl+Shift+S`.
pub fn shortcut_label(unparsed: &str) -> String {
    let mut rest = unparsed;
    let mut parts: Vec<String> = Vec::new();
    while let Some((word, label)) = [
        ("ctrl-", "Ctrl"),
        ("alt-", "Alt"),
        ("shift-", "Shift"),
        ("cmd-", "Win"),
        ("win-", "Win"),
        ("super-", "Win"),
        ("fn-", "Fn"),
    ]
    .into_iter()
    .find(|(word, _)| rest.starts_with(word) && rest.len() > word.len())
    {
        parts.push(label.to_string());
        rest = &rest[word.len()..];
    }
    let mut key = rest.chars();
    let key = match key.next() {
        Some(first) => first.to_uppercase().chain(key).collect::<String>(),
        None => String::new(),
    };
    parts.push(key);
    parts.join("+")
}

/// Alt pressed and released with no other key in between, which opens the menu as in other
/// Windows apps.
#[derive(Debug, Default)]
pub struct AltTap {
    armed: bool,
}

impl AltTap {
    /// The modifier keys changed. True when this was the release of a lone Alt.
    pub fn modifiers_changed(&mut self, alt: bool, others: bool) -> bool {
        if alt && !others {
            self.armed = true;
            false
        } else if !alt && !others && self.armed {
            self.armed = false;
            true
        } else {
            self.armed = false;
            false
        }
    }

    /// A key or a mouse button was pressed, so the Alt that is down is part of a shortcut.
    pub fn other_input(&mut self) {
        self.armed = false;
    }
}

/// The menu button and its panels.
pub struct AppMenu {
    state: MenuState,
    open: bool,
    /// The top-level menu whose items show.
    shown: usize,
    /// The row lit by the keyboard or the pointer.
    highlight: Option<usize>,
    focus: FocusHandle,
    /// Where focus was before the menu took it.
    return_focus: Option<FocusHandle>,
    closed_at: Option<gpui::Point<gpui::Pixels>>,
}

impl AppMenu {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            state: MenuState::default(),
            open: false,
            shown: 0,
            highlight: None,
            focus: cx.focus_handle(),
            return_focus: None,
            closed_at: None,
        }
    }

    pub fn set_state(&mut self, state: MenuState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.return_focus = window.focused(cx);
        self.open = true;
        self.shown = 0;
        self.highlight = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.highlight = None;
        if let Some(handle) = self.return_focus.take() {
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    fn menus(&self) -> Vec<Menu> {
        menus::app_menus(&self.state)
            .into_iter()
            // Margin's own menu holds the macOS items; on Windows it keeps About, Settings and Quit.
            .filter(|m| !m.items.is_empty())
            .collect()
    }

    fn rows_of(&self, ix: usize, cx: &App) -> Vec<Row> {
        let menus = self.menus();
        let Some(menu) = menus.get(ix) else {
            return Vec::new();
        };
        rows(menu, &|action| shortcut_of(action, cx))
    }

    fn run(&mut self, action: Box<dyn Action>, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        window.dispatch_action(action, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let rows = self.rows_of(self.shown, cx);
        let step = |from: Option<usize>, down: bool| -> Option<usize> {
            let n = rows.len();
            (1..=n)
                .map(|i| match (from, down) {
                    (Some(f), true) => (f + i) % n,
                    (None, true) => i - 1,
                    (Some(f), false) => (f + n - i % n) % n,
                    (None, false) => n - i,
                })
                .find(|&ix| rows[ix].runs())
        };
        match event.keystroke.key.as_str() {
            "escape" | "f10" => self.close(window, cx),
            "down" => self.highlight = step(self.highlight, true),
            "up" => self.highlight = step(self.highlight, false),
            "right" => {
                let count = self.menus().len();
                self.shown = (self.shown + 1) % count.max(1);
                self.highlight = None;
            }
            "left" => {
                let count = self.menus().len();
                self.shown = (self.shown + count.max(1) - 1) % count.max(1);
                self.highlight = None;
            }
            "enter" => {
                if let Some(ix) = self.highlight
                    && let Some(Row::Item { action, .. }) = rows.into_iter().nth(ix)
                {
                    self.run(action, window, cx);
                    return;
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

fn shortcut_of(action: &dyn Action, cx: &App) -> Option<String> {
    let bindings = cx.key_bindings();
    let bindings = bindings.borrow();
    let binding = bindings.bindings_for_action(action).next_back()?;
    let keys: Vec<String> = binding
        .keystrokes()
        .iter()
        .map(|k| shortcut_label(&k.unparse(gpui::OperatingSystem::Windows)))
        .collect();
    (!keys.is_empty()).then(|| keys.join(" "))
}

impl Focusable for AppMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppMenu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let fill_strong = t.fill_strong;
        let open = self.open;
        let button = div()
            .id("app-menu-button")
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(t.text_2)
            .when(open, |this| this.bg(fill_strong))
            .hover(move |s| s.bg(fill_strong))
            .font_family(super::ICON_FONT)
            .text_size(px(16.))
            // GlobalNavButton
            .child("\u{E700}")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    // The press that just closed the menu from outside does not open it again.
                    if this.closed_at.take() == Some(event.position) {
                        return;
                    }
                    this.toggle(window, cx);
                }),
            );
        let panels = open.then(|| self.render_panels(&t, cx));
        div()
            .relative()
            .flex_none()
            .h_full()
            .child(button)
            .children(panels)
    }
}

impl AppMenu {
    fn render_panels(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let menus = self.menus();
        let tops: Vec<AnyElement> = menus
            .iter()
            .enumerate()
            .map(|(ix, menu)| {
                let lit = ix == self.shown;
                let fill = t.fill;
                div()
                    .id(("app-menu-top", ix))
                    .mx(px(4.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(lit, |this| this.bg(fill))
                    .hover(move |s| s.bg(fill))
                    .child(menu.name.clone())
                    .child(div().text_color(t.text_3).child("\u{203A}"))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.shown != ix {
                            this.shown = ix;
                            this.highlight = None;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.shown = ix;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let items: Vec<AnyElement> = self
            .rows_of(self.shown, cx)
            .into_iter()
            .enumerate()
            .map(|(ix, row)| self.render_row(ix, row, t, cx))
            .collect();
        let panel = |id: &'static str| {
            div()
                .id(id)
                .occlude()
                .w(px(PANEL_WIDTH))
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
        };
        let both = div()
            .id("app-menu")
            .track_focus(&self.focus)
            .key_context("AppMenu")
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key_down(event, window, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                this.closed_at = Some(event.position);
                this.close(window, cx);
            }))
            .flex()
            .flex_row()
            .items_start()
            .gap(px(2.))
            .child(panel("app-menu-tops").children(tops))
            .child(panel("app-menu-items").children(items));
        // The anchored element is absolute and has no offset, so its origin is where the layout
        // puts it: below the button, one title bar height down. The position is added to that
        // origin, so it stays zero. A position of the title bar height would count it twice.
        #[cfg(test)]
        let both = both.debug_selector(|| "app-menu-panels".into());
        deferred(
            anchored()
                .position(gpui::Point::new(px(0.), px(0.)))
                .position_mode(gpui::AnchoredPositionMode::Local)
                .child(both),
        )
        .with_priority(2)
        .into_any_element()
    }

    fn render_row(&self, ix: usize, row: Row, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Separator => div().my(px(4.)).h(px(1.)).bg(t.border).into_any_element(),
            Row::Heading(name) => div()
                .mx(px(4.))
                .px(px(8.))
                .h(px(24.))
                .flex()
                .items_center()
                .text_size(px(11.5))
                .text_color(t.text_3)
                .child(SharedString::from(name))
                .into_any_element(),
            Row::Item {
                label,
                action,
                shortcut,
                checked,
                disabled,
            } => {
                let fill = t.fill;
                let lit = self.highlight == Some(ix);
                div()
                    .id(("app-menu-item", ix))
                    .mx(px(4.))
                    .px(px(8.))
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(5.))
                    .when(disabled, |this| this.text_color(t.text_3))
                    .when(!disabled, |this| {
                        this.cursor_pointer().hover(move |s| s.bg(fill))
                    })
                    .when(lit && !disabled, |this| this.bg(fill))
                    .child(
                        div()
                            .w(px(14.))
                            .child(if checked { "\u{2713}" } else { "" }),
                    )
                    .child(div().flex_1().child(label))
                    .children(
                        shortcut.map(|s| div().text_size(px(12.)).text_color(t.text_3).child(s)),
                    )
                    .when(!disabled, |this| {
                        this.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.run(action.boxed_clone(), window, cx)
                            }),
                        )
                    })
                    .into_any_element()
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn labels(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Item { label, .. } => label.clone(),
                Row::Heading(h) => format!("# {h}"),
                Row::Separator => "-".into(),
            })
            .collect()
    }

    #[test]
    fn windows_labels_for_shortcuts() {
        assert_eq!(shortcut_label("ctrl-n"), "Ctrl+N");
        assert_eq!(shortcut_label("ctrl-shift-s"), "Ctrl+Shift+S");
        assert_eq!(shortcut_label("alt-ctrl-b"), "Alt+Ctrl+B");
        assert_eq!(shortcut_label("ctrl-+"), "Ctrl++");
        assert_eq!(shortcut_label("ctrl--"), "Ctrl+-");
        assert_eq!(shortcut_label("f10"), "F10");
        assert_eq!(shortcut_label("ctrl-tab"), "Ctrl+Tab");
    }

    #[test]
    fn the_windows_menu_drops_macos_items_and_tidies_separators() {
        let none = |_: &dyn Action| None;
        let all = menus::app_menus(&MenuState {
            tabs: vec!["a.md".into()],
            active: Some(0),
            ..MenuState::default()
        });
        let margin = rows(&all[0], &none);
        let names = labels(&margin);
        assert!(names.contains(&"About Margin".to_string()));
        assert!(names.contains(&"Quit Margin".to_string()));
        for gone in ["Hide Margin", "Hide Others", "Show All"] {
            assert!(!names.contains(&gone.to_string()), "{gone}");
        }
        // No separator leads, trails or doubles.
        for menu in &all {
            let r = labels(&rows(menu, &none));
            assert_ne!(r.first().map(String::as_str), Some("-"), "{}", menu.name);
            assert_ne!(r.last().map(String::as_str), Some("-"), "{}", menu.name);
            assert!(r.windows(2).all(|w| w != ["-", "-"]), "{}", menu.name);
        }
        let file = labels(&rows(&all[1], &none));
        // Open Recent is flattened under a heading.
        assert!(file.contains(&"# Open Recent".to_string()), "{file:?}");
        assert!(file.contains(&"Clear Menu".to_string()));
        let window = labels(&rows(&all[4], &none));
        assert!(!window.contains(&"Bring All to Front".to_string()));
        assert!(window.contains(&"a.md".to_string()));
    }

    #[test]
    fn the_windows_menu_lists_the_export_formats_under_a_heading() {
        let none = |_: &dyn Action| None;
        let all = menus::app_menus(&MenuState {
            exports: vec![
                ("text".into(), "Plain text".into()),
                ("page".into(), "Web page".into()),
            ],
            ..MenuState::default()
        });
        let file = labels(&rows(&all[1], &none));
        let at = file
            .iter()
            .position(|l| l == "# Export")
            .expect("an Export heading");
        assert_eq!(file[at + 1], "Plain text…");
        assert_eq!(file[at + 2], "Web page…");
    }

    /// A title bar like the window's: the menu button at the left, 100 px in, the bar 38 px high.
    struct Bar {
        menu: gpui::Entity<AppMenu>,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(600.)).h(px(300.)).child(
                div()
                    .h(px(38.))
                    .flex()
                    .flex_row()
                    .child(div().w(px(100.)))
                    .child(self.menu.clone()),
            )
        }
    }

    #[gpui::test]
    fn the_open_menu_sits_under_the_button_and_lines_up_with_its_left_edge(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
        });
        let (bar, cx) = cx.add_window_view(|_, cx| Bar {
            menu: gpui::AppContext::new(cx, AppMenu::new),
        });
        let menu = bar.read_with(cx, |bar, _| bar.menu.clone());
        cx.update(|window, cx| menu.update(cx, |menu, cx| menu.toggle(window, cx)));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let panels = cx
            .debug_bounds("app-menu-panels")
            .expect("the menu is drawn");
        // The button is 46 px wide and 38 px high, at x = 100. The panels start at its left edge
        // and directly under it, not one bar height further down.
        assert_eq!(panels.origin.x, px(100.), "left edge");
        assert_eq!(panels.origin.y, px(38.), "top edge");
    }

    #[test]
    fn a_lone_alt_tap_opens_the_menu() {
        let mut tap = AltTap::default();
        assert!(!tap.modifiers_changed(true, false));
        assert!(tap.modifiers_changed(false, false));
        // Alt with a key in between is a shortcut.
        assert!(!tap.modifiers_changed(true, false));
        tap.other_input();
        assert!(!tap.modifiers_changed(false, false));
        // Alt with another modifier is not a tap.
        assert!(!tap.modifiers_changed(true, true));
        assert!(!tap.modifiers_changed(false, false));
    }
}
