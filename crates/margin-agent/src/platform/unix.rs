//! Unix back end: the data folder (`~/Library/Application Support/Margin` on macOS,
//! `$XDG_DATA_HOME/margin` on Linux), executable mode bits, and a Unix socket in a private
//! folder.

use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

use super::random_hex;

/// A connection the server accepted.
pub type Accepted = UnixStream;
/// A connection a client opened.
pub type Connected = UnixStream;

/// The default data folder when `MARGIN_DATA_DIR` is not set.
pub fn default_data_dir() -> anyhow::Result<PathBuf> {
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
    #[cfg(target_os = "linux")]
    {
        linux_data_dir(std::env::var_os("XDG_DATA_HOME"), home)
            .ok_or_else(|| anyhow::anyhow!("neither XDG_DATA_HOME nor HOME is set"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let home = home.ok_or_else(|| anyhow::anyhow!("HOME is not set"))?;
        Ok(PathBuf::from(home).join("Library/Application Support/Margin"))
    }
}

/// Margin's data folder on Linux: `$XDG_DATA_HOME/margin` when that is an absolute path (the
/// XDG rule: a relative one is ignored), otherwise `~/.local/share/margin`.
#[cfg(any(target_os = "linux", test))]
fn linux_data_dir(
    xdg_data_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(dir) = xdg_data_home.map(PathBuf::from)
        && dir.is_absolute()
    {
        return Some(dir.join("margin"));
    }
    let home = home.filter(|v| !v.is_empty())?;
    Some(PathBuf::from(home).join(".local/share/margin"))
}

/// Whether `command` names a path, as opposed to a program to look up on `PATH`.
pub fn is_path_like(command: &str) -> bool {
    command.contains('/')
}

/// Whether `path` is a file the person can run.
pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// The files that `dir` may hold for the program `name`, in lookup order.
pub fn program_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    vec![dir.join(name)]
}

/// How to start `program`. Nothing to change on Unix.
pub fn launch_command(
    program: PathBuf,
    args: Vec<String>,
    _path_var: Option<&std::ffi::OsStr>,
) -> (PathBuf, Vec<String>) {
    (program, args)
}

/// A listening socket and the owner it checks peers against.
pub struct Listener {
    listener: UnixListener,
    dir: PathBuf,
    socket: PathBuf,
    owner: u32,
}

/// Removes the socket and its folder when dropped.
pub struct Cleanup {
    dir: PathBuf,
    socket: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

impl Listener {
    /// Listen on a socket in a new folder only this user can open.
    pub fn bind() -> anyhow::Result<Self> {
        let dir = private_dir()?;
        let socket = dir.join("mcp.sock");
        let listener = UnixListener::bind(&socket)?;
        let owner = std::fs::metadata(&dir)?.uid();
        Ok(Self {
            listener,
            dir,
            socket,
            owner,
        })
    }

    /// Where clients connect.
    pub fn address(&self) -> &Path {
        &self.socket
    }

    pub fn cleanup(&self) -> Cleanup {
        Cleanup {
            dir: self.dir.clone(),
            socket: self.socket.clone(),
        }
    }

    /// The next connection, or `None` when its process belongs to another user.
    pub async fn accept(&mut self) -> io::Result<Option<Accepted>> {
        let (stream, _) = self.listener.accept().await?;
        let same_user = stream.peer_cred().map(|c| c.uid()).ok() == Some(self.owner);
        Ok(same_user.then_some(stream))
    }
}

/// Connect to a listener's address.
pub async fn connect(address: &Path) -> io::Result<Connected> {
    UnixStream::connect(address).await
}

fn private_dir() -> anyhow::Result<PathBuf> {
    // Unix socket paths are limited to 104 bytes on macOS, so stay short.
    let base = std::env::temp_dir();
    for _ in 0..16 {
        let dir = base.join(format!("margin-mcp-{}", random_hex(6)?));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    anyhow::bail!("could not create a private folder for the MCP socket")
}

/// Whether the folder holding the socket is closed to other users. Used by tests.
pub fn address_is_private(address: &Path) -> bool {
    address
        .parent()
        .and_then(|dir| std::fs::metadata(dir).ok())
        .is_some_and(|m| m.permissions().mode() & 0o777 == 0o700)
}

/// Makes a folder readable by this user only (mode 0700).
pub fn restrict_to_owner(dir: &Path) -> io::Result<()> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// The person's home folder.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn os(text: &str) -> Option<OsString> {
        Some(text.into())
    }

    #[test]
    fn linux_data_is_under_xdg_data_home_when_it_is_set() {
        assert_eq!(
            linux_data_dir(os("/data"), os("/home/a")),
            Some(PathBuf::from("/data/margin"))
        );
    }

    #[test]
    fn linux_data_defaults_to_local_share() {
        assert_eq!(
            linux_data_dir(None, os("/home/a")),
            Some(PathBuf::from("/home/a/.local/share/margin"))
        );
        // A relative XDG_DATA_HOME is ignored, as the XDG rule says.
        assert_eq!(
            linux_data_dir(os("data"), os("/home/a")),
            Some(PathBuf::from("/home/a/.local/share/margin"))
        );
        assert_eq!(linux_data_dir(None, None), None);
    }
}
