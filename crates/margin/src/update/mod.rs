//! Updates: Margin reads a signed manifest that names the newest release, says when it is newer
//! than the running version, and on macOS and Windows downloads, verifies and installs it.
//!
//! The manifest is one file, `margin-update.json`, uploaded last by the release workflow. It
//! holds the inner manifest as a string and an Ed25519 signature over that string's bytes
//! ([`manifest`]). The public keys Margin trusts are in [`keys`]. [`check`] holds the state, the
//! timers and the request. [`download`] fetches and checks the archive and unpacks it next to the
//! app. [`apply`] swaps the apps, in a helper process started from the new app's binary.

use std::ffi::OsString;
use std::process::ExitCode;

pub mod apply;
pub mod check;
pub mod download;
pub mod keys;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod manifest;
#[cfg(windows)]
pub mod windows;

pub use check::{BannerKind, Config, Outcome, State, Updates};
pub use download::{Install, Staged, Tools};
pub use manifest::{Asset, Manifest};

/// The install for this build, when it runs from an app that can be replaced.
pub fn install_here(support_dir: &std::path::Path) -> Option<Install> {
    #[cfg(target_os = "macos")]
    {
        macos::install_here(support_dir)
    }
    #[cfg(windows)]
    {
        windows::install_here(support_dir)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = support_dir;
        None
    }
}

/// `margin --apply-update ...`, handled before anything else starts. `args` follow the flag.
pub fn run_helper(args: &[OsString]) -> ExitCode {
    #[cfg(target_os = "macos")]
    {
        macos::run_helper(args)
    }
    #[cfg(windows)]
    {
        windows::run_helper(args)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = args;
        eprintln!("margin {}: not supported here", apply::APPLY_ARG);
        ExitCode::FAILURE
    }
}

/// Called once the first window is open: tells a waiting helper that this version started, and
/// removes what an update left behind.
pub fn started(support_dir: &std::path::Path) {
    let version = env!("CARGO_PKG_VERSION");
    let _ = std::fs::create_dir_all(support_dir.join("updates"));
    let _ = std::fs::write(apply::marker_path(support_dir, version), "");
    // Only builds with updates on own the folders next to the app.
    if !check::enabled() {
        return;
    }
    if let Some(install) = install_here(support_dir) {
        apply::cleanup_leftovers(install.parent(), support_dir, version);
    }
}
