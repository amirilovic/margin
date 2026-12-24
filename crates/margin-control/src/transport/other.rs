//! No control connection on this system yet: every command fails with `unsupported_platform`. A
//! named pipe for Windows is a later change.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{Peer, Prepared};
use crate::envelope::{ControlError, ErrorCode, Reply, Request};

pub struct Stream;

fn unsupported() -> ControlError {
    ControlError::new(
        ErrorCode::UnsupportedPlatform,
        "The control connection needs a Unix socket, which this system does not have here.",
    )
}

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join(crate::SOCKET_NAME)
}

pub fn connect(_dir: &Path) -> Option<Stream> {
    None
}

pub fn request(
    _stream: Stream,
    _request: &Request,
    _timeout: Option<Duration>,
    _on_event: &mut dyn FnMut(Value),
) -> Result<Reply, ControlError> {
    Err(unsupported())
}

pub fn serve<F>(_dir: &Path, _handler: F) -> Result<(), ControlError>
where
    F: Fn(Prepared, Peer, &mut dyn FnMut(Value) -> bool) -> Reply + Send + Sync + 'static,
{
    Err(unsupported())
}
