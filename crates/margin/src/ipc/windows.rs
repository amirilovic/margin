//! Single instance over a named pipe. The pipe's name comes from the support folder, so each
//! folder has its own instance, and only the current user can open it.

use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::os::windows::io::{FromRawHandle as _, RawHandle};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result};
use margin_agent::platform::OwnerOnly;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, GetLastError, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::core::PCWSTR;

pub type Stream = File;

/// `\\.\pipe\margin-<hash of the support folder>`.
pub fn pipe_name(dir: &Path) -> String {
    let hash = margin_agent::data_dir::fnv64(dir.as_os_str().as_encoded_bytes());
    format!(r"\\.\pipe\margin-{hash:016x}")
}

/// Connects to a running Margin, or `None` when none listens.
pub fn connect(dir: &Path) -> Result<Option<Stream>> {
    let name = pipe_name(dir);
    // Every instance can be busy for a moment when launches arrive together.
    for _ in 0..40 {
        match OpenOptions::new().read(true).write(true).open(&name) {
            Ok(file) => return Ok(Some(file)),
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            // ERROR_PIPE_BUSY
            Err(err) if err.raw_os_error() == Some(231) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(err.into()),
        }
    }
    anyhow::bail!("the running Margin did not accept a connection")
}

/// Listens on the pipe and calls `handle` for each client on a thread of its own, so a client
/// that sends nothing blocks only itself. The listener stops when `handle` returns `false`.
/// Fails when another Margin already listens.
pub fn listen(dir: &Path, handle: impl Fn(Stream) -> bool + Send + Sync + 'static) -> Result<()> {
    let name = pipe_name(dir);
    // The first instance fails when the name is taken, which means another Margin listens.
    let first = create_instance(&name, true)
        .with_context(|| format!("another Margin is listening on {name}"))?;
    let handle = std::sync::Arc::new(handle);
    std::thread::Builder::new()
        .name("margin-ipc".into())
        .spawn(move || {
            let mut pipe = first;
            loop {
                let connected = wait_for_client(&pipe);
                let Ok(next) = create_instance(&name, false) else {
                    return;
                };
                let client = std::mem::replace(&mut pipe, next);
                if !connected {
                    continue;
                }
                let handle = handle.clone();
                let _ = std::thread::Builder::new()
                    .name("margin-ipc-client".into())
                    .spawn(move || handle(client));
            }
        })?;
    Ok(())
}

fn create_instance(name: &str, first: bool) -> std::io::Result<File> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let owner = OwnerOnly::new()?;
    let attributes = owner.attributes();
    let mut open_mode = PIPE_ACCESS_DUPLEX;
    if first {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `wide` is a NUL-terminated name and `attributes` points at a descriptor that
    // `owner` keeps alive for the call.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            Some(&attributes),
        )
    };
    if handle.is_invalid() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: CreateNamedPipeW returned a new handle that nothing else owns.
    Ok(unsafe { File::from_raw_handle(handle.0 as RawHandle) })
}

/// Blocks until a client connects to `pipe`.
fn wait_for_client(pipe: &File) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    let handle = HANDLE(pipe.as_raw_handle());
    // SAFETY: `handle` is a pipe server handle that stays open for the call.
    match unsafe { ConnectNamedPipe(handle, None) } {
        Ok(()) => true,
        // A client that connected between CreateNamedPipe and ConnectNamedPipe.
        // SAFETY: Reads the calling thread's last error.
        Err(_) => (unsafe { GetLastError() }) == ERROR_PIPE_CONNECTED,
    }
}
