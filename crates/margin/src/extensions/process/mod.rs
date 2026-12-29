//! One running extension process. It serves every open document of its editor type.
//!
//! Three kinds of traffic share the control channel:
//!
//! - Requests the agent core makes from tokio threads (`mcp`, `encode`, and `requestSave` with an
//!   id). They wait on a reply that the reader thread hands straight back, so the GPUI thread is
//!   never involved and never waits.
//! - Everything else the editor sends is about one document. The reader thread passes it to that
//!   document's channel, which its tab's view reads on the GPUI thread.
//! - The process becoming ready (its Mach check-in) and exiting go to every attached document.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::mpsc::UnboundedSender;
use margin_editor_protocol::protocol::{
    API, CAP_EXPORT, CAP_EXPORT_FILE, CAP_EXPORT_SCREEN, EDITOR_ARG, EditorMessage, HostMessage,
};
use margin_editor_protocol::transport::{read_message, write_message_with_bytes};
use serde_json::Value;

use super::surface::Native;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

/// What `system::spawn` hands back: the running child and the channels to it.
struct Started {
    pid: u32,
    control: system::Control,
    stderr: Option<Box<dyn std::io::Read + Send>>,
    child: system::Child,
    link: system::SurfaceLink,
}

/// How long the process has to check in, where it has to (over Mach on macOS).
const CHECK_IN_TIMEOUT: Duration = Duration::from_secs(10);

/// What a document's view hears from the process.
#[derive(Debug)]
pub enum DocEvent {
    /// The process checked in, so surfaces can go to it.
    Ready,
    Message(EditorMessage, Option<Vec<u8>>),
    Exited(String),
}

enum RequestError {
    Timeout,
    Stopped,
}

/// Why `ExtensionProcess::export` produced nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportError {
    /// The editor did not declare the `export` capability. Nothing was sent.
    NotDeclared,
    /// The process is not running or stopped before it answered.
    NotRunning,
    /// No answer in time.
    Timeout,
    /// The editor answered with this error.
    Failed(String),
}

/// What an editor answered to `export`: the bytes of the format and what it has to say about them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Produced {
    pub bytes: Vec<u8>,
    /// Sentences for the person, one per thing that could not be exported faithfully.
    pub warnings: Vec<String>,
    /// CSP hashes (`sha256-<base64>`) of the inline scripts of a page export.
    pub script_hashes: Vec<String>,
    /// The editor wrote the export into the file Margin named, and `bytes` is empty.
    pub written: bool,
}

/// Where an editor that declared `export.file` writes an export.
#[derive(Clone, Copy, Debug)]
pub struct ExportFile<'a> {
    /// The temporary file Margin named. Margin removes it.
    pub temp: &'a Path,
    /// The path the export will be moved to.
    pub target: &'a Path,
}

/// A reply to a request the agent core made.
enum Reply {
    Bytes(Result<Vec<u8>, String>),
    Exported(Result<Produced, String>),
    /// The export is still working. Not an answer: it restarts the wait.
    Progress,
    Mcp(Value),
}

type Outgoing = (HostMessage, Option<Vec<u8>>);

struct Shared {
    /// For answers the reader thread sends itself. Cleared when the process handle drops, so
    /// the writer channel can close.
    writer: Mutex<Option<mpsc::Sender<Outgoing>>>,
    ready: AtomicBool,
    link: Arc<system::SurfaceLink>,
    docs: Mutex<HashMap<String, UnboundedSender<DocEvent>>>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Reply>>>,
    alive: AtomicBool,
    /// What the editor declared in its `hello`.
    capabilities: Mutex<Vec<String>>,
    /// Set once the waiter thread reaped the process, so its pid is never signalled again.
    reaped: AtomicBool,
    exit: Mutex<Option<String>>,
}

pub struct ExtensionProcess {
    pub pid: i32,
    pub spawned_at: Instant,
    writer: mpsc::Sender<Outgoing>,
    shared: Arc<Shared>,
    next_id: AtomicU64,
    /// Surface ids are unique in the process, because its documents share one surface inbox.
    next_surface: std::sync::atomic::AtomicU32,
}

