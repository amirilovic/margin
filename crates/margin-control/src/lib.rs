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
/// `~/Library/Application Support/Margin`. The app's `session::support_dir` returns the same.
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARGIN_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Library/Application Support/Margin")
}
