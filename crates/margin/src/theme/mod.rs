//! Colour, type and spacing tokens from `designs/DESIGN.md`, and their
//! projection onto gpui-component's theme so its editor uses the same colours.

use std::sync::Arc;

use gpui::{App, Global, Hsla, Pixels, Rgba, SharedString, WindowAppearance, px, rgb, rgba};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeMode};

use crate::settings::{AccentChoice, ThemeChoice};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

/// Title bar and tab height.
pub const TITLEBAR_HEIGHT: Pixels = px(38.);
/// Default, minimum and maximum chat margin width.
pub const CHAT_WIDTH: f32 = 400.;
pub const CHAT_MIN: f32 = 320.;
pub const CHAT_MAX: f32 = 560.;
/// Width of the plain text column, in points. A rendered block page uses `PAGE_WIDTH`.
pub const PROSE_WIDTH: Pixels = px(720.);
/// Widest text column of a rendered block page, in points.
pub const PAGE_WIDTH: Pixels = px(1024.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    /// The appearance for the Theme setting: Light or Dark as chosen, System as macOS is.
    pub fn resolve(choice: ThemeChoice, appearance: WindowAppearance) -> Self {
        match choice {
            ThemeChoice::Light => Self::Light,
            ThemeChoice::Dark => Self::Dark,
            ThemeChoice::System => Self::from_window(appearance),
        }
    }

    /// The appearance to use for the system's `appearance`. `MARGIN_APPEARANCE`
    /// set to `light` or `dark` overrides it, for screenshots.
    pub fn from_window(appearance: WindowAppearance) -> Self {
        match std::env::var("MARGIN_APPEARANCE").as_deref() {
            Ok("light") => return Self::Light,
            Ok("dark") => return Self::Dark,
            _ => {}
        }
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
        }
    }
}

/// The named colours of `DESIGN.md`, resolved for one appearance.
#[derive(Clone, Debug)]
pub struct Tokens {
    pub appearance: Appearance,
    pub bg_editor: Hsla,
    pub bg_panel: Hsla,
    pub bg_titlebar: Hsla,
    pub bg_elevated: Hsla,
    pub fill: Hsla,
    pub fill_strong: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub text: Hsla,
    pub text_2: Hsla,
    pub text_3: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub selection: Hsla,
    pub context: Hsla,
    pub context_line: Hsla,
    pub ok: Hsla,
    pub danger: Hsla,
    pub warn: Hsla,
    pub ui_font: SharedString,
    pub mono_font: SharedString,
    /// Reading text, scaled by the Text size setting. `prose` is the document body, `code` the
    /// code and plain text editors, `chat` the messages and the composer. All are 14/21 at the
    /// default size. The UI chrome stays at 13 and the `mono` font for cell values and key hints
    /// at 12.5; neither scales.
    pub prose_size: Pixels,
    pub prose_line_height: Pixels,
    pub code_size: Pixels,
    pub code_line_height: Pixels,
    pub chat_size: Pixels,
    pub chat_line_height: Pixels,
}

impl Global for Tokens {}

fn black(alpha: f32) -> Hsla {
    Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: alpha,
    }
    .into()
}

fn white(alpha: f32) -> Hsla {
    Rgba {
        r: 1.,
        g: 1.,
        b: 1.,
        a: alpha,
    }
    .into()
}

fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

impl Tokens {
    pub fn light() -> Self {
        Self {
            appearance: Appearance::Light,
            bg_editor: hex(0xffffff),
            bg_panel: hex(0xf6f6f6),
            bg_titlebar: hex(0xececec),
            bg_elevated: hex(0xfbfbfb),
            fill: black(0.06),
            fill_strong: black(0.10),
            border: black(0.10),
            border_strong: black(0.16),
            text: black(0.85),
            text_2: black(0.50),
            text_3: black(0.30),
            accent: hex(0x007aff),
            accent_text: hex(0x0068da),
            selection: rgba(0x007aff2e).into(),
            context: rgba(0x007aff24).into(),
            context_line: hex(0x007aff),
            ok: hex(0x1a7f37),
            danger: hex(0xc9302c),
            warn: hex(0xb25e00),
            ui_font: platform::DEFAULT_UI_FONT.into(),
            mono_font: platform::DEFAULT_MONO_FONT.into(),
            prose_size: px(14.),
            prose_line_height: px(21.),
            code_size: px(14.),
            code_line_height: px(21.),
            chat_size: px(14.),
            chat_line_height: px(21.),
        }
    }