impl Drop for ExtensionProcess {
    fn drop(&mut self) {
        // The last handle went: let the writer channel close, which ends the editor.
        *lock(&self.shared.writer) = None;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ExtensionProcess {
    /// Starts `executable` with the control channel and says hello.
    pub fn spawn(executable: &Path) -> Result<Arc<Self>> {
        let spawned_at = Instant::now();
        let Started {
            pid: raw_pid,
            control,
            stderr,
            mut child,
            link,
        } = system::spawn(executable, EDITOR_ARG)
            .with_context(|| format!("starting {}", executable.display()))?;
        let pid = i32::try_from(raw_pid).context("pid")?;
        let name = executable
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log::info!("started {name}, pid {pid}");
        let link = Arc::new(link);

        let shared = Arc::new(Shared {
            writer: Mutex::new(None),
            ready: AtomicBool::new(false),
            link: link.clone(),
            docs: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            capabilities: Mutex::new(Vec::new()),
            reaped: AtomicBool::new(false),
            exit: Mutex::new(None),
        });

        // The editor's log goes to ours.
        if let Some(stderr) = stderr {
            let name = name.clone();
            std::thread::Builder::new()
                .name("extension-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        eprintln!("[{name} {pid}] {line}");
                    }
                })?;
        }

        // Writer thread: callers never block on the socket.
        let (writer, outbox) = mpsc::channel::<Outgoing>();
        *lock(&shared.writer) = Some(writer.clone());
        let mut write_stream = control.writer;
        std::thread::Builder::new()
            .name("extension-writer".into())
            .spawn(move || {
                for (message, bytes) in outbox {
                    write_stream.prepare(&message);
                    if let Err(error) =
                        write_message_with_bytes(&mut write_stream, &message, bytes.as_deref())
                    {
                        log::debug!("extension writer stopped: {error:#}");
                        break;
                    }
                }
                // Margin let go of the process: the editor reads the end of its input and exits.
                write_stream.close();
            })?;

        // Reader thread.
        let mut read_stream = control.reader;
        let reader_shared = shared.clone();
        std::thread::Builder::new()
            .name("extension-reader".into())
            .spawn(move || {
                loop {
                    match read_message::<EditorMessage>(&mut read_stream) {
                        Ok(Some(received)) => {
                            route(&reader_shared, received.message, received.bytes);
                        }
                        Ok(None) => break,
                        Err(error) => {
                            log::warn!("extension reader: {error:#}");
                            break;
                        }
                    }
                }
            })?;

        // Check-in thread: waits until surfaces can go to the process.
        let ready_shared = shared.clone();
        std::thread::Builder::new()
            .name("extension-checkin".into())
            .spawn(
                move || match ready_shared.link.wait_ready(CHECK_IN_TIMEOUT) {
                    Ok(()) => {
                        log::debug!("pid {pid} checked in after {:?}", spawned_at.elapsed());
                        // Under the document map, so `attach` sees the flag or the document is told.
                        let docs = lock(&ready_shared.docs);
                        ready_shared.ready.store(true, Ordering::SeqCst);
                        for sender in docs.values() {
                            let _ = sender.unbounded_send(DocEvent::Ready);
                        }
                    }
                    Err(error) => {
                        log::error!("{error:#}");
                        kill_unless_reaped(raw_pid, &ready_shared.reaped);
                    }
                },
            )?;

        // Waiter thread: owns the child and reports its exit.
        let waiter_shared = shared.clone();
        std::thread::Builder::new()
            .name("extension-waiter".into())
            .spawn(move || {
                let status = child.wait();
                log::info!("{name} (pid {pid}) exited: {status}");
                waiter_shared.reaped.store(true, Ordering::SeqCst);
                waiter_shared.alive.store(false, Ordering::SeqCst);
                waiter_shared.link.forget();
                let docs = lock(&waiter_shared.docs);
                *lock(&waiter_shared.exit) = Some(status.clone());
                // Requests waiting for an answer get none.
                lock(&waiter_shared.pending).clear();
                for sender in docs.values() {
                    let _ = sender.unbounded_send(DocEvent::Exited(status.clone()));
                }
            })?;

        let process = Arc::new(Self {
            pid,
            spawned_at,
            writer,
            shared,
            next_id: AtomicU64::new(1),
            next_surface: std::sync::atomic::AtomicU32::new(1),
        });
        process.send(HostMessage::Hello { api: API.into() }, None);
        Ok(process)
    }

    /// Two new surface ids for a document of this process.
    pub fn surface_ids(&self) -> [u32; 2] {
        let first = self.next_surface.fetch_add(2, Ordering::SeqCst);
        [first, first + 1]
    }

