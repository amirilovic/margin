//! The child side of Margin's editor protocol (`designs/PROTOCOL.md`).
//!
//! An extension editor implements [`Editor`] for one open document and calls [`run`] from its
//! `main`. This crate does the rest:
//!
//! - the control channel on fd 3 and the Mach surface channel, through `margin-editor-protocol`;
//! - offscreen egui on wgpu (Metal), drawn into the IOSurfaces Margin sent, one egui context and
//!   one renderer per document;
//! - input and IME into egui, the cursor and caret back to Margin, and plain-text paste and copy
//!   through the system pasteboard, and a picture on it as `egui::Event::PasteImage`;
//! - the file lifecycle: `init`, `ready`, `dirty`, `requestSave`, `save`, `saved`, `saveFailed`,
//!   `reload` and `encode`;
//! - the selection, sent once it stayed the same for 250 ms, and MCP messages passed to the
//!   editor's own MCP server;
//! - file panels through Margin ([`MarginFiles`], capability `files`) and files dropped on the
//!   view, given to egui as its dropped files (capability `files.drop`).
//!
//! A document draws only when something changed: input, a host message, or a repaint egui or the
//! editor asked for. With nothing to do, the process sleeps in a blocking read.
//!
//! This crate is outside Margin's root workspace. Each extension builds it against its own egui,
//! through its own `Cargo.lock` and `[patch]` section.

mod channel;
pub mod clipboard;
pub mod commands;
mod doc;
mod export_file;
mod files;
mod gpu;
mod hash;
mod input;
pub mod tools_json;

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
pub use export_file::{ExportRequest, ExportStatus};
pub use files::{FileFilter, MarginFiles, PickKind, PickRequest, Picked};
pub use hash::script_hash;
pub use margin_editor_protocol::protocol::{
    CAP_EXPORT, CAP_EXPORT_FILE, CAP_EXPORT_SCREEN, CAP_FILES, CAP_FILES_DROP, DocRect, EDITOR_ARG,
    FileInfo, Rect, Selection, ThemeMode,
};
use margin_editor_protocol::transport::MAX_MESSAGE;
use margin_editor_protocol::{
    protocol::{API, EditorMessage, HostMessage},
    transport::{Received, read_message, write_message_with_bytes},
};
use serde_json::Value;

use channel::{Inbox, Writer};
use doc::Doc;
use gpu::Gpu;

/// One open document, as the extension implements it. Every call runs on the process's main
/// thread, between frames, except [`Editor::ui`], which runs inside the document's egui pass.
pub trait Editor {
    /// Open `bytes` as `file`. An error is shown to the person by the host; the editor should
    /// also refuse to save, so the file on disk is never replaced by something that did not open.
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> std::result::Result<(), String>;

    /// Replace the document with `bytes`: an undo, or a change on disk.
    fn reload(&mut self, bytes: Vec<u8>);

    fn is_dirty(&self) -> bool;

    /// The person asked to save inside the editor, for example through its own File menu.
    fn take_save_request(&mut self) -> bool {
        false
    }

    /// Encode the document for Margin to write. Each `Ok` is answered later by
    /// [`Editor::save_answered`], in order.
    fn save(&mut self) -> std::result::Result<Vec<u8>, String>;

    /// Margin wrote (`true`) or failed to write the oldest unanswered save.
    fn save_answered(&mut self, saved: bool);

    /// Encode the document without saving it. Margin keeps these bytes as history snapshots, so
    /// the same document should encode to the same bytes.
    fn encode(&mut self) -> std::result::Result<Vec<u8>, String>;

    /// Like [`Editor::encode`], but the slow part runs on another thread so frames and messages
    /// carry on. Take a snapshot of the document here and return a job that encodes it. `None`
    /// (the default) means the editor only has the synchronous [`Editor::encode`].
    fn encode_job(&mut self) -> Option<std::result::Result<EncodeJob, String>> {
        None
    }

    /// Export the document as it is in memory, unsaved changes included, to the manifest's
    /// format `format`. Change nothing: not the dirty flag, not the undo stack, and do not save.
    /// The default fails, for an editor whose manifest lists no formats.
    fn export(&mut self, format: &str) -> std::result::Result<Exported, String> {
        Err(format!("this editor cannot export to {format}"))
    }

    /// Like [`Editor::export`], but the slow part runs on another thread, as
    /// [`Editor::encode_job`] does. `None` (the default) means the editor only has the
    /// synchronous [`Editor::export`].
    fn export_job(&mut self, _format: &str) -> Option<std::result::Result<ExportJob, String>> {
        None
    }

