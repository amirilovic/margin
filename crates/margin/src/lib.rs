//! Margin's app shell: the window, tabs and built-in editors.

// serde_json::json! for the syntax theme nests deeper than the default.
#![recursion_limit = "256"]

pub mod agents;
pub mod alert;
pub mod assets;
pub mod banner;
#[cfg(feature = "capture")]
pub mod capture;
pub mod chat;
pub mod chrome;
#[cfg(unix)]
pub mod command_install;
pub mod component;
pub mod control;
#[cfg(unix)]
pub mod desktop_entry;
pub mod dialogs;
pub mod editors;
pub mod export;
pub mod extensions;
pub mod file_identity;
pub mod file_types;
pub mod icons;
pub mod ipc;
pub mod keys;
pub mod languages;
#[cfg(unix)]
pub mod launch;
pub mod localtime;
pub mod menus;
pub mod panic_log;
pub mod pi_dialog;
pub mod pi_setup;
pub mod preview;
pub mod session;
pub mod settings;
pub mod settings_view;
pub mod shell_env;
pub mod theme;
pub mod update;
pub mod watcher;
pub mod webext;
pub mod webview;
pub mod window_shot;
pub mod workspace;
pub mod zoom;
