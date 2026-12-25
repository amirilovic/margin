//! Linux: the first installed of a list of common fonts, and the accent from the desktop
//! portal's `accent-color` setting.

use std::process::{Command, Stdio};
use std::sync::OnceLock;

use gpui::{App, SharedString};

use super::Accent;

/// The interface font before the fonts installed are known.
pub const DEFAULT_UI_FONT: &str = "DejaVu Sans";
/// The code font before the fonts installed are known.
pub const DEFAULT_MONO_FONT: &str = "DejaVu Sans Mono";

const UI_FONTS: [&str; 5] = ["Inter", "Cantarell", "Noto Sans", "Ubuntu", "DejaVu Sans"];
const MONO_FONTS: [&str; 4] = [
    "JetBrains Mono",
    "Noto Sans Mono",
    "Ubuntu Mono",
    "DejaVu Sans Mono",
];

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

/// Inter, Cantarell, Noto Sans, Ubuntu, then DejaVu Sans.
pub fn ui_font_name(cx: &App) -> SharedString {
    first_installed(cx, &UI_FONTS, DEFAULT_UI_FONT)
}

/// JetBrains Mono, Noto Sans Mono, Ubuntu Mono, then DejaVu Sans Mono.
pub fn mono_font_name(cx: &App) -> SharedString {
    first_installed(cx, &MONO_FONTS, DEFAULT_MONO_FONT)
}

/// The accent from the portal's `org.freedesktop.appearance` `accent-color`, matched to the
/// nearest of Margin's accents. Blue when the desktop has no portal or no accent. Read once,
/// because it starts a process.
pub fn system_accent() -> Accent {
    static ACCENT: OnceLock<Accent> = OnceLock::new();
    *ACCENT.get_or_init(|| {
        portal_accent_output()
            .and_then(|text| parse_accent(&text))
            .map_or(Accent::Blue, |(r, g, b)| nearest_accent(r, g, b))
    })
}

fn portal_accent_output() -> Option<String> {
    let output = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "1",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.Read",
            "org.freedesktop.appearance",
            "accent-color",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The three channels of `(<<(0.21, 0.52, 0.89)>>,)`, as 0 to 255. None when the portal says the
/// accent is unset (channels outside 0 to 1) or the text is not that shape.
fn parse_accent(text: &str) -> Option<(u32, u32, u32)> {
    let numbers: Vec<f64> = text
        .split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | 'e')))
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    let [r, g, b] = numbers[..] else {
        return None;
    };
    let channel = |v: f64| (0.0..=1.0).contains(&v).then(|| (v * 255.0).round() as u32);
    Some((channel(r)?, channel(g)?, channel(b)?))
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
    fn reads_the_portal_reply() {
        assert_eq!(
            parse_accent("(<<(0.2078, 0.5176, 0.8941)>>,)\n"),
            Some((53, 132, 228))
        );
        assert_eq!(parse_accent("(<<(-1.0, -1.0, -1.0)>>,)"), None);
        assert_eq!(parse_accent("nonsense"), None);
    }

    #[test]
    fn the_gnome_blue_maps_to_blue() {
        assert_eq!(nearest_accent(53, 132, 228), Accent::Blue);
        assert_eq!(nearest_accent(0xe8, 0x11, 0x23), Accent::Red);
    }
}
