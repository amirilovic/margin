//! A media guest on the host side. The core's `MediaPreview` decodes, draws frames, plays sound
//! and applies zoom and pan gestures. The guest lays out the controls and answers a press with
//! commands. No frame, no decoder and no platform type crosses the interface.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Render, Styled, Subscription, Window, div, px, rgb,
};
use margin::editors::MediaKind;
use margin::preview::MediaView as MediaPreview;
use wasmtime::Store;
use wasmtime::component::{Component, ResourceAny};

use crate::runtime::{Ctx, GuestError, Runtime, ticks};

mod bindings {
    wasmtime::component::bindgen!({ path: "wit", world: "media-view" });
}

use bindings::MediaView;
pub use bindings::exports::margin::ext::media as wit;

pub struct MediaGuest {
    store: Store<Ctx>,
    bindings: MediaView,
    view: ResourceAny,
    deadline: Duration,
    dead: bool,
}

impl MediaGuest {
    pub fn open(
        runtime: &Runtime,
        component: &Component,
        state: &wit::State,
        deadline: Duration,
    ) -> Result<Self, GuestError> {
        let fail = |e| GuestError::classify(e, deadline);
        let linker = runtime
            .linker()
            .map_err(|e| GuestError::Failed(format!("{e:#}")))?;
        let mut store = runtime.store();
        store.set_epoch_deadline(ticks(Duration::from_secs(5)));
        let bindings = MediaView::instantiate(&mut store, component, &linker).map_err(fail)?;
        let view = bindings
            .margin_ext_media()
            .view()
            .call_constructor(&mut store, *state)
            .map_err(fail)?;
        Ok(Self {
            store,
            bindings,
            view,
            deadline,
            dead: false,
        })
    }

    fn guard<T>(
        &mut self,
        call: impl FnOnce(&mut Self) -> wasmtime::Result<T>,
    ) -> Result<T, GuestError> {
        if self.dead {
            return Err(GuestError::Dead);
        }
        self.store.set_epoch_deadline(ticks(self.deadline));
        call(self).map_err(|e| {
            self.dead = true;
            GuestError::classify(e, self.deadline)
        })
    }

    pub fn layout(&mut self, state: &wit::State) -> Result<wit::Layout, GuestError> {
        self.guard(|g| {
            g.bindings
                .margin_ext_media()
                .view()
                .call_layout(&mut g.store, g.view, *state)
        })
    }

    pub fn press(&mut self, id: u32, value: f64) -> Result<Vec<wit::Command>, GuestError> {
        self.guard(|g| {
            g.bindings
                .margin_ext_media()
                .view()
                .call_press(&mut g.store, g.view, id, value)
        })
    }
}

/// The state the guest hears about, read from the core's element.
pub fn state_of(preview: &MediaPreview, stage: (f32, f32)) -> wit::State {
    let (width, height) = preview.pixel_size().unwrap_or((0, 0));
    wit::State {
        kind: match preview.kind() {
            MediaKind::Image => wit::Kind::Image,
            MediaKind::Video => wit::Kind::Video,
            MediaKind::Audio => wit::Kind::Audio,
        },
        playing: preview.is_playing(),
        muted: preview.is_muted(),
        position: preview.position().unwrap_or(0.),
        duration: preview.duration(),
        zoom: preview
            .zoom()
            .and_then(|z| if z.is_fit() { None } else { Some(z.scale()) }),
        natural_width: width,
        natural_height: height,
        stage_width: stage.0,
        stage_height: stage.1,
    }
}

/// Applies a guest's command to the core's element.
pub fn apply(preview: &mut MediaPreview, command: &wit::Command, cx: &mut Context<MediaPreview>) {
    match command {
        wit::Command::Play => {
            if !preview.is_playing() {
                preview.toggle_playback(cx);
            }
        }
        wit::Command::Pause => preview.pause(cx),
        wit::Command::Stop => {
            preview.pause(cx);
            preview.seek(0., cx);
        }
        wit::Command::Seek(seconds) => preview.seek(*seconds, cx),
        wit::Command::ToggleMute => preview.toggle_mute(cx),
        wit::Command::ZoomIn => preview.zoom_action("in", cx),
        wit::Command::ZoomOut => preview.zoom_action("out", cx),
        wit::Command::ZoomFit => preview.zoom_action("fit", cx),
        wit::Command::ZoomActual => preview.zoom_action("100", cx),
    }
}

/// The core's element, drawn without its own controls.
pub struct Stage {
    preview: Entity<MediaPreview>,
    _observe: Subscription,
}

impl Stage {
    pub fn new(preview: Entity<MediaPreview>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&preview, |_, _, cx| cx.notify());
        Self {
            preview,
            _observe: observe,
        }
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.preview.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(preview.update(cx, |p, cx| p.render_stage(window, cx)))
    }
}

/// What the host did for the report.
#[derive(Default, Clone, Debug)]
pub struct Counters {
    /// Times the guest was asked for a layout.
    pub layouts: u32,
    /// Times the guest was asked about a press.
    pub presses: u32,
    pub errors: Vec<String>,
}

pub const BAR_HEIGHT: f32 = 44.;

