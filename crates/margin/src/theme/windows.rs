//! Windows: Segoe UI Variable and Cascadia Mono where they are installed, and the accent from
//! the registry.

use gpui::{App, SharedString};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{HSTRING, PCWSTR};

use super::Accent;

/// The interface font before the fonts installed are known. Segoe UI is on every Windows 11.
pub const DEFAULT_UI_FONT: &str = "Segoe UI";
/// The code font before the fonts installed are known. Consolas is on every Windows 11.
pub const DEFAULT_MONO_FONT: &str = "Consolas";

/// The first of `candidates` that is installed, or `fallback`.
fn first_installed(cx: &App, candidates: &[&'static str], fallback: &'static str) -> SharedString {
    let names = cx.text_system().all_font_names();
    candidates
        .iter()
        .find(|c| names.iter().any(|n| n == *c))
        .copied()
        .unwrap_or(fallback)
        .into()
}

/// Segoe UI Variable Text (Windows 11), then Segoe UI.
pub fn ui_font_name(cx: &App) -> SharedString {
    first_installed(cx, &["Segoe UI Variable Text", "Segoe UI"], DEFAULT_UI_FONT)
}

/// Cascadia Mono (Windows 11), then Consolas.
pub fn mono_font_name(cx: &App) -> SharedString {
    first_installed(cx, &["Cascadia Mono", "Consolas"], DEFAULT_MONO_FONT)
}

/// The accent colour from Settings › Personalization › Colors, which Windows keeps as an
/// `AccentColor` DWORD (0xAABBGGRR) under `HKCU\Software\Microsoft\Windows\DWM`, matched to the
/// nearest of Margin's accents. Blue when it is not set.
pub fn system_accent() -> Accent {
    match accent_dword() {
        Some(abgr) => nearest_accent(abgr & 0xff, (abgr >> 8) & 0xff, (abgr >> 16) & 0xff),
        None => Accent::Blue,
    }
}

fn accent_dword() -> Option<u32> {
    let key = HSTRING::from(r"Software\Microsoft\Windows\DWM");
    let name = HSTRING::from("AccentColor");
    let mut value: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` has room for the DWORD and `size` says so.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

/// The accent whose light colour is nearest to (r, g, b) in RGB space.
fn nearest_accent(r: u32, g: u32, b: u32) -> Accent {
    let distance = |hex: u32| {
        let d = |a: u32, b: u32| (a as i64 - b as i64).pow(2);
        d(r, (hex >> 16) & 0xff) + d(g, (hex >> 8) & 0xff) + d(b, hex & 0xff)
    };
    Accent::ALL
        .into_iter()
        .min_by_key(|accent| distance(accent.hex(false)))
        .unwrap_or(Accent::Blue)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_windows_blue_maps_to_blue() {
        assert_eq!(nearest_accent(0x00, 0x78, 0xd4), Accent::Blue);
        assert_eq!(nearest_accent(0xe8, 0x11, 0x23), Accent::Red);
        assert_eq!(nearest_accent(0x10, 0x7c, 0x10), Accent::Green);
    }
}
