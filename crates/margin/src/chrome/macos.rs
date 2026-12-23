//! macOS: a transparent title bar with the traffic lights inset into Margin's own bar.

use gpui::{TitlebarOptions, point, px};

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