    /// Like [`Editor::export`], with the values of the format's declared options by option id.
    /// The default ignores them and calls [`Editor::export`].
    fn export_with(
        &mut self,
        format: &str,
        _options: &Value,
    ) -> std::result::Result<Exported, String> {
        self.export(format)
    }

    /// Like [`Editor::export_job`], with the format's options. The default ignores them and calls
    /// [`Editor::export_job`].
    fn export_job_with(
        &mut self,
        format: &str,
        _options: &Value,
    ) -> Option<std::result::Result<ExportJob, String>> {
        self.export_job(format)
    }

    /// The person chose File > Export: show the editor's own export screen. Sent only when the
    /// editor declared [`CAP_EXPORT_SCREEN`] in [`Options::capabilities`]. Change nothing in the
    /// document.
    fn show_export(&mut self) {}

    /// Start an export that writes into `request.file` and runs across frames, so a long one
    /// (a video) never has to travel over the control channel or finish inside one message.
    /// `Some(Ok(()))` means it started: the library then asks [`Editor::poll_export`] about
    /// `request.id` between frames, sends `exportProgress` for a running one, and answers
    /// `exported` without bytes when it reports [`ExportStatus::Written`]. `Some(Err)` is the
    /// answer: refuse a `request.target` that is one of the editor's own source files with a
    /// sentence for the person. `None` (the default) means the editor does not export into
    /// files, and the bytes path runs. Only called for an editor that declared
    /// [`CAP_EXPORT_FILE`] (see [`Options::with_export_file`]). Change nothing in the document.
    fn begin_export(&mut self, _request: ExportRequest) -> Option<std::result::Result<(), String>> {
        None
    }

    /// How far the export `id`, started by [`Editor::begin_export`], is. Called about every
    /// 200 ms while it runs, on the main thread, so return at once and do the work elsewhere.
    fn poll_export(&mut self, _id: u64) -> ExportStatus {
        ExportStatus::Failed("this editor does not export into files".into())
    }

    /// Margin gave up on the export `id` (its time ran out): stop it. Margin removes the temporary file. The library sends nothing more
    /// for `id`.
    fn cancel_export(&mut self, _id: u64) {}

    /// The current selection. `view_rect` is in view points.
    fn selection(&mut self, ctx: &egui::Context) -> Option<Selection>;

    /// One MCP JSON-RPC message. Returns the reply, if there is one.
    fn mcp(&mut self, message: Value) -> Option<Value>;

    fn set_theme(&mut self, _mode: ThemeMode) {}

    /// Margin left presentation mode on its own (Esc twice, or the window left full screen): end
    /// the slide show or whatever asked for `ViewportCommand::Fullscreen(true)`.
    fn present_ended(&mut self) {}

    /// Whether the editor reads the system clipboard itself when it pastes, as a craft app with
    /// `SystemClipboard` installed does. Then Cmd+V sends no `egui::Event::Paste`, so the pasteboard
    /// is read once: a dictation tool that pastes and restores the clipboard after the first read
    /// would otherwise have restored it before the editor's own read.
    fn reads_clipboard(&self) -> bool {
        false
    }

    /// Runs before each frame with the input about to go in. Files dropped on the view are in
    /// `raw.dropped_files`; the editor removes those it does not take, and Margin opens them as
    /// new tabs instead.
    fn before_input(&mut self, _ctx: &egui::Context, _raw: &mut egui::RawInput) {}

    /// Draw the document's whole view.
    fn ui(&mut self, ui: &mut egui::Ui);
}

/// A document snapshot's encoding, run on a worker thread.
pub type EncodeJob = Box<dyn FnOnce() -> std::result::Result<Vec<u8>, String> + Send>;

/// What an export produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exported {
    pub bytes: Vec<u8>,
    /// One short sentence per thing that could not be exported faithfully, for the person.
    pub warnings: Vec<String>,
    /// CSP hashes of the export's own inline scripts, from [`script_hash`], for an HTML export
    /// whose viewer must run. Margin lets exactly these run.
    pub script_hashes: Vec<String>,
}

/// A document snapshot's export, run on a worker thread.
pub type ExportJob = Box<dyn FnOnce() -> std::result::Result<Exported, String> + Send>;

/// How an export request starts.
pub(crate) enum ExportStart {
    /// The editor returned a job to run on a worker thread.
    Job(ExportJob),
    /// The export is already done, or failed.
    Done(std::result::Result<Exported, String>),
}

