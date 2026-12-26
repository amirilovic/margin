//! macOS: the control channel is a Unix socket passed as file descriptor 3, and surfaces reach
//! the child as Mach ports after a bootstrap rendezvous.

use std::io::Write;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_editor_protocol::mach::{RENDEZVOUS_ENV, RendezvousServer, SendRight, send_surfaces};
use margin_editor_protocol::protocol::HostMessage;

use super::Started;
use crate::extensions::surface::Native;

/// The host's ends of the control channel.
pub struct Control {
    pub reader: UnixStream,
    pub writer: Writer,
}

pub struct Writer(UnixStream);

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

impl Writer {
    /// Nothing travels with a message on this system.
    pub fn prepare(&mut self, _message: &HostMessage) {}

    /// Ends the host's side of the channel, so the editor reads the end of its input.
    pub fn close(self) {
        let _ = self.0.shutdown(std::net::Shutdown::Write);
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

/// The Mach side of the surface channel.
pub struct SurfaceLink {
    server: Arc<RendezvousServer>,
    pid: i32,
    port: Mutex<Option<SendRight>>,
}

impl SurfaceLink {
    /// Waits for the child to check in with its surface port.
    pub fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let port = self.server.wait_for(self.pid, timeout)?;
        *self
            .port
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(port);
        Ok(())
    }

    /// Drops a check-in that will never be claimed.
    pub fn forget(&self) {
        self.server.forget(self.pid);
    }

    /// Sends the pair over Mach. No control message names them, so none is returned.
    pub fn send(
        &self,
        _doc: &str,
        ids: [u32; 2],
        surfaces: [&Native; 2],
        width: u32,
        height: u32,
    ) -> Result<Option<HostMessage>> {
        let port = self
            .port
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let port = port.as_ref().context("the extension has not checked in")?;
        send_surfaces(port, ids, surfaces, width, height)?;
        Ok(None)
    }
}

/// Starts `executable --margin-editor` with the control channel on fd 3.
pub(super) fn spawn(executable: &Path, arg: &str) -> Result<Started> {
    let server = RendezvousServer::shared()?;
    let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
    let child_fd: OwnedFd = child_end.into();
    let raw = child_fd.as_raw_fd();
    let mut command = Command::new(executable);
    command
        .arg(arg)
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
    let mut child = command.spawn()?;
    drop(child_fd);
    let pid = child.id();
    let stderr = child
        .stderr
        .take()
        .map(|e| Box::new(e) as Box<dyn std::io::Read + Send>);
    let writer = Writer(host_end.try_clone()?);
    Ok(Started {
        pid,
        control: Control {
            reader: host_end,
            writer,
        },
        stderr,
        child: Child(child),
        link: SurfaceLink {
            server,
            pid: i32::try_from(pid)?,
            port: Mutex::new(None),
        },
    })
}

/// Sends SIGKILL to `pid`.
pub(super) fn kill(pid: u32) {
    // SAFETY: Plain kill(2) on our own child, not yet reaped.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
}
