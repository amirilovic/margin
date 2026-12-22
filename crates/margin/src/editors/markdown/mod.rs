//! The rendered Markdown editor: blocks shown formatted and edited in place.

pub mod diagram;
pub mod diagram_dialog;
pub mod doc;
pub mod edit;
mod field_text;
mod paste;
pub mod table;
pub mod view;

pub use view::{MarkdownView, MarkdownViewEvent, bind_keys};
