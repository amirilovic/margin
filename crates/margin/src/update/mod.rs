//! Update checks: Margin reads a signed manifest that names the newest release, and says when
//! it is newer than the running version.
//!
//! The manifest is one file, `margin-update.json`, uploaded last by the release workflow. It
//! holds the inner manifest as a string and an Ed25519 signature over that string's bytes
//! ([`manifest`]). The public keys Margin trusts are in [`keys`]. [`check`] holds the state, the
//! timers and the request. This task only finds out and tells; downloading and installing come
//! later.

pub mod check;
pub mod keys;
pub mod manifest;

pub use check::{Config, Outcome, State, Updates};
pub use manifest::{Asset, Manifest};
