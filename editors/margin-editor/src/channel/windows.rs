//! Windows: the control channel is two anonymous pipes Margin made inheritable, named by the
//! environment. Surfaces arrive as `surfaces` messages on it, ahead of the `init` that uses them.

use std::fs::File;
use std::os::windows::io::{FromRawHandle as _, RawHandle};
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_editor_protocol::surface::{ReceivedSurfaces, SurfaceInbox};
use margin_editor_protocol::transport::{CONTROL_IN_ENV, CONTROL_OUT_ENV};

pub type Reader = File;
pub type Writer = File;
pub type Received = ReceivedSurfaces;

fn handle_from_env(name: &str) -> Result<File> {
    let value = std::env::var(name)
        .with_context(|| format!("{name} is not set; Margin starts this editor"))?;
    let raw: usize = value
        .parse()
        .with_context(|| format!("{name} is not a handle: {value}"))?;
    // SAFETY: Margin made this handle inheritable and put its value here for this process, and
    // nothing else in the process owns it.
    Ok(unsafe { File::from_raw_handle(raw as RawHandle) })
}

/// The two ends of the control channel.
pub fn open_control() -> Result<(Reader, Writer)> {
    Ok((
        handle_from_env(CONTROL_IN_ENV)?,
        handle_from_env(CONTROL_OUT_ENV)?,
    ))
}

pub struct Inbox(SurfaceInbox);

impl Inbox {
    pub fn check_in() -> Result<Self> {
        Ok(Self(SurfaceInbox::new()))
    }

    /// Keeps a pair that a `surfaces` message announced.
    pub fn insert(&mut self, ids: [u32; 2], handles: [u64; 2], width: u32, height: u32) {
        self.0.insert(ids, handles, width, height);
    }

    pub fn take(&mut self, ids: [u32; 2], timeout: Duration) -> Result<Received> {
        self.0.take(ids, timeout)
    }
}
