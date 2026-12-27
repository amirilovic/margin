//! A diagram on a canvas with zoom and pan, shared by the expanded-diagram dialog and the
//! figure view of a figure editor's tab.
//!
//! While the person zooms or pans, the canvas shows the diagram's cached raster scaled. Once
//! they pause, it draws the visible part of the SVG again at the size shown, so text is sharp
//! at every zoom without a bitmap the size of the zoomed diagram.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, Bounds, ClickEvent, Context, FocusHandle, Focusable, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    PinchEvent, Pixels, Point, Render, RenderImage, ScrollEvent, StatefulInteractiveElement,
    Styled, Task, Window, canvas, div, img, px,
};

use gpui::AppContext as _;
use gpui::prelude::FluentBuilder as _;

use super::diagram::{Diagram, rasterize_markup};
use crate::theme::{self, Tokens};

pub const MIN_ZOOM: f32 = 0.1;
pub const MAX_ZOOM: f32 = 8.;
/// How long zooming or panning pauses before the visible part is drawn sharp again.
const SHARPEN_AFTER: Duration = Duration::from_millis(150);
/// Room around the diagram when it fits.
const FIT_MARGIN: f32 = 24.;
/// How much of the drawn diagram stays on the canvas, per axis, in logical pixels. A diagram
/// drawn smaller than this, or a canvas smaller than this, keeps all of it.
const KEEP_VISIBLE: f32 = 64.;

