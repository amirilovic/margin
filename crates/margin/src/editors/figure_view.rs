//! The rendered view of a figure editor: the whole text of the file drawn by one of its
//! extension's figure modules, with zoom and pan ([`ZoomCanvas`]). It reads the same
//! [`EditorState`] as the source and never writes to it, so opening a file draws it and leaves
//! its bytes alone. A source the module cannot draw shows the module's message above the text.

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use gpui_component::input::EditorState;

use super::blocks::diagram::{self, Cache, DiagramTheme, Key, Outcome, Slot};
use super::blocks::zoom_canvas::ZoomCanvas;
use crate::component::figure::Figure;
use crate::theme::{self, Tokens};

/// What the view shows now.
enum Shown {
    /// The first drawing is on its way.
    Waiting,
    /// The text is blank, so the canvas is empty and there is nothing to draw.
    Blank,
    /// A drawing, on the canvas.
    Drawn(Key),
    /// The module's message for the source, and the source under it.
    Message(String),
}

pub struct FigureView {
    state: Entity<EditorState>,
    figure: Arc<Figure>,
    canvas: Option<Entity<ZoomCanvas>>,
    cache: Cache<Outcome>,
    shown: Shown,
    /// The source and theme the view should show, which may still be drawing.
    wanted: Option<Key>,
    wait: Option<Task<()>>,
    raster: Option<Task<()>>,
    /// How many times the module was asked to draw. For tests.
    renders: usize,
    scale: f32,
    focus: FocusHandle,
}

