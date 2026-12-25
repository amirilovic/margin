//! Linux: no shared surfaces yet. A later task adds them, so a surface extension is refused with
//! [`UNAVAILABLE`] until then.

/// What Margin says when a surface extension is asked for on Linux.
pub const UNAVAILABLE: &str = "Surface extensions are not available on Linux yet.";

/// A surface. Linux has none yet, so nothing makes one.
#[derive(Debug)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
}