    /// Whether the editor declared `capability` in its `hello`. False until the `hello` came,
    /// which is before any document's `ready`.
    pub fn has_capability(&self, capability: &str) -> bool {
        lock(&self.shared.capabilities)
            .iter()
            .any(|c| c == capability)
    }

    pub fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::SeqCst)
    }

    /// Whether the process checked in, so surfaces can be sent.
    pub fn is_ready(&self) -> bool {
        self.shared.ready.load(Ordering::SeqCst)
    }

    /// Routes `doc`'s messages to `events`. When the process is already ready or gone, the
    /// channel hears so at once.
    pub fn attach(&self, doc: &str, events: UnboundedSender<DocEvent>) {
        // Hold the document map while looking, so the check-in or the exit is either seen here
        // or sent to this document by its thread, never missed. A second `Ready` is harmless.
        let mut docs = lock(&self.shared.docs);
        if self.is_ready() {
            let _ = events.unbounded_send(DocEvent::Ready);
        }
        if let Some(status) = lock(&self.shared.exit).clone() {
            let _ = events.unbounded_send(DocEvent::Exited(status));
        }
        docs.insert(doc.to_string(), events);
    }

    /// Stops routing `doc` and tells the editor to forget it.
    pub fn close(&self, doc: &str) {
        lock(&self.shared.docs).remove(doc);
        self.send(HostMessage::Close { doc: doc.into() }, None);
    }

    /// How many documents the process serves.
    pub fn documents(&self) -> usize {
        lock(&self.shared.docs).len()
    }

    pub fn send(&self, message: HostMessage, bytes: Option<Vec<u8>>) {
        if self.writer.send((message, bytes)).is_err() {
            log::debug!("the extension's writer is gone");
        }
    }

    /// Sends a pair of surfaces, before the `init` or `resize` that names them. On macOS they
    /// travel over the Mach channel. On Windows the link duplicates their handles into the
    /// process and the `surfaces` message that names them goes on the control channel.
    pub fn send_surfaces(
        &self,
        doc: &str,
        ids: [u32; 2],
        surfaces: [&Native; 2],
        width: u32,
        height: u32,
    ) -> Result<()> {
        if !self.is_ready() {
            bail!("the extension has not checked in");
        }
        if let Some(message) = self.shared.link.send(doc, ids, surfaces, width, height)? {
            self.send(message, None);
        }
        Ok(())
    }

    /// Ends the process at once, as a crash would.
    pub fn kill(&self) {
        kill_unless_reaped(self.pid as u32, &self.shared.reaped);
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    /// Sends a request built from a fresh id and waits for its reply. Call this off the GPUI
    /// thread. `timeout` is the longest wait for news: each `exportProgress` for the request
    /// restarts it.
    fn request(
        &self,
        timeout: Duration,
        build: impl FnOnce(u64) -> (HostMessage, Option<Vec<u8>>),
    ) -> Result<Reply> {
        self.request_typed(timeout, build, None)
            .map_err(|error| match error {
                RequestError::Timeout => anyhow!("the editor did not answer within {timeout:?}"),
                RequestError::Stopped => anyhow!("the editor process stopped"),
            })
    }

    /// Like [`Self::request`]. On a timeout, `cancel` builds the message that tells the editor
    /// to stop.
    fn request_typed(
        &self,
        timeout: Duration,
        build: impl FnOnce(u64) -> (HostMessage, Option<Vec<u8>>),
        cancel: Option<&dyn Fn(u64) -> HostMessage>,
    ) -> Result<Reply, RequestError> {
        if !self.is_alive() {
            return Err(RequestError::Stopped);
        }
        let id = self.next_id();
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let (message, bytes) = build(id);
        self.send(message, bytes);
        // `exportProgress` restarts the wait, so `timeout` is the longest silence.
        let reply = loop {
            match rx.recv_timeout(timeout) {
                Ok(Reply::Progress) => {}
                other => break other,
            }
        };
        lock(&self.shared.pending).remove(&id);
        match reply {
            Ok(reply) => Ok(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Margin gives up: tell an editor that works in a file to stop.
                if let Some(cancel) = cancel {
                    self.send(cancel(id), None);
                }
                Err(RequestError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RequestError::Stopped),
        }
    }

    /// The document's bytes without saving them.
    pub fn encode(&self, doc: &str, timeout: Duration) -> Result<Vec<u8>> {
        let doc = doc.to_string();
        match self.request(timeout, |id| (HostMessage::Encode { doc, id }, None))? {
            Reply::Bytes(result) => result.map_err(anyhow::Error::msg),
            Reply::Exported(_) | Reply::Progress | Reply::Mcp(_) => {
                bail!("the editor answered encode with MCP")
            }
        }
    }

    /// The document exported to the manifest's format `format`, as it is in memory. Refused when
    /// the editor did not declare the `export` capability, and then nothing is sent. Call this
    /// off the GPUI thread. `timeout` is the longest wait with no `exportProgress`.
    pub fn export(
        &self,
        doc: &str,
        format: &str,
        options: &serde_json::Map<String, Value>,
        timeout: Duration,
    ) -> Result<Produced, ExportError> {
        self.export_request(doc, format, options, None, timeout)
    }

    /// Like [`Self::export`], but the editor writes the export into `file.temp` and sends no
    /// bytes. Refused as `NotDeclared`, with nothing sent, when the editor did not declare
    /// `export.file`. On a timeout the editor is sent `exportCancel`.
    pub fn export_to_file(
        &self,
        doc: &str,
        format: &str,
        options: &serde_json::Map<String, Value>,
        file: ExportFile<'_>,
        timeout: Duration,
    ) -> Result<Produced, ExportError> {
        if !self.has_capability(CAP_EXPORT_FILE) {
            return Err(ExportError::NotDeclared);
        }
        self.export_request(doc, format, options, Some(file), timeout)
    }

    /// Whether the editor declared `export.file` in `hello`.
    pub fn has_export_file(&self) -> bool {
        self.has_capability(CAP_EXPORT_FILE)
    }

    fn export_request(
        &self,
        doc: &str,
        format: &str,
        options: &serde_json::Map<String, Value>,
        file: Option<ExportFile<'_>>,
        timeout: Duration,
    ) -> Result<Produced, ExportError> {
        if !self.is_alive() {
            return Err(ExportError::NotRunning);
        }
        if !self.has_capability(CAP_EXPORT) {
            return Err(ExportError::NotDeclared);
        }
        let (doc, format) = (doc.to_string(), format.to_string());
        // A format without options sends no `options` field, as an older editor expects.
        let options = (!options.is_empty()).then(|| options.clone());
        let (temp, target) = match file {
            Some(file) => (
                Some(file.temp.display().to_string()),
                Some(file.target.display().to_string()),
            ),
            None => (None, None),
        };
        let cancel_doc = doc.clone();
        let cancel = move |id| HostMessage::ExportCancel {
            doc: cancel_doc.clone(),
            id,
        };
        let reply = self
            .request_typed(
                timeout,
                |id| {
                    (
                        HostMessage::Export {
                            doc,
                            id,
                            format,
                            options,
                            file: temp,
                            target,
                        },
                        None,
                    )
                },
                file.is_some().then_some(&cancel),
            )
            .map_err(|error| match error {
                RequestError::Timeout => ExportError::Timeout,
                RequestError::Stopped => ExportError::NotRunning,
            })?;
        match reply {
            Reply::Exported(result) => result.map_err(ExportError::Failed),
            Reply::Bytes(_) | Reply::Progress | Reply::Mcp(_) => Err(ExportError::Failed(
                "the editor answered export with another kind of reply".into(),
            )),
        }
    }

    /// Asks the editor to show its own export screen. Returns `false`, and sends nothing, when
    /// the editor did not declare `export.screen` or is not running.
    pub fn show_export(&self, doc: &str) -> bool {
        if !self.is_alive() || !self.has_capability(CAP_EXPORT_SCREEN) {
            return false;
        }
        self.send(
            HostMessage::ShowExport {
                doc: doc.to_string(),
            },
            None,
        );
        true
    }

    /// Whether the editor declared `export.screen` in `hello`.
    pub fn has_export_screen(&self) -> bool {
        self.has_capability(CAP_EXPORT_SCREEN)
    }

    /// The document's bytes for a save the agent core makes. The editor counts it as an
    /// unanswered save until `saved` or `saveFailed`.
    pub fn save_for_agent(&self, doc: &str, timeout: Duration) -> Result<Vec<u8>> {
        let doc = doc.to_string();
        match self.request(timeout, |id| {
            (HostMessage::RequestSave { doc, id: Some(id) }, None)
        })? {
            Reply::Bytes(result) => result.map_err(anyhow::Error::msg),
            Reply::Exported(_) | Reply::Progress | Reply::Mcp(_) => {
                bail!("the editor answered requestSave with MCP")
            }
        }
    }

    /// One MCP request to the document's server. The request's id is replaced by one of ours.
    pub fn mcp(&self, doc: &str, mut message: Value, timeout: Duration) -> Result<Value> {
        let doc = doc.to_string();
        match self.request(timeout, |id| {
            message["id"] = Value::from(id);
            (HostMessage::Mcp { doc, message }, None)
        })? {
            Reply::Mcp(reply) => Ok(reply),
            Reply::Bytes(_) | Reply::Exported(_) | Reply::Progress => {
                Err(anyhow!("the editor answered MCP with bytes"))
            }
        }
    }
}

/// Hands a message from the editor to whoever waits for it.
fn route(shared: &Shared, message: EditorMessage, bytes: Option<Vec<u8>>) {
    let waiting = |id: u64| lock(&shared.pending).remove(&id);
    match message {
        EditorMessage::Save {
            doc,
            id: Some(id),
            error,
        } if !lock(&shared.pending).contains_key(&id) => {
            // The agent core stopped waiting for this save. The editor still counts it, so
            // answer it, or every later `saved` would be paired with the wrong save.
            if error.is_none()
                && let Some(writer) = lock(&shared.writer).as_ref()
            {
                let _ = writer.send((
                    HostMessage::SaveFailed {
                        doc,
                        error: "Margin stopped waiting for this save".into(),
                    },
                    None,
                ));
            }
        }
        EditorMessage::Encoded { id, error, .. }
        | EditorMessage::Save {
            id: Some(id),
            error,
            ..
        } => {
            if let Some(tx) = waiting(id) {
                let result = match error {
                    Some(error) => Err(error),
                    None => Ok(bytes.unwrap_or_default()),
                };
                let _ = tx.send(Reply::Bytes(result));
            }
        }
        EditorMessage::Exported {
            id,
            error,
            warnings,
            script_hashes,
            written,
            ..
        } => {
            if let Some(tx) = waiting(id) {
                let result = match error {
                    Some(error) => Err(error),
                    None => Ok(Produced {
                        bytes: bytes.unwrap_or_default(),
                        warnings,
                        script_hashes,
                        written,
                    }),
                };
                let _ = tx.send(Reply::Exported(result));
            }
        }
        EditorMessage::ExportProgress { id, .. } => {
            // Only a request that still waits is kept alive. The entry stays.
            if let Some(tx) = lock(&shared.pending).get(&id) {
                let _ = tx.send(Reply::Progress);
            }
        }
        EditorMessage::Mcp { message, .. } => {
            let id = message.get("id").and_then(Value::as_u64);
            match id.and_then(waiting) {
                Some(tx) => {
                    let _ = tx.send(Reply::Mcp(message));
                }
                None => log::debug!("an MCP message nobody waits for: {message}"),
            }
        }
        EditorMessage::Hello { api, capabilities } => {
            log::debug!("the editor speaks {api} with {capabilities:?}");
            *lock(&shared.capabilities) = capabilities;
        }
        EditorMessage::ClipboardRead { .. } | EditorMessage::ClipboardWrite { .. } => {
            // Linux editors have no clipboard of their own. Any open document's view answers,
            // because the clipboard belongs to the window, not to a document.
            let docs = lock(&shared.docs);
            match docs.values().next() {
                Some(sender) => {
                    let _ = sender.unbounded_send(DocEvent::Message(message, bytes));
                }
                None => log::debug!("a clipboard request with no open document"),
            }
        }
        other => {
            let Some(doc) = other.doc().map(str::to_string) else {
                return;
            };
            match lock(&shared.docs).get(&doc) {
                Some(sender) => {
                    let _ = sender.unbounded_send(DocEvent::Message(other, bytes));
                }
                None => log::debug!("a message for {doc}, which is closed"),
            }
        }
    }
}

/// Ends the process unless it was already reaped and its pid may be reused.
fn kill_unless_reaped(pid: u32, reaped: &AtomicBool) {
    if !reaped.load(Ordering::SeqCst) {
        system::kill(pid);
    }
}
