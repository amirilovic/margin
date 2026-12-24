//! The Unix socket: `control.sock` in the support folder, mode 0600, same user only.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{MAX_REQUEST_BYTES, Peer, Prepared, finish, prepare};
use crate::envelope::{ControlError, ErrorCode, Line, Reply, Request};

pub type Stream = UnixStream;

/// A Unix socket path must stay under this many bytes on macOS.
const MAX_SOCKET_PATH: usize = 104;

/// How long the server waits for a client to send its request line.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

pub fn socket_path(dir: &Path) -> PathBuf {
    dir.join(crate::SOCKET_NAME)
}

/// Connects to a running Margin. `None` when nothing answers.
pub fn connect(dir: &Path) -> Option<Stream> {
    UnixStream::connect(socket_path(dir)).ok()
}

/// Sends `request` and reads the answer. Each event line goes to `on_event`. `timeout` limits the
/// wait for each line of the answer.
pub fn request(
    mut stream: Stream,
    request: &Request,
    timeout: Option<Duration>,
    on_event: &mut dyn FnMut(Value),
) -> Result<Reply, ControlError> {
    let io = |err: std::io::Error| ControlError::internal(format!("Margin connection: {err}"));
    stream.set_read_timeout(timeout).map_err(io)?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(io)?;
    stream
        .write_all(request.to_line().as_bytes())
        .and_then(|()| stream.flush())
        .map_err(io)?;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => {
                return Err(ControlError::internal(
                    "Margin closed the connection without an answer.",
                ));
            }
            Ok(_) => match Reply::from_line(&line)? {
                Line::Event(event) => on_event(event),
                Line::Final(reply) => return Ok(reply),
            },
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err(ControlError::new(
                    ErrorCode::Timeout,
                    "Margin did not answer in time.",
                ));
            }
            Err(err) => return Err(io(err)),
        }
    }
}

/// Whether a connection from `peer_uid` is allowed when the server runs as `own_uid`.
pub fn uid_allowed(peer_uid: u32, own_uid: u32) -> bool {
    peer_uid == own_uid
}

/// Starts the server on its own thread. `handler` runs on a thread per connection, never on the
/// caller's thread; it gets the validated request, the peer and a function that writes an event
/// line and returns whether the client is still connected, and returns the final reply.
pub fn serve<F>(dir: &Path, handler: F) -> Result<(), ControlError>
where
    F: Fn(Prepared, Peer, &mut dyn FnMut(Value) -> bool) -> Reply + Send + Sync + 'static,
{
    // SAFETY: geteuid has no preconditions.
    let own_uid = unsafe { libc::geteuid() };
    serve_as(dir, own_uid, handler)
}

/// [`serve`] with the uid it compares peers against given, for tests.
pub fn serve_as<F>(dir: &Path, own_uid: u32, handler: F) -> Result<(), ControlError>
where
    F: Fn(Prepared, Peer, &mut dyn FnMut(Value) -> bool) -> Reply + Send + Sync + 'static,
{
    let io = |err: std::io::Error| ControlError::internal(format!("control socket: {err}"));
    std::fs::create_dir_all(dir).map_err(io)?;
    let path = socket_path(dir);
    if path.as_os_str().len() >= MAX_SOCKET_PATH {
        return Err(ControlError::internal(format!(
            "The socket path is {} bytes, over the limit of {MAX_SOCKET_PATH}.",
            path.as_os_str().len()
        )));
    }
    // Remove the socket file only when nothing listens on it any more, as ipc.rs does.
    match UnixStream::connect(&path) {
        Ok(_) => {
            return Err(ControlError::internal(format!(
                "another Margin listens on {}",
                path.display()
            )));
        }
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
            ) =>
        {
            let _ = std::fs::remove_file(&path);
        }
        Err(err) => return Err(io(err)),
    }
    let listener = UnixListener::bind(&path).map_err(io)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
    let handler = std::sync::Arc::new(handler);
    std::thread::Builder::new()
        .name("margin-control".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let handler = handler.clone();
                let spawned = std::thread::Builder::new()
                    .name("margin-control-conn".into())
                    .spawn(move || serve_connection(stream, own_uid, &*handler));
                if let Err(err) = spawned {
                    log_warn(&format!("cannot start a connection thread: {err}"));
                }
            }
        })
        .map_err(io)?;
    Ok(())
}

