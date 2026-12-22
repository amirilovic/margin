//! The GPUI side: shows the child's frames with `surface()`, forwards input and IME, sends
//! resizes, and shows a stopped state with Restart when the child exits.

pub mod selftest;

use super::{
    session::{Session, SessionEvent},
    surfaces::SharedSurface,
};
use crate::{
    mach::{self, RendezvousServer, SendRight},
    protocol::{
        CursorShape, EditorMessage, HostMessage, InputEvent, Modifiers, PointerButton, Rect, View,
        WheelPhase, WheelUnit,
    },
};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString,
    TouchPhase, UTF16Selection, Window, canvas, div, prelude::*, px, rgb, rgba, surface,
};
use std::{collections::HashMap, ops::Range, sync::Arc, time::Duration};

/// How long a replaced surface stays reserved: two refreshes at 60 Hz.
const PRESENT_DELAY: Duration = Duration::from_millis(34);

/// The single document id this spike uses.
const DOC: &str = "doc-1";

/// A surface size in device pixels plus the scale it was made for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PixelSize {
    width: u32,
    height: u32,
    scale: f32,
}

enum Status {
    Starting,
    Running,
    Stopped(String),
}

pub struct SurfaceView {
    server: Arc<RendezvousServer>,
    focus_handle: FocusHandle,
    session: Option<Session>,
    /// Bumped on every spawn, so events from an old child are ignored.
    generation: u64,
    status: Status,
    port: Option<SendRight>,
    next_surface_id: u32,
    /// Every surface the child may still draw into or that we still show, by id.
    surfaces: HashMap<u32, SharedSurface>,
    /// The ids of the newest pair sent to the child.
    current_pair: Option<[u32; 2]>,
    /// The surface on screen now.
    displayed: Option<u32>,
    /// Layout of the view, from the last paint.
    origin: Point<Pixels>,
    wanted: Option<PixelSize>,
    /// The size of the newest pair sent to the child.
    sent: Option<PixelSize>,
    /// A pair was sent and no frame from it arrived yet.
    resize_in_flight: bool,
    suspended: bool,
    cursor: CursorShape,
    caret: Option<Rect>,
    marked_text: Option<String>,
    first_frame: Option<Duration>,
    frames: u64,
    /// Self-test only: pretend the window has this backing scale.
    scale_override: Option<f32>,
    /// Bounds and scale from the last paint.
    last_layout: Option<(Bounds<Pixels>, f32)>,
}

impl SurfaceView {
    pub fn new(server: Arc<RendezvousServer>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            server,
            focus_handle: cx.focus_handle(),
            session: None,
            generation: 0,
            status: Status::Starting,
            port: None,
            next_surface_id: 1,
            surfaces: HashMap::new(),
            current_pair: None,
            displayed: None,
            origin: Point::default(),
            wanted: None,
            sent: None,
            resize_in_flight: false,
            suspended: false,
            cursor: CursorShape::Default,
            caret: None,
            marked_text: None,
            first_frame: None,
            frames: 0,
            scale_override: None,
            last_layout: None,
        };
        cx.on_focus(&view.focus_handle, window, |this, _, _| {
            this.send_input(InputEvent::Focus { focused: true });
        })
        .detach();
        cx.on_blur(&view.focus_handle, window, |this, _, _| {
            this.send_input(InputEvent::Focus { focused: false });
        })
        .detach();
        view.start(window, cx);
        view
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.status = Status::Starting;
        self.port = None;
        self.surfaces.clear();
        self.current_pair = None;
        self.displayed = None;
        self.sent = None;
        self.resize_in_flight = false;
        self.suspended = false;
        self.cursor = CursorShape::Default;
        self.caret = None;
        self.marked_text = None;
        self.first_frame = None;
        self.frames = 0;