/// Starts an export through the editor's option-aware methods. A request without `options`
/// passes an empty object, so an editor that implements only [`Editor::export`] is unaffected.
pub(crate) fn start_export(
    editor: &mut dyn Editor,
    format: &str,
    options: Option<serde_json::Map<String, Value>>,
) -> ExportStart {
    let options = Value::Object(options.unwrap_or_default());
    match editor.export_job_with(format, &options) {
        Some(Ok(job)) => ExportStart::Job(job),
        Some(Err(error)) => ExportStart::Done(Err(error)),
        None => ExportStart::Done(editor.export_with(format, &options)),
    }
}

/// Wall-clock milliseconds since the Unix epoch, for the encode job's log lines.
fn wall_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Runs the calling thread below the frame thread, on efficiency cores when the Mac is busy.
fn lower_priority() {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: sets the QoS class of the calling thread only.
        let code =
            unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
        if code != 0 {
            log::warn!("could not lower the encode thread's priority: {code}");
        }
    }
}

/// Runs `job` on its own thread and wakes the main loop with the result.
pub(crate) fn spawn_encode(doc: String, id: u64, job: EncodeJob, wake: mpsc::Sender<Wake>) {
    let failed = wake.clone();
    let doc_in = doc.clone();
    let spawned = std::thread::Builder::new()
        .name("margin-encode".into())
        .spawn(move || {
            lower_priority();
            log::info!("encode job start {}", wall_ms());
            let result = job();
            log::info!("encode job end {}", wall_ms());
            let _ = wake.send(Wake::Encoded {
                doc: doc_in,
                id,
                result,
            });
        });
    if let Err(error) = spawned {
        let _ = failed.send(Wake::Encoded {
            doc,
            id,
            result: Err(format!("couldn't start the encoding thread: {error}")),
        });
    }
}

/// Runs `job` on its own thread and wakes the main loop with the result.
pub(crate) fn spawn_export(doc: String, id: u64, job: ExportJob, wake: mpsc::Sender<Wake>) {
    let failed = wake.clone();
    let doc_in = doc.clone();
    let spawned = std::thread::Builder::new()
        .name("margin-export".into())
        .spawn(move || {
            lower_priority();
            let result = job();
            let _ = wake.send(Wake::Exported {
                doc: doc_in,
                id,
                result,
            });
        });
    if let Err(error) = spawned {
        let _ = failed.send(Wake::Exported {
            doc,
            id,
            result: Err(format!("couldn't start the export thread: {error}")),
        });
    }
}

/// What wakes the main loop.
pub(crate) enum Wake {
    /// An [`ExportJob`] finished.
    Exported {
        doc: String,
        id: u64,
        result: std::result::Result<Exported, String>,
    },
    /// An [`EncodeJob`] finished.
    Encoded {
        doc: String,
        id: u64,
        result: std::result::Result<Vec<u8>, String>,
    },
    Host(Received<HostMessage>),
    /// egui or the editor asked for a frame of this document after `delay`.
    Repaint {
        doc: String,
        delay: Duration,
    },
    Closed,
}

/// How long to wait for surfaces that the host announced.
const SURFACE_TIMEOUT: Duration = Duration::from_secs(2);

/// Settings for [`run`].
pub struct Options {
    /// Capabilities sent in `hello`. An editor that implements [`Editor::show_export`] adds
    /// [`CAP_EXPORT_SCREEN`] (or calls [`Options::with_export_screen`]), and Margin then sends
    /// `showExport` instead of listing the export formats in the File menu.
    pub capabilities: Vec<String>,
}

impl Options {
    /// Declares `export.file` in `hello`. Call it for an editor that implements
    /// [`Editor::begin_export`]. Margin then sends `export` with a `file` to write into, restarts
    /// the export's timeout at every progress report, and sends `exportCancel` when it gives up.
    pub fn with_export_file(mut self) -> Self {
        if !self.capabilities.iter().any(|c| c == CAP_EXPORT_FILE) {
            self.capabilities.push(CAP_EXPORT_FILE.into());
        }
        self
    }

    /// Declares `export.screen` in `hello`. An editor that does not call this declares nothing.
    pub fn with_export_screen(mut self) -> Self {
        if !self.capabilities.iter().any(|c| c == CAP_EXPORT_SCREEN) {
            self.capabilities.push(CAP_EXPORT_SCREEN.into());
        }
        self
    }
}

/// Makes the editor of a document Margin opens, from the document's egui context and its file
/// service.
pub trait NewEditor: FnMut(&egui::Context, MarginFiles) -> Box<dyn Editor> {}

impl<F: FnMut(&egui::Context, MarginFiles) -> Box<dyn Editor>> NewEditor for F {}