    pub fn dark() -> Self {
        Self {
            appearance: Appearance::Dark,
            bg_editor: hex(0x1e1e1e),
            bg_panel: hex(0x232325),
            bg_titlebar: hex(0x2a2a2c),
            bg_elevated: hex(0x2b2b2d),
            fill: white(0.07),
            fill_strong: white(0.12),
            border: white(0.10),
            border_strong: white(0.16),
            text: white(0.85),
            text_2: white(0.55),
            text_3: white(0.28),
            accent: hex(0x0a84ff),
            accent_text: hex(0x419cff),
            selection: rgba(0x0a84ff4d).into(),
            context: rgba(0x0a84ff3d).into(),
            context_line: hex(0x0a84ff),
            ok: hex(0x5bd17a),
            danger: hex(0xff7b72),
            warn: hex(0xffb340),
            ui_font: platform::DEFAULT_UI_FONT.into(),
            mono_font: platform::DEFAULT_MONO_FONT.into(),
            prose_size: px(14.),
            prose_line_height: px(21.),
            code_size: px(14.),
            code_line_height: px(21.),
            chat_size: px(14.),
            chat_line_height: px(21.),
        }
    }

    pub fn for_appearance(appearance: Appearance) -> Self {
        match appearance {
            Appearance::Light => Self::light(),
            Appearance::Dark => Self::dark(),
        }
    }

    pub fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }

    /// Scales the reading text by `scale` (the Text size over 14), keeping its ratios. Sizes
    /// round to a half point and line heights to a whole one, so text stays crisp.
    pub fn with_text_scale(mut self, scale: f32) -> Self {
        let half = |v: f32| px((v * scale * 2.).round() / 2.);
        let whole = |v: f32| px((v * scale).round());
        self.prose_size = half(14.);
        self.prose_line_height = whole(21.);
        self.code_size = half(14.);
        self.code_line_height = whole(21.);
        self.chat_size = half(14.);
        self.chat_line_height = whole(21.);
        self
    }

    /// Uses `accent` for the focus ring, caret, selection, primary buttons, the active tab mark,
    /// the selection chip and links. Blue keeps the exact values of `DESIGN.md`.
    pub fn with_accent(mut self, accent: Accent) -> Self {
        let dark = self.is_dark();
        let (base, text) = match accent {
            Accent::Blue if dark => (hex(0x0a84ff), hex(0x419cff)),
            Accent::Blue => (hex(0x007aff), hex(0x0068da)),
            other => {
                let base = hex(other.hex(dark));
                (base, accent_text(base, dark))
            }
        };
        self.accent = base;
        self.accent_text = text;
        self.selection = base.opacity(if dark { 0.30 } else { 0.18 });
        self.context = base.opacity(if dark { 0.24 } else { 0.14 });
        self.context_line = base;
        self
    }
}

/// A resolved accent colour: the setting, with System replaced by the colour macOS uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Graphite,
}

