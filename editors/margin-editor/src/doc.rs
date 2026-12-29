//! One open document: its egui context, its editor, its two surfaces and what was last reported
//! to Margin.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::channel::Received;
use anyhow::{Context as _, Result};
use margin_editor_protocol::protocol::{
    CursorShape, EditorMessage, FileInfo, HostMessage, InputEvent, Rect, Selection, ThemeMode, View,
};

use crate::Payload;
use crate::clipboard::{self, Image, Pasteboard};
use crate::export_file::{ExportRequest, FileExports, POLL_EVERY};
use crate::files::{DroppedPath, MarginFiles};
use crate::gpu::{FORMAT, Gpu, Target};
use crate::input::InputState;
use crate::{Editor, Host, SURFACE_TIMEOUT, Wake};

/// How long a new selection must stay the same before it is reported.
const SELECTION_SETTLE: Duration = Duration::from_millis(250);

/// Repaint requests further out than this are treated as "never".
const FAR_FUTURE: Duration = Duration::from_secs(3600);

struct Slot {
    target: Target,
    /// Margin holds this surface: a frame went out and no `frameDone` came back yet.
    held: bool,
}

pub(crate) struct Doc {
    id: String,
    ctx: egui::Context,
    editor: Box<dyn Editor>,
    renderer: egui_wgpu::Renderer,
    input: InputState,
    pasteboard: Box<dyn Pasteboard>,
    view: View,
    theme: ThemeMode,
    slots: Vec<Slot>,
    events: Vec<egui::Event>,
    suspended: bool,
    needs_frame: bool,
    repaint_at: Option<Instant>,
    cursor: CursorShape,
    caret: Option<Rect>,
    /// The editor asked for presentation mode (egui's `ViewportCommand::Fullscreen(true)`) and
    /// has not left it.
    presenting: bool,
    dirty_sent: Option<bool>,
    /// The selection Margin was last told about.
    selection_sent: Option<Selection>,
    /// A new selection waiting to settle, and since when.
    selection_pending: Option<(Option<Selection>, Instant)>,
    cjk_font_loaded: bool,
    frames: u64,
    started: Instant,
    files: MarginFiles,
    wake: mpsc::Sender<Wake>,
    /// Files held over the view, given to egui as its hovered files on every pass.
    hovered: Vec<PathBuf>,
    /// Files let go over the view, given to egui as its dropped files on the next pass.
    dropped: Vec<PathBuf>,
    /// Exports that write into a file Margin named and have not finished.
    file_exports: FileExports,
    /// When the running file exports are asked next.
    export_poll_at: Option<Instant>,
}

