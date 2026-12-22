//! The controls under a media element, as a media extension lays them out. The core draws what
//! the guest describes (buttons, a slider, labels, rules), tells the guest the element's state,
//! and applies the commands a press returns.
//!
//! Nothing here calls the guest. State and presses go to the tab's worker, which answers on its
//! own thread. A drag on the slider moves the thumb at once and sends at most one press for each
//! frame, from `render`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    AnyElement, AppContext as _, Bounds, Context, DispatchPhase, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, canvas, div,
    prelude::FluentBuilder, px, svg,
};

use super::{MediaPreview, Status};
use crate::banner;
use crate::component::media::{Env, Input, MediaGuest, Reply, wit};
use crate::component::{Deadlines, Runtime, Update, Worker};
use crate::editors::MediaKind;
use crate::theme::{self, Tokens};

/// The width the first state assumes, until the bar is measured.
const FIRST_WIDTH: f32 = 600.;

/// Puts the controls of the loaded media extension under `preview`. Without one the element
/// shows alone, and its keys and gestures still work.
pub fn attach(preview: &gpui::Entity<MediaPreview>, cx: &mut gpui::App) {
    let Some(editor) = crate::extensions::ExtensionHost::media_editor(cx) else {
        return;
    };
    let (Some(spec), Some(runtime)) = (&editor.component, crate::component::shared()) else {
        return;
    };
    // `<extensions folder>/<id>/<version>`, as `Runtime::load` keys its cache.
    let version = editor
        .folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let module = editor.folder.join(&spec.module);
    let id = editor.extension.clone();
    let memory_mb = spec.memory_mb;
    let bar = cx.new(|cx| MediaBar::new(preview, runtime, id, version, module, memory_mb, cx));
    preview.update(cx, |p, cx| p.set_bar(bar, cx));
}

/// What the guest sees change, to send a state only when one did.
#[derive(Clone, PartialEq)]
struct Key {
    status: u8,
    playing: bool,
    muted: bool,
    position: u64,
    zoom: u32,
    fits: bool,
    size: (u32, u32),
    width: u32,
}

/// A drag on the guest's slider.
#[derive(Clone, Copy)]
struct Drag {
    id: u32,
    /// The slider's rect in the bar, and its range.
    x: f32,
    w: f32,
    max: f64,
    /// Where the thumb is, in the slider's units.
    value: f64,
}

pub struct MediaBar {
    preview: WeakEntity<MediaPreview>,
    runtime: Arc<Runtime>,
    env: Env,
    memory_mb: Option<u32>,
    worker: Option<Worker<MediaGuest>>,
    /// Counts what the core sent. An answer for an older number is stale.
    version: u64,
    layout: wit::Layout,
    /// The bar's bounds in the window, from the last frame.
    bounds: Bounds<Pixels>,
    stopped: Option<String>,
    last_key: Option<Key>,
    last_push: Instant,
    /// The push that waits for the end of the throttle interval, or follows a playing position.
    trailing: Option<Task<()>>,
    drag: Option<Drag>,
    /// The press this frame sends.
    pending: Option<(u32, f64)>,
    /// How many states and presses went to the worker.
    states_sent: u32,
    presses_sent: u32,
    /// The commands applied to the element, for tests.
    applied: Vec<wit::Command>,
    _updates: Option<Task<()>>,
    _observe: Subscription,
}

impl MediaBar {
    pub fn new(
        preview: &gpui::Entity<MediaPreview>,
        runtime: Arc<Runtime>,
        id: String,
        version: String,
        module: std::path::PathBuf,
        memory_mb: Option<u32>,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = state_of(preview.read(cx), FIRST_WIDTH, Status::Loading);
        let observe = cx.observe(preview, |this, _, cx| this.push(false, cx));
        let mut bar = Self {
            preview: preview.downgrade(),
            runtime,
            env: Env {
                id,
                version,
                module,
                state,
            },
            memory_mb,
            worker: None,
            version: 0,
            layout: wit::Layout {
                controls: Vec::new(),
                bar_height: 0.,
                max_hz: 4,
            },
            bounds: Bounds::default(),
            stopped: None,
            last_key: None,
            last_push: Instant::now() - Duration::from_secs(1),
            trailing: None,
            drag: None,
            pending: None,
            states_sent: 0,
            presses_sent: 0,
            applied: Vec::new(),
            _updates: None,
            _observe: observe,
        };
        bar.start(cx);
        bar
    }

