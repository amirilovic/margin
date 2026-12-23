//! A Mermaid diagram in a large dialog with zoom and pan (Plan T17, item 6).
//!
//! While the person zooms or pans, the dialog shows the diagram's cached raster scaled. Once
//! they pause, it draws the visible part of the SVG again at the size shown, so text is sharp
//! at every zoom without a bitmap the size of the zoomed diagram.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, ClickEvent, Context, EventEmitter, FocusHandle, Focusable, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PinchEvent, Pixels, Point, Render, RenderImage, ScrollEvent, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, img, point, px,
};

use gpui::AppContext as _;

use super::diagram::{Diagram, rasterize_markup};
use crate::theme::{self, Tokens};

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 8.;
/// How long zooming or panning pauses before the visible part is drawn sharp again.
const SHARPEN_AFTER: Duration = Duration::from_millis(150);
const HEADER: f32 = 44.;
/// Room around the diagram when it fits.
const FIT_MARGIN: f32 = 24.;

/// What a key does in the dialog. ⌘+, ⌘− and ⌘0 arrive as the window zoom's actions, which
/// the dialog handles before the window does (a binding of its own would lose to the window's,
/// which have no context); the other keys come here when no binding took them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DialogKey {
    ZoomIn,
    ZoomOut,
    Fit,
    Close,
}

impl DialogKey {
    pub fn for_keystroke(keystroke: &gpui::Keystroke) -> Option<Self> {
        let m = &keystroke.modifiers;
        if keystroke.key == "escape" && !m.modified() {
            return Some(Self::Close);
        }
        if !m.platform || m.control || m.alt {
            return None;
        }
        match keystroke.key.as_str() {
            "=" | "+" => Some(Self::ZoomIn),
            "-" if !m.shift => Some(Self::ZoomOut),
            "0" if !m.shift => Some(Self::Fit),
            _ => None,
        }
    }
}

pub enum DiagramDialogEvent {
    Close,
}

/// Where and how big the diagram shows: the zoom, and where its top left corner sits in the
/// canvas, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl View {
    /// The view that shows the whole `diagram` (w, h) centred in a `canvas` (w, h).
    pub fn fit(diagram: (f32, f32), canvas: (f32, f32)) -> Self {
        let room = (
            (canvas.0 - 2. * FIT_MARGIN).max(1.),
            (canvas.1 - 2. * FIT_MARGIN).max(1.),
        );
        let zoom = (room.0 / diagram.0)
            .min(room.1 / diagram.1)
            .clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            zoom,
            x: (canvas.0 - diagram.0 * zoom) / 2.,
            y: (canvas.1 - diagram.1 * zoom) / 2.,
        }
    }

    /// Zooms by `factor`, keeping the diagram point under `at` (canvas pixels) in place.
    pub fn zoom_by(self, factor: f32, at: (f32, f32)) -> Self {
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let k = zoom / self.zoom;
        Self {
            zoom,
            x: at.0 - (at.0 - self.x) * k,
            y: at.1 - (at.1 - self.y) * k,
        }
    }

    /// The part of the diagram a `canvas` shows, in the diagram's own pixels: x, y, w, h.
    pub fn visible(self, canvas: (f32, f32)) -> [f32; 4] {
        [
            -self.x / self.zoom,
            -self.y / self.zoom,
            canvas.0 / self.zoom,
            canvas.1 / self.zoom,
        ]
    }
}

pub struct DiagramDialog {
    focus: FocusHandle,
    /// The block the diagram comes from.
    pub block: usize,
    diagram: Diagram,
    title: SharedString,
    view: Option<View>,
    /// Whether the view still fits: it fits again when the window changes size.
    fitted: bool,
    canvas: (f32, f32),
    /// The visible part drawn sharp, for the view and canvas it was drawn for.
    sharp: Option<(View, (f32, f32), Arc<RenderImage>)>,
    _sharpen: Option<Task<()>>,
    drag: Option<Point<Pixels>>,
}

impl EventEmitter<DiagramDialogEvent> for DiagramDialog {}