fn log_warn(message: &str) {
    eprintln!("margin-control: {message}");
}

fn serve_connection<F>(stream: UnixStream, own_uid: u32, handler: &F)
where
    F: Fn(Prepared, Peer, &mut dyn FnMut(Value) -> bool) -> Reply,
{
    let peer = peer_of(&stream);
    // Another user's connection is dropped without an answer.
    match peer {
        Some(peer) if uid_allowed(peer.uid, own_uid) => {}
        _ => return,
    }
    let Some(peer) = peer else { return };
    let _ = stream.set_read_timeout(Some(REQUEST_TIMEOUT));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut out = stream;
    let mut line = String::new();
    let limit = MAX_REQUEST_BYTES as u64 + 1;
    let read = BufReader::new(read_half).take(limit).read_line(&mut line);
    let reply = match read {
        Ok(0) | Err(_) => return,
        Ok(n) if n as u64 >= limit => Reply::Err(ControlError::bad_input(format!(
            "The request is longer than {MAX_REQUEST_BYTES} bytes."
        ))),
        Ok(_) => match prepare(&line) {
            Err(err) => Reply::Err(err),
            Ok(prepared) => {
                let fields = prepared.fields.clone();
                let mut event_out = match out.try_clone() {
                    Ok(out) => out,
                    Err(_) => return,
                };
                let mut emit = |event: Value| {
                    let line = format!("{}\n", serde_json::json!({ "event": event }));
                    event_out
                        .write_all(line.as_bytes())
                        .and_then(|()| event_out.flush())
                        .is_ok()
                };
                let reply = handler(prepared, peer, &mut emit);
                finish(reply, fields.as_deref())
            }
        },
    };
    let _ = out.write_all(reply.to_line().as_bytes());
    let _ = out.flush();
}

/// The uid and, where the system says, the pid of the process on the other end.
#[cfg(target_os = "macos")]
pub fn peer_of(stream: &UnixStream) -> Option<Peer> {
    let fd = stream.as_raw_fd();
    let (mut uid, mut gid) = (0 as libc::uid_t, 0 as libc::gid_t);
    // SAFETY: fd is a live socket and the pointers are to locals.
    if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
        return None;
    }
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: as above; LOCAL_PEERPID writes a pid_t.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    Some(Peer {
        uid,
        pid: (rc == 0 && pid > 0).then_some(pid as u32),
    })
}

#[cfg(target_os = "linux")]
pub fn peer_of(stream: &UnixStream) -> Option<Peer> {
    let fd = stream.as_raw_fd();
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: fd is a live socket and SO_PEERCRED writes a ucred.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(Peer {
        uid: cred.uid,
        pid: (cred.pid > 0).then_some(cred.pid as u32),
    })
}

