//! Single instance. The first Margin listens on a Unix socket; a later
//! `margin a.md` sends its paths there and exits, so the files open as tabs in
//! the running window.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use futures::channel::mpsc::UnboundedSender;

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join("margin.sock")
}

/// Sends `paths` to a running Margin. Returns `Ok(true)` when one answered.
pub fn send_to_running(dir: &Path, paths: &[PathBuf]) -> Result<bool> {
    let Ok(mut stream) = UnixStream::connect(socket_path(dir)) else {
        return Ok(false);
    };
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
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
    std::fs::create_dir_all(dir)?;
    let path = socket_path(dir);
    // Nobody answered on it, so any socket file left here is stale.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new()
        .name("margin-ipc".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                match serde_json::from_str::<Vec<PathBuf>>(line.trim()) {
                    Ok(paths) => {
                        let _ = reader.get_mut().write_all(b"ok\n");
                        if tx.unbounded_send(paths).is_err() {
                            return;
                        }
                    }
                    Err(err) => log::warn!("bad message on the Margin socket: {err}"),
                }
            }
        })?;
    Ok(())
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
        Ok(())
    }
}