        let (sender, mut receiver) = mpsc::unbounded();
        match Session::spawn(self.server.clone(), sender) {
            Ok(session) => self.session = Some(session),
            Err(error) => {
                self.status = Status::Stopped(format!("{error:#}"));
                return;
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = receiver.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    if this.generation == generation {
                        this.on_session_event(event, window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn send(&self, message: HostMessage) {
        if let Some(session) = &self.session {
            session.send(message);
        }
    }

    fn send_input(&self, event: InputEvent) {
        log::trace!("input {event:?}");
        if matches!(self.status, Status::Running) && !self.suspended {
            self.send(HostMessage::Input {
                doc: DOC.into(),
                events: vec![event],
            });
        }
    }

    fn on_session_event(
        &mut self,
        event: SessionEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SessionEvent::Ready(port) => {
                self.port = Some(port);
                self.sync_size();
            }
            SessionEvent::Message(message) => self.on_message(message, window, cx),
            SessionEvent::Exited(status) => {
                log::info!("surface-child exited: {status}");
                self.session = None;
                self.port = None;
                self.status = Status::Stopped(status);
                self.cursor = CursorShape::Default;
                self.caret = None;
                self.marked_text = None;
            }
        }
        cx.notify();
    }

    fn on_message(&mut self, message: EditorMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            EditorMessage::Hello { api, capabilities } => {
                log::debug!("child speaks {api} with {capabilities:?}");
            }
            EditorMessage::Frame { surface, .. } => {
                if !self.surfaces.contains_key(&surface) {
                    log::debug!("frame for released surface {surface}");
                    return;
                }
                if self.first_frame.is_none()
                    && let Some(session) = &self.session
                {
                    let elapsed = session.spawned_at.elapsed();
                    log::info!(
                        "first frame {:.1} ms after spawn",
                        elapsed.as_secs_f64() * 1000.0
                    );
                    self.first_frame = Some(elapsed);
                    self.status = Status::Running;
                }
                self.frames += 1;
                let previous = self.displayed.replace(surface);
                let in_current = self
                    .current_pair
                    .is_some_and(|pair| pair.contains(&surface));
                if in_current && self.resize_in_flight {
                    // The child moved to the new pair; the old one can go once it is off screen.
                    self.resize_in_flight = false;
                    let keep = self.current_pair;
                    let stale: Vec<u32> = self
                        .surfaces
                        .keys()
                        .copied()
                        .filter(|id| !keep.is_some_and(|pair| pair.contains(id)))
                        .collect();
                    self.after_present(window, cx, move |this| {
                        for id in stale {
                            this.surfaces.remove(&id);
                        }
                    });
                    self.sync_size();
                } else if let Some(previous) = previous
                    && previous != surface
                    && self
                        .current_pair
                        .is_some_and(|pair| pair.contains(&previous))
                {
                    // Hand the old surface back once GPUI can no longer be reading it.
                    self.after_present(window, cx, move |this| {
                        this.send(HostMessage::FrameDone {
                            doc: DOC.into(),
                            surface: previous,
                        });
                    });
                }
            }
            EditorMessage::Caret { rect, .. } => {
                self.caret = rect;
                window.invalidate_character_coordinates();
            }
            EditorMessage::Cursor { shape, .. } => self.cursor = shape,
            // The spike opens no file, so there is no lifecycle, selection or MCP.
            _ => {}
        }
    }

    /// Runs `f` once a frame that no longer shows the previous surface has surely been drawn
    /// and its GPU work finished. GPUI draws at most once per display refresh, so two refresh
    /// intervals are enough. A timer, not `on_next_frame`, because GPUI draws no frames while
    /// the window is occluded, and the child must not starve then.
    fn after_present(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PRESENT_DELAY).await;
            let _ = this.update(cx, |this, _| f(this));
        })
        .detach();
    }

    /// Sends a new pair of surfaces when the view's pixel size or scale changed.
    fn sync_size(&mut self) {
        let (Some(wanted), Some(port)) = (self.wanted, self.port.as_ref()) else {
            return;
        };
        if self.resize_in_flight || self.sent == Some(wanted) || self.suspended {
            return;
        }
        let ids = [self.next_surface_id, self.next_surface_id + 1];
        self.next_surface_id += 2;
        let pair = match (
            SharedSurface::new(ids[0], wanted.width, wanted.height, wanted.scale),
            SharedSurface::new(ids[1], wanted.width, wanted.height, wanted.scale),
        ) {
            (Ok(a), Ok(b)) => [a, b],
            (Err(error), _) | (_, Err(error)) => {
                log::error!("creating surfaces: {error:#}");
                return;
            }
        };
        if let Err(error) = mach::send_surfaces(
            port,
            ids,
            [&pair[0].surface, &pair[1].surface],
            wanted.width,
            wanted.height,
        ) {
            log::error!("sending surfaces: {error:#}");
            return;
        }
        for surface in pair {
            self.surfaces.insert(surface.id, surface);
        }
        let points = View {
            width: wanted.width as f32 / wanted.scale,
            height: wanted.height as f32 / wanted.scale,
            scale: wanted.scale,
        };
        let message = if self.sent.is_none() {
            HostMessage::Init {
                file: Default::default(),
                theme: Default::default(),
                doc: DOC.into(),
                view: points,
                surfaces: ids,
            }
        } else {
            HostMessage::Resize {
                doc: DOC.into(),
                width: points.width,
                height: points.height,
                scale: points.scale,
                surfaces: ids,
            }
        };
        log::debug!(
            "surfaces {ids:?} at {}x{} @{}",
            wanted.width,
            wanted.height,
            wanted.scale
        );
        self.send(message);
        self.current_pair = Some(ids);
        self.sent = Some(wanted);
        self.resize_in_flight = true;
    }

    fn layout_changed(&mut self, bounds: Bounds<Pixels>, scale: f32) {
        self.last_layout = Some((bounds, scale));
        let scale = self.scale_override.unwrap_or(scale);
        self.origin = bounds.origin;
        let width = (f32::from(bounds.size.width) * scale).round() as u32;
        let height = (f32::from(bounds.size.height) * scale).round() as u32;
        if width == 0 || height == 0 {
            return;
        }
        let wanted = PixelSize {
            width,
            height,
            scale,
        };
        self.wanted = Some(wanted);
        // Cheap when nothing changed; also retries a pair that failed to go out.
        self.sync_size();
    }

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.origin;
        (f32::from(local.x), f32::from(local.y))
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session.take() {
            session.kill();
        }
        self.start(window, cx);
    }

    fn kill(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.kill();
        }
    }

    fn toggle_suspend(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Running) {
            return;
        }
        if self.suspended {
            self.suspended = false;
            self.send(HostMessage::Resume { doc: DOC.into() });
            // The child gave up its surfaces; send a fresh pair.
            self.sent = None;
            self.resize_in_flight = false;
            self.port_resend_after_resume();
        } else {
            self.suspended = true;
            self.send(HostMessage::Suspend { doc: DOC.into() });
            // Keep only the surface on screen, so the last frame stays visible.
            let displayed = self.displayed;
            self.surfaces.retain(|id, _| Some(*id) == displayed);
            self.current_pair = None;
        }
        cx.notify();
    }

    fn port_resend_after_resume(&mut self) {
        // `sync_size` sends `init` when nothing was sent; after a resume we want `resize`.
        let wanted = self.wanted;
        self.sent = wanted.map(|size| PixelSize {
            width: 0,
            height: 0,
            scale: size.scale,
        });
        self.sync_size();
    }

    fn status_text(&self) -> SharedString {
        let state = match &self.status {
            Status::Starting => "Starting".to_string(),
            Status::Running if self.suspended => "Suspended".to_string(),
            Status::Running => "Running".to_string(),
            Status::Stopped(_) => "Stopped".to_string(),
        };
        let first = self
            .first_frame
            .map(|d| format!(", first frame {:.1} ms", d.as_secs_f64() * 1000.0))
            .unwrap_or_default();
        let pid = self
            .session
            .as_ref()
            .map(|s| format!(", pid {}", s.pid))
            .unwrap_or_default();
        let size = self
            .sent
            .filter(|size| size.width > 0)
            .map(|s| format!(", {}x{} px @{}x", s.width, s.height, s.scale))
            .unwrap_or_default();
        format!("{state}{pid}{first}{size}, {} frames", self.frames).into()
    }
}