/// Other Unix systems give no peer: every connection is dropped.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn peer_of(_stream: &UnixStream) -> Option<Peer> {
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::commands::Call;
    use serde_json::json;

    fn short_dir() -> tempfile::TempDir {
        // A Unix socket path must stay under 104 bytes.
        tempfile::Builder::new()
            .prefix("mc")
            .tempdir_in("/tmp")
            .unwrap()
    }

    fn echo(prepared: Prepared, _: Peer, emit: &mut dyn FnMut(Value) -> bool) -> Reply {
        emit(json!({"seen": true}));
        match prepared.call {
            Call::List => Reply::Ok(json!({"tabs": []})),
            other => Reply::Ok(json!({"call": format!("{other:?}")})),
        }
    }

    #[test]
    fn serves_a_request_with_events_and_fields() {
        let dir = short_dir();
        serve(dir.path(), echo).unwrap();
        let stream = connect(dir.path()).unwrap();
        let mut events = Vec::new();
        let reply = request(
            stream,
            &Request::new("list", json!({})),
            Some(Duration::from_secs(5)),
            &mut |e| events.push(e),
        )
        .unwrap();
        assert_eq!(reply, Reply::Ok(json!({"tabs": []})));
        assert_eq!(events, vec![json!({"seen": true})]);

        let mut with_fields = Request::new("list", json!({}));
        with_fields.fields = Some(vec!["tabs".into()]);
        let reply = request(
            connect(dir.path()).unwrap(),
            &with_fields,
            None,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(reply, Reply::Ok(json!({"tabs": []})));
    }

    #[test]
    fn the_socket_file_is_private() {
        let dir = short_dir();
        serve(dir.path(), echo).unwrap();
        let mode = std::fs::metadata(socket_path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn another_users_connection_is_dropped() {
        let dir = short_dir();
        // The server believes it runs as a uid that is not ours, so our own connection is foreign.
        let own = unsafe { libc::geteuid() };
        serve_as(dir.path(), own.wrapping_add(1), echo).unwrap();
        let err = request(
            connect(dir.path()).unwrap(),
            &Request::new("list", json!({})),
            Some(Duration::from_secs(5)),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Internal);
        assert!(!uid_allowed(own.wrapping_add(1), own));
        assert!(uid_allowed(own, own));
    }

    #[test]
    fn the_peer_is_this_process() {
        let dir = short_dir();
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        serve(dir.path(), move |_, peer, _| {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send(peer);
            }
            Reply::Ok(json!({}))
        })
        .unwrap();
        request(
            connect(dir.path()).unwrap(),
            &Request::new("list", json!({})),
            None,
            &mut |_| {},
        )
        .unwrap();
        let peer = rx.recv().unwrap();
        assert_eq!(peer.uid, unsafe { libc::geteuid() });
        assert_eq!(peer.pid, Some(std::process::id()));
    }

    /// Writes raw JSON to the socket, as a client other than the CLI would.
    fn raw(dir: &Path, text: &str) -> Value {
        let mut stream = connect(dir).unwrap();
        stream.write_all(text.as_bytes()).unwrap();
        stream.write_all(b"\n").unwrap();
        let mut reply = String::new();
        BufReader::new(stream).read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }

    #[test]
    fn raw_requests_are_validated_like_the_cli_ones() {
        let dir = short_dir();
        let reached = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = reached.clone();
        serve(dir.path(), move |_, _, _| {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
            Reply::Ok(json!({}))
        })
        .unwrap();
        let bad_path = raw(
            dir.path(),
            r#"{"v":1,"command":"open","input":{"file":"a\nb.md"},"cwd":"/tmp"}"#,
        );
        assert_eq!(bad_path["ok"], false);
        assert_eq!(bad_path["error"]["code"], "bad_path");
        let encoded = raw(
            dir.path(),
            r#"{"v":1,"command":"read","input":{"file":"%2e%2e/x.md"},"cwd":"/tmp"}"#,
        );
        assert_eq!(encoded["error"]["code"], "bad_path");
        let extra = raw(
            dir.path(),
            r#"{"v":1,"command":"open","input":{"file":"/tmp/a.md","extra":1}}"#,
        );
        assert_eq!(extra["error"]["code"], "unknown_field");
        let garbage = raw(dir.path(), "{nope");
        assert_eq!(garbage["error"]["code"], "bad_input");
        assert!(!reached.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn a_stale_socket_is_replaced_and_a_live_one_is_kept() {
        let dir = short_dir();
        // A leftover socket file with nobody behind it.
        drop(UnixListener::bind(socket_path(dir.path())).unwrap());
        serve(dir.path(), echo).unwrap();
        assert!(connect(dir.path()).is_some());
        assert!(serve(dir.path(), echo).is_err());
    }

    #[test]
    fn a_silent_client_does_not_block_the_next_one() {
        let dir = short_dir();
        serve(dir.path(), echo).unwrap();
        let _silent = connect(dir.path()).unwrap();
        let reply = request(
            connect(dir.path()).unwrap(),
            &Request::new("list", json!({})),
            Some(Duration::from_secs(5)),
            &mut |_| {},
        )
        .unwrap();
        assert!(matches!(reply, Reply::Ok(_)));
    }
}
