//! Icons built into the binary, served to GPUI's `svg()` elements.
//!
//! The SVGs are Lucide icons (ISC license). GPUI draws an SVG as a mask, so
//! the element's text colour sets the icon's colour.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// Lucide `send`: a paper plane.
pub const SEND: &str = "icons/send.svg";
/// Lucide `paperclip`.
pub const PAPERCLIP: &str = "icons/paperclip.svg";
/// Lucide `chevron-right`.
pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
/// Lucide `chevron-down`.
pub const CHEVRON_DOWN: &str = "icons/chevron-down.svg";

/// Lucide `text`: lines of text, for the rendered Markdown view.
pub const RENDERED: &str = "icons/text.svg";
/// Lucide `code-xml`, for the Markdown source.
pub const SOURCE: &str = "icons/code-xml.svg";

/// Lucide `check`, at the path gpui-component's `IconName::Check` loads, for the check
/// marks in menus.
pub const CHECK: &str = "icons/check.svg";

const FILES: [(&str, &str); 7] = [
    (
        CHECK,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#,
    ),
    (
        RENDERED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 6.1H3"/><path d="M21 12.1H3"/><path d="M15.1 18H3"/></svg>"#,
    ),
    (
        SOURCE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m18 16 4-4-4-4"/><path d="m6 8-4 4 4 4"/><path d="m14.5 4-5 16"/></svg>"#,
    ),
    (
        SEND,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/></svg>"#,
    ),
    (
        PAPERCLIP,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m16 6-8.414 8.586a2 2 0 0 0 2.828 2.828l8.414-8.586a4 4 0 1 0-5.656-5.656l-8.586 8.586a6 6 0 1 0 8.485 8.485l8.414-8.586"/></svg>"#,
    ),
    (
        CHEVRON_RIGHT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"#,
    ),
    (
        CHEVRON_DOWN,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>"#,
    ),
];

/// Margin's built-in assets.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .chain(crate::preview::ICONS.iter())
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .chain(crate::preview::ICONS.iter())
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}