impl Accent {
    /// Every accent.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    pub const ALL: [Accent; 8] = [
        Accent::Blue,
        Accent::Purple,
        Accent::Pink,
        Accent::Red,
        Accent::Orange,
        Accent::Yellow,
        Accent::Green,
        Accent::Graphite,
    ];

    /// The macOS accent colours, as AppKit draws controls with them.
    pub fn hex(self, dark: bool) -> u32 {
        match (self, dark) {
            (Accent::Blue, false) => 0x007aff,
            (Accent::Blue, true) => 0x0a84ff,
            (Accent::Purple, false) => 0x953d96,
            (Accent::Purple, true) => 0xa550a7,
            (Accent::Pink, false) => 0xe0398d,
            (Accent::Pink, true) => 0xf74f9e,
            (Accent::Red, false) => 0xe0383e,
            (Accent::Red, true) => 0xff5257,
            (Accent::Orange, false) => 0xf7821b,
            (Accent::Orange, true) => 0xf7821b,
            (Accent::Yellow, false) => 0xffc600,
            (Accent::Yellow, true) => 0xffc600,
            (Accent::Green, false) => 0x62ba46,
            (Accent::Green, true) => 0x62ba46,
            (Accent::Graphite, false) => 0x8c8c8c,
            (Accent::Graphite, true) => 0x8c8c8c,
        }
    }

    /// The accent for a setting. System reads the accent set in the system's settings; Multicolour
    /// (no accent set) is blue.
    pub fn resolve(choice: AccentChoice) -> Self {
        match choice {
            AccentChoice::System => platform::system_accent(),
            AccentChoice::Blue => Accent::Blue,
            AccentChoice::Purple => Accent::Purple,
            AccentChoice::Pink => Accent::Pink,
            AccentChoice::Red => Accent::Red,
            AccentChoice::Orange => Accent::Orange,
            AccentChoice::Yellow => Accent::Yellow,
            AccentChoice::Green => Accent::Green,
            AccentChoice::Graphite => Accent::Graphite,
        }
    }
}

/// Accent text on a tinted fill: darker than the accent in light, lighter in dark.
fn accent_text(base: Hsla, dark: bool) -> Hsla {
    let c = Rgba::from(base);
    let (toward, amount) = if dark { (1., 0.25) } else { (0., 0.15) };
    let mix = |v: f32| v + (toward - v) * amount;
    Rgba {
        r: mix(c.r),
        g: mix(c.g),
        b: mix(c.b),
        a: 1.,
    }
    .into()
}

/// The popover shadow, the only shadow in the app:
/// `0 12px 32px rgb(0 0 0 / .18)` light and `/ .50` dark.
pub fn popover_shadow(t: &Tokens) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: black(if t.is_dark() { 0.50 } else { 0.18 }),
        offset: gpui::point(px(0.), px(12.)),
        blur_radius: px(32.),
        spread_radius: px(0.),
        inset: false,
    }]
}

/// Short access to the active tokens.
pub fn tokens(cx: &App) -> &Tokens {
    cx.global::<Tokens>()
}

/// Installs the tokens for the window's system `appearance` and the settings: the Theme setting
/// picks light or dark (System follows `appearance`), and the accent and text size apply too.
pub fn apply_for_window(appearance: WindowAppearance, cx: &mut App) {
    let settings = crate::settings::get(cx);
    apply(Appearance::resolve(settings.theme, appearance), cx);
}

/// The tokens for `appearance` with the accent, text size and fonts from the settings, whether
/// or not `appearance` is the one that shows.
pub fn tokens_for(appearance: Appearance, cx: &App) -> Tokens {
    let settings = crate::settings::get(cx);
    let mut tokens = Tokens::for_appearance(appearance)
        .with_accent(Accent::resolve(settings.accent))
        .with_text_scale(settings.text_scale());
    tokens.ui_font = platform::ui_font_name(cx);
    tokens.mono_font = platform::mono_font_name(cx);
    tokens
}