    /// Starts the worker, which opens the guest and answers with its first layout.
    fn start(&mut self, cx: &mut Context<Self>) {
        let (tx, mut rx) = unbounded();
        self.stopped = None;
        self.worker = Some(Worker::spawn(
            self.runtime.clone(),
            self.env.clone(),
            String::new(),
            self.version,
            self.memory_mb,
            Deadlines::default(),
            tx,
        ));
        self._updates = Some(cx.spawn(async move |this, cx| {
            while let Some(update) = rx.next().await {
                if this
                    .update(cx, |this, cx| this.on_update(update, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.last_key = None;
        self.push(true, cx);
    }

    /// Starts the guest again after it stopped.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.start(cx);
        cx.notify();
    }

    /// Whether the guest stopped, with the reason.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// The controls the guest drew last, for tests.
    pub fn controls(&self) -> &[wit::Control] {
        &self.layout.controls
    }

    pub fn bar_height(&self) -> f32 {
        self.layout.bar_height
    }

    pub fn on_update(&mut self, update: Update<Reply>, cx: &mut Context<Self>) {
        let current = update.applies_to(self.version);
        match update {
            Update::Answer { answer, .. } => {
                // A command is the person's act, so it applies even when a newer state was sent
                // since. Only the layout can be stale.
                if !answer.commands.is_empty() {
                    if let Some(preview) = self.preview.upgrade() {
                        for command in &answer.commands {
                            preview.update(cx, |p, cx| apply(p, command, cx));
                            if self.applied.len() == 64 {
                                self.applied.remove(0);
                            }
                            self.applied.push(*command);
                        }
                    }
                    self.push(true, cx);
                }
                if current {
                    self.layout = answer.layout;
                    cx.notify();
                }
            }
            Update::Stopped(err) => {
                log::warn!("the media controls stopped: {err}");
                self.stopped = Some(err.to_string());
                self.worker = None;
                self.drag = None;
                self.pending = None;
                cx.notify();
            }
        }
    }

    /// Tells the guest the element's state, at most `max-hz` times a second unless `force`. A
    /// change that arrives inside the interval is sent when the interval ends, and a playing
    /// position is asked for again after each interval, so the guest always hears the last state.
    fn push(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.worker.is_none() {
            return;
        }
        let interval = Duration::from_secs_f64(1. / f64::from(self.layout.max_hz.max(1)));
        if !force && self.last_push.elapsed() < interval {
            self.push_later(interval - self.last_push.elapsed(), cx);
            return;
        }
        let Some(preview) = self.preview.upgrade() else {
            return;
        };
        let preview = preview.read(cx);
        let status = preview.status();
        let state = state_of(preview, self.bounds_width(), status);
        let key = key_of(&state);
        let playing = state.playing;
        if !force && self.last_key.as_ref() == Some(&key) {
            if playing {
                self.push_later(interval, cx);
            }
            return;
        }
        self.last_key = Some(key);
        self.last_push = Instant::now();
        self.version += 1;
        self.states_sent += 1;
        if let Some(worker) = &self.worker {
            worker.send(self.version, Input::State(state));
        }
        if playing {
            self.push_later(interval, cx);
        }
    }

    fn push_later(&mut self, wait: Duration, cx: &mut Context<Self>) {
        if self.trailing.is_some() {
            return;
        }
        self.trailing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                this.trailing = None;
                this.push(false, cx);
            });
        }));
    }

    fn bounds_width(&self) -> f32 {
        let width = self.bounds.size.width.as_f32();
        if width > 0. { width } else { FIRST_WIDTH }
    }

    pub fn begin_drag(&mut self, control: &wit::Control, x: Pixels, cx: &mut Context<Self>) {
        let wit::Widget::Slider(slider) = &control.widget else {
            return;
        };
        if !control.enabled || slider.max <= 0. {
            return;
        }
        let mut drag = Drag {
            id: control.id,
            x: control.rect.x,
            w: control.rect.w,
            max: slider.max,
            value: slider.value,
        };
        drag.value = self.value_at(&drag, x);
        self.pending = Some((drag.id, drag.value));
        self.drag = Some(drag);
        cx.notify();
    }

    fn value_at(&self, drag: &Drag, x: Pixels) -> f64 {
        let left = self.bounds.origin.x.as_f32() + drag.x;
        let fraction = if drag.w > 0. {
            ((x.as_f32() - left) / drag.w).clamp(0., 1.)
        } else {
            0.
        };
        f64::from(fraction) * drag.max
    }

