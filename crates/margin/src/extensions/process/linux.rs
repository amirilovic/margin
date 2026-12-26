//! Linux: the control channel is a Unix socket passed as file descriptor 3, as on macOS. Surfaces
//! are file descriptors (dma-bufs or memfds) sent with `SCM_RIGHTS` on that same socket, attached
//! to a `surfaceFds` message. The editor learns the renderer's GPU from the environment.

use std::collections::HashMap;
use std::io::Write;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_editor_protocol::protocol::{HostMessage, SURFACE_ADAPTER_ENV};
use margin_editor_protocol::surface::fd::FdWriter;

use super::Started;
use crate::extensions::surface::Native;

/// Descriptors waiting to go out with the `surfaceFds` message that names them, by the ids.
type Waiting = Arc<Mutex<HashMap<[u32; 2], Vec<OwnedFd>>>>;

/// The host's ends of the control channel.
pub struct Control {
    pub reader: UnixStream,
    pub writer: Writer,
}

pub struct Writer {
    inner: FdWriter,
    waiting: Waiting,
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl Writer {
    /// Gets the descriptors of a `surfaceFds` message ready to go out with it.
    pub fn prepare(&mut self, message: &HostMessage) {
        if let HostMessage::SurfaceFds { ids, .. } = message {
            let fds = self
                .waiting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(ids)
                .unwrap_or_default();
            self.inner.attach(fds);
        }
    }

    /// Ends the host's side of the channel, so the editor reads the end of its input.
    pub fn close(self) {
        self.inner.shutdown();
    }
}

/// The child process, to wait for.
pub struct Child(std::process::Child);

impl Child {
    /// Waits for the process to end and describes how it ended.
    pub fn wait(&mut self) -> String {
        match self.0.wait() {
            Ok(status) => status.to_string(),
            Err(error) => format!("wait failed: {error}"),
        }
    }
}

/// The surface side of the channel: descriptors travel with the `surfaceFds` message.
pub struct SurfaceLink {
    waiting: Waiting,
}

impl SurfaceLink {
    /// The editor takes descriptors from its socket as soon as it runs.
    pub fn wait_ready(&self, _timeout: Duration) -> Result<()> {
        Ok(())
    }

    pub fn forget(&self) {
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Keeps duplicates of the pair's descriptors for the writer thread, and returns the
    /// `surfaceFds` message that names them. The writer attaches them when it sends it.
    pub fn send(
        &self,
        doc: &str,
        ids: [u32; 2],
        surfaces: [&Native; 2],
        width: u32,
        height: u32,
    ) -> Result<Option<HostMessage>> {
        let first = surfaces[0];
        let fds = vec![
            surfaces[0]
                .duplicate_fd()
                .context("duplicating a surface")?,
            surfaces[1]
                .duplicate_fd()
                .context("duplicating a surface")?,
        ];
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(ids, fds);
        Ok(Some(HostMessage::SurfaceFds {
            doc: doc.to_string(),
            ids,
            width,
            height,
            stride: first.stride,
            mode: first.mode,
            config: first.config.map(|config| config.name()),
        }))
    }
}

/// Starts `executable --margin-editor` with the control channel on fd 3.
pub(super) fn spawn(executable: &Path, arg: &str) -> Result<Started> {
    let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
    let child_fd: OwnedFd = child_end.into();
    let raw = child_fd.as_raw_fd();
    let mut command = Command::new(executable);
    command.arg(arg);
    // The editor opens its device on the GPU the renderer draws on.
    if let Some(uuid) = crate::extensions::surface::adapter_uuid() {
        command.env(SURFACE_ADAPTER_ENV, uuid);
    }
    command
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
    let mut child = command.spawn()?;
    drop(child_fd);
    let pid = child.id();
    let stderr = child
        .stderr
        .take()
        .map(|e| Box::new(e) as Box<dyn std::io::Read + Send>);
    let waiting = Waiting::default();
    let writer = Writer {
        inner: FdWriter::new(host_end.try_clone()?),
        waiting: waiting.clone(),
    };
    Ok(Started {
        pid,
        control: Control {
            reader: host_end,
            writer,
        },
        stderr,
        child: Child(child),
        link: SurfaceLink { waiting },
    })
}

/// Sends SIGKILL to `pid`.
pub(super) fn kill(pid: u32) {
    // SAFETY: Plain kill(2) on our own child, not yet reaped.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
}
