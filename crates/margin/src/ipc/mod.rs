//! Single instance. The first Margin listens on a local endpoint (a Unix socket, or a named pipe
//! on Windows, see the per-system modules); a later `margin a.md` sends its paths there and exits,
//! so the files open as tabs in the running window.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use anyhow::Result;
use futures::channel::mpsc::UnboundedSender;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;

pub use system::Stream;

/// Whether a Margin is listening. Connects and sends nothing, so the running one stays as it is.
pub fn is_running(dir: &Path) -> bool {
    matches!(system::connect(dir), Ok(Some(_)))
}

/// Sends `paths` to a running Margin. Returns `Ok(true)` when one answered.
pub fn send_to_running(dir: &Path, paths: &[PathBuf]) -> Result<bool> {
    let Some(mut stream) = system::connect(dir)? else {
        return Ok(false);
    };
    let mut line = serde_json::to_string(paths)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;
    // Wait for the acknowledgement so the caller exits only after delivery.
    let mut ack = String::new();
    BufReader::new(stream).read_line(&mut ack)?;
    Ok(ack.trim() == "ok")
}

/// Starts listening. Each message sent on `tx` is the list of paths one later
/// launch asked to open; an empty list means "come to the front".
pub fn listen(dir: &Path, tx: UnboundedSender<Vec<PathBuf>>) -> Result<()> {
    system::listen(dir, move |stream| serve(stream, &tx))
}

/// Reads one client's message and answers it. Returns `false` when the window is gone and the
/// listener should stop.
fn serve(stream: Stream, tx: &UnboundedSender<Vec<PathBuf>>) -> bool {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return true;
    }
    // `is_running` connects and sends nothing, which is not a bad message.
    if line.trim().is_empty() {
        return true;
    }
    match serde_json::from_str::<Vec<PathBuf>>(line.trim()) {
        Ok(paths) => {
            let _ = reader.get_mut().write_all(b"ok\n");
            tx.unbounded_send(paths).is_ok()
        }
        Err(err) => {
            log::warn!("bad message on the Margin endpoint: {err}");
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    #[test]
    fn second_launch_delivers_paths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(!send_to_running(dir.path(), &[])?);
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        listen(dir.path(), tx)?;
        let paths = vec![PathBuf::from("/tmp/notes.md")];
        assert!(send_to_running(dir.path(), &paths)?);
        let got = futures::executor::block_on(rx.next());
        assert_eq!(got, Some(paths));

        // A second listener refuses to steal the live endpoint.
        let (tx2, _rx2) = futures::channel::mpsc::unbounded();
        assert!(listen(dir.path(), tx2).is_err());

        // A silent client does not block the next launch.
        let _silent = system::connect(dir.path())?;
        let more = vec![PathBuf::from("/tmp/b.md")];
        assert!(send_to_running(dir.path(), &more)?);
        assert_eq!(futures::executor::block_on(rx.next()), Some(more));
        Ok(())
    }
}
