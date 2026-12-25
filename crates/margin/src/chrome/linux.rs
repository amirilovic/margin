//! Linux: client-side decorations. Margin draws the title bar, the menu button and the caption
//! buttons itself, as on Windows. GPUI gives the window no frame (`WindowDecorations::Client`),
//! so the buttons call the window's own minimize, maximize and close, a press on an empty
//! title bar area starts the compositor's window move, and the window edges resize through
//! [`crate::chrome::resize`].

use gpui::AppContext as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ModifiersChangedEvent,
    ParentElement, Pixels, Stateful, StatefulInteractiveElement as _, Styled, TitlebarOptions,
    Window, div, px, rgb,
};

use super::menu::{AltTap, AppMenu};
use crate::menus::MenuState;
use crate::theme::Tokens;

/// How the window is decorated: Margin draws the frame.
pub const DECORATIONS: gpui::WindowDecorations = gpui::WindowDecorations::Client;

pub fn titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Margin".into()),
        appears_transparent: true,
        traffic_light_position: None,
    }
}

/// Unused on Linux: the compositor moves the window when Margin asks (`start_window_move`).
pub const APP_OWNS_TITLEBAR_DRAG: bool = false;

/// The width of one caption button.
const CAPTION_BUTTON: f32 = 46.0;

/// The space between the menu button and the first tab.
const MENU_GAP: f32 = 8.0;

/// The red of the close button under the pointer.
const CLOSE_HOVER: u32 = 0xC42B1C;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Caption {
    Minimize,
    Maximize,
    Close,
}

/// The menu button's panels and the Alt tap that opens them.
pub struct Chrome {
    menu: Entity<AppMenu>,
    alt: AltTap,
}

impl Chrome {
    pub fn new(cx: &mut App) -> Self {
        Chrome {
            menu: cx.new(AppMenu::new),
            alt: AltTap::default(),
        }
    }

    /// The menu button's width and the gap after it, so the first tab does not touch the button.
    pub fn leading_width(&self, _zoom: f32) -> Pixels {
        px(CAPTION_BUTTON + MENU_GAP)
    }

    /// The menu button, in the place the traffic lights take on macOS.
    pub fn leading(&self) -> Option<AnyElement> {
        Some(self.menu.clone().into_any_element())
    }

    /// Minimize, maximize or restore, and close, at the right edge.
    pub fn trailing(&self, window: &Window, t: &Tokens) -> Option<AnyElement> {
        let maximized = window.is_maximized();
        let button = |id: &'static str, glyph: &'static str, action: Caption| {
            let fill = t.fill_strong;
            let close = action == Caption::Close;
            div()
                .id(id)
                .w(px(CAPTION_BUTTON))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .font_family(super::ICON_FONT)
                .text_size(px(13.))
                .text_color(t.text)
                .cursor_pointer()
                .hover(move |s| {
                    if close {
                        s.bg(rgb(CLOSE_HOVER)).text_color(rgb(0xFFFFFF))
                    } else {
                        s.bg(fill)
                    }
                })
                .on_click(move |_, window, _| match action {
                    Caption::Minimize => window.minimize_window(),
                    Caption::Maximize => window.zoom_window(),
                    Caption::Close => window.remove_window(),
                })
                .child(glyph)
        };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_none()
                .h_full()
                .child(button("caption-min", "\u{2212}", Caption::Minimize))
                .child(button(
                    "caption-max",
                    if maximized { "\u{2750}" } else { "\u{25A1}" },
                    Caption::Maximize,
                ))
                .child(button("caption-close", "\u{2715}", Caption::Close))
                .into_any_element(),
        )
    }

    /// An area the person drags the window by. The workspace starts the move on a press and
    /// maximizes the window on a double click.
    pub fn drag_area(&self, area: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
        area
    }

    /// The resize strips along the window's edges.
    pub fn edges(&self, window: &Window) -> Vec<AnyElement> {
        super::resize::edges(window)
    }

    /// Tells the menu what the window shows now.
    pub fn sync_menus<V: 'static>(&self, state: &MenuState, cx: &mut Context<V>) {
        self.menu
            .update(cx, |menu, cx| menu.set_state(state.clone(), cx));
    }

    pub fn toggle_menu<V: 'static>(&self, window: &mut Window, cx: &mut Context<V>) {
        self.menu.update(cx, |menu, cx| menu.toggle(window, cx));
    }

    /// Alt pressed and released alone opens the menu.
    pub fn modifiers_changed<V: 'static>(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let m = event.modifiers;
        let others = m.control || m.shift || m.platform || m.function;
        if self.alt.modifiers_changed(m.alt, others) {
            self.toggle_menu(window, cx);
        }
    }

    /// A key or a mouse button went down, so a held Alt is part of a shortcut.
    pub fn other_input(&mut self) {
        self.alt.other_input();
    }
}
