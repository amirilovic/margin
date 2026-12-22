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
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow, bail};
use futures::channel::mpsc::UnboundedSender;
use margin_editor_protocol::mach::{RENDEZVOUS_ENV, RendezvousServer, SendRight, send_surfaces};
use margin_editor_protocol::protocol::{API, EDITOR_ARG, EditorMessage, HostMessage};
use margin_editor_protocol::transport::{read_message, write_message_with_bytes};
use objc2_io_surface::IOSurfaceRef;
use serde_json::Value;

/// How long the process has to check in over Mach.
const CHECK_IN_TIMEOUT: Duration = Duration::from_secs(10);

/// What a document's view hears from the process.
#[derive(Debug)]
pub enum DocEvent {
    /// The process checked in, so surfaces can go to it.
    Ready,
    Message(EditorMessage, Option<Vec<u8>>),
    Exited(String),
}

/// A reply to a request the agent core made.
enum Reply {
    Bytes(Result<Vec<u8>, String>),
    Mcp(Value),
}

type Outgoing = (HostMessage, Option<Vec<u8>>);

struct Shared {
    /// For answers the reader thread sends itself. Cleared when the process handle drops, so
    /// the writer channel can close.
    writer: Mutex<Option<mpsc::Sender<Outgoing>>>,
    port: Mutex<Option<SendRight>>,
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
    /// Surface ids are unique in the process, because its documents share one Mach inbox.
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
    /// Starts `executable` with the control channel on fd 3 and says hello.
    pub fn spawn(executable: &Path) -> Result<Arc<Self>> {
        let server = RendezvousServer::shared()?;
        let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
        let child_fd: OwnedFd = child_end.into();
        let raw = child_fd.as_raw_fd();
        let spawned_at = Instant::now();
        let mut command = Command::new(executable);
        command
            .arg(EDITOR_ARG)
            .env(RENDEZVOUS_ENV, server.name())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // SAFETY: Only async-signal-safe calls (dup2, fcntl) run between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if raw == 3 {
                    let flags = libc::fcntl(3, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(raw, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("starting {}", executable.display()))?;
        drop(child_fd);
        let pid = i32::try_from(child.id()).context("pid")?;
        let name = executable
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        log::info!("started {name}, pid {pid}");

        let shared = Arc::new(Shared {
            writer: Mutex::new(None),
            port: Mutex::new(None),
            docs: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            alive: AtomicBool::new(true),
            capabilities: Mutex::new(Vec::new()),
            reaped: AtomicBool::new(false),
            exit: Mutex::new(None),
        });

        // The editor's log goes to ours.
        if let Some(stderr) = child.stderr.take() {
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
        let mut write_stream = host_end.try_clone()?;
        std::thread::Builder::new()
            .name("extension-writer".into())
            .spawn(move || {
                for (message, bytes) in outbox {
                    if let Err(error) =
                        write_message_with_bytes(&mut write_stream, &message, bytes.as_deref())
                    {
                        log::debug!("extension writer stopped: {error:#}");
                        break;
                    }
                }
                // Margin let go of the process: the editor reads the end of its input and exits.
                let _ = write_stream.shutdown(std::net::Shutdown::Write);
            })?;

        // Reader thread.
        let mut read_stream = host_end;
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

        // Rendezvous thread: waits for the Mach check-in.
        let rendezvous_shared = shared.clone();
        std::thread::Builder::new()
            .name("extension-rendezvous".into())
            .spawn(move || match server.wait_for(pid, CHECK_IN_TIMEOUT) {
                Ok(port) => {
                    log::debug!("pid {pid} checked in after {:?}", spawned_at.elapsed());
                    *lock(&rendezvous_shared.port) = Some(port);
                    let docs = lock(&rendezvous_shared.docs);
                    for sender in docs.values() {
                        let _ = sender.unbounded_send(DocEvent::Ready);
                    }
                }
                Err(error) => {
                    log::error!("{error:#}");
                    kill_unless_reaped(pid, &rendezvous_shared.reaped);
                }
            })?;

        // Waiter thread: owns the child and reports its exit.
        let waiter_shared = shared.clone();
        let waiter_server = RendezvousServer::shared()?;
        std::thread::Builder::new()
            .name("extension-waiter".into())
            .spawn(move || {
                let status = match child.wait() {
                    Ok(status) => status.to_string(),
                    Err(error) => format!("wait failed: {error}"),
                };
                log::info!("{name} (pid {pid}) exited: {status}");
                waiter_shared.reaped.store(true, Ordering::SeqCst);
                waiter_shared.alive.store(false, Ordering::SeqCst);
                waiter_server.forget(pid);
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
        lock(&self.shared.port).is_some()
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

    /// Sends a pair of IOSurfaces, before the `init` or `resize` that names them.
    pub fn send_surfaces(
        &self,
        ids: [u32; 2],
        surfaces: [&IOSurfaceRef; 2],
        width: u32,
        height: u32,
    ) -> Result<()> {
        let port = lock(&self.shared.port);
        let port = port.as_ref().context("the extension has not checked in")?;
        send_surfaces(port, ids, surfaces, width, height)
    }

    /// Ends the process at once, as a crash would.
    pub fn kill(&self) {
        kill_unless_reaped(self.pid, &self.shared.reaped);
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    /// Sends a request built from a fresh id and waits for its reply. Call this off the GPUI
    /// thread.
    fn request(
        &self,
        timeout: Duration,
        build: impl FnOnce(u64) -> (HostMessage, Option<Vec<u8>>),
    ) -> Result<Reply> {
        if !self.is_alive() {
            bail!("the editor process is not running");
        }
        let id = self.next_id();
        let (tx, rx) = mpsc::channel();
        lock(&self.shared.pending).insert(id, tx);
        let (message, bytes) = build(id);
        self.send(message, bytes);
        let reply = rx.recv_timeout(timeout);
        lock(&self.shared.pending).remove(&id);
        match reply {
            Ok(reply) => Ok(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                bail!("the editor did not answer within {timeout:?}")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("the editor process stopped"),
        }
    }

    /// The document's bytes without saving them.
    pub fn encode(&self, doc: &str, timeout: Duration) -> Result<Vec<u8>> {
        let doc = doc.to_string();
        match self.request(timeout, |id| (HostMessage::Encode { doc, id }, None))? {
            Reply::Bytes(result) => result.map_err(anyhow::Error::msg),
            Reply::Mcp(_) => bail!("the editor answered encode with MCP"),
        }
    }

    /// The document's bytes for a save the agent core makes. The editor counts it as an
    /// unanswered save until `saved` or `saveFailed`.
    pub fn save_for_agent(&self, doc: &str, timeout: Duration) -> Result<Vec<u8>> {
        let doc = doc.to_string();
        match self.request(timeout, |id| {
            (HostMessage::RequestSave { doc, id: Some(id) }, None)
        })? {
            Reply::Bytes(result) => result.map_err(anyhow::Error::msg),
            Reply::Mcp(_) => bail!("the editor answered requestSave with MCP"),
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
            Reply::Bytes(_) => Err(anyhow!("the editor answered MCP with bytes")),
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

/// Sends SIGKILL unless the process was already reaped and its pid may be reused.
fn kill_unless_reaped(pid: i32, reaped: &AtomicBool) {
    if !reaped.load(Ordering::SeqCst) {
        // SAFETY: Plain kill(2) on our own child, not yet reaped.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}
