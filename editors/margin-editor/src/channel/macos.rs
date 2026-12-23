//! macOS: the control channel is file descriptor 3, and the surfaces come over Mach ports.

use std::os::fd::FromRawFd as _;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_editor_protocol::mach::{RENDEZVOUS_ENV, ReceivedSurfaces, SurfaceInbox};
use margin_editor_protocol::protocol::CONTROL_FD;

pub type Reader = UnixStream;
pub type Writer = UnixStream;
pub type Received = ReceivedSurfaces;

/// The two ends of the control channel.
pub fn open_control() -> Result<(Reader, Writer)> {
    // SAFETY: Margin passes the control socket as fd 3, and nothing else in this process owns it.
    let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
    let reader = stream.try_clone()?;
    Ok((reader, stream))
}

pub struct Inbox(SurfaceInbox);

impl Inbox {
    pub fn check_in() -> Result<Self> {
        let service = std::env::var(RENDEZVOUS_ENV)
            .with_context(|| format!("{RENDEZVOUS_ENV} is not set; Margin starts this editor"))?;
        Ok(Self(
            SurfaceInbox::check_in(&service).context("Mach rendezvous")?,
        ))
    }

    /// The pair with these ids, waiting up to `timeout` for it.
    pub fn take(&mut self, ids: [u32; 2], timeout: Duration) -> Result<Received> {
        self.0.take(ids, timeout)
    }
}
