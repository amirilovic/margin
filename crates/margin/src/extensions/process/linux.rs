//! Linux: the control channel is a Unix socket passed as file descriptor 3, as on macOS. Surfaces
//! are not available yet, so [`spawn`] refuses to start an extension process until they are.

use std::io::Write;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use margin_editor_protocol::protocol::HostMessage;
use margin_editor_protocol::surface::UNAVAILABLE;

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

/// The surface side of the channel. Linux has no surfaces yet.
pub struct SurfaceLink;

impl SurfaceLink {
    /// There is no check-in to wait for.
    pub fn wait_ready(&self, _timeout: Duration) -> Result<()> {
        Ok(())
    }

    pub fn forget(&self) {}

    /// Fails: no surface can be made on Linux yet.
    pub fn send(
        &self,
        _doc: &str,
        _ids: [u32; 2],
        _surfaces: [&Native; 2],
        _width: u32,
        _height: u32,
    ) -> Result<Option<HostMessage>> {
        bail!(UNAVAILABLE)
    }
}

/// Whether an extension process can show its surfaces on this system.
const SURFACES_AVAILABLE: bool = false;

/// Starts `executable --margin-editor` with the control channel on fd 3.
pub(super) fn spawn(executable: &Path, arg: &str) -> Result<Started> {
    if !SURFACES_AVAILABLE {
        bail!(UNAVAILABLE);
    }
    let (host_end, child_end) = UnixStream::pair().context("socketpair")?;
    let child_fd: OwnedFd = child_end.into();
    let raw = child_fd.as_raw_fd();
    let mut command = Command::new(executable);
    command
        .arg(arg)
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
        link: SurfaceLink,
    })
}

/// Sends SIGKILL to `pid`.
pub(super) fn kill(pid: u32) {
    // SAFETY: Plain kill(2) on our own child, not yet reaped.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
}