/// Installs the tokens for `appearance`, with the accent and text size from the settings, and
/// projects them onto gpui-component's theme and syntax colours.
pub fn apply(appearance: Appearance, cx: &mut App) {
    let tokens = tokens_for(appearance, cx);
    let mode = match appearance {
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    };
    Theme::change(mode, None, cx);
    let highlight = highlight_theme(&tokens);
    let t = tokens.clone();
    Theme::update(cx, move |theme| {
        theme.font_family = t.ui_font.clone();
        theme.font_size = px(13.);
        theme.mono_font_family = t.mono_font.clone();
        theme.mono_font_size = px(12.5);
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        theme.shadow = false;
        theme.background = t.bg_editor;
        theme.foreground = t.text;
        theme.muted = t.fill;
        theme.muted_foreground = t.text_2;
        theme.border = t.border;
        theme.input = t.border_strong;
        theme.ring = t.accent;
        theme.caret = t.accent;
        theme.selection = t.selection;
        theme.accent = t.fill;
        theme.accent_foreground = t.text;
        theme.primary = t.accent;
        theme.primary_hover = t.accent;
        theme.primary_active = t.accent;
        theme.primary_foreground = hex(0xffffff);
        theme.secondary = t.fill;
        theme.secondary_hover = t.fill_strong;
        theme.secondary_active = t.fill_strong;
        theme.secondary_foreground = t.text;
        theme.popover = t.bg_elevated;
        theme.popover_foreground = t.text;
        theme.link = t.accent_text;
        theme.danger = t.danger;
        theme.warning = t.warn;
        theme.success = t.ok;
        theme.scrollbar = gpui::transparent_black();
        theme.highlight_theme = highlight;
    });
    Theme::sync_base(cx);
    cx.set_global(tokens);
    cx.refresh_windows();
}

/// Syntax colours close to Xcode's defaults, on the editor background from
/// the tokens. Document headings use `title`, which is bold.
pub(crate) fn highlight_theme(t: &Tokens) -> Arc<HighlightTheme> {
    let fallback = if t.is_dark() {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    };
    let to_hex = |color: Hsla| {
        let c = Rgba::from(color);
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            (c.r * 255.).round() as u8,
            (c.g * 255.).round() as u8,
            (c.b * 255.).round() as u8,
            (c.a * 255.).round() as u8
        )
    };
    let (keyword, string, comment, number, function, ty, property, constant) = if t.is_dark() {
        (
            "#fc5fa3", "#fc6a5d", "#7f8c98", "#d0bf69", "#67b7a4", "#5dd8ff", "#a167e6", "#d0bf69",
        )
    } else {
        (
            "#9b2393", "#c41a16", "#5d6c79", "#1c00cf", "#326d74", "#0b4f79", "#6c36a9", "#1c00cf",
        )
    };
    let style = |color: &str| serde_json::json!({ "color": color });
    let json = serde_json::json!({
        "name": if t.is_dark() { "Margin dark" } else { "Margin light" },
        "appearance": if t.is_dark() { "dark" } else { "light" },
        "style": {
            "editor.background": to_hex(t.bg_editor),
            "editor.foreground": to_hex(t.text),
            "editor.active_line.background": to_hex(gpui::transparent_black()),
            "editor.line_number": to_hex(t.text_3),
            "editor.active_line_number": to_hex(t.text_2),
            "editor.invisible": to_hex(t.text_3),
            "editor.gutter.background": to_hex(t.bg_editor),
            "syntax": {
                "keyword": style(keyword),
                "string": style(string),
                "comment": { "color": comment, "font_style": "italic" },
                "comment_doc": { "color": comment, "font_style": "italic" },
                "number": style(number),
                "boolean": style(keyword),
                "constant": style(constant),
                "function": style(function),
                "type": style(ty),
                "constructor": style(ty),
                "property": style(property),
                "attribute": style(property),
                "variable.special": style(keyword),
                "operator": { "color": to_hex(t.text) },
                "punctuation": { "color": to_hex(t.text) },
                "punctuation.bracket": { "color": to_hex(t.text) },
                "punctuation.delimiter": { "color": to_hex(t.text) },
                "punctuation.special": { "color": to_hex(t.text_3) },
                "punctuation.list_marker": { "color": to_hex(t.text_2) },
                "title": { "color": to_hex(t.text), "font_weight": 700 },
                "emphasis": { "font_style": "italic" },
                "emphasis.strong": { "font_weight": 700 },
                "text.literal": { "color": string },
                "text.code.span": { "color": to_hex(t.text_2) },
                "link_text": { "color": to_hex(t.accent_text) },
                "link_uri": { "color": to_hex(t.text_2) },
                "string.escape": style(constant),
                "tag": style(keyword),
                "label": style(property),
                "embedded": { "color": to_hex(t.text) }
            }
        }
    });
    match serde_json::from_value::<HighlightTheme>(json) {
        Ok(theme) => Arc::new(theme),
        Err(err) => {
            log::warn!("highlight theme did not parse, using the default: {err}");
            fallback
        }
    }
}

