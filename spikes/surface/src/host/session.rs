//! One running child process: spawn, control channel threads and exit detection.

use crate::{
    mach::{RENDEZVOUS_ENV, RendezvousServer, SendRight},
    protocol::{API, EditorMessage, HostMessage},
    transport::{read_message, write_message},
};
use anyhow::{Context as _, Result};
use futures::channel::mpsc::UnboundedSender;
use std::{
    io::{BufRead as _, BufReader},
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{net::UnixStream, process::CommandExt},
    },
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// What a session reports to the view.
pub enum SessionEvent {
    /// The child checked in over Mach; surfaces can go to this port.
    Ready(SendRight),
    Message(EditorMessage),
    Exited(String),
}

pub struct Session {
    pub pid: i32,
    pub spawned_at: Instant,
    /// The newest `demo state:` line the child logged. The self-test reads it.
    pub last_state: Arc<Mutex<String>>,
    writer: mpsc::Sender<HostMessage>,
    /// Set once the waiter thread reaped the child, so its pid is never signalled again.
    reaped: Arc<AtomicBool>,
}

/// Sends SIGKILL to the child unless it was already reaped and its pid may be reused.
fn kill_unless_reaped(pid: i32, reaped: &AtomicBool) {
    if !reaped.load(Ordering::SeqCst) {
        // SAFETY: Plain kill(2) on our own, not yet reaped child.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

/// The child binary sits next to the host binary.
pub fn child_executable() -> Result<PathBuf> {
    let host = std::env::current_exe().context("locating surface-host")?;
    Ok(host.with_file_name("surface-child"))
}

impl Session {
    pub fn spawn(
        server: Arc<RendezvousServer>,
        events: UnboundedSender<SessionEvent>,
    ) -> Result<Self> {
        let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
        let child_fd: OwnedFd = child_end.into();
        let raw = child_fd.as_raw_fd();
        let executable = child_executable()?;
        let spawned_at = Instant::now();
        let mut command = Command::new(&executable);
        command
            .arg("--margin-editor")
            .env(RENDEZVOUS_ENV, server.name())
            .stdin(Stdio::null())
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
            .with_context(|| format!("spawning {}", executable.display()))?;
        drop(child_fd);
        let pid = child.id() as i32;

        // Forward the child's log to ours, and keep its latest demo state.
        let last_state = Arc::new(Mutex::new(String::new()));
        if let Some(stderr) = child.stderr.take() {
            let last_state = last_state.clone();
            std::thread::Builder::new()
                .name("child-stderr".into())
                .spawn(move || {
                    for line in BufReader::new(stderr)
                        .lines()
                        .map_while(std::result::Result::ok)
                    {
                        eprintln!("[child {pid}] {line}");
                        if let Some((_, state)) = line.split_once("demo state: ")
                            && let Ok(mut last) = last_state.lock()
                        {
                            *last = state.to_string();
                        }
                    }
                })?;
        }
        log::info!("spawned surface-child pid {pid}");

        // Writer thread: the UI thread never blocks on the socket.
        let (writer, outbox) = mpsc::channel::<HostMessage>();
        let mut write_stream = host_end.try_clone()?;
        std::thread::Builder::new()
            .name("control-writer".into())
            .spawn(move || {
                for message in outbox {
                    if let Err(error) = write_message(&mut write_stream, &message) {
                        log::debug!("control writer stopped: {error:#}");
                        break;
                    }
                }
            })?;

        // Reader thread.
        let mut read_stream = host_end;
        let reader_events = events.clone();
        std::thread::Builder::new()
            .name("control-reader".into())
            .spawn(move || {
                loop {
                    match read_message::<EditorMessage>(&mut read_stream) {
                        Ok(Some(received)) => {
                            if reader_events
                                .unbounded_send(SessionEvent::Message(received.message))
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            log::warn!("control reader: {error:#}");
                            break;
                        }
                    }
                }
            })?;

        let reaped = Arc::new(AtomicBool::new(false));

        // Rendezvous thread: waits for the child's Mach check-in.
        let rendezvous_reaped = reaped.clone();
        let rendezvous_events = events.clone();
        let rendezvous_server = server.clone();
        std::thread::Builder::new()
            .name("rendezvous-wait".into())
            .spawn(
                move || match rendezvous_server.wait_for(pid, Duration::from_secs(5)) {
                    Ok(port) => {
                        log::debug!("pid {pid} checked in after {:?}", spawned_at.elapsed());
                        let _ = rendezvous_events.unbounded_send(SessionEvent::Ready(port));
                    }
                    Err(error) => {
                        log::error!("{error:#}");
                        kill_unless_reaped(pid, &rendezvous_reaped);
                    }
                },
            )?;

        // Waiter thread: owns the child and reports its exit.
        let waiter_reaped = reaped.clone();
        std::thread::Builder::new()
            .name("child-waiter".into())
            .spawn(move || {
                let status = match child.wait() {
                    Ok(status) => status.to_string(),
                    Err(error) => format!("wait failed: {error}"),
                };
                waiter_reaped.store(true, Ordering::SeqCst);
                server.forget(pid);
                let _ = events.unbounded_send(SessionEvent::Exited(status));
            })?;

        let session = Self {
            pid,
            spawned_at,
            last_state,
            reaped,
            writer,
        };
        session.send(HostMessage::Hello { api: API.into() });
        Ok(session)
    }

    pub fn send(&self, message: HostMessage) {
        if self.writer.send(message).is_err() {
            log::debug!("control writer is gone");
        }
    }

    /// Ends the child at once, as a crash would.
    pub fn kill(&self) {
        kill_unless_reaped(self.pid, &self.reaped);
    }
}
