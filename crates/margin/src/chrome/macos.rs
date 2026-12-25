//! macOS: a transparent title bar with the traffic lights inset into Margin's own bar, and the
//! system menu bar.

use gpui::{
    AnyElement, App, Context, ModifiersChangedEvent, Pixels, Stateful, TitlebarOptions, Window,
    point, px,
};

use crate::menus::MenuState;
use crate::theme::Tokens;

pub fn titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Margin".into()),
        appears_transparent: true,
        traffic_light_position: Some(point(px(13.), px(13.))),
    }
}

/// The tabs sit in the title bar, so AppKit must not move the window when a tab is dragged:
/// Margin moves it from its own empty title bar areas (`window_drag_area`).
pub const APP_OWNS_TITLEBAR_DRAG: bool = true;

/// The window's frame state: nothing, because AppKit owns the traffic lights and the menu bar.
pub struct Chrome;

impl Chrome {
    pub fn new(_: &mut App) -> Self {
        Chrome
    }

    /// Room for the traffic lights. AppKit draws them at the same size at any zoom, so the room
    /// is 84 points, not 84 pixels.
    pub fn leading_width(&self, zoom: f32) -> Pixels {
        px(84. / zoom)
    }

    /// Nothing is drawn over the traffic lights.
    pub fn leading(&self) -> Option<AnyElement> {
        None
    }

    /// No caption buttons: the traffic lights are on the left.
    pub fn trailing(&self, _: &Window, _: &Tokens) -> Option<AnyElement> {
        None
    }

    /// An area the person drags the window by.
    pub fn drag_area(&self, area: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
        area
    }

    /// No resize strips: the system draws the frame.
    pub fn edges(&self, _: &Window) -> Vec<AnyElement> {
        Vec::new()
    }

    /// The system menu bar shows the menus.
    pub fn sync_menus<V: 'static>(&self, _: &MenuState, _: &mut Context<V>) {}

    pub fn toggle_menu<V: 'static>(&self, _: &mut Window, _: &mut Context<V>) {}

    pub fn modifiers_changed<V: 'static>(
        &mut self,
        _: &ModifiersChangedEvent,
        _: &mut Window,
        _: &mut Context<V>,
    ) {
    }

    pub fn other_input(&mut self) {}
}