impl Focusable for DiagramDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiagramDialog {
    pub fn new(block: usize, diagram: Diagram, title: &str, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            block,
            diagram,
            title: title.to_string().into(),
            view: None,
            fitted: true,
            canvas: (0., 0.),
            sharp: None,
            _sharpen: None,
            drag: None,
        }
    }

    /// Shows a new drawing of the same diagram, after an edit or a theme change.
    pub fn set_diagram(&mut self, diagram: Diagram, cx: &mut Context<Self>) {
        if Arc::ptr_eq(&diagram.image, &self.diagram.image) {
            return;
        }
        let size_changed =
            diagram.width != self.diagram.width || diagram.height != self.diagram.height;
        self.diagram = diagram;
        self.sharp = None;
        if size_changed && self.fitted {
            self.view = None;
        }
        self.changed(cx);
    }

    pub fn image(&self) -> &Arc<RenderImage> {
        &self.diagram.image
    }

    pub fn zoom(&self) -> Option<f32> {
        self.view.map(|v| v.zoom)
    }

    /// Sets the zoom around the canvas centre. For captures and tests.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if let Some(view) = self.view {
            let center = (self.canvas.0 / 2., self.canvas.1 / 2.);
            self.set_view(view.zoom_by(zoom / view.zoom, center), cx);
        }
    }

    /// Pans by `dx`, `dy` logical pixels, as a drag does. For captures and tests.
    pub fn pan(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        if let Some(view) = self.view {
            self.set_view(
                View {
                    x: view.x + dx,
                    y: view.y + dy,
                    ..view
                },
                cx,
            );
        }
    }

    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.fitted = true;
        self.view = Some(View::fit(
            (self.diagram.width, self.diagram.height),
            self.canvas,
        ));
        self.changed(cx);
    }

    fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.fitted = false;
        self.view = Some(view);
        self.changed(cx);
    }

    fn zoom_step(&mut self, factor: f32, cx: &mut Context<Self>) {
        if let Some(view) = self.view {
            let center = (self.canvas.0 / 2., self.canvas.1 / 2.);
            self.set_view(view.zoom_by(factor, center), cx);
        }
    }

    /// The view changed: draw the visible part sharp once it stays put.
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(view) = self.view else { return };
        if self
            .sharp
            .as_ref()
            .is_some_and(|(v, c, _)| *v == view && *c == self.canvas)
        {
            return;
        }
        let canvas = self.canvas;
        let Some(markup) = self.diagram.crop(view.visible(canvas), canvas) else {
            return;
        };
        let svg = cx.svg_renderer();
        self._sharpen = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHARPEN_AFTER).await;
            let image = cx
                .background_spawn(async move { rasterize_markup(&markup, &svg) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(image) = image
                    && this.view == Some(view)
                    && this.canvas == canvas
                {
                    this.sharp = Some((view, canvas, image));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Whether the canvas shows the sharp drawing for the current view.
    pub fn is_sharp(&self) -> bool {
        self.sharp
            .as_ref()
            .is_some_and(|(v, c, _)| Some(*v) == self.view && *c == self.canvas)
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(DiagramDialogEvent::Close);
    }

    fn scroll(&mut self, event: &ScrollEvent, origin: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(view) = self.view else { return };
        let delta = event.delta.pixel_delta(px(20.));
        if event.modifiers.platform || event.modifiers.control {
            // Scrolling up zooms in; 100 points of scroll is about a factor of 2.7.
            let factor = (delta.y.as_f32() / 100.).exp();
            let at = event.position - origin;
            self.set_view(view.zoom_by(factor, (at.x.as_f32(), at.y.as_f32())), cx);
        } else {
            self.set_view(
                View {
                    x: view.x + delta.x.as_f32(),
                    y: view.y + delta.y.as_f32(),
                    ..view
                },
                cx,
            );
        }
    }

    fn pinch(&mut self, event: &PinchEvent, origin: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(view) = self.view else { return };
        let at = event.position - origin;
        self.set_view(
            view.zoom_by(1. + event.delta, (at.x.as_f32(), at.y.as_f32())),
            cx,
        );
    }

    fn render_controls(&self, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let fill = t.fill;
        let button = |id: &'static str, label: &'static str, tip: &'static str| {
            div()
                .id(id)
                .h(px(22.))
                .min_w(px(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover(move |s| s.bg(fill))
                .child(label)
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let percent = self
            .view
            .map(|v| format!("{}%", (v.zoom * 100.).round()))
            .unwrap_or_default();
        div()
            .absolute()
            .right(px(12.))
            .bottom(px(12.))
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(8.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .shadow(theme::popover_shadow(t))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(t.text)
            .child(
                button("dd-zoom-out", "−", crate::keys::hint("Zoom out (⌘−)"))
                    .text_size(px(15.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_step(0.8, cx))),
            )
            .child(
                div()
                    .min_w(px(44.))
                    .flex()
                    .justify_center()
                    .text_color(t.text_2)
                    .child(percent),
            )
            .child(
                button("dd-zoom-in", "+", crate::keys::hint("Zoom in (⌘+)"))
                    .text_size(px(15.))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_step(1.25, cx))),
            )
            .child(div().w(px(1.)).h(px(14.)).mx(px(2.)).bg(t.border_strong))
            .child(
                button("dd-fit", "Fit", crate::keys::hint("Fit the diagram (⌘0)"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fit(cx))),
            )
    }
}

impl Render for DiagramDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let viewport = window.viewport_size();
        let (vw, vh) = (viewport.width.as_f32(), viewport.height.as_f32());
        let (w, h) = ((vw * 0.9).round(), (vh * 0.9).round());
        let canvas = ((w - 2.).max(1.), (h - HEADER - 2.).max(1.));
        let origin = point(px((vw - w) / 2. + 1.), px((vh - h) / 2. + HEADER + 1.));
        if canvas != self.canvas {
            self.canvas = canvas;
            if self.fitted || self.view.is_none() {
                self.fit(cx);
            } else {
                self.changed(cx);
            }
        }
        if self.view.is_none() {
            self.fit(cx);
        }
        let view = self.view.unwrap_or(View {
            zoom: 1.,
            x: 0.,
            y: 0.,
        });

        // The sharp drawing of the visible part, or the whole raster scaled until it comes.
        let picture = match &self.sharp {
            Some((v, c, image)) if *v == view && *c == canvas => div()
                .absolute()
                .left_0()
                .top_0()
                .child(img(image.clone()).w(px(canvas.0)).h(px(canvas.1)))
                .into_any_element(),
            _ => div()
                .absolute()
                .left(px(view.x))
                .top(px(view.y))
                .child(
                    img(self.diagram.image.clone())
                        .w(px(self.diagram.width * view.zoom))
                        .h(px(self.diagram.height * view.zoom)),
                )
                .into_any_element(),
        };
        let surface: gpui::Hsla = if t.is_dark() {
            gpui::rgb(0x252527).into()
        } else {
            t.bg_panel
        };
        let fill = t.fill;
        let body = div()
            .id("dd-canvas")
            .relative()
            .w(px(canvas.0))
            .h(px(canvas.1))
            .overflow_hidden()
            .bg(surface)
            .cursor_grab()
            .child(picture)
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| this.scroll(e, origin, cx)))
            .on_pinch(cx.listener(move |this, e: &PinchEvent, _, cx| this.pinch(e, origin, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.drag = Some(e.position);
                }),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                let Some(last) = this.drag else { return };
                if e.pressed_button != Some(MouseButton::Left) {
                    this.drag = None;
                    return;
                }
                let d = e.position - last;
                this.drag = Some(e.position);
                this.pan(d.x.as_f32(), d.y.as_f32(), cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.drag = None),
            )
            .child(self.render_controls(&t, cx));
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
            .track_focus(&self.focus)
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
            .on_action(
                cx.listener(|this, _: &crate::menus::ZoomIn, _, cx| this.zoom_step(1.25, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::menus::ZoomOut, _, cx| this.zoom_step(0.8, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::menus::ActualSize, _, cx| this.fit(cx)))
            .on_action(cx.listener(|this, _: &super::view::Escape, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let Some(key) = DialogKey::for_keystroke(&event.keystroke) else {
                    return;
                };
                cx.stop_propagation();
                match key {
                    DialogKey::ZoomIn => this.zoom_step(1.25, cx),
                    DialogKey::ZoomOut => this.zoom_step(0.8, cx),
                    DialogKey::Fit => this.fit(cx),
                    DialogKey::Close => this.close(cx),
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn dialog_keys() {
        fn key(s: &'static str) -> Option<DialogKey> {
            gpui::Keystroke::parse(s)
                .ok()
                .and_then(|k| DialogKey::for_keystroke(&k))
        }
        assert_eq!(key("cmd-="), Some(DialogKey::ZoomIn));
        assert_eq!(key("cmd-+"), Some(DialogKey::ZoomIn));
        assert_eq!(key("cmd-shift-="), Some(DialogKey::ZoomIn));
        assert_eq!(key("cmd--"), Some(DialogKey::ZoomOut));
        assert_eq!(key("cmd-0"), Some(DialogKey::Fit));
        assert_eq!(key("escape"), Some(DialogKey::Close));
        assert_eq!(key("0"), None);
        assert_eq!(key("cmd-c"), None);
    }

    #[test]
    fn fit_centres_the_whole_diagram() {
        let v = View::fit((1000., 500.), (1048., 548.));
        assert_eq!(v.zoom, 1.);
        assert_eq!((v.x, v.y), (24., 24.));
        let v = View::fit((100., 100.), (2000., 2000.));
        assert_eq!(v.zoom, MAX_ZOOM);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let v = View {
            zoom: 1.,
            x: 10.,
            y: 20.,
        };
        let z = v.zoom_by(3., (110., 120.));
        assert_eq!(z.zoom, 3.);
        // The diagram point (100, 100) stays at canvas (110, 120).
        assert_eq!((100. * z.zoom + z.x, 100. * z.zoom + z.y), (110., 120.));
        assert_eq!(v.zoom_by(1000., (0., 0.)).zoom, MAX_ZOOM);
        assert_eq!(v.zoom_by(0.0001, (0., 0.)).zoom, MIN_ZOOM);
    }

    #[test]
    fn visible_part_in_diagram_pixels() {
        let v = View {
            zoom: 2.,
            x: -100.,
            y: 50.,
        };
        assert_eq!(v.visible((400., 300.)), [50., -25., 200., 150.]);
    }
}
