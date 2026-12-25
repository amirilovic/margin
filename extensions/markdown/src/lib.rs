//! The Markdown extension.

#[cfg(target_arch = "wasm32")]
mod bindings;
pub mod edit;
pub mod export;
pub mod parse;
pub mod paste;
pub mod session;
pub mod table;
