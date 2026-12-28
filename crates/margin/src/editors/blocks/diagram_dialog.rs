//! A figure in a large dialog with zoom and pan (Plan T17, item 6). The canvas is
//! [`ZoomCanvas`], which the figure view of a figure editor's tab shares.

use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use super::diagram::Diagram;
use super::zoom_canvas::ZoomCanvas;
pub use super::zoom_canvas::{DialogKey, MAX_ZOOM, MIN_ZOOM, View};
use crate::theme;

const HEADER: f32 = 44.;

pub enum DiagramDialogEvent {
    Close,
}

pub struct DiagramDialog {
    /// The block the diagram comes from.
    pub block: usize,
    canvas: Entity<ZoomCanvas>,
    title: SharedString,
}

impl EventEmitter<DiagramDialogEvent> for DiagramDialog {}

impl Focusable for DiagramDialog {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.canvas.read(cx).focus_handle(cx)
    }
}

impl DiagramDialog {
    pub fn new(block: usize, diagram: Diagram, title: &str, cx: &mut Context<Self>) -> Self {
        let t = theme::tokens(cx);
        let surface: gpui::Hsla = if t.is_dark() {
            gpui::rgb(0x252527).into()
        } else {
            t.bg_panel
        };
        Self {
            block,
            canvas: cx.new(|cx| ZoomCanvas::new(diagram, surface, false, None, cx)),
            title: title.to_string().into(),
        }
    }

    /// Shows a new drawing of the same diagram, after an edit or a theme change.
    pub fn set_diagram(&mut self, diagram: Diagram, cx: &mut Context<Self>) {
        self.canvas
            .update(cx, |canvas, cx| canvas.set_diagram(diagram, cx));
    }

    pub fn image(&self, cx: &App) -> std::sync::Arc<gpui::RenderImage> {
        self.canvas.read(cx).image().clone()
    }

    pub fn zoom(&self, cx: &App) -> Option<f32> {
        self.canvas.read(cx).zoom()
    }

    /// Sets the zoom around the canvas centre. For captures and tests.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.canvas
            .update(cx, |canvas, cx| canvas.set_zoom(zoom, cx));
    }

    /// Pans by `dx`, `dy` logical pixels, as a drag does. For captures and tests.
    pub fn pan(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.pan(dx, dy, cx));
    }

    /// The view as drawn: zoom and the corner's place in the canvas. For tests.
    pub fn view(&self, cx: &App) -> Option<View> {
        self.canvas.read(cx).view()
    }

    /// Zooms by `factor` keeping the point under `at` (canvas pixels) in place, as a pinch
    /// does. For captures and tests.
    pub fn zoom_at(&mut self, factor: f32, at: (f32, f32), cx: &mut Context<Self>) {
        self.canvas
            .update(cx, |canvas, cx| canvas.zoom_at(factor, at, cx));
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.fit(cx));
    }

    /// Whether the canvas shows the sharp drawing for the current view.
    pub fn is_sharp(&self, cx: &App) -> bool {
        self.canvas.read(cx).is_sharp()
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiagramDialogEvent::Close);
    }
}

impl Render for DiagramDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let viewport = window.viewport_size();
        let (vw, vh) = (viewport.width.as_f32(), viewport.height.as_f32());
        let (w, h) = ((vw * 0.9).round(), (vh * 0.9).round());
        let canvas = ((w - 2.).max(1.), (h - HEADER - 2.).max(1.));
        self.canvas.update(cx, |c, cx| c.set_canvas(canvas, cx));
        let fill = t.fill;
        let body = div()
            .w(px(canvas.0))
            .h(px(canvas.1))
            .child(self.canvas.clone());
        let header = div()
            .h(px(HEADER))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(t.border)
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .id("dd-close")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_color(t.text_2)
                    .hover(move |s| s.bg(fill))
                    .child("✕")
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Close (Esc)").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close(cx))),
            );
        let dialog = div()
            .id("diagram-dialog")
            .occlude()
            .w(px(w))
            .h(px(h))
            .flex()
            .flex_col()
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(12.))
            .shadow(theme::popover_shadow(&t))
            .overflow_hidden()
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .on_action(cx.listener(|this, _: &super::view::Escape, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if DialogKey::for_keystroke(&event.keystroke) == Some(DialogKey::Close) {
                    cx.stop_propagation();
                    this.close(cx);
                }
            }))
            .child(header)
            .child(body);
        div()
            .id("diagram-scrim")
            .w(px(vw))
            .h(px(vh))
            .occlude()
            .bg(gpui::black().opacity(if t.is_dark() { 0.40 } else { 0.18 }))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close(cx);
                }),
            )
            .child(dialog.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
    }
}
