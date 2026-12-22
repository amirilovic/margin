//! Web extensions: an extension's HTML page in the system web view, over text the core keeps
//! (`designs/EXTENSIONS.md`, "Web type").
//!
//! - [`scheme`]: what the `margin-ext` and `margin-user` URL schemes serve.
//! - [`bridge`]: the messages between Margin and the page, and the text changes Margin sends.
//! - [`view`]: [`WebExtView`], the tab's view.

pub mod bridge;
pub mod scheme;
pub mod view;

pub use view::{KEY_CONTEXT, PageSelection, WebExtEvent, WebExtView};
