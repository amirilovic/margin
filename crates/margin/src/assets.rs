//! Icons built into the binary, served to GPUI's `svg()` elements.
//!
//! The SVGs are Lucide icons (ISC license). GPUI draws an SVG as a mask, so
//! the element's text colour sets the icon's colour.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// Lucide `send`: a paper plane.
// core-names: allow the app's own icon files
pub const SEND: &str = "icons/send.svg";
/// Lucide `paperclip`.
pub const PAPERCLIP: &str = "icons/paperclip.svg";
/// Lucide `chevron-right`.
pub const CHEVRON_RIGHT: &str = "icons/chevron-right.svg";
/// Lucide `chevron-down`.
pub const CHEVRON_DOWN: &str = "icons/chevron-down.svg";

/// Lucide `text`: lines of text, for the rendered view.
pub const RENDERED: &str = "icons/text.svg";
/// Lucide `code-xml`, for the source.
pub const SOURCE: &str = "icons/code-xml.svg";
// core-names: end

/// Lucide `check`, at the path gpui-component's `IconName::Check` loads, for the check
/// marks in menus.
// core-names: allow the app's own icon files
pub const CHECK: &str = "icons/check.svg";

/// Lucide `eye`, for an agent shown in the picker.
pub const EYE: &str = "icons/eye.svg";
/// Lucide `eye-off`, for an agent hidden from the picker.
pub const EYE_OFF: &str = "icons/eye-off.svg";
/// Lucide `circle-check`, for an installed agent.
pub const CIRCLE_CHECK: &str = "icons/circle-check.svg";
/// Lucide `circle-dashed`, for an agent that is not installed.
pub const CIRCLE_DASHED: &str = "icons/circle-dashed.svg";

/// Lucide `pencil`, for editing an agent.
pub const PENCIL: &str = "icons/pencil.svg";
/// Lucide `rotate-ccw`, for putting a built-in agent's command back.
pub const ROTATE_CCW: &str = "icons/rotate-ccw.svg";
/// Lucide `trash-2`, for removing an agent.
pub const TRASH: &str = "icons/trash-2.svg";

/// Lucide `maximize-2`, for opening a diagram large.
pub const MAXIMIZE: &str = "icons/maximize-2.svg";

/// Lucide `message-square`, for showing or hiding the chat.
pub const CHAT: &str = "icons/message-square.svg";
/// Lucide `search`, for the start screen's filter.
pub const SEARCH: &str = "icons/search.svg";
// core-names: end

const FILES: [(&str, &str); 17] = [
    (
        CHAT,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z"/></svg>"#,
    ),
    (
        SEARCH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/></svg>"#,
    ),
    (
        MAXIMIZE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15 3h6v6"/><path d="m21 3-7 7"/><path d="m3 21 7-7"/><path d="M9 21H3v-6"/></svg>"#,
    ),
    (
        PENCIL,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/></svg>"#,
    ),
    (
        ROTATE_CCW,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/></svg>"#,
    ),
    (
        TRASH,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 11v6"/><path d="M14 11v6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M3 6h18"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>"#,
    ),
    (
        EYE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/></svg>"#,
    ),
    (
        EYE_OFF,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49"/><path d="M14.084 14.158a3 3 0 0 1-4.242-4.242"/><path d="M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143"/><path d="m2 2 20 20"/></svg>"#,
    ),
    (
        CIRCLE_CHECK,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/></svg>"#,
    ),
    (
        CIRCLE_DASHED,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10.1 2.182a10 10 0 0 1 3.8 0"/><path d="M13.9 21.818a10 10 0 0 1-3.8 0"/><path d="M17.609 3.721a10 10 0 0 1 2.69 2.7"/><path d="M2.182 13.9a10 10 0 0 1 0-3.8"/><path d="M20.279 17.609a10 10 0 0 1-2.7 2.69"/><path d="M21.818 10.1a10 10 0 0 1 0 3.8"/><path d="M3.721 6.391a10 10 0 0 1 2.7-2.69"/><path d="M6.391 20.279a10 10 0 0 1-2.69-2.7"/></svg>"#,
    ),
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

/// The agents' logos (see `assets/agents/README.md`), by the paths `agents::badge_for` names.
const AGENT_LOGOS: [(&str, &str); 8] = [
    (
        // core-names: allow the app's own icon files
        "icons/agents/claude-code.svg",
        include_str!("../assets/agents/claude-code.svg"),
    ),
    (
        "icons/agents/codex.svg",
        include_str!("../assets/agents/codex.svg"),
    ),
    (
        "icons/agents/gemini.svg",
        include_str!("../assets/agents/gemini.svg"),
    ),
    (
        "icons/agents/opencode.svg",
        include_str!("../assets/agents/opencode.svg"),
    ),
    (
        "icons/agents/goose.svg",
        include_str!("../assets/agents/goose.svg"),
    ),
    (
        "icons/agents/copilot.svg",
        include_str!("../assets/agents/copilot.svg"),
    ),
    (
        "icons/agents/hermes.svg",
        include_str!("../assets/agents/hermes.svg"),
    ),
    (
        "icons/agents/openclaw.svg",
        include_str!("../assets/agents/openclaw.svg"),
        // core-names: end
    ),
];

/// Lucide `download`, for installing an extension.
// core-names: allow the app's own icon files
pub const DOWNLOAD: &str = "icons/download.svg";
/// Lucide `circle-arrow-up`, for updating an extension.
pub const UPDATE: &str = "icons/circle-arrow-up.svg";
/// Lucide `puzzle`, for Settings › Extensions.
pub const PUZZLE: &str = "icons/puzzle.svg";
/// Lucide `x`, for cancelling a download.
pub const CLOSE: &str = "icons/x.svg";
// core-names: end

/// The icons of Settings › Extensions.
const EXTENSION_ICONS: [(&str, &str); 4] = [
    (
        DOWNLOAD,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/></svg>"#,
    ),
    (
        UPDATE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="m16 12-4-4-4 4"/><path d="M12 16V8"/></svg>"#,
    ),
    (
        PUZZLE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/></svg>"#,
    ),
    (
        CLOSE,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>"#,
    ),
];

/// Lucide `folder-open`, for "Show in Finder" in the tab menu.
// core-names: allow the app's own icon files
pub const FOLDER_OPEN: &str = "icons/folder-open.svg";
/// Lucide `copy`, for "Copy Path" in the tab menu.
pub const COPY: &str = "icons/copy.svg";
// core-names: end

/// The icons of the tab's right-click menu.
const TAB_MENU_ICONS: [(&str, &str); 2] = [
    (
        FOLDER_OPEN,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/></svg>"#,
    ),
    (
        COPY,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>"#,
    ),
];

/// Margin's built-in assets.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .chain(crate::preview::ICONS.iter())
            .chain(AGENT_LOGOS.iter())
            .chain(EXTENSION_ICONS.iter())
            .chain(TAB_MENU_ICONS.iter())
            .find(|(name, _)| *name == path)
            .map(|(_, svg)| Cow::Borrowed(svg.as_bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .chain(crate::preview::ICONS.iter())
            .chain(AGENT_LOGOS.iter())
            .chain(EXTENSION_ICONS.iter())
            .chain(TAB_MENU_ICONS.iter())
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_menu_icons_load() {
        for path in [FOLDER_OPEN, COPY] {
            let svg = Assets.load(path).ok().flatten();
            assert!(
                svg.is_some_and(|bytes| bytes.starts_with(b"<svg")),
                "{path} did not load"
            );
        }
    }
}