fn mods(modifiers: &gpui::Modifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.control,
        alt: modifiers.alt,
        cmd: modifiers.platform,
    }
}

fn pointer_button(button: MouseButton) -> Option<PointerButton> {
    match button {
        MouseButton::Left => Some(PointerButton::Left),
        MouseButton::Right => Some(PointerButton::Right),
        MouseButton::Middle => Some(PointerButton::Middle),
        _ => None,
    }
}

fn cursor_style(shape: CursorShape) -> CursorStyle {
    match shape {
        CursorShape::Default => CursorStyle::Arrow,
        CursorShape::Text => CursorStyle::IBeam,
        CursorShape::Pointer => CursorStyle::PointingHand,
        CursorShape::Crosshair => CursorStyle::Crosshair,
        CursorShape::Grab => CursorStyle::OpenHand,
        CursorShape::Grabbing => CursorStyle::ClosedHand,
        CursorShape::ResizeH => CursorStyle::ResizeLeftRight,
        CursorShape::ResizeV => CursorStyle::ResizeUpDown,
        CursorShape::NotAllowed => CursorStyle::OperationNotAllowed,
        CursorShape::Hidden => CursorStyle::Arrow,
    }
}

fn button(label: &'static str, id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(rgba(0xffffff12))
        .hover(|style| style.bg(rgba(0xffffff1f)))
        .cursor(CursorStyle::PointingHand)
        .child(label)
}