impl Doc {
    // One argument per piece of state the doc owns; a parameter struct would only move the list.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        id: String,
        ctx: egui::Context,
        editor: Box<dyn Editor>,
        files: MarginFiles,
        gpu: &Gpu,
        view: View,
        theme: ThemeMode,
        wake: mpsc::Sender<Wake>,
    ) -> Self {
        let renderer = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
        let repaint_doc = id.clone();
        let wake_tx = wake.clone();
        ctx.set_request_repaint_callback(move |info| {
            let _ = wake.send(Wake::Repaint {
                doc: repaint_doc.clone(),
                delay: info.delay,
            });
        });
        let mut doc = Self {
            id,
            ctx,
            editor,
            renderer,
            input: InputState::new(clipboard::system()),
            pasteboard: clipboard::system(),
            view,
            theme,
            slots: Vec::new(),
            events: Vec::new(),
            suspended: false,
            needs_frame: true,
            repaint_at: None,
            cursor: CursorShape::Default,
            caret: None,
            presenting: false,
            dirty_sent: None,
            selection_sent: None,
            selection_pending: None,
            cjk_font_loaded: false,
            frames: 0,
            started: Instant::now(),
            files,
            wake: wake_tx,
            hovered: Vec::new(),
            dropped: Vec::new(),
            file_exports: FileExports::default(),
            export_poll_at: None,
        };
        doc.editor.set_theme(theme);
        doc.input.paste_events = !doc.editor.reads_clipboard();
        doc
    }

    pub(crate) fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.needs_frame = true;
        self.editor.open(file, bytes)
    }

    pub(crate) fn set_surfaces(&mut self, gpu: &Gpu, received: Received) -> Result<()> {
        let (ids, width, height) = (received.ids, received.width, received.height);
        let [a, b] = gpu.targets(received)?;
        self.slots = vec![
            Slot {
                target: a,
                held: false,
            },
            Slot {
                target: b,
                held: false,
            },
        ];
        log::debug!("{}: surfaces {:?} at {}x{} px", self.id, ids, width, height);
        self.needs_frame = true;
        Ok(())
    }

    /// Ask for a frame after `delay`.
    pub(crate) fn schedule(&mut self, delay: Duration) {
        if delay.is_zero() {
            self.needs_frame = true;
        } else if delay < FAR_FUTURE {
            let at = Instant::now() + delay;
            self.repaint_at = Some(self.repaint_at.map_or(at, |old| old.min(at)));
        }
    }

    fn can_draw(&self) -> bool {
        !self.suspended && self.slots.iter().any(|slot| !slot.held)
    }

    /// When this document next needs the main loop: a frame it can draw, or a selection to report.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let frame = if self.suspended {
            None
        } else if self.needs_frame && self.can_draw() {
            Some(Instant::now())
        } else {
            self.repaint_at
        };
        let selection = self
            .selection_pending
            .as_ref()
            .map(|(_, since)| *since + SELECTION_SETTLE);
        [frame, selection, self.export_poll_at]
            .into_iter()
            .flatten()
            .min()
    }

    pub(crate) fn handle(
        &mut self,
        host: &mut Host,
        message: HostMessage,
        bytes: Option<Vec<u8>>,
    ) -> Result<()> {
        match message {
            HostMessage::Resize {
                width,
                height,
                scale,
                surfaces,
                ..
            } => {
                self.view = View {
                    width,
                    height,
                    scale,
                };
                let received = host.inbox.take(surfaces, SURFACE_TIMEOUT)?;
                let set = self.set_surfaces(&host.gpu, received);
                // Linux: the host can send a pair of another kind.
                #[cfg(target_os = "linux")]
                if let Err(error) = set {
                    log::error!("{}: {error:#}", self.id);
                    return host.send(&EditorMessage::SurfaceFailed {
                        doc: self.id.clone(),
                        ids: surfaces,
                        reason: format!("{error:#}"),
                    });
                }
                #[cfg(not(target_os = "linux"))]
                set?;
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
                    match event {
                        InputEvent::FilesHovered { paths } => {
                            self.hovered = paths.into_iter().map(PathBuf::from).collect();
                        }
                        InputEvent::FilesDropped { x, y, paths } => {
                            // egui takes a drop where the pointer is.
                            self.events
                                .push(egui::Event::PointerMoved(egui::pos2(x, y)));
                            self.hovered.clear();
                            self.dropped.extend(paths.into_iter().map(PathBuf::from));
                        }
                        other => self.input.push(other, &mut self.events),
                    }
                }
                self.needs_frame = true;
            }
            HostMessage::FilesPicked { id, paths, .. } => {
                if self.files.answered(id, paths) {
                    self.needs_frame = true;
                }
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
                // The surfaces belong to Margin. Dropping the textures lets Margin free them;
                // `resume` comes with a `resize` that brings new ones.
                self.suspended = true;
                self.slots.clear();
                self.repaint_at = None;
            }
            HostMessage::Resume { .. } => {
                self.suspended = false;
                self.needs_frame = true;
            }
            HostMessage::Present { on, .. } => {
                // Margin left presentation mode on its own.
                if !on && self.presenting {
                    self.presenting = false;
                    self.editor.present_ended();
                    self.needs_frame = true;
                }
            }
            HostMessage::Theme { mode, .. } => {
                self.theme = mode;
                self.editor.set_theme(mode);
                self.needs_frame = true;
            }
            HostMessage::RequestSave { id, .. } => self.save(host, id)?,
            HostMessage::Saved { .. } => self.editor.save_answered(true),
            HostMessage::SaveFailed { error, .. } => {
                log::warn!("{}: Margin could not save: {error}", self.id);
                self.editor.save_answered(false);
            }
            HostMessage::Reload { .. } => {
                self.editor.reload(bytes.unwrap_or_default());
                self.needs_frame = true;
            }
            HostMessage::Encode { id, .. } => {
                let doc = self.id.clone();
                // A job runs on its own thread and answers through `Wake::Encoded`.
                match self.editor.encode_job() {
                    Some(Ok(job)) => {
                        crate::spawn_encode(doc, id, job, self.wake.clone());
                        return Ok(());
                    }
                    Some(Err(error)) => {
                        return host.send(&EditorMessage::Encoded {
                            doc,
                            id,
                            error: Some(error),
                        });
                    }
                    None => {}
                }
                match self.editor.encode() {
                    Ok(bytes) => host.send_payload(
                        EditorMessage::Encoded {
                            doc,
                            id,
                            error: None,
                        },
                        &bytes,
                        Payload::Encode,
                    )?,
                    Err(error) => host.send(&EditorMessage::Encoded {
                        doc,
                        id,
                        error: Some(error),
                    })?,
                }
            }
            HostMessage::ExportCancel { id, .. } => {
                self.file_exports.cancel(&mut *self.editor, id);
                if self.file_exports.is_empty() {
                    self.export_poll_at = None;
                }
            }
            HostMessage::Export {
                id,
                format,
                options,
                file,
                target,
                ..
            } => {
                // An editor that exports into files takes the request, and the bytes path is
                // the fallback for one that does not.
                if let Some(file) = file
                    && self.start_file_export(host, id, &format, &options, file, target)?
                {
                    return Ok(());
                }
                let doc = self.id.clone();
                // A job runs on its own thread and answers through `Wake::Exported`.
                match crate::start_export(&mut *self.editor, &format, options) {
                    crate::ExportStart::Job(job) => {
                        crate::spawn_export(doc, id, job, self.wake.clone())
                    }
                    crate::ExportStart::Done(result) => host.send_exported(doc, id, result)?,
                }
            }
            HostMessage::ShowExport { .. } => self.editor.show_export(),
            HostMessage::Mcp { message, .. } => {
                if let Some(reply) = self.editor.mcp(message) {
                    host.send(&EditorMessage::Mcp {
                        doc: self.id.clone(),
                        message: reply,
                    })?;
                }
                // The tool may have changed the document: show it while the turn runs.
                self.needs_frame = true;
            }
            // `Surfaces` and `SurfaceFds` are handled before the document exists (the Windows and
            // Linux surface channels), and the clipboard answers go to the waiting call.
            HostMessage::Hello { .. }
            | HostMessage::Init { .. }
            | HostMessage::Close { .. }
            | HostMessage::Surfaces { .. }
            | HostMessage::SurfaceFds { .. }
            | HostMessage::ClipboardText { .. }
            | HostMessage::ClipboardWritten { .. } => {}
        }
        Ok(())
    }

    fn save(&mut self, host: &mut Host, id: Option<u64>) -> Result<()> {
        let doc = self.id.clone();
        match self.editor.save() {
            Ok(bytes) => host.send_payload(
                EditorMessage::Save {
                    doc,
                    id,
                    error: None,
                },
                &bytes,
                Payload::Save,
            ),
            Err(error) => host.send(&EditorMessage::Save {
                doc,
                id,
                error: Some(error),
            }),
        }
    }

    /// Starts an `export` that names a file. Returns false when the editor does not export into
    /// files, and the request then takes the bytes path.
    fn start_file_export(
        &mut self,
        host: &mut Host,
        id: u64,
        format: &str,
        options: &Option<serde_json::Map<String, serde_json::Value>>,
        file: String,
        target: Option<String>,
    ) -> Result<bool> {
        let request = ExportRequest {
            id,
            format: format.to_string(),
            options: serde_json::Value::Object(options.clone().unwrap_or_default()),
            file: file.into(),
            target: target.unwrap_or_default().into(),
        };
        match self.file_exports.begin(&mut *self.editor, request) {
            None => Ok(false),
            Some(Ok(())) => {
                self.export_poll_at = Some(Instant::now());
                Ok(true)
            }
            Some(Err(error)) => {
                host.send_exported(self.id.clone(), id, Err(error))?;
                Ok(true)
            }
        }
    }

    /// Asks the running file exports where they are and tells Margin.
    fn poll_file_exports(&mut self, host: &mut Host) -> Result<()> {
        let Some(at) = self.export_poll_at else {
            return Ok(());
        };
        if at > Instant::now() {
            return Ok(());
        }
        for report in self.file_exports.poll(&mut *self.editor) {
            host.send(&report.message(&self.id))?;
        }
        self.export_poll_at = (!self.file_exports.is_empty()).then(|| Instant::now() + POLL_EVERY);
        Ok(())
    }

    /// Draws when needed, then reports the dirty flag, a save the editor asked for and the
    /// selection.
    pub(crate) fn tick(&mut self, host: &mut Host) -> Result<()> {
        if let Some(at) = self.repaint_at
            && at <= Instant::now()
        {
            self.repaint_at = None;
            self.needs_frame = true;
        }
        if self.needs_frame && self.can_draw() {
            self.draw(host)?;
        }
        self.poll_file_exports(host)?;
        if let Some((id, request)) = self.files.next_request() {
            host.send(&EditorMessage::FilesPick {
                doc: self.id.clone(),
                id,
                request,
            })?;
        }
        if self.editor.take_save_request() {
            self.save(host, None)?;
        }
        let dirty = self.editor.is_dirty();
        if self.dirty_sent != Some(dirty) {
            self.dirty_sent = Some(dirty);
            host.send(&EditorMessage::Dirty {
                doc: self.id.clone(),
                dirty,
            })?;
        }
        self.report_selection(host)
    }

    fn report_selection(&mut self, host: &mut Host) -> Result<()> {
        let now = self.editor.selection(&self.ctx);
        if now == self.selection_sent {
            self.selection_pending = None;
            return Ok(());
        }
        let same_target = |a: &Option<Selection>, b: &Option<Selection>| match (a, b) {
            (Some(a), Some(b)) => a.address == b.address,
            (None, None) => true,
            _ => false,
        };
        // The same node moved on screen (a scroll or zoom): report at once, so the outline
        // follows it.
        let settled = if same_target(&now, &self.selection_sent) {
            true
        } else {
            match &self.selection_pending {
                Some((pending, since)) if same_target(pending, &now) => {
                    since.elapsed() >= SELECTION_SETTLE
                }
                _ => {
                    self.selection_pending = Some((now.clone(), Instant::now()));
                    false
                }
            }
        };
        if settled {
            self.selection_pending = None;
            self.selection_sent = now.clone();
            host.send(&EditorMessage::Selection {
                doc: self.id.clone(),
                selection: now,
            })?;
        }
        Ok(())
    }

    fn draw(&mut self, host: &mut Host) -> Result<()> {
        let Some(index) = self.slots.iter().position(|slot| !slot.held) else {
            return Ok(());
        };
        let view = self.view;
        let started = Instant::now();
        self.needs_frame = false;

        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(view.width, view.height),
            )),
            time: Some(host.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            focused: self.input.focused,
            max_texture_side: Some(host.gpu.max_texture_side),
            system_theme: Some(match self.theme {
                ThemeMode::Light => egui::Theme::Light,
                ThemeMode::Dark => egui::Theme::Dark,
            }),
            ..Default::default()
        };
        {
            let viewport = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            viewport.native_pixels_per_point = Some(view.scale);
            viewport.focused = Some(self.input.focused);
            viewport.inner_rect = raw.screen_rect;
            viewport.fullscreen = Some(self.presenting);
        }
        let dropped = std::mem::take(&mut self.dropped);
        raw.hovered_files = self
            .hovered
            .iter()
            .map(|path| egui::HoveredFile {
                path: Some(path.clone()),
                mime: String::new(),
            })
            .collect();
        raw.dropped_files = dropped
            .iter()
            .map(|path| Arc::new(DroppedPath(path.clone())) as egui::DroppedFileHandle)
            .collect();
        self.editor.before_input(&self.ctx, &mut raw);
        // The editor removed the dropped files it does not take: Margin opens those.
        let refused: Vec<String> = dropped
            .iter()
            .filter(|path| !raw.dropped_files.iter().any(|f| f.path() == path.as_path()))
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if !refused.is_empty() {
            host.send(&EditorMessage::DropRefused {
                doc: self.id.clone(),
                paths: refused,
            })?;
        }
        let editor = &mut self.editor;
        let output = self.ctx.run_ui(raw, |ui| editor.ui(ui));
        write_copies(self.pasteboard.as_ref(), &output.platform_output.commands);

        let primitives = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let device = &host.gpu.device;
        let queue = &host.gpu.queue;
        let mut textures = output.textures_delta;
        for (id, deltas) in textures.set.drain() {
            for delta in &deltas {
                self.renderer.update_texture(device, queue, id, delta);
            }
        }
        let slot = self.slots.get_mut(index).context("surface slot")?;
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
        slot.target.copy_out(&mut encoder);
        commands.push(encoder.finish());
        queue.submit(commands);
        // The protocol says to announce a frame only once the GPU finished it.
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .context("waiting for the GPU")?;
        slot.target.write_out(device)?;
        for id in textures.free.drain() {
            self.renderer.free_texture(&id);
        }
        slot.held = true;
        let surface = slot.target.id;
        self.frames += 1;
        if self.frames == 1 {
            log::info!(
                "{}: first frame {:?} after init",
                self.id,
                self.started.elapsed()
            );
        }
        log::trace!(
            "{}: frame {} into surface {surface} in {:?}",
            self.id,
            self.frames,
            started.elapsed()
        );

        let doc = self.id.clone();
        host.send(&EditorMessage::Frame {
            doc: doc.clone(),
            surface,
            damage: None,
        })?;

        let cursor = cursor_shape(output.platform_output.cursor_icon);
        if cursor != self.cursor {
            self.cursor = cursor;
            host.send(&EditorMessage::Cursor {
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
            host.send(&EditorMessage::Caret { doc, rect: caret })?;
        }

        // A full-screen window is how an egui app presents (a slide show): Margin shows only this
        // document, full screen, until the editor leaves it.
        let fullscreen = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .and_then(|viewport| {
                viewport
                    .commands
                    .iter()
                    .rev()
                    .find_map(|command| match command {
                        egui::ViewportCommand::Fullscreen(on) => Some(*on),
                        _ => None,
                    })
            });
        if let Some(on) = fullscreen
            && on != self.presenting
        {
            self.presenting = on;
            host.send(&EditorMessage::Present {
                doc: self.id.clone(),
                on,
            })?;
        }

        let delay = output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
            .unwrap_or(Duration::MAX);
        self.schedule(delay);
        Ok(())
    }
}

