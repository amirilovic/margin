//! Single instance over a Unix socket in the support folder.

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;

pub type Stream = UnixStream;

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join("margin.sock")
}

/// Connects to a running Margin, or `None` when none listens.
pub fn connect(dir: &Path) -> Result<Option<Stream>> {
    let Ok(stream) = UnixStream::connect(socket_path(dir)) else {
        return Ok(None);
    };
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    // Longer than the server's per-client timeout, so one stuck client
    // ahead of us does not make this launch give up.
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    Ok(Some(stream))
}

/// Listens on the socket and calls `handle` for each client, one at a time, until it returns
/// `false`. Fails when another Margin already listens.
pub fn listen(dir: &Path, handle: impl Fn(Stream) -> bool + Send + 'static) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = socket_path(dir);
    // Remove the socket file only when nothing listens on it any more.
    match UnixStream::connect(&path) {
        Ok(_) => anyhow::bail!("another Margin is listening on {}", path.display()),
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
            ) =>
        {
            let _ = std::fs::remove_file(&path);
        }
        Err(err) => return Err(err.into()),
    }
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new()
        .name("margin-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                // A client that connects and sends nothing must not block
                // later launches.
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                if !handle(stream) {
                    return;
                }
            }
        })?;
    Ok(())
}
