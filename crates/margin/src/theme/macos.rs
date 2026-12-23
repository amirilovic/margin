//! macOS: the system font, SF Mono, and the accent from System Settings.

use gpui::{App, SharedString};

use super::Accent;

/// The interface font before the fonts installed are known: the system font.
pub const DEFAULT_UI_FONT: &str = ".SystemUIFont";
/// The code font before the fonts installed are known.
pub const DEFAULT_MONO_FONT: &str = "Menlo";

/// The interface font: the system font.
pub fn ui_font_name(_cx: &App) -> SharedString {
    DEFAULT_UI_FONT.into()
}

/// Picks SF Mono when Core Text knows it, as `DESIGN.md` asks, and Menlo
/// otherwise.
pub fn mono_font_name(cx: &App) -> SharedString {
    let names = cx.text_system().all_font_names();
    if names.iter().any(|name| name == "SF Mono") {
        "SF Mono".into()
    } else {
        DEFAULT_MONO_FONT.into()
    }
}

/// The accent colour set in System Settings › Appearance, from the global `AppleAccentColor`
/// default: -1 graphite, 0 red, 1 orange, 2 yellow, 3 green, 4 blue, 5 purple, 6 pink, and no
/// value for Multicolour.
pub fn system_accent() -> Accent {
    use objc2_core_foundation::{CFPreferencesGetAppIntegerValue, CFString};
    let key = CFString::from_static_str("AppleAccentColor");
    let mut exists: u8 = 0;
    // SAFETY: both strings are valid CFStrings and `exists` outlives the call.
    let value = unsafe {
        CFPreferencesGetAppIntegerValue(
            &key,
            objc2_core_foundation::kCFPreferencesAnyApplication,
            &mut exists,
        )
    };
    if exists == 0 {
        return Accent::Blue;
    }
    match value {
        -1 => Accent::Graphite,
        0 => Accent::Red,
        1 => Accent::Orange,
        2 => Accent::Yellow,
        3 => Accent::Green,
        5 => Accent::Purple,
        6 => Accent::Pink,
        _ => Accent::Blue,
    }
}