impl FigureView {
    pub fn new(state: Entity<EditorState>, figure: Arc<Figure>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            state,
            figure,
            canvas: None,
            cache: Cache::new(16),
            shown: Shown::Waiting,
            wanted: None,
            wait: None,
            raster: None,
            renders: 0,
            scale: 2.,
            focus: cx.focus_handle(),
        };
        view.refresh(false, cx);
        view
    }

    fn source(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    fn key(&self, cx: &App) -> (Key, DiagramTheme) {
        let t = theme::tokens(cx);
        let theme = DiagramTheme::from_tokens(t, t.bg_editor);
        let key = Key {
            lang: String::new(),
            source: self.source(cx),
            theme: theme.key(),
        };
        (key, theme)
    }

    /// The text changed: draws it again once the typing pauses.
    pub fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh(true, cx);
    }

    /// The tab shows the drawing again: draws the current text at once, with no debounce.
    pub fn shown_again(&mut self, cx: &mut Context<Self>) {
        self.refresh(false, cx);
    }

    /// How many times the module was asked to draw. For tests.
    pub fn render_count(&self) -> usize {
        self.renders
    }

    /// The message shown instead of a drawing, when the module could not draw the source.
    pub fn message(&self) -> Option<&str> {
        match &self.shown {
            Shown::Message(message) => Some(message),
            _ => None,
        }
    }

    /// Whether a drawing is on the canvas for the text and theme now.
    pub fn is_drawn(&self, cx: &App) -> bool {
        matches!((&self.shown, self.key(cx).0), (Shown::Drawn(k), now) if *k == now)
    }

    /// The canvas, while a drawing shows.
    pub fn canvas(&self) -> Option<&Entity<ZoomCanvas>> {
        match self.shown {
            Shown::Drawn(_) => self.canvas.as_ref(),
            _ => None,
        }
    }

    /// Asks for the drawing of the text and theme now. `debounce` waits for a pause in typing
    /// before the module is asked.
    fn refresh(&mut self, debounce: bool, cx: &mut Context<Self>) {
        let (key, theme) = self.key(cx);
        if self.wanted.as_ref() == Some(&key) {
            return;
        }
        self.wanted = Some(key.clone());
        self.wait = None;
        if key.source.trim().is_empty() {
            self.raster = None;
            self.shown = Shown::Blank;
            cx.notify();
            return;
        }
        match self.cache.get(&key) {
            Some(Slot::Done(outcome)) => {
                let outcome = outcome.clone();
                self.apply(key, outcome, cx);
            }
            Some(Slot::Pending) => {}
            None if debounce => {
                self.wait = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(diagram::DEBOUNCE).await;
                    this.update(cx, |this, cx| this.start(key, theme, cx)).ok();
                }));
            }
            None => self.start(key, theme, cx),
        }
        cx.notify();
    }

    /// Draws `key` off the main thread and stores the outcome.
    fn start(&mut self, key: Key, theme: DiagramTheme, cx: &mut Context<Self>) {
        if !self.cache.begin(key.clone()) {
            return;
        }
        self.renders += 1;
        let svg = cx.svg_renderer();
        let figure = self.figure.clone();
        let source = key.source.clone();
        let work = cx.background_spawn(async move {
            let outcome = diagram::render(&figure, &source, &theme, &svg);
            diagram::release_freed_memory_soon();
            outcome
        });
        cx.spawn(async move |this, cx| {
            let outcome = work.await;
            this.update(cx, |this, cx| {
                this.cache.finish(key.clone(), outcome.clone());
                if this.wanted.as_ref() == Some(&key) {
                    this.apply(key, outcome, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows `outcome` for `key`: the drawing once its pixels are ready, or the message.
    fn apply(&mut self, key: Key, outcome: Outcome, cx: &mut Context<Self>) {
        let message = match outcome {
            Outcome::Drawn(svg) => {
                let (w, h) = diagram::raster_size(svg.width, svg.height, self.scale);
                let renderer = cx.svg_renderer();
                let markup = svg.markup.clone();
                let work = cx.background_spawn(async move {
                    let image = diagram::rasterize_at(&markup, w, h, &renderer);
                    diagram::release_freed_memory_soon();
                    image
                });
                self.raster = Some(cx.spawn(async move |this, cx| {
                    let image = work.await;
                    this.update(cx, |this, cx| {
                        if this.wanted.as_ref() != Some(&key) {
                            return;
                        }
                        let Some(image) = image else {
                            this.shown =
                                Shown::Message("The diagram could not be drawn.".to_string());
                            cx.notify();
                            return;
                        };
                        let drawing = svg.with_image(image);
                        let t = theme::tokens(cx);
                        let surface = t.bg_editor;
                        let focus = this.focus.clone();
                        match &this.canvas {
                            Some(canvas) => canvas.update(cx, |canvas, cx| {
                                canvas.set_surface(surface, cx);
                                canvas.set_diagram(drawing, cx);
                            }),
                            None => {
                                this.canvas = Some(cx.new(|cx| {
                                    ZoomCanvas::new(drawing, surface, true, Some(focus), cx)
                                }));
                            }
                        }
                        this.shown = Shown::Drawn(key);
                        cx.notify();
                    })
                    .ok();
                }));
                return;
            }
            Outcome::Error(message) => message,
            Outcome::Unsupported(kind) => format!("Margin can't draw {kind} diagrams."),
            Outcome::TooSlow => format!(
                "This diagram took longer than {} seconds to draw.",
                diagram::DEADLINE.as_secs()
            ),
        };
        self.raster = None;
        self.shown = Shown::Message(message);
        cx.notify();
    }

    fn render_message(&self, message: &str, t: &Tokens, cx: &App) -> impl IntoElement {
        div()
            .id("figure-message")
            .size_full()
            .overflow_y_scroll()
            .bg(t.bg_editor)
            .px(px(24.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(t.text_2)
                    .child(SharedString::from(message.to_string())),
            )
            .child(
                div()
                    .font_family(t.mono_font.clone())
                    .text_size(t.code_size)
                    .line_height(t.code_line_height)
                    .text_color(t.text)
                    .child(SharedString::from(self.source(cx))),
            )
    }
}

impl Focusable for FigureView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for FigureView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scale = window.scale_factor();
        // A theme change draws the text again, with no wait.
        self.refresh(false, cx);
        let t = theme::tokens(cx).clone();
        let body = match &self.shown {
            Shown::Drawn(_) => match &self.canvas {
                Some(canvas) => div().size_full().child(canvas.clone()).into_any_element(),
                None => div().size_full().into_any_element(),
            },
            Shown::Message(message) => self.render_message(message, &t, cx).into_any_element(),
            Shown::Blank => div().size_full().into_any_element(),
            Shown::Waiting => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(t.text_3)
                .child("Drawing the diagram…")
                .into_any_element(),
        };
        // The canvas tracks the focus handle while it shows.
        let canvas_shows = matches!(self.shown, Shown::Drawn(_)) && self.canvas.is_some();
        div()
            .id("figure-view")
            .size_full()
            .when(!canvas_shows, |d| d.track_focus(&self.focus))
            .bg(t.bg_editor)
            .child(body)
    }
}
