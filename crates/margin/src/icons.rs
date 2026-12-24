//! The small coloured file badge shown in tabs, as in the mockups. The letters and colours come
//! from the extensions' manifests (see [`crate::file_types`]).

use std::path::Path;

use gpui::{App, Hsla, SharedString, rgb};

use crate::extensions::ExtensionHost;
use crate::file_types::Badge;

pub struct FileBadge {
    pub letter: SharedString,
    pub color: Hsla,
}

impl From<&Badge> for FileBadge {
    fn from(badge: &Badge) -> Self {
        Self {
            letter: badge.letter.clone(),
            color: rgb(badge.color).into(),
        }
    }
}

/// The badge for `path`: the one its type's extension declares, else the neutral one.
pub fn badge_for(path: &Path, cx: &App) -> FileBadge {
    FileBadge::from(&ExtensionHost::file_types(cx).badge(path))
}
