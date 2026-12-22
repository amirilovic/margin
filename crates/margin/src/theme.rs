//! Colour, type and spacing tokens from `designs/DESIGN.md`, and their
//! projection onto gpui-component's theme so its editor uses the same colours.

use std::sync::Arc;

use gpui::{App, Global, Hsla, Pixels, Rgba, SharedString, WindowAppearance, px, rgb, rgba};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeMode};

/// Title bar and tab height.
pub const TITLEBAR_HEIGHT: Pixels = px(38.);
/// Default, minimum and maximum chat margin width.
pub const CHAT_WIDTH: f32 = 400.;
pub const CHAT_MIN: f32 = 320.;
pub const CHAT_MAX: f32 = 560.;
/// Readable line width for Markdown, in points.
pub const PROSE_WIDTH: Pixels = px(720.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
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
    /// Markdown body text, 14/21 by default.
    pub prose_size: Pixels,
    pub prose_line_height: Pixels,
    /// Source in the code and plain text editors and in Markdown code blocks, 14/21 by default.
    pub code_size: Pixels,
    pub code_line_height: Pixels,
    /// Chat messages and input, 14/21 by default.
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
            ui_font: ".SystemUIFont".into(),
            mono_font: "Menlo".into(),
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
            ui_font: ".SystemUIFont".into(),
            mono_font: "Menlo".into(),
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

/// Picks SF Mono when Core Text knows it, as `DESIGN.md` asks, and Menlo
/// otherwise.
fn mono_font_name(cx: &App) -> SharedString {
    let names = cx.text_system().all_font_names();
    if names.iter().any(|name| name == "SF Mono") {
        "SF Mono".into()
    } else {
        "Menlo".into()
    }
}

/// Installs the tokens for `appearance` and projects them onto
/// gpui-component's theme and syntax colours.
pub fn apply(appearance: Appearance, cx: &mut App) {
    let mut tokens = Tokens::for_appearance(appearance);
    tokens.mono_font = mono_font_name(cx);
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
/// the tokens. Markdown headings use `title`, which is bold.
fn highlight_theme(t: &Tokens) -> Arc<HighlightTheme> {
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
    fn tokens_match_design_md() {
        let light = Tokens::light();
        assert_eq!(Rgba::from(light.bg_titlebar), Rgba::from(hex(0xececec)));
        let dark = Tokens::dark();
        assert_eq!(Rgba::from(dark.bg_editor), Rgba::from(hex(0x1e1e1e)));
        assert!((Rgba::from(dark.text).a - 0.85).abs() < 0.01);
    }
}
