//! The Markdown extension.

#[cfg(target_arch = "wasm32")]
mod bindings;
pub mod edit;
pub mod parse;
pub mod paste;
pub mod session;
pub mod table;