/// What a key does on the canvas. ⌘+, ⌘− and ⌘0 arrive as the window zoom's actions, which
/// the canvas handles before the window does (a binding of its own would lose to the window's,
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

    /// Moves the view so that at least [`KEEP_VISIBLE`] pixels of the drawn `diagram` (w, h)
    /// stay on the `canvas` (w, h) on each axis. The zoom is not touched. A canvas that is not
    /// laid out yet leaves the view as it is.
    pub fn clamp(self, diagram: (f32, f32), canvas: (f32, f32)) -> Self {
        if !(canvas.0 > 0. && canvas.1 > 0.) {
            return self;
        }
        Self {
            zoom: self.zoom,
            x: clamp_axis(self.x, diagram.0 * self.zoom, canvas.0),
            y: clamp_axis(self.y, diagram.1 * self.zoom, canvas.1),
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

/// Keeps `keep` pixels of a drawn size `drawn` on an axis of length `canvas`, where `pos` is
/// the drawn part's start.
fn clamp_axis(pos: f32, drawn: f32, canvas: f32) -> f32 {
    let keep = KEEP_VISIBLE.min(drawn).min(canvas);
    let (lo, hi) = (keep - drawn, canvas - keep);
    if pos.is_nan() || lo.is_nan() || hi.is_nan() || lo > hi {
        return (canvas - drawn) / 2.;
    }
    pos.clamp(lo, hi)
}

pub struct ZoomCanvas {
    focus: FocusHandle,
    diagram: Diagram,
    /// What the canvas is drawn on.
    surface: Hsla,
    /// Whether the canvas takes its size from its layout (a tab) or is told it (the dialog).
    measured: bool,
    /// Where the canvas was last laid out, written by its paint.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    view: Option<View>,
    /// Whether the view still fits: it fits again when the canvas changes size.
    fitted: bool,
    canvas: (f32, f32),
    /// The visible part drawn sharp, for the view and canvas it was drawn for.
    sharp: Option<(View, (f32, f32), Arc<RenderImage>)>,
    _sharpen: Option<Task<()>>,
    drag: Option<Point<Pixels>>,
}

impl Focusable for ZoomCanvas {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ZoomCanvas {
    /// A canvas that takes the focus of `focus`, or has one of its own, of a size it is told ([`Self::set_canvas`]) when `measured` is false, or of its
    /// own layout when true.
    pub fn new(
        diagram: Diagram,
        surface: Hsla,
        measured: bool,
        focus: Option<FocusHandle>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus: focus.unwrap_or_else(|| cx.focus_handle()),
            diagram,
            surface,
            measured,
            bounds: Rc::default(),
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
        if size_changed {
            if self.fitted {
                self.view = None;
            } else {
                self.clamp_view();
            }
        }
        self.changed(cx);
    }

    /// The colour the canvas is drawn on, changed with the theme.
    pub fn set_surface(&mut self, surface: Hsla, cx: &mut Context<Self>) {
        if self.surface != surface {
            self.surface = surface;
            cx.notify();
        }
    }

    pub fn image(&self) -> &Arc<RenderImage> {
        &self.diagram.image
    }

    pub fn zoom(&self) -> Option<f32> {
        self.view.map(|v| v.zoom)
    }

    /// The view as drawn. For tests.
    pub fn view(&self) -> Option<View> {
        self.view
    }

    /// The diagram's size and the canvas's. For tests.
    #[cfg(test)]
    pub fn sizes(&self) -> ((f32, f32), (f32, f32)) {
        ((self.diagram.width, self.diagram.height), self.canvas)
    }

    /// Whether the view fits the whole diagram.
    pub fn is_fitted(&self) -> bool {
        self.fitted
    }

    /// Tells the canvas its size, when it is not measured. It fits again when it was fitted.
    pub fn set_canvas(&mut self, canvas: (f32, f32), cx: &mut Context<Self>) {
        if canvas == self.canvas {
            return;
        }
        self.canvas = canvas;
        if self.fitted || self.view.is_none() {
            self.fit(cx);
        } else {
            self.clamp_view();
            self.changed(cx);
        }
    }

    /// Pulls a moved view back so part of the diagram shows. `fitted` stays as it was.
    fn clamp_view(&mut self) {
        let diagram = (self.diagram.width, self.diagram.height);
        self.view = self.view.map(|v| v.clamp(diagram, self.canvas));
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
        self.view = Some(view.clamp((self.diagram.width, self.diagram.height), self.canvas));
        self.changed(cx);
    }

    /// Zooms by `factor` about the canvas centre, as ⌘+ and ⌘− do.
    pub fn zoom_step(&mut self, factor: f32, cx: &mut Context<Self>) {
        if let Some(view) = self.view {
            let center = (self.canvas.0 / 2., self.canvas.1 / 2.);
            self.set_view(view.zoom_by(factor, center), cx);
        }
    }

    /// Zooms by `factor` keeping the diagram point under `at` (canvas pixels) in place, as a
    /// pinch or ⌘-scroll does.
    pub fn zoom_at(&mut self, factor: f32, at: (f32, f32), cx: &mut Context<Self>) {
        if let Some(view) = self.view {
            self.set_view(view.zoom_by(factor, at), cx);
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

    fn origin(&self) -> Point<Pixels> {
        self.bounds.get().origin
    }

    fn scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(view) = self.view else { return };
        let delta = event.delta.pixel_delta(px(20.));
        if event.modifiers.platform || event.modifiers.control {
            // Scrolling up zooms in; 100 points of scroll is about a factor of 2.7.
            let factor = (delta.y.as_f32() / 100.).exp();
            let at = event.position - self.origin();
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

    fn pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        let at = event.position - self.origin();
        self.zoom_at(1. + event.delta, (at.x.as_f32(), at.y.as_f32()), cx);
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

impl Render for ZoomCanvas {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        if self.measured {
            let size = self.bounds.get().size;
            let measured = (size.width.as_f32().max(1.), size.height.as_f32().max(1.));
            if size.width.as_f32() > 0. && size.height.as_f32() > 0. {
                self.set_canvas(measured, cx);
            }
        }
        if self.view.is_none() && self.canvas.0 > 0. {
            self.fit(cx);
        }
        let canvas_size = self.canvas;
        let view = self.view.unwrap_or(View {
            zoom: 1.,
            x: 0.,
            y: 0.,
        });

        // The sharp drawing of the visible part, or the whole raster scaled until it comes.
        let picture = match &self.sharp {
            Some((v, c, image)) if *v == view && *c == canvas_size => div()
                .absolute()
                .left_0()
                .top_0()
                .child(img(image.clone()).w(px(canvas_size.0)).h(px(canvas_size.1)))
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
        // Records where the canvas is laid out, and asks for a frame when a measured canvas
        // changed size.
        let bounds = self.bounds.clone();
        let measured = self.measured;
        let weak = cx.weak_entity();
        let tracker = canvas(
            move |b, window: &mut Window, cx: &mut App| {
                let old = bounds.replace(b);
                if measured && old.size != b.size {
                    weak.update(cx, |_, cx| cx.notify()).ok();
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        div()
            .id("dd-canvas")
            .track_focus(&self.focus)
            .relative()
            .when(measured, |d| d.size_full())
            .when(!measured, |d| d.w(px(canvas_size.0)).h(px(canvas_size.1)))
            .overflow_hidden()
            .bg(self.surface)
            .cursor_grab()
            .child(tracker)
            .child(picture)
            .on_action(
                cx.listener(|this, _: &crate::menus::ZoomIn, _, cx| this.zoom_step(1.25, cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::menus::ZoomOut, _, cx| this.zoom_step(0.8, cx)),
            )
            .on_action(cx.listener(|this, _: &crate::menus::ActualSize, _, cx| this.fit(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match DialogKey::for_keystroke(&event.keystroke) {
                    Some(DialogKey::ZoomIn) => this.zoom_step(1.25, cx),
                    Some(DialogKey::ZoomOut) => this.zoom_step(0.8, cx),
                    Some(DialogKey::Fit) => this.fit(cx),
                    // Closing is the dialog's.
                    Some(DialogKey::Close) | None => return,
                }
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.scroll(e, cx)))
            .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| this.pinch(e, cx)))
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
            .child(self.render_controls(&t, cx))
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

    const CANVAS: (f32, f32) = (800., 600.);

    /// How many logical pixels of the drawn diagram are on the canvas, per axis.
    fn on_canvas(v: View, diagram: (f32, f32), canvas: (f32, f32)) -> (f32, f32) {
        let span = |pos: f32, drawn: f32, len: f32| (pos + drawn).min(len) - pos.max(0.);
        (
            span(v.x, diagram.0 * v.zoom, canvas.0),
            span(v.y, diagram.1 * v.zoom, canvas.1),
        )
    }

    #[test]
    fn fit_centres_the_whole_diagram() {
        let v = View::fit((1000., 500.), (1048., 548.));
        assert_eq!(v.zoom, 1.);
        assert_eq!((v.x, v.y), (24., 24.));
        let v = View::fit((100., 100.), (2000., 2000.));
        assert_eq!(v.zoom, MAX_ZOOM);
        // A diagram larger than the canvas shrinks to show whole, centred.
        let v = View::fit((2000., 1000.), (1048., 548.));
        assert!((v.zoom - 0.5).abs() < 1e-6);
        assert!((v.x - 24.).abs() < 1e-3 && (v.y - 24.).abs() < 1e-3);
        // A small diagram in a large canvas scales up past 100%, within the margin, centred.
        let v = View::fit((200., 100.), CANVAS);
        assert!(v.zoom > 1. && v.zoom <= MAX_ZOOM);
        assert!(200. * v.zoom <= CANVAS.0 - 2. * FIT_MARGIN + 1e-3);
        assert!(100. * v.zoom <= CANVAS.1 - 2. * FIT_MARGIN + 1e-3);
        assert!((v.x - (CANVAS.0 - 200. * v.zoom) / 2.).abs() < 1e-3);
        assert!((v.y - (CANVAS.1 - 100. * v.zoom) / 2.).abs() < 1e-3);
        // The fit is already inside the clamp.
        assert_eq!(v.clamp((200., 100.), CANVAS), v);
    }

    #[test]
    fn panning_far_keeps_part_of_the_diagram_on_the_canvas() {
        let diagram = (200., 100.);
        let start = View::fit(diagram, CANVAS);
        for (dx, dy) in [
            (10_000., 0.),
            (-10_000., 0.),
            (0., 10_000.),
            (0., -10_000.),
            (10_000., 10_000.),
            (-10_000., -10_000.),
        ] {
            let v = View {
                x: start.x + dx,
                y: start.y + dy,
                ..start
            }
            .clamp(diagram, CANVAS);
            let (w, h) = on_canvas(v, diagram, CANVAS);
            assert!(
                w >= KEEP_VISIBLE - 1e-3 && h >= KEEP_VISIBLE - 1e-3,
                "{dx} {dy}"
            );
            assert_eq!(v.zoom, start.zoom);
        }
    }

    #[test]
    fn zooming_to_the_maximum_far_from_the_diagram_keeps_part_of_it() {
        let diagram = (200., 100.);
        let start = View::fit(diagram, CANVAS);
        for at in [(0., 0.), (800., 600.), (800., 0.), (0., 600.)] {
            let v = start.zoom_by(1000., at).clamp(diagram, CANVAS);
            assert_eq!(v.zoom, MAX_ZOOM);
            let (w, h) = on_canvas(v, diagram, CANVAS);
            assert!(w >= KEEP_VISIBLE - 1e-3 && h >= KEEP_VISIBLE - 1e-3);
        }
    }

    #[test]
    fn a_large_diagram_can_reach_each_edge_and_corner() {
        let diagram = (2000., 1500.);
        let zoom = 1.;
        let left = View {
            zoom,
            x: 10_000.,
            y: 0.,
        }
        .clamp(diagram, CANVAS);
        assert!(
            left.x >= 0. && left.x < CANVAS.0,
            "left edge inside the canvas"
        );
        let right = View {
            zoom,
            x: -10_000.,
            y: 0.,
        }
        .clamp(diagram, CANVAS);
        assert!(right.x + diagram.0 * zoom <= CANVAS.0, "right edge inside");
        assert!(right.x + diagram.0 * zoom > 0.);
        let top = View {
            zoom,
            x: 0.,
            y: 10_000.,
        }
        .clamp(diagram, CANVAS);
        assert!(top.y >= 0. && top.y < CANVAS.1, "top edge inside");
        let bottom = View {
            zoom,
            x: 0.,
            y: -10_000.,
        }
        .clamp(diagram, CANVAS);
        assert!(
            bottom.y + diagram.1 * zoom <= CANVAS.1,
            "bottom edge inside"
        );
        assert!(bottom.y + diagram.1 * zoom > 0.);
        // A view that already shows part of it is not moved.
        let inside = View {
            zoom,
            x: -300.,
            y: -200.,
        };
        assert_eq!(inside.clamp(diagram, CANVAS), inside);
    }

    #[test]
    fn a_smaller_canvas_or_diagram_pulls_a_moved_view_back() {
        let moved = View {
            zoom: 2.,
            x: 700.,
            y: 500.,
        };
        // On an 800 by 600 canvas this shows a good part of a 200 by 100 diagram.
        assert_eq!(moved.clamp((200., 100.), CANVAS), moved);
        // A canvas of 300 by 200 leaves it off to the right and below.
        let v = moved.clamp((200., 100.), (300., 200.));
        let (w, h) = on_canvas(v, (200., 100.), (300., 200.));
        assert!(w >= KEEP_VISIBLE - 1e-3 && h >= KEEP_VISIBLE - 1e-3);
        // The same view over a diagram that shrank to 20 by 20 keeps all of it.
        let v = View {
            zoom: 1.,
            x: -500.,
            y: 900.,
        }
        .clamp((20., 20.), CANVAS);
        let (w, h) = on_canvas(v, (20., 20.), CANVAS);
        assert!((w - 20.).abs() < 1e-3 && (h - 20.).abs() < 1e-3);
    }

    #[test]
    fn a_tiny_diagram_stays_wholly_on_the_canvas() {
        let v = View {
            zoom: 1.,
            x: 5_000.,
            y: -5_000.,
        }
        .clamp((30., 10.), CANVAS);
        assert!(v.x >= 0. && v.x + 30. <= CANVAS.0);
        assert!(v.y >= 0. && v.y + 10. <= CANVAS.1);
    }

    #[test]
    fn a_canvas_not_laid_out_leaves_the_view_alone() {
        let v = View {
            zoom: 3.,
            x: -9_000.,
            y: 9_000.,
        };
        assert_eq!(v.clamp((200., 100.), (0., 0.)), v);
        assert_eq!(v.clamp((200., 100.), (800., 0.)), v);
    }

    fn canvas_of(
        width: u32,
        height: u32,
        size: (f32, f32),
        cx: &mut gpui::TestAppContext,
    ) -> gpui::Entity<ZoomCanvas> {
        let svg = cx.update(|cx| cx.svg_renderer());
        let diagram = super::super::diagram::test_diagram(width, height, &svg).unwrap();
        let canvas = cx.new(|cx| ZoomCanvas::new(diagram, gpui::black(), false, None, cx));
        canvas.update(cx, |c, cx| c.set_canvas(size, cx));
        canvas
    }

    fn visible_enough(c: &ZoomCanvas) -> bool {
        let v = c.view().unwrap();
        let (w, h) = on_canvas(v, (c.diagram.width, c.diagram.height), c.canvas);
        let need = |len: f32, canvas: f32| KEEP_VISIBLE.min(len * v.zoom).min(canvas);
        w >= need(c.diagram.width, c.canvas.0) - 1e-3
            && h >= need(c.diagram.height, c.canvas.1) - 1e-3
    }

    #[gpui::test]
    fn the_canvas_keeps_the_diagram_in_view_through_every_gesture(cx: &mut gpui::TestAppContext) {
        let canvas = canvas_of(200, 100, CANVAS, cx);
        let fitted = canvas.read_with(cx, |c, _| c.view().unwrap());
        assert!(fitted.zoom > 1.);
        assert!(canvas.read_with(cx, |c, _| c.is_fitted()));
        for (dx, dy) in [
            (-10_000., -10_000.),
            (10_000., 10_000.),
            (-10_000., 10_000.),
        ] {
            canvas.update(cx, |c, cx| {
                c.pan(dx, dy, cx);
                assert!(visible_enough(c));
            });
        }
        canvas.update(cx, |c, cx| {
            c.fit(cx);
            c.zoom_at(1000., (0., 0.), cx);
            assert_eq!(c.zoom(), Some(MAX_ZOOM));
            assert!(visible_enough(c));
            c.set_zoom(0.01, cx);
            assert_eq!(c.zoom(), Some(MIN_ZOOM));
            assert!(visible_enough(c));
            // Fit shows the whole diagram, centred, as on open.
            c.fit(cx);
        });
        assert_eq!(canvas.read_with(cx, |c, _| c.view().unwrap()), fitted);
    }

    #[gpui::test]
    fn a_resize_refits_a_fitted_view_and_only_clamps_a_moved_one(cx: &mut gpui::TestAppContext) {
        let canvas = canvas_of(200, 100, CANVAS, cx);
        canvas.update(cx, |c, cx| c.set_canvas((1000., 700.), cx));
        let refit = canvas.read_with(cx, |c, _| c.view().unwrap());
        assert_eq!(refit, View::fit((200., 100.), (1000., 700.)));
        assert!(canvas.read_with(cx, |c, _| c.is_fitted()));
        // A moved view keeps its place when the canvas grows ...
        canvas.update(cx, |c, cx| c.pan(100., 50., cx));
        let moved = canvas.read_with(cx, |c, _| c.view().unwrap());
        canvas.update(cx, |c, cx| c.set_canvas((1200., 900.), cx));
        assert_eq!(canvas.read_with(cx, |c, _| c.view().unwrap()), moved);
        assert!(!canvas.read_with(cx, |c, _| c.is_fitted()));
        // ... and is pulled back when the canvas shrinks under it.
        canvas.update(cx, |c, cx| c.pan(1_000., 1_000., cx));
        canvas.update(cx, |c, cx| c.set_canvas((300., 200.), cx));
        canvas.read_with(cx, |c, _| {
            assert!(visible_enough(c));
            assert!(!c.is_fitted());
        });
    }

    #[gpui::test]
    fn a_smaller_diagram_after_an_edit_stays_in_view(cx: &mut gpui::TestAppContext) {
        let canvas = canvas_of(2000, 1000, CANVAS, cx);
        canvas.update(cx, |c, cx| {
            c.zoom_at(4., (400., 300.), cx);
            c.pan(-3_000., -3_000., cx);
        });
        let svg = cx.update(|cx| cx.svg_renderer());
        let smaller = super::super::diagram::test_diagram(40, 30, &svg).unwrap();
        canvas.update(cx, |c, cx| {
            c.set_diagram(smaller, cx);
            assert!(!c.is_fitted());
            assert!(visible_enough(c));
        });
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
