//! The banner a tab shows when the thing that drew its view stopped: a web extension's page
//! whose process ended, or a component extension's guest that trapped or missed its deadline.
//! The text is the core's and is safe, so the tab goes on as the core's text editor with this
//! bar above it.

use gpui::{
    ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::theme::Tokens;

/// The bar: `message`, and a button named `action` ("Reload", "Restart") that calls `on_click`.
pub fn stopped(
    t: &Tokens,
    id: impl Into<ElementId>,
    message: &str,
    action: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(6.))
        .bg(t.bg_elevated)
        .border_b_1()
        .border_color(t.border)
        .text_size(px(12.))
        .text_color(t.text_2)
        .child(message.to_string())
        .child(
            div()
                .id(id)
                .px(px(8.))
                .py(px(2.))
                .rounded(px(5.))
                .border_1()
                .border_color(t.border_strong)
                .text_color(t.text)
                .cursor_pointer()
                .child(action.to_string())
                .on_click(on_click),
        )
}