    pub fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        drag.value = self.value_at(&drag, event.position.x);
        self.drag = Some(drag);
        // The press waits for the next frame, so a fast drag sends one press for each frame.
        self.pending = Some((drag.id, drag.value));
        cx.notify();
    }

    pub fn drag_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        if event.button == MouseButton::Left {
            drag.value = self.value_at(&drag, event.position.x);
            self.pending = Some((drag.id, drag.value));
        }
        cx.notify();
    }

    /// Hands the frame's press to the worker. Called from `render`, once for each frame.
    pub fn flush_press(&mut self) {
        let Some((id, value)) = self.pending.take() else {
            return;
        };
        self.version += 1;
        self.presses_sent += 1;
        if let Some(worker) = &self.worker {
            worker.send(self.version, Input::Press { id, value });
        }
    }

    /// Presses control `id` as a click or a slider press would: the press goes to the worker at
    /// the next frame. `value` is the slider position, and 0 for a button.
    pub fn press(&mut self, id: u32, value: f64, cx: &mut Context<Self>) {
        self.pending = Some((id, value));
        cx.notify();
    }

    /// The commands applied to the element so far, for harnesses and tests.
    pub fn applied(&self) -> &[wit::Command] {
        &self.applied
    }

    /// Sets the bar's bounds and adds a control to the layout, as a window's frame and a guest's
    /// answer would. For tests that drive the bar without a window.
    #[doc(hidden)]
    pub fn place_for_tests(&mut self, bounds: Bounds<Pixels>, controls: Vec<wit::Control>) {
        self.bounds = bounds;
        self.layout.controls.extend(controls);
    }

    /// Empties the layout, to see the next answer arrive.
    #[doc(hidden)]
    pub fn clear_layout_for_tests(&mut self) {
        self.layout.controls.clear();
    }

    /// Makes the next answer for versions before the current one stale.
    #[doc(hidden)]
    pub fn skip_versions_for_tests(&mut self, by: u64) {
        self.version += by;
    }

    /// How many states and presses went to the worker, for harnesses.
    pub fn sent(&self) -> (u32, u32) {
        (self.states_sent, self.presses_sent)
    }

    fn control(&self, control: &wit::Control, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let id = control.id;
        let r = &control.rect;
        let enabled = control.enabled;
        let base = div()
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .flex()
            .items_center();
        match &control.widget {
            wit::Widget::Button(button) => {
                let (path, size) = (
                    match button.icon {
                        wit::Icon::Play => super::PLAY,
                        wit::Icon::Pause => super::PAUSE,
                        wit::Icon::Volume => super::VOLUME,
                        wit::Icon::VolumeOff => super::VOLUME_OFF,
                    },
                    if button.look == wit::Look::Quiet {
                        16.
                    } else {
                        14.
                    },
                );
                let color = match button.look {
                    wit::Look::Accent => gpui::white(),
                    wit::Look::Fill => t.text,
                    wit::Look::Quiet => t.text_2,
                };
                let hover = t.fill;
                base.id(("control", id))
                    .justify_center()
                    .map(|el| match button.look {
                        wit::Look::Fill => el.rounded(px(6.)).bg(t.fill),
                        wit::Look::Accent => el.rounded_full().bg(t.accent),
                        wit::Look::Quiet => el.rounded(px(6.)),
                    })
                    .when(!enabled, |el| el.opacity(0.5))
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .when(button.look == wit::Look::Quiet, |el| {
                                el.hover(move |s| s.bg(hover))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.press(id, 0., cx)))
                    })
                    .child(svg().path(path).size(px(size)).text_color(color))
                    .into_any_element()
            }
            wit::Widget::Slider(slider) => {
                let value = match self.drag {
                    Some(drag) if drag.id == id => drag.value,
                    _ => slider.value,
                };
                let fraction = if slider.max > 0. {
                    (value / slider.max).clamp(0., 1.) as f32
                } else {
                    0.
                };
                let control = control.clone();
                base.id(("control", id))
                    .relative()
                    .when(enabled, |el| el.cursor_pointer())
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px((r.h - 3.) / 2.))
                            .h(px(3.))
                            .rounded(px(2.))
                            .bg(t.fill_strong),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px((r.h - 3.) / 2.))
                            .h(px(3.))
                            .w(gpui::relative(fraction))
                            .rounded(px(2.))
                            .bg(t.accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px((r.h - 12.) / 2.))
                            .left(gpui::relative(fraction))
                            .ml(px(-6.))
                            .size(px(12.))
                            .rounded_full()
                            .bg(gpui::white())
                            .border_1()
                            .border_color(t.border_strong),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.begin_drag(&control, event.position.x, cx)
                        }),
                    )
                    .into_any_element()
            }
            wit::Widget::Label(label) => {
                let base = match label.align {
                    wit::Align::Start => base.justify_start(),
                    wit::Align::Center => base.justify_center(),
                    wit::Align::End => base.justify_end(),
                };
                let text = label.text.clone();
                match label.tone {
                    wit::Tone::Secondary => base
                        .text_size(px(12.))
                        .text_color(t.text_2)
                        .child(text)
                        .into_any_element(),
                    wit::Tone::Mono => base
                        .font_family(t.mono_font.clone())
                        .text_size(px(12.))
                        .text_color(t.text_2)
                        .child(text)
                        .into_any_element(),
                    wit::Tone::Chip => base
                        .child(
                            div()
                                .h(px(20.))
                                .px(px(7.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(t.fill)
                                .text_color(t.text)
                                .text_size(px(11.5))
                                .child(text),
                        )
                        .into_any_element(),
                    wit::Tone::Key => base
                        .child(
                            div()
                                .px(px(4.))
                                .py(px(1.))
                                .rounded(px(4.))
                                .border_1()
                                .border_color(t.border_strong)
                                .font_family(t.mono_font.clone())
                                .text_size(px(11.))
                                .text_color(t.text_3)
                                .child(text),
                        )
                        .into_any_element(),
                }
            }
            wit::Widget::Rule => div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(1.))
                .bg(t.border)
                .into_any_element(),
        }
    }
}

