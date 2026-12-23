//! Windows: no system title bar. GPUI hides it when `appears_transparent` is set and asks Margin
//! which parts of its own bar are the caption, the buttons and the drag area.

use gpui::TitlebarOptions;

pub fn titlebar_options() -> TitlebarOptions {
    TitlebarOptions {
        title: Some("Margin".into()),
        appears_transparent: true,
        traffic_light_position: None,
    }
}

/// Windows drags a window by the caption area Margin reports, so there is nothing to own.
pub const APP_OWNS_TITLEBAR_DRAG: bool = false;