impl Focusable for SurfaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SurfaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let displayed = self
            .displayed
            .and_then(|id| self.surfaces.get(&id))
            .map(|surface| {
                (
                    surface.pixel_buffer.clone(),
                    surface.width as f32 / surface.scale,
                    surface.height as f32 / surface.scale,
                )
            });
        let stopped = match &self.status {
            Status::Stopped(reason) => Some(reason.clone()),
            _ => None,
        };

        let toolbar = div()
            .h(px(38.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .bg(rgb(0x2a2a2c))
            .border_b_1()
            .border_color(rgba(0xffffff1a))
            .text_size(px(13.))
            .text_color(rgba(0xffffffd9))
            .child(div().flex_1().child(self.status_text()))
            .child(
                button(if self.suspended { "Resume" } else { "Suspend" }, "suspend")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_suspend(window, cx))),
            )
            .child(
                button("Kill child", "kill")
                    .on_click(cx.listener(|this, _, window, cx| this.kill(window, cx))),
            );

        let mut content = div()
            .id("editor")
            .relative()
            .flex_1()
            .overflow_hidden()
            .bg(rgb(0x1e1e1e))
            .track_focus(&self.focus_handle)
            .cursor(cursor_style(self.cursor))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                if !hovered {
                    this.send_input(InputEvent::PointerLeave);
                }
            }))
            .on_scroll(cx.listener(Self::scroll))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up));

        if let Some((pixel_buffer, width, height)) = displayed {
            // Draw at the surface's own pixel size, pinned top left, so a frame is never
            // scaled (and blurred) while a resize is in flight.
            content = content.child(
                surface(pixel_buffer)
                    .object_fit(ObjectFit::Fill)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(width))
                    .h(px(height)),
            );
        }
        let input_entity = entity.clone();
        content = content.child(
            canvas(
                move |bounds, window, cx| {
                    let scale = window.scale_factor();
                    entity.update(cx, |this, _| this.layout_changed(bounds, scale));
                    bounds
                },
                move |bounds, _, window, cx| {
                    let focus = input_entity.read(cx).focus_handle.clone();
                    window.handle_input(&focus, ElementInputHandler::new(bounds, input_entity), cx);
                },
            )
            .absolute()
            .size_full(),
        );
        if let Some(reason) = stopped {
            content = content.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.))
                    .bg(rgba(0x1e1e1ee6))
                    .text_color(rgba(0xffffffd9))
                    .child(div().text_size(px(15.)).child("The editor stopped"))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgba(0xffffff8c))
                            .child(SharedString::from(reason)),
                    )
                    .child(
                        div()
                            .id("restart")
                            .h(px(26.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .bg(rgb(0x0a84ff))
                            .text_color(rgb(0xffffff))
                            .text_size(px(13.))
                            .cursor(CursorStyle::PointingHand)
                            .child("Restart")
                            .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
                    ),
            );
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(".SystemUIFont")
            .child(toolbar)
            .child(content)
    }
}