/// The core's element with the guest's controls under it.
pub struct MediaHost {
    pub preview: Entity<MediaPreview>,
    stage: Entity<Stage>,
    guest: MediaGuest,
    pub layout: wit::Layout,
    last_push: Instant,
    last_state: Option<(bool, bool, u64, Option<u32>)>,
    pub counters: Counters,
    size: (f32, f32),
    /// The push that waits for the end of the throttle interval.
    trailing: Option<gpui::Task<()>>,
    /// Asks for the state at the guest's rate, because a playing position changes with no
    /// notification from the element.
    _tick: gpui::Task<()>,
    _observe: Subscription,
}

impl MediaHost {
    pub fn new(
        preview: Entity<MediaPreview>,
        guest: MediaGuest,
        size: (f32, f32),
        cx: &mut Context<Self>,
    ) -> Self {
        let stage = cx.new(|cx| Stage::new(preview.clone(), cx));
        let observe = cx.observe(&preview, |this, _, cx| this.push(false, cx));
        let tick = cx.spawn(async move |this, cx| {
            loop {
                let hz = this
                    .read_with(cx, |this, _| this.layout.max_hz.max(1))
                    .unwrap_or(4);
                cx.background_executor()
                    .timer(Duration::from_secs_f64(1. / f64::from(hz)))
                    .await;
                if this.update(cx, |this, cx| this.push(false, cx)).is_err() {
                    break;
                }
            }
        });
        let mut host = Self {
            preview,
            stage,
            guest,
            layout: wit::Layout {
                controls: Vec::new(),
                max_hz: 4,
            },
            last_push: Instant::now() - Duration::from_secs(1),
            last_state: None,
            counters: Counters::default(),
            size,
            trailing: None,
            _tick: tick,
            _observe: observe,
        };
        host.push(true, cx);
        host
    }

    /// Tells the guest the element's state, at most `max_hz` times a second unless `force`.
    /// A change that arrives inside the interval is sent when the interval ends, so the guest
    /// always hears the last state.
    pub fn push(&mut self, force: bool, cx: &mut Context<Self>) {
        let interval = Duration::from_secs_f64(1. / f64::from(self.layout.max_hz.max(1)));
        if !force && self.last_push.elapsed() < interval {
            if self.trailing.is_none() {
                let wait = interval - self.last_push.elapsed();
                self.trailing = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |this, cx| {
                        this.trailing = None;
                        this.push(false, cx);
                    });
                }));
            }
            return;
        }
        let state = state_of(self.preview.read(cx), (self.size.0, BAR_HEIGHT));
        let key = (
            state.playing,
            state.muted,
            state.position.to_bits(),
            state.zoom.map(f32::to_bits),
        );
        if !force && self.last_state == Some(key) {
            return;
        }
        self.last_state = Some(key);
        self.last_push = Instant::now();
        self.counters.layouts += 1;
        match self.guest.layout(&state) {
            Ok(layout) => {
                self.layout = layout;
                cx.notify();
            }
            Err(err) => self.counters.errors.push(err.to_string()),
        }
    }

    /// A press on control `id` with slider position `value`.
    pub fn press(&mut self, id: u32, value: f64, cx: &mut Context<Self>) {
        self.counters.presses += 1;
        match self.guest.press(id, value) {
            Ok(commands) => {
                for command in &commands {
                    self.preview.update(cx, |p, cx| apply(p, command, cx));
                }
                self.push(true, cx);
            }
            Err(err) => self.counters.errors.push(err.to_string()),
        }
    }

    fn control(&self, control: &wit::Control, cx: &mut Context<Self>) -> AnyElement {
        let id = control.id;
        let rect = &control.rect;
        let base = div()
            .absolute()
            .left(px(rect.x))
            .top(px(rect.y))
            .w(px(rect.w))
            .h(px(rect.h))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(0x202020));
        match &control.widget {
            wit::Widget::Button(icon) => base
                .id(("control", id))
                .child(format!("{icon:?}"))
                .rounded(px(6.))
                .bg(rgb(0xe8e8e8))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| this.press(id, 0., cx)),
                )
                .into_any_element(),
            wit::Widget::Slider(slider) => {
                let fraction = if slider.max > 0. {
                    (slider.value / slider.max).clamp(0., 1.)
                } else {
                    0.
                };
                let (left, width, max) = (rect.x, rect.w, slider.max);
                base.id(("control", id))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded(px(3.))
                            .bg(rgb(0xcccccc))
                            .child(
                                div()
                                    .w(px(rect.w * fraction as f32))
                                    .h_full()
                                    .rounded(px(3.))
                                    .bg(rgb(0x3b82f6)),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let x = event.position.x.as_f32() - left;
                            this.press(id, f64::from((x / width).clamp(0., 1.)) * max, cx);
                        }),
                    )
                    .into_any_element()
            }
            wit::Widget::Label(text) => base.child(text.clone()).into_any_element(),
        }
    }
}

impl Render for MediaHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls: Vec<AnyElement> = self
            .layout
            .controls
            .iter()
            .map(|c| self.control(c, cx))
            .collect();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xffffff))
            .child(div().flex_1().min_h_0().child(self.stage.clone()))
            .child(
                div()
                    .h(px(BAR_HEIGHT))
                    .flex_none()
                    .relative()
                    .children(controls),
            )
    }
}
