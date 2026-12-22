//! Spike: component extensions. A WebAssembly guest behind a versioned interface
//! (`wit/margin.wit`), the host that runs it with a deadline, and the adapters that connect its
//! answers to the core's own views.

#[cfg(feature = "wasm")]
pub mod media;
#[cfg(feature = "wasm")]
pub mod runtime;
pub mod stats;
#[cfg(feature = "wasm")]
pub mod wasm_grammar;