impl SurfaceView {
    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(button) = pointer_button(event.button) else {
            return;
        };
        let (x, y) = self.local(event.position);
        self.send_input(InputEvent::PointerDown {
            x,
            y,
            button,
            clicks: u32::try_from(event.click_count).unwrap_or(1),
            mods: mods(&event.modifiers),
        });
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let Some(button) = pointer_button(event.button) else {
            return;
        };
        let (x, y) = self.local(event.position);
        self.send_input(InputEvent::PointerUp {
            x,
            y,
            button,
            mods: mods(&event.modifiers),
        });
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        let (x, y) = self.local(event.position);
        self.send_input(InputEvent::PointerMove {
            x,
            y,
            mods: mods(&event.modifiers),
        });
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let (dx, dy, unit) = match event.delta {
            ScrollDelta::Pixels(delta) => {
                (f32::from(delta.x), f32::from(delta.y), WheelUnit::Pixel)
            }
            ScrollDelta::Lines(delta) => (delta.x, delta.y, WheelUnit::Line),
        };
        let phase = match event.touch_phase {
            TouchPhase::Started => WheelPhase::Started,
            TouchPhase::Moved => WheelPhase::Moved,
            TouchPhase::Ended | TouchPhase::Cancelled => WheelPhase::Ended,
        };
        self.send_input(InputEvent::Wheel {
            dx,
            dy,
            unit,
            phase,
            mods: mods(&event.modifiers),
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) {
        // Text arrives through the input handler; this forwards the key itself, for editing
        // keys and shortcuts. Propagation continues so the IME still sees the key.
        self.send_input(InputEvent::KeyDown {
            key: event.keystroke.key.clone(),
            mods: mods(&event.keystroke.modifiers),
            repeat: event.is_held,
        });
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.send_input(InputEvent::KeyUp {
            key: event.keystroke.key.clone(),
            mods: mods(&event.keystroke.modifiers),
        });
    }

    fn send_ime(&self, preedit: Option<String>, commit: Option<String>) {
        if matches!(self.status, Status::Running) && !self.suspended {
            self.send(HostMessage::Ime {
                doc: DOC.into(),
                preedit,
                commit,
            });
        }
    }

    fn marked_len(&self) -> usize {
        self.marked_text
            .as_deref()
            .map(|text| text.encode_utf16().count())
            .unwrap_or(0)
    }
}

/// The host keeps no copy of the document. It tracks only the marked (composing) text, which
/// is all AppKit needs to drive dead keys and input methods.
impl EntityInputHandler for SurfaceView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let marked: Vec<u16> = self.marked_text.as_deref()?.encode_utf16().collect();
        let end = range.end.min(marked.len());
        let start = range.start.min(end);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&marked[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked_len();
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(text) = self.marked_text.take() {
            self.send_ime(None, Some(text));
        }
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked_text = None;
        self.send_ime(None, Some(text.to_string()));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_string());
        self.send_ime(Some(new_text.to_string()), None);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let caret = self.caret?;
        Some(Bounds::new(
            element_bounds.origin + gpui::point(px(caret.x), px(caret.y)),
            gpui::size(px(caret.width.max(1.0)), px(caret.height)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
