//! The blocks editor: blocks shown formatted and edited in place.

pub mod diagram;
pub mod diagram_dialog;
mod field_text;
pub mod view;
pub mod zoom_canvas;

/// The block model, shared with the extension that parses it.
pub mod doc {
    pub use margin_blocks::*;
}

/// Edits and caret moves over shown text.
pub mod edit {
    pub use margin_blocks::edit::*;
    pub use margin_blocks::text::*;
}

pub mod table {
    pub use margin_blocks::table::*;
}

pub use view::{BlocksEnv, BlocksView, BlocksViewEvent, bind_keys};
