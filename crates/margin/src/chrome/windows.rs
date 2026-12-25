//! Windows: no system title bar. GPUI hides it when `appears_transparent` is set and asks Margin
//! which parts of its own bar are the caption, the buttons and the drag area.

use gpui::AppContext as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ModifiersChangedEvent,
    ParentElement, Pixels, Stateful, Styled, TitlebarOptions, Window, WindowControlArea, div, px,
    rgb,
};

use super::ICON_FONT;
use super::menu::{AltTap, AppMenu};
use crate::menus::MenuState;
use crate::theme::Tokens;

pub fn titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Margin".into()),
        appears_transparent: true,
        traffic_light_position: None,
    }
}

/// Windows drags a window by the caption area Margin reports, so there is nothing to own.
pub const APP_OWNS_TITLEBAR_DRAG: bool = false;

/// The width of one caption button.
const CAPTION_BUTTON: f32 = 46.0;

/// The space between the menu button and the first tab.
const MENU_GAP: f32 = 8.0;

/// The red of the close button under the pointer, as Windows draws it.
const CLOSE_HOVER: u32 = 0xC42B1C;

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
        let button = |id: &'static str, glyph: &'static str, area: WindowControlArea| {
            let fill = t.fill_strong;
            let close = area == WindowControlArea::Close;
            div()
                .id(id)
                .w(px(CAPTION_BUTTON))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .font_family(ICON_FONT)
                .text_size(px(10.))
                .text_color(t.text)
                .window_control_area(area)
                .hover(move |s| {
                    if close {
                        s.bg(rgb(CLOSE_HOVER)).text_color(rgb(0xFFFFFF))
                    } else {
                        s.bg(fill)
                    }
                })
                .child(glyph)
        };
        Some(
            div()
                .flex()
                .flex_row()
                .flex_none()
                .h_full()
                // ChromeMinimize, ChromeMaximize or ChromeRestore, ChromeClose
                .child(button("caption-min", "\u{E921}", WindowControlArea::Min))
                .child(button(
                    "caption-max",
                    if maximized { "\u{E923}" } else { "\u{E922}" },
                    WindowControlArea::Max,
                ))
                .child(button(
                    "caption-close",
                    "\u{E8BB}",
                    WindowControlArea::Close,
                ))
                .into_any_element(),
        )
    }

    /// An area the person drags the window by. Windows moves the window itself and maximizes it
    /// on a double click.
    pub fn drag_area(&self, area: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
        area.window_control_area(WindowControlArea::Drag)
    }

    /// No resize strips: the system draws the frame.
    pub fn edges(&self, _: &Window) -> Vec<AnyElement> {
        Vec::new()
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