impl Render for MediaBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_press();
        let t = theme::tokens(cx).clone();
        if let Some(reason) = &self.stopped {
            log::debug!("showing the stopped controls: {reason}");
            return banner::stopped(
                &t,
                "media-controls-restart",
                "The controls stopped. Your file is safe.",
                "Restart",
                cx.listener(|this, _, _, cx| this.restart(cx)),
            )
            .into_any_element();
        }
        let controls: Vec<AnyElement> = self
            .layout
            .controls
            .iter()
            .map(|c| self.control(c, &t, cx))
            .collect();
        let entity = cx.entity();
        // Measures the bar, and while a slider is dragged follows the pointer anywhere in the
        // window.
        let dragging = self.drag.is_some();
        let measure = {
            let entity = entity.clone();
            canvas(
                {
                    let entity = entity.clone();
                    move |bounds, _, cx| {
                        entity.update(cx, |this, cx| {
                            let changed =
                                (this.bounds.size.width - bounds.size.width).abs() > px(0.5);
                            this.bounds = bounds;
                            if changed {
                                cx.spawn(async move |this, cx| {
                                    let _ = this.update(cx, |this, cx| this.push(true, cx));
                                })
                                .detach();
                            }
                        });
                    }
                },
                move |_, _, window, _| {
                    if !dragging {
                        return;
                    }
                    let moves = entity.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            moves.update(cx, |this, cx| this.drag_move(event, cx));
                        }
                    });
                    let ups = entity.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Bubble {
                            ups.update(cx, |this, cx| this.drag_up(event, cx));
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        div()
            .w_full()
            .flex_none()
            .relative()
            .h(px(self.layout.bar_height))
            .child(measure)
            .children(controls)
            .into_any_element()
    }
}

fn key_of(state: &wit::State) -> Key {
    Key {
        status: match state.status {
            wit::Status::Loading => 0,
            wit::Status::Ready => 1,
            wit::Status::Failed(_) => 2,
        },
        playing: state.playing,
        muted: state.muted,
        position: state.position.to_bits(),
        zoom: state.zoom.to_bits(),
        fits: state.fits,
        size: (state.natural_width, state.natural_height),
        width: state.width.to_bits(),
    }
}

/// The state the guest hears, read from the core's element.
fn state_of(preview: &MediaPreview, width: f32, status: Status) -> wit::State {
    let (natural_width, natural_height) = preview.pixel_size().unwrap_or((0, 0));
    let (zoom, fits) = match preview.zoom() {
        Some(z) => (z.scale(), z.is_fit()),
        None => (1., true),
    };
    wit::State {
        kind: match preview.kind() {
            MediaKind::Image => wit::Kind::Image,
            MediaKind::Video => wit::Kind::Video,
            MediaKind::Audio => wit::Kind::Audio,
        },
        status: match status {
            Status::Loading => wit::Status::Loading,
            Status::Ready => wit::Status::Ready,
            Status::Failed(message) => wit::Status::Failed(message),
        },
        playing: preview.is_playing(),
        muted: preview.is_muted(),
        position: preview.position().unwrap_or(0.),
        duration: preview.duration(),
        zoom,
        fits,
        natural_width,
        natural_height,
        width,
        file_size: preview.file_size(),
        format: preview.format_label(),
    }
}

/// Applies a guest's command to the core's element.
fn apply(preview: &mut MediaPreview, command: &wit::Command, cx: &mut Context<MediaPreview>) {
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
