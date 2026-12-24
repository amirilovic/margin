//! The parts of the agent core that differ by operating system: the default data folder, what
//! counts as an executable, and the local transport the per-file MCP server listens on.
//!
//! `unix.rs` is the macOS (and later Linux) back end. `windows.rs` is the Windows one. Both give
//! the same names, so the rest of the crate has no `cfg` blocks.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// `n` random bytes from the system, as hex.
pub(crate) fn random_hex(n: usize) -> anyhow::Result<String> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no system randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
