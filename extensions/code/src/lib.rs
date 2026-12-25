//! The Code extension's exporter.

#[cfg(target_arch = "wasm32")]
mod bindings;
pub mod export;
