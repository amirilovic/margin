//! The editor side: a windowless egui app that draws into the host's IOSurfaces.
//! This is the code that would later move into a `margin-editor` crate.

pub mod gpu;
pub mod input;
pub mod ui;

use crate::{
    mach::{self, RENDEZVOUS_ENV, ReceiveRight},
    protocol::{API, CursorShape, EditorMessage, HostMessage, Rect, View},
    transport::{read_message, write_message},
};
use anyhow::{Context as _, Result, bail};
use gpu::{FORMAT, Gpu, Target};
use std::{
    os::{fd::FromRawFd, unix::net::UnixStream},
    sync::mpsc::{self, RecvTimeoutError},
    time::{Duration, Instant},
};

/// The control channel is always file descriptor 3.
pub const CONTROL_FD: i32 = 3;

/// How long to wait for surfaces that the host announced.
const SURFACE_TIMEOUT: Duration = Duration::from_secs(2);

struct Slot {
    target: Target,
    /// The host holds this surface: we sent a frame and have no `frameDone` for it yet.
    held: bool,
}

struct Child {
    gpu: Gpu,
    renderer: egui_wgpu::Renderer,
    ctx: egui::Context,
    demo: ui::Demo,
    input: input::InputState,
    inbox: ReceiveRight,
    writer: UnixStream,
    start: Instant,
    doc: Option<String>,
    view: Option<View>,
    slots: Vec<Slot>,
    events: Vec<egui::Event>,
    suspended: bool,
    needs_frame: bool,
    repaint_at: Option<Instant>,
    cursor: CursorShape,
    caret: Option<Rect>,
    frames: u64,
    frame_time_total: Duration,
    /// The demo state last written to the log, which the self-test reads.
    last_state: String,
    /// egui's built-in fonts have no CJK glyphs; a system font is added on first use.
    cjk_font_loaded: bool,
}

