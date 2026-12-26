//! The control connection to a running Margin, and the `margin <command>` line that uses it.
//!
//! This crate has no GPUI dependency. It holds the request and reply envelope, the error and exit
//! codes, input validation, the command definitions with their JSON schemas, the Unix socket
//! transport and the command line parser. The app serves the same validation on what arrives, so
//! a request sent straight to the socket is checked exactly like one from the CLI.

pub mod app_args;
pub mod cli;
pub mod commands;
pub mod envelope;
pub mod transport;
pub mod validate;

/// A path that is absolute on this system: `abs("work/n.txt")` is `/work/n.txt` on Unix and
/// `C:\work\n.txt` on Windows. For tests.
#[cfg(test)]
pub(crate) fn abs(path: &str) -> PathBuf {
    let root = if cfg!(windows) { "C:\\" } else { "/" };
    path.split('/')
        .fold(PathBuf::from(root), |full, part| full.join(part))
}

use std::path::PathBuf;

pub use commands::Call;
pub use envelope::{Client, ControlError, ErrorCode, Reply, Request};

/// The guide for agents. `margin help agent` prints it and the app bundle ships it as `SKILL.md`.
pub const SKILL: &str = include_str!("../SKILL.md"); // core-names: allow the guide file name

/// The file name of the control socket in the support folder.
pub const SOCKET_NAME: &str = "control.sock";

/// Margin's support folder: `$MARGIN_HOME` when set, otherwise
/// `~/Library/Application Support/Margin` (on Linux `$XDG_DATA_HOME/margin`, default
/// `~/.local/share/margin`). The app's `session::support_dir` returns the same.
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARGIN_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    #[cfg(target_os = "linux")]
    {
        linux_support_dir(std::env::var_os("XDG_DATA_HOME"), home)
    }
    #[cfg(not(target_os = "linux"))]
    {
        home.join("Library/Application Support/Margin")
    }
}

/// `$XDG_DATA_HOME/margin` when that is an absolute path, otherwise `<home>/.local/share/margin`.
/// Built for tests on Unix only: it follows Unix path rules, and on Windows `/data` is not
/// absolute.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn linux_support_dir(xdg_data_home: Option<std::ffi::OsString>, home: PathBuf) -> PathBuf {
    if let Some(dir) = xdg_data_home.map(PathBuf::from)
        && dir.is_absolute()
    {
        return dir.join("margin");
    }
    home.join(".local/share/margin")
}

#[cfg(all(test, unix))]
mod support_dir_tests {
    use super::*;

    #[test]
    fn linux_support_dir_follows_xdg_data_home() {
        assert_eq!(
            linux_support_dir(Some("/data".into()), PathBuf::from("/home/a")),
            PathBuf::from("/data/margin")
        );
        assert_eq!(
            linux_support_dir(None, PathBuf::from("/home/a")),
            PathBuf::from("/home/a/.local/share/margin")
        );
        assert_eq!(
            linux_support_dir(Some("rel".into()), PathBuf::from("/home/a")),
            PathBuf::from("/home/a/.local/share/margin")
        );
    }
}