/// Serves documents until Margin closes the control channel. `new_editor` makes the editor for
/// each document Margin opens, with that document's egui context and file service.
pub fn run(options: Options, mut new_editor: impl NewEditor) -> Result<()> {
    let start = Instant::now();
    let (mut reader, writer) = channel::open_control()?;
    let inbox = Inbox::check_in()?;
    log::debug!("checked in after {:?}", start.elapsed());

    let (wake_tx, wake_rx) = mpsc::channel::<Wake>();
    let reader_tx = wake_tx.clone();
    std::thread::Builder::new()
        .name("control-reader".into())
        .spawn(move || {
            loop {
                match read_message::<HostMessage>(&mut reader) {
                    Ok(Some(received)) => {
                        // Linux: the main loop may be waiting for this answer inside a
                        // clipboard call, so it cannot be the one to read it.
                        #[cfg(target_os = "linux")]
                        if clipboard::deliver(&received.message) {
                            continue;
                        }
                        if reader_tx.send(Wake::Host(received)).is_err() {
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
            let _ = reader_tx.send(Wake::Closed);
        })?;

    let gpu = Gpu::new()?;
    log::debug!("gpu ready after {:?}", start.elapsed());
    let mut host = Host {
        gpu,
        inbox,
        writer,
        start,
        wake: wake_tx,
        docs: HashMap::new(),
        capabilities: options.capabilities,
    };
    // Margin sends `export` only for formats the manifest lists, so every editor can say it
    // understands the message. An editor without exports answers with the trait's default error.
    if !host.capabilities.iter().any(|c| c == CAP_EXPORT) {
        host.capabilities.push(CAP_EXPORT.into());
    }

    loop {
        let wake = match host.next_deadline() {
            Some(at) if at <= Instant::now() => wake_rx.try_recv().ok(),
            Some(at) => match wake_rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(wake) => Some(wake),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match wake_rx.recv() {
                Ok(wake) => Some(wake),
                Err(_) => break,
            },
        };
        let mut closed = false;
        if let Some(wake) = wake {
            closed |= host.handle_wake(wake, &mut new_editor)?;
            // Take everything already queued, so a burst of input becomes one frame.
            while let Ok(wake) = wake_rx.try_recv() {
                closed |= host.handle_wake(wake, &mut new_editor)?;
            }
        }
        if closed {
            break;
        }
        host.tick()?;
    }
    log::info!(
        "Margin closed the control channel after {:?}",
        start.elapsed()
    );
    Ok(())
}

pub(crate) struct Host {
    gpu: Gpu,
    inbox: Inbox,
    writer: Writer,
    start: Instant,
    wake: mpsc::Sender<Wake>,
    docs: HashMap<String, Doc>,
    capabilities: Vec<String>,
}

/// What a document's bytes are for. It picks the end of the sentence for an over-size refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Payload {
    Export,
    Save,
    Encode,
}

/// The sentence for the person when `len` bytes are over `limit`, or `None` when they fit.
fn too_large(len: usize, limit: usize, what: Payload) -> Option<String> {
    if len <= limit {
        return None;
    }
    const MIB: f64 = 1024.0 * 1024.0;
    // Round up, so a result one byte over the limit never reads as exactly the limit.
    let size = (len as f64 / MIB * 10.0).ceil() / 10.0;
    let max = limit as f64 / MIB;
    Some(match what {
        Payload::Export => format!(
            "The export is {size:.1} MiB, more than the {max:.0} MiB an editor can send to Margin, so nothing was written."
        ),
        Payload::Save => format!(
            "The file is {size:.1} MiB, more than the {max:.0} MiB an editor can send to Margin, so the file was not saved."
        ),
        Payload::Encode => format!(
            "The document is {size:.1} MiB, more than the {max:.0} MiB an editor can send to Margin, so it could not be sent to Margin."
        ),
    })
}

/// Decides what goes on the wire for an answer that carries a document's bytes. Within `limit`,
/// the message and the bytes are unchanged. Over it, the message gets an error and no bytes
/// follow. `export`, `save` and `encode` all go through here, for sync and for background jobs.
fn payload_message(
    mut message: EditorMessage,
    bytes: &[u8],
    limit: usize,
    what: Payload,
) -> (EditorMessage, Option<&[u8]>) {
    let Some(sentence) = too_large(bytes.len(), limit, what) else {
        return (message, Some(bytes));
    };
    log::warn!(
        "{}: {} bytes are over the {limit} byte limit, answering with an error",
        message.doc().unwrap_or("?"),
        bytes.len()
    );
    match &mut message {
        EditorMessage::Exported {
            error,
            warnings,
            script_hashes,
            written,
            ..
        } => {
            *error = Some(sentence);
            warnings.clear();
            script_hashes.clear();
            *written = false;
        }
        EditorMessage::Save { error, .. } | EditorMessage::Encoded { error, .. } => {
            *error = Some(sentence);
        }
        _ => {}
    }
    (message, None)
}

impl Host {
    pub(crate) fn send(&mut self, message: &EditorMessage) -> Result<()> {
        write_message_with_bytes(&mut self.writer, message, None)
    }

    /// Sends a document's bytes after `message`. Bytes over the limit are not sent: the message
    /// goes out with an error sentence instead, and the editor keeps running. Only a failing
    /// writer returns an error.
    pub(crate) fn send_payload(
        &mut self,
        message: EditorMessage,
        bytes: &[u8],
        what: Payload,
    ) -> Result<()> {
        let (message, bytes) = payload_message(message, bytes, MAX_MESSAGE, what);
        write_message_with_bytes(&mut self.writer, &message, bytes)
    }

    #[cfg(windows)]
    fn inbox_insert(&mut self, ids: [u32; 2], handles: [u64; 2], width: u32, height: u32) {
        self.inbox.insert(ids, handles, width, height);
    }

    #[cfg(not(windows))]
    fn inbox_insert(&mut self, _: [u32; 2], _: [u64; 2], _: u32, _: u32) {
        log::warn!("a surfaces message arrived on a system that sends surfaces another way");
    }

    /// Linux: keeps the pair that a `surfaceFds` message announced, with its descriptors.
    #[cfg(target_os = "linux")]
    fn inbox_insert_fds(
        &mut self,
        ids: [u32; 2],
        width: u32,
        height: u32,
        stride: u32,
        mode: margin_editor_protocol::protocol::SurfaceMode,
        config: Option<&str>,
    ) {
        if let Err(error) = self.inbox.insert(ids, width, height, stride, mode, config) {
            log::error!("surfaceFds: {error:#}");
        }
    }

    /// The earliest time a document wants to draw or report its selection.
    fn next_deadline(&self) -> Option<Instant> {
        self.docs.values().filter_map(Doc::deadline).min()
    }

    /// Returns true when the host closed the channel.
    fn handle_wake(&mut self, wake: Wake, new_editor: &mut impl NewEditor) -> Result<bool> {
        match wake {
            Wake::Closed => return Ok(true),
            Wake::Repaint { doc, delay } => {
                if let Some(doc) = self.docs.get_mut(&doc) {
                    doc.schedule(delay);
                }
            }
            Wake::Host(received) => self.handle(received, new_editor)?,
            Wake::Exported { doc, id, result } => self.send_exported(doc, id, result)?,
            Wake::Encoded { doc, id, result } => match result {
                Ok(bytes) => self.send_payload(
                    EditorMessage::Encoded {
                        doc,
                        id,
                        error: None,
                    },
                    &bytes,
                    Payload::Encode,
                )?,
                Err(error) => self.send(&EditorMessage::Encoded {
                    doc,
                    id,
                    error: Some(error),
                })?,
            },
        }
        Ok(false)
    }

    /// Answers `export` `id`.
    pub(crate) fn send_exported(
        &mut self,
        doc: String,
        id: u64,
        result: std::result::Result<Exported, String>,
    ) -> Result<()> {
        match result {
            Ok(exported) => self.send_payload(
                EditorMessage::Exported {
                    doc,
                    id,
                    error: None,
                    warnings: exported.warnings,
                    script_hashes: exported.script_hashes,
                    written: false,
                },
                &exported.bytes,
                Payload::Export,
            ),
            Err(error) => self.send(&EditorMessage::Exported {
                doc,
                id,
                error: Some(error),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
                written: false,
            }),
        }
    }

    fn handle(
        &mut self,
        received: Received<HostMessage>,
        new_editor: &mut impl NewEditor,
    ) -> Result<()> {
        let Received { message, bytes } = received;
        match message {
            HostMessage::Hello { api } => {
                if api != API {
                    bail!("Margin speaks {api}, not {API}");
                }
                let capabilities = self.capabilities.clone();
                self.send(&EditorMessage::Hello {
                    api: API.into(),
                    capabilities,
                })?;
            }
            HostMessage::Init {
                doc,
                file,
                theme,
                view,
                surfaces,
            } => {
                // A document that can't start fails alone; the process keeps serving the others.
                let received = match self.inbox.take(surfaces, SURFACE_TIMEOUT) {
                    Ok(received) => received,
                    Err(error) => {
                        log::error!("{doc}: {error:#}");
                        return self.send(&EditorMessage::Ready {
                            doc,
                            error: Some(format!("the editor got no surfaces: {error:#}")),
                        });
                    }
                };
                let ctx = egui::Context::default();
                let files = MarginFiles::new(ctx.clone());
                let editor = new_editor(&ctx, files.clone());
                let mut opened = Doc::new(
                    doc.clone(),
                    ctx,
                    editor,
                    files,
                    &self.gpu,
                    view,
                    theme,
                    self.wake.clone(),
                );
                if let Err(error) = opened.set_surfaces(&self.gpu, received) {
                    log::error!("{doc}: {error:#}");
                    // Linux: the document opens without surfaces, and Margin answers with a
                    // pair it can share (a memfd) in a `resize`.
                    #[cfg(target_os = "linux")]
                    self.send(&EditorMessage::SurfaceFailed {
                        doc: doc.clone(),
                        ids: surfaces,
                        reason: format!("{error:#}"),
                    })?;
                    #[cfg(not(target_os = "linux"))]
                    return self.send(&EditorMessage::Ready {
                        doc,
                        error: Some(format!("the editor can't draw: {error:#}")),
                    });
                }
                let error = opened.open(&file, bytes.unwrap_or_default()).err();
                if let Some(error) = &error {
                    log::warn!("{} did not open: {error}", file.name);
                }
                self.docs.insert(doc.clone(), opened);
                self.send(&EditorMessage::Ready { doc, error })?;
            }
            HostMessage::Close { doc } => {
                self.docs.remove(&doc);
            }
            // The Windows surface channel: the pair is kept until the `init` or `resize` that
            // names it. macOS sends surfaces over Mach ports and never this message.
            HostMessage::Surfaces {
                ids,
                handles,
                width,
                height,
                ..
            } => self.inbox_insert(ids, handles, width, height),
            // The Linux surface channel: the descriptors came with this message.
            #[cfg(target_os = "linux")]
            HostMessage::SurfaceFds {
                ids,
                width,
                height,
                stride,
                mode,
                config,
                ..
            } => self.inbox_insert_fds(ids, width, height, stride, mode, config.as_deref()),
            other => self.handle_doc_message(other, bytes)?,
        }
        Ok(())
    }

    /// A message for an open document.
    fn handle_doc_message(&mut self, message: HostMessage, bytes: Option<Vec<u8>>) -> Result<()> {
        let Some(id) = message.doc().map(str::to_string) else {
            return Ok(());
        };
        let Some(mut doc) = self.docs.remove(&id) else {
            log::warn!("message for a document that is not open: {id}");
            return self.answer_unknown(&id, message);
        };
        // One document's failure (a surface that did not arrive, a GPU error) is logged and
        // leaves the other documents of this process running.
        if let Err(error) = doc.handle(self, message, bytes) {
            log::error!("{id}: {error:#}");
        }
        self.docs.insert(id, doc);
        Ok(())
    }

    /// Requests that wait for an answer get one even when the document is gone.
    fn answer_unknown(&mut self, doc: &str, message: HostMessage) -> Result<()> {
        let error = format!("document {doc} is not open");
        match message {
            HostMessage::RequestSave { id, .. } => self.send(&EditorMessage::Save {
                doc: doc.into(),
                id,
                error: Some(error),
            }),
            HostMessage::Encode { id, .. } => self.send(&EditorMessage::Encoded {
                doc: doc.into(),
                id,
                error: Some(error),
            }),
            HostMessage::Export { id, .. } => self.send(&EditorMessage::Exported {
                doc: doc.into(),
                id,
                error: Some(error),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
                written: false,
            }),
            HostMessage::Mcp { message, .. } => match mcp_error(&message, &error) {
                Some(reply) => self.send(&EditorMessage::Mcp {
                    doc: doc.into(),
                    message: reply,
                }),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// Draws every document that needs a frame and reports what changed.
    fn tick(&mut self) -> Result<()> {
        let ids: Vec<String> = self.docs.keys().cloned().collect();
        for id in ids {
            let Some(mut doc) = self.docs.remove(&id) else {
                continue;
            };
            if let Err(error) = doc.tick(self) {
                log::error!("{id}: {error:#}");
            }
            self.docs.insert(id, doc);
        }
        Ok(())
    }
}

/// A JSON-RPC error reply to `request`, or `None` for a notification.
pub(crate) fn mcp_error(request: &Value, message: &str) -> Option<Value> {
    let id = request
        .get("id")
        .filter(|id| id.is_string() || id.is_number())?;
    Some(serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {"code": -32603, "message": message},
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod encode_tests {
    use super::*;

    /// An editor that implements only what the trait requires, plus what a test sets.
    #[derive(Default)]
    struct Stub {
        old_export: bool,
        new_export: bool,
        screens: usize,
    }

    impl Editor for Stub {
        fn open(&mut self, _: &FileInfo, _: Vec<u8>) -> std::result::Result<(), String> {
            Ok(())
        }
        fn reload(&mut self, _: Vec<u8>) {}
        fn is_dirty(&self) -> bool {
            false
        }
        fn save(&mut self) -> std::result::Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
        fn save_answered(&mut self, _: bool) {}
        fn encode(&mut self) -> std::result::Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
        fn selection(&mut self, _: &egui::Context) -> Option<Selection> {
            None
        }
        fn mcp(&mut self, _: Value) -> Option<Value> {
            None
        }
        fn ui(&mut self, _: &mut egui::Ui) {}
        fn export(&mut self, format: &str) -> std::result::Result<Exported, String> {
            if !self.old_export {
                return Err("no".into());
            }
            Ok(Exported {
                bytes: format.as_bytes().to_vec(),
                ..Exported::default()
            })
        }
        fn export_with(
            &mut self,
            format: &str,
            options: &Value,
        ) -> std::result::Result<Exported, String> {
            if !self.new_export {
                return self.export(format);
            }
            Ok(Exported {
                bytes: format!("{format} {options}").into_bytes(),
                ..Exported::default()
            })
        }
        fn show_export(&mut self) {
            self.screens += 1;
        }
    }

    fn bytes(start: ExportStart) -> Vec<u8> {
        match start {
            ExportStart::Done(result) => result.unwrap().bytes,
            ExportStart::Job(_) => panic!("expected an answer"),
        }
    }

    #[test]
    fn options_reach_an_editor_that_implements_export_with() {
        let mut editor = Stub {
            new_export: true,
            ..Stub::default()
        };
        let options = serde_json::json!({"upper": true}).as_object().cloned();
        assert_eq!(
            bytes(start_export(&mut editor, "text", options)),
            br#"text {"upper":true}"#
        );
        assert_eq!(bytes(start_export(&mut editor, "text", None)), b"text {}");
    }

    #[test]
    fn an_editor_with_only_the_old_export_still_exports_and_ignores_options() {
        let mut editor = Stub {
            old_export: true,
            ..Stub::default()
        };
        let options = serde_json::json!({"upper": true}).as_object().cloned();
        assert_eq!(bytes(start_export(&mut editor, "text", options)), b"text");
    }

    #[test]
    fn show_export_runs_the_editors_method_and_the_default_does_nothing() {
        let mut editor = Stub::default();
        editor.show_export();
        assert_eq!(editor.screens, 1);
        struct Plain;
        impl Editor for Plain {
            fn open(&mut self, _: &FileInfo, _: Vec<u8>) -> std::result::Result<(), String> {
                Ok(())
            }
            fn reload(&mut self, _: Vec<u8>) {}
            fn is_dirty(&self) -> bool {
                false
            }
            fn save(&mut self) -> std::result::Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
            fn save_answered(&mut self, _: bool) {}
            fn encode(&mut self) -> std::result::Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
            fn selection(&mut self, _: &egui::Context) -> Option<Selection> {
                None
            }
            fn mcp(&mut self, _: Value) -> Option<Value> {
                None
            }
            fn ui(&mut self, _: &mut egui::Ui) {}
        }
        Plain.show_export();
    }

    #[test]
    fn export_screen_is_declared_only_when_asked_for() {
        let none = Options {
            capabilities: Vec::new(),
        };
        assert!(none.capabilities.is_empty());
        let some = Options {
            capabilities: vec![CAP_FILES.into()],
        }
        .with_export_screen()
        .with_export_screen();
        assert_eq!(some.capabilities, vec![CAP_FILES, CAP_EXPORT_SCREEN]);
    }

    #[test]
    fn an_export_job_answers_through_wake_with_its_warnings() {
        let (tx, rx) = mpsc::channel();
        spawn_export(
            "doc-1".into(),
            4,
            Box::new(|| {
                Ok(Exported {
                    bytes: b"<html>".to_vec(),
                    warnings: vec!["No font.".into()],
                    script_hashes: vec![script_hash("x")],
                })
            }),
            tx.clone(),
        );
        spawn_export("doc-1".into(), 5, Box::new(|| Err("nope".into())), tx);
        let mut got = Vec::new();
        for _ in 0..2 {
            match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
                Wake::Exported { id, result, .. } => got.push((id, result)),
                _ => panic!("expected an export"),
            }
        }
        got.sort_by_key(|(id, _)| *id);
        let exported = got[0].1.clone().unwrap();
        assert_eq!(exported.bytes, b"<html>");
        assert_eq!(exported.warnings, vec!["No font."]);
        assert_eq!(exported.script_hashes.len(), 1);
        assert_eq!(got[1].1.clone().unwrap_err(), "nope");
    }

    #[test]
    fn a_slow_encode_job_does_not_block_the_caller_and_answers_through_wake() {
        let (tx, rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let started = Instant::now();
        spawn_encode(
            "doc-1".into(),
            7,
            Box::new(move || {
                let _ = release_rx.recv();
                Ok(b"bytes".to_vec())
            }),
            tx.clone(),
        );
        // The job is blocked, yet the caller is free and other wakes still arrive first.
        assert!(started.elapsed() < Duration::from_secs(1));
        tx.send(Wake::Closed).unwrap();
        assert!(matches!(rx.recv().unwrap(), Wake::Closed));
        assert!(rx.try_recv().is_err());
        release_tx.send(()).unwrap();
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Wake::Encoded { doc, id, result } => {
                assert_eq!((doc.as_str(), id), ("doc-1", 7));
                assert_eq!(result.unwrap(), b"bytes");
            }
            _ => panic!("expected the encoded bytes"),
        }
    }

    #[test]
    fn a_failed_encode_job_reports_its_error() {
        let (tx, rx) = mpsc::channel();
        spawn_encode("d".into(), 1, Box::new(|| Err("nope".into())), tx);
        match rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            Wake::Encoded { result, .. } => assert_eq!(result.unwrap_err(), "nope"),
            _ => panic!("expected the error"),
        }
    }
}

#[cfg(test)]
mod payload_tests {
    use super::*;

    const LIMIT: usize = 64 * 1024 * 1024;

    fn exported() -> EditorMessage {
        EditorMessage::Exported {
            doc: "d".into(),
            id: 3,
            error: None,
            warnings: vec!["w".into()],
            script_hashes: Vec::new(),
            written: false,
        }
    }

    // `Host::send_exported` is the one place that answers an export, for the request path
    // (`export_with`) and for a finished background job (`Wake::Exported`), so this covers both.
    #[test]
    fn an_export_over_the_limit_is_an_error_without_bytes() {
        let bytes = vec![0u8; LIMIT + 1];
        let (message, sent) = payload_message(exported(), &bytes, LIMIT, Payload::Export);
        assert!(sent.is_none());
        let sentence = "The export is 64.1 MiB, more than the 64 MiB an editor can send to Margin, so nothing was written.";
        assert_eq!(
            message,
            EditorMessage::Exported {
                doc: "d".into(),
                id: 3,
                error: Some(sentence.into()),
                warnings: Vec::new(),
                script_hashes: Vec::new(),
                written: false,
            }
        );
    }

    #[test]
    fn the_size_has_one_decimal() {
        let sentence = too_large(LIMIT * 2 + LIMIT / 2, LIMIT, Payload::Export);
        assert_eq!(
            sentence.as_deref(),
            Some(
                "The export is 160.0 MiB, more than the 64 MiB an editor can send to Margin, so nothing was written."
            )
        );
    }

    #[test]
    fn save_and_encode_over_the_limit_are_errors_without_bytes() {
        let bytes = vec![0u8; LIMIT + 1];
        let save = EditorMessage::Save {
            doc: "d".into(),
            id: None,
            error: None,
        };
        let (message, sent) = payload_message(save, &bytes, LIMIT, Payload::Save);
        assert!(sent.is_none());
        assert_eq!(
            message,
            EditorMessage::Save {
                doc: "d".into(),
                id: None,
                error: too_large(bytes.len(), LIMIT, Payload::Save),
            }
        );
        assert!(
            too_large(bytes.len(), LIMIT, Payload::Save)
                .is_some_and(|e| e.ends_with("so the file was not saved."))
        );

        let encoded = EditorMessage::Encoded {
            doc: "d".into(),
            id: 1,
            error: None,
        };
        let (message, sent) = payload_message(encoded, &bytes, LIMIT, Payload::Encode);
        assert!(sent.is_none());
        assert_eq!(
            message,
            EditorMessage::Encoded {
                doc: "d".into(),
                id: 1,
                error: too_large(bytes.len(), LIMIT, Payload::Encode),
            }
        );
        assert!(
            too_large(bytes.len(), LIMIT, Payload::Encode)
                .is_some_and(|e| e.ends_with("so it could not be sent to Margin."))
        );
    }

    #[test]
    fn a_result_within_the_limit_is_sent_unchanged() {
        let bytes = [1u8; 10];
        for len in [10, 0] {
            let (message, sent) = payload_message(exported(), &bytes[..len], 10, Payload::Export);
            assert_eq!(sent, Some(&bytes[..len]));
            assert_eq!(message, exported());
        }
    }
}