/// Runs the child until the host closes the control channel.
pub fn run() -> Result<()> {
    let start = Instant::now();
    // SAFETY: The host passes the control socket as fd 3 and nothing else in this process owns it.
    let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
    let service = std::env::var(RENDEZVOUS_ENV)
        .with_context(|| format!("{RENDEZVOUS_ENV} is not set; run me from surface-host"))?;
    let inbox = mach::check_in(&service).context("Mach rendezvous")?;
    log::debug!("checked in after {:?}", start.elapsed());

    let (sender, receiver) = mpsc::channel::<HostMessage>();
    let mut reader = stream.try_clone()?;
    std::thread::Builder::new()
        .name("control-reader".into())
        .spawn(move || {
            loop {
                match read_message::<HostMessage>(&mut reader) {
                    Ok(Some(received)) => {
                        if sender.send(received.message).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        log::error!("control channel: {error:#}");
                        break;
                    }
                }
            }
        })?;

    let gpu = Gpu::new()?;
    let renderer = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
    let ctx = egui::Context::default();
    ctx.global_style_mut(|style| {
        // A blinking caret would wake the process twice a second forever.
        style.visuals.text_cursor.blink = false;
    });
    log::debug!("gpu ready after {:?}", start.elapsed());

    let mut child = Child {
        gpu,
        renderer,
        ctx,
        demo: ui::Demo::default(),
        input: input::InputState::default(),
        inbox,
        writer: stream,
        start,
        doc: None,
        view: None,
        slots: Vec::new(),
        events: Vec::new(),
        suspended: false,
        needs_frame: false,
        repaint_at: None,
        cursor: CursorShape::Default,
        caret: None,
        frames: 0,
        frame_time_total: Duration::ZERO,
        last_state: String::new(),
        cjk_font_loaded: false,
    };

    loop {
        let message = if child.needs_frame && child.can_draw() {
            receiver.try_recv().ok()
        } else {
            match child.repaint_at {
                Some(at) => {
                    match receiver.recv_timeout(at.saturating_duration_since(Instant::now())) {
                        Ok(message) => Some(message),
                        Err(RecvTimeoutError::Timeout) => {
                            child.repaint_at = None;
                            child.needs_frame = true;
                            None
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                None => match receiver.recv() {
                    Ok(message) => Some(message),
                    Err(_) => break,
                },
            }
        };
        if let Some(message) = message {
            child.handle(message)?;
            // Take everything already queued so a burst of input becomes one frame.
            while let Ok(message) = receiver.try_recv() {
                child.handle(message)?;
            }
        }
        if child.needs_frame && child.can_draw() {
            child.draw()?;
        }
    }
    if child.frames > 0 {
        log::info!(
            "exiting after {} frames, mean frame time {:?}",
            child.frames,
            child.frame_time_total / child.frames as u32
        );
    }
    Ok(())
}

impl Child {
    fn send(&mut self, message: &EditorMessage) -> Result<()> {
        write_message(&mut self.writer, message)
    }

    fn doc(&self) -> String {
        self.doc.clone().unwrap_or_default()
    }

    fn can_draw(&self) -> bool {
        !self.suspended && self.view.is_some() && self.slots.iter().any(|slot| !slot.held)
    }

    fn take_surfaces(&mut self, ids: [u32; 2]) -> Result<()> {
        let received = mach::receive_surfaces(&self.inbox, ids[0], SURFACE_TIMEOUT)?;
        if received.ids != ids {
            bail!("expected surfaces {ids:?}, got {:?}", received.ids);
        }
        let [a, b] = received.surfaces;
        self.slots = vec![
            Slot {
                target: self.gpu.target(ids[0], a)?,
                held: false,
            },
            Slot {
                target: self.gpu.target(ids[1], b)?,
                held: false,
            },
        ];
        log::debug!(
            "surfaces {ids:?} at {}x{} px",
            received.width,
            received.height
        );
        Ok(())
    }

    fn handle(&mut self, message: HostMessage) -> Result<()> {
        match message {
            HostMessage::Hello { api } => {
                if api != API {
                    bail!("host speaks {api}, not {API}");
                }
                self.send(&EditorMessage::Hello {
                    api: API.into(),
                    capabilities: Vec::new(),
                })?;
            }
            HostMessage::Init {
                doc,
                view,
                surfaces,
            } => {
                self.doc = Some(doc);
                self.view = Some(view);
                self.take_surfaces(surfaces)?;
                self.needs_frame = true;
            }
            HostMessage::Resize {
                width,
                height,
                scale,
                surfaces,
                ..
            } => {
                self.view = Some(View {
                    width,
                    height,
                    scale,
                });
                self.take_surfaces(surfaces)?;
                self.needs_frame = true;
            }
            HostMessage::FrameDone { surface, .. } => {
                for slot in &mut self.slots {
                    if slot.target.id == surface {
                        slot.held = false;
                    }
                }
            }
            HostMessage::Input { events, .. } => {
                for event in events {
                    self.input.push(event, &mut self.events);
                }
                self.needs_frame = true;
            }
            HostMessage::Ime {
                preedit, commit, ..
            } => {
                let text = preedit.iter().chain(commit.iter());
                if !self.cjk_font_loaded && text.flat_map(|t| t.chars()).any(|c| c >= '\u{2e80}') {
                    self.cjk_font_loaded = true;
                    load_cjk_font(&self.ctx);
                }
                self.input.push_ime(preedit, commit, &mut self.events);
                self.needs_frame = true;
            }
            HostMessage::Suspend { .. } => {
                // The surfaces belong to the host. Dropping our textures lets the host free
                // them; `resume` comes with a `resize` that brings new ones.
                self.suspended = true;
                self.slots.clear();
                self.repaint_at = None;
            }
            HostMessage::Resume { .. } => {
                self.suspended = false;
                self.needs_frame = true;
            }
        }
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let Some(view) = self.view else {
            return Ok(());
        };
        let Some(index) = self.slots.iter().position(|slot| !slot.held) else {
            return Ok(());
        };
        let started = Instant::now();
        self.needs_frame = false;

        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(view.width, view.height),
            )),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: self.input.focused,
            ..Default::default()
        };
        raw.viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(view.scale);
        let demo = &mut self.demo;
        let output = self.ctx.run_ui(raw, |ui| demo.ui(ui));
        let state = self.demo.summary();
        if state != self.last_state {
            log::info!("demo state: {state}");
            self.last_state = state;
        }

        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let device = &self.gpu.device;
        let queue = &self.gpu.queue;
        let mut textures = output.textures_delta;
        for (id, deltas) in textures.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(device, queue, id, delta);
            }
        }
        let slot = &mut self.slots[index];
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [slot.target.width, slot.target.height],
            pixels_per_point: output.pixels_per_point,
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("egui"),
        });
        let mut commands =
            self.renderer
                .update_buffers(device, queue, &mut encoder, &primitives, &screen);
        let fill = self.ctx.global_style().visuals.panel_fill;
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("egui"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &slot.target.view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(fill.r()) / 255.0,
                                g: f64::from(fill.g()) / 255.0,
                                b: f64::from(fill.b()) / 255.0,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &primitives, &screen);
        }
        commands.push(encoder.finish());
        queue.submit(commands);
        // The protocol says to announce a frame only once the GPU finished it.
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("waiting for the GPU")?;
        for id in textures.free.drain() {
            self.renderer.free_texture(&id);
        }
        slot.held = true;
        let surface = slot.target.id;
        let elapsed = started.elapsed();
        self.frames += 1;
        self.frame_time_total += elapsed;
        log::debug!(
            "frame {} into surface {surface} in {elapsed:?}",
            self.frames
        );

        let doc = self.doc();
        self.send(&EditorMessage::Frame {
            doc: doc.clone(),
            surface,
            damage: Some(vec![Rect {
                x: 0.0,
                y: 0.0,
                width: view.width,
                height: view.height,
            }]),
        })?;

        let cursor = cursor_shape(output.platform_output.cursor_icon);
        if cursor != self.cursor {
            self.cursor = cursor;
            self.send(&EditorMessage::Cursor {
                doc: doc.clone(),
                shape: cursor,
            })?;
        }
        let caret = output.platform_output.ime.map(|ime| {
            let rect = ime.cursor_rect;
            Rect {
                x: rect.min.x,
                y: rect.min.y,
                width: rect.width(),
                height: rect.height(),
            }
        });
        if caret != self.caret {
            self.caret = caret;
            self.send(&EditorMessage::Caret { doc, rect: caret })?;
        }

        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .unwrap_or(Duration::MAX);
        if delay.is_zero() {
            self.needs_frame = true;
        } else if delay < Duration::from_secs(3600) {
            self.repaint_at = Some(Instant::now() + delay);
        }
        Ok(())
    }
}

