//! Margin's app shell: the window, tabs and built-in editors.

// serde_json::json! for the syntax theme nests deeper than the default.
#![recursion_limit = "256"]

pub mod agents;
pub mod assets;
#[cfg(feature = "capture")]
pub mod capture;
pub mod chat;
pub mod editors;
pub mod extensions;
pub mod icons;
pub mod ipc;
pub mod menus;
pub mod preview;
pub mod session;
pub mod settings;
pub mod settings_view;
pub mod shell_env;
pub mod theme;
pub mod watcher;
pub mod webview;
pub mod workspace;
pub mod zoom;
