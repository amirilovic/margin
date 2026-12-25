//! The window's resize edges. With client-side decorations the compositor draws no frame, so
//! Margin lays thin strips along the four edges and four corner squares over the window. A press
//! on one asks the compositor to start a resize from that edge (`start_window_resize`).

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, MouseButton, ResizeEdge, Styled as _,
    Window, div, px,
};

/// The width of the edge strips.
const EDGE: f32 = 4.0;
/// The side of the corner squares.
const CORNER: f32 = 10.0;

/// The strips and squares, or nothing while the window is maximized or full screen (it has no
/// edges to drag then).
pub fn edges(window: &Window) -> Vec<AnyElement> {
    if window.is_maximized() || window.is_fullscreen() || !window.is_resizable() {
        return Vec::new();
    }
    let zone = |id: &'static str, edge: ResizeEdge| {
        let base = div().id(id).absolute().occlude();
        let base = match edge {
            ResizeEdge::Top => base.top_0().left(px(CORNER)).right(px(CORNER)).h(px(EDGE)),
            ResizeEdge::Bottom => base
                .bottom_0()
                .left(px(CORNER))
                .right(px(CORNER))
                .h(px(EDGE)),
            ResizeEdge::Left => base.left_0().top(px(CORNER)).bottom(px(CORNER)).w(px(EDGE)),
            ResizeEdge::Right => base
                .right_0()
                .top(px(CORNER))
                .bottom(px(CORNER))
                .w(px(EDGE)),
            ResizeEdge::TopLeft => base.top_0().left_0().size(px(CORNER)),
            ResizeEdge::TopRight => base.top_0().right_0().size(px(CORNER)),
            ResizeEdge::BottomLeft => base.bottom_0().left_0().size(px(CORNER)),
            ResizeEdge::BottomRight => base.bottom_0().right_0().size(px(CORNER)),
        };
        let base = match edge {
            ResizeEdge::Top | ResizeEdge::Bottom => base.cursor_ns_resize(),
            ResizeEdge::Left | ResizeEdge::Right => base.cursor_ew_resize(),
            ResizeEdge::TopLeft | ResizeEdge::BottomRight => base.cursor_nwse_resize(),
            ResizeEdge::TopRight | ResizeEdge::BottomLeft => base.cursor_nesw_resize(),
        };
        base.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
        .into_any_element()
    };
    vec![
        zone("resize-top", ResizeEdge::Top),
        zone("resize-bottom", ResizeEdge::Bottom),
        zone("resize-left", ResizeEdge::Left),
        zone("resize-right", ResizeEdge::Right),
        zone("resize-top-left", ResizeEdge::TopLeft),
        zone("resize-top-right", ResizeEdge::TopRight),
        zone("resize-bottom-left", ResizeEdge::BottomLeft),
        zone("resize-bottom-right", ResizeEdge::BottomRight),
    ]
}