/// Adds a system CJK font as a fallback after egui's own fonts. Loaded lazily because it
/// costs a few megabytes and most sessions never need it.
fn load_cjk_font(ctx: &egui::Context) {
    const PATH: &str = "/System/Library/Fonts/Hiragino Sans GB.ttc";
    match std::fs::read(PATH) {
        Ok(bytes) => {
            let families = [egui::FontFamily::Proportional, egui::FontFamily::Monospace]
                .into_iter()
                .map(|family| egui::epaint::text::InsertFontFamily {
                    family,
                    priority: egui::epaint::text::FontPriority::Lowest,
                })
                .collect();
            ctx.add_font(egui::epaint::text::FontInsert::new(
                "cjk-fallback",
                egui::FontData::from_owned(bytes),
                families,
            ));
            log::debug!("loaded CJK fallback font");
        }
        Err(error) => log::warn!("no CJK fallback font at {PATH}: {error}"),
    }
}

fn cursor_shape(icon: egui::CursorIcon) -> CursorShape {
    use egui::CursorIcon as I;
    match icon {
        I::Text | I::VerticalText => CursorShape::Text,
        I::PointingHand => CursorShape::Pointer,
        I::Crosshair => CursorShape::Crosshair,
        I::Grab => CursorShape::Grab,
        I::Grabbing => CursorShape::Grabbing,
        I::ResizeHorizontal | I::ResizeColumn | I::ResizeEast | I::ResizeWest => {
            CursorShape::ResizeH
        }
        I::ResizeVertical | I::ResizeRow | I::ResizeNorth | I::ResizeSouth => CursorShape::ResizeV,
        I::NotAllowed | I::NoDrop => CursorShape::NotAllowed,
        _ => CursorShape::Default,
    }
}
