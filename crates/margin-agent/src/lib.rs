//! Margin's agent core.
//!
//! Everything the per-file chat needs except its UI:
//!
//! - [`client`]: an ACP client that spawns an agent process, serves several
//!   sessions on it and turns `session/update` into typed [`events::SessionEvent`]s.
//! - [`registry`]: the known ACP agents, how to start them and which are installed.
//! - [`mcp`]: a per-file MCP server on `rmcp`, reachable only by that file's
//!   session through a stdio shim and a per-session token.
//! - [`tools`]: the [`tools::EditorTools`] trait, tool filtering and
//!   [`tools::TextDocumentTools`] for the built-in text editors.
//! - [`file_chat`]: one file's chat. Runs turns, applies the write guard,
//!   auto-saves, records history and persists the transcript.
//! - [`history`] and [`chat_store`]: on-disk history and chat persistence.
//!
//! No GPUI dependency. The app drives this through [`file_chat::FileChat`].

pub mod agent_lists;
pub mod bare_session;
pub mod chat_store;
pub mod client;
pub mod cmd_shim;
pub mod data_dir;
pub mod document;
pub mod draft;
pub mod events;
pub mod file_chat;
pub mod history;
pub mod mcp;
pub mod npx;
pub mod pi;
pub mod platform;
pub mod policy;
pub mod registry;
pub mod tool_input;
pub mod tools;

pub use data_dir::DataDir;
pub use document::{MemoryDocument, Selection, TextBuffer};
pub use events::{AgentCommand, SessionEvent, command_in};
pub use file_chat::{FileChat, FileChatOptions, PromptContext, TurnOutcome};