/// Adds a system CJK font as a fallback after egui's own fonts. Loaded lazily because it costs a
/// few megabytes and most sessions never need it.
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
        }
        Err(error) => log::warn!("no CJK fallback font at {PATH}: {error}"),
    }
}

/// Writes the copies an editor's frame asked for to the pasteboard. A write that fails is logged:
/// egui has no way to hear about it.
fn write_copies(pasteboard: &dyn Pasteboard, commands: &[egui::OutputCommand]) {
    for command in commands {
        let written = match command {
            egui::OutputCommand::CopyText(text) => pasteboard.write_text(text),
            egui::OutputCommand::CopyImage(image) => {
                pasteboard.write_image(&Image::from_color_image(image))
            }
            _ => continue,
        };
        if let Err(why) = written {
            log::warn!("copy failed: {why}");
        }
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
        I::None => CursorShape::Hidden,
        _ => CursorShape::Default,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::clipboard::MemoryPasteboard;

    #[test]
    fn copy_commands_reach_the_pasteboard() {
        let board = MemoryPasteboard::new();
        write_copies(&board, &[egui::OutputCommand::CopyText("hi".into())]);
        assert_eq!(board.read_text().as_deref(), Some("hi"));
        let pixels = [egui::Color32::from_rgb(10, 20, 30); 4];
        let image = egui::ColorImage::new([2, 2], pixels.to_vec());
        write_copies(&board, &[egui::OutputCommand::CopyImage(image)]);
        let copied = board.read_image().unwrap();
        assert_eq!((copied.width, copied.height), (2, 2));
        assert_eq!(&copied.rgba[..4], &[10, 20, 30, 255]);
        assert_eq!(board.read_text(), None);
    }

    #[test]
    fn a_refused_copy_does_not_stop_the_next() {
        let board = MemoryPasteboard::new();
        board.set_fail_writes(true);
        write_copies(&board, &[egui::OutputCommand::CopyText("hi".into())]);
        assert_eq!(board.writes(), 0);
    }
}