/// The capture names a highlighter reports, which the highlight theme gives a colour. A name
/// with a dot and no entry of its own takes the colour of the part before the first dot.
pub const CAPTURE_NAMES: [&str; 41] = [
    "attribute",
    "boolean",
    "comment",
    "comment.doc",
    "constant",
    "constructor",
    "embedded",
    "emphasis",
    "emphasis.strong",
    "enum",
    "function",
    "hint",
    "keyword",
    "label",
    "link_text",
    "link_uri",
    "number",
    "operator",
    "predictive",
    "preproc",
    "primary",
    "property",
    "punctuation",
    "punctuation.bracket",
    "punctuation.delimiter",
    "punctuation.list_marker",
    "punctuation.special",
    "string",
    "string.escape",
    "string.regex",
    "string.special",
    "string.special.symbol",
    "tag",
    "tag.doctype",
    "text.code.span",
    "text.literal",
    "title",
    "type",
    "variable",
    "variable.special",
    "variant",
];

/// A colour as `#rrggbb`, or `#rrggbbaa` when it is not opaque.
pub fn css_hex(color: Hsla) -> String {
    let c = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    if byte(c.a) == 255 {
        format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
    } else {
        format!(
            "#{:02x}{:02x}{:02x}{:02x}",
            byte(c.r),
            byte(c.g),
            byte(c.b),
            byte(c.a)
        )
    }
}

/// The colour `theme` gives each capture name, as a JSON object of name to hex colour. A name the
/// theme leaves uncoloured is left out.
pub fn syntax_colors(theme: &HighlightTheme) -> serde_json::Value {
    use gpui_base::input::HighlightStyleResolver;
    let mut map = serde_json::Map::new();
    for name in CAPTURE_NAMES {
        if let Some(color) = theme.style(name).and_then(|s| s.color) {
            map.insert(name.to_string(), css_hex(color).into());
        }
    }
    map.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_theme_parses_for_both_appearances() {
        for tokens in [Tokens::light(), Tokens::dark()] {
            let theme = highlight_theme(&tokens);
            assert!(
                theme.name.starts_with("Margin"),
                "fell back: {}",
                theme.name
            );
        }
    }

    #[test]
    fn accent_and_text_scale_follow_the_settings() {
        let purple = Tokens::dark().with_accent(Accent::Purple);
        assert_eq!(Rgba::from(purple.accent), Rgba::from(hex(0xa550a7)));
        assert_eq!(Rgba::from(purple.context_line), Rgba::from(hex(0xa550a7)));
        assert!((Rgba::from(purple.selection).a - 0.30).abs() < 0.01);
        let blue = Tokens::light().with_accent(Accent::Blue);
        assert_eq!(Rgba::from(blue.accent_text), Rgba::from(hex(0x0068da)));
        let big = Tokens::light().with_text_scale(18. / 14.);
        assert_eq!(big.chat_size, px(18.));
        assert_eq!(big.prose_line_height, px(27.));
        assert_eq!(big.code_size, px(18.));
        let default = Tokens::light().with_text_scale(1.);
        assert_eq!(default.prose_size, px(14.));
        assert_eq!(default.chat_line_height, px(21.));
    }

    #[test]
    fn tokens_match_design_md() {
        let light = Tokens::light();
        assert_eq!(Rgba::from(light.bg_titlebar), Rgba::from(hex(0xececec)));
        let dark = Tokens::dark();
        assert_eq!(Rgba::from(dark.bg_editor), Rgba::from(hex(0x1e1e1e)));
        assert!((Rgba::from(dark.text).a - 0.85).abs() < 0.01);
    }
}
