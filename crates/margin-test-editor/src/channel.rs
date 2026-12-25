//! The child side of the control channel, as `editors/margin-editor/src/channel` has it: file
//! descriptor 3 and the Mach check-in on macOS (descriptor 3 alone on Linux), the two inherited pipes on Windows.

#[cfg(target_os = "macos")]
mod imp {
    use std::os::fd::FromRawFd as _;
    use std::os::unix::net::UnixStream;

    use anyhow::{Context as _, Result};
    use margin_editor_protocol::mach::{RENDEZVOUS_ENV, SurfaceInbox};
    use margin_editor_protocol::protocol::CONTROL_FD;

    pub type Reader = UnixStream;
    pub type Writer = UnixStream;

    /// The two ends of the control channel.
    pub fn open_control() -> Result<(Reader, Writer)> {
        // SAFETY: Margin passes the control socket as fd 3, and nothing else in this process owns it.
        let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
        let reader = stream.try_clone()?;
        Ok((reader, stream))
    }

    /// Margin waits for this check-in before it counts the process as ready. The returned inbox
    /// must stay alive, and no surface is ever taken from it.
    pub fn check_in() -> Result<SurfaceInbox> {
        let service = std::env::var(RENDEZVOUS_ENV)
            .with_context(|| format!("{RENDEZVOUS_ENV} is not set; Margin starts this editor"))?;
        SurfaceInbox::check_in(&service).context("Mach rendezvous")
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::os::fd::FromRawFd as _;
    use std::os::unix::net::UnixStream;

    use anyhow::Result;
    use margin_editor_protocol::protocol::CONTROL_FD;

    pub type Reader = UnixStream;
    pub type Writer = UnixStream;

    /// The two ends of the control channel.
    pub fn open_control() -> Result<(Reader, Writer)> {
        // SAFETY: Margin passes the control socket as fd 3, and nothing else in this process owns it.
        let stream = unsafe { UnixStream::from_raw_fd(CONTROL_FD) };
        let reader = stream.try_clone()?;
        Ok((reader, stream))
    }

    /// Surfaces are not available on Linux yet, so there is nothing to check in with.
    pub fn check_in() -> Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use std::fs::File;
    use std::os::windows::io::{FromRawHandle as _, RawHandle};

    use anyhow::{Context as _, Result};
    use margin_editor_protocol::transport::{CONTROL_IN_ENV, CONTROL_OUT_ENV};

    pub type Reader = File;
    pub type Writer = File;

    fn handle_from_env(name: &str) -> Result<File> {
        let value = std::env::var(name)
            .with_context(|| format!("{name} is not set; Margin starts this editor"))?;
        let raw: usize = value
            .parse()
            .with_context(|| format!("{name} is not a handle: {value}"))?;
        // SAFETY: Margin made this handle inheritable and put its value here for this process,
        // and nothing else in the process owns it.
        Ok(unsafe { File::from_raw_handle(raw as RawHandle) })
    }

    /// The two ends of the control channel.
    pub fn open_control() -> Result<(Reader, Writer)> {
        Ok((
            handle_from_env(CONTROL_IN_ENV)?,
            handle_from_env(CONTROL_OUT_ENV)?,
        ))
    }

    /// Surfaces arrive as messages on Windows, so there is nothing to check in with.
    pub fn check_in() -> Result<()> {
        Ok(())
    }
}

pub use imp::*;
