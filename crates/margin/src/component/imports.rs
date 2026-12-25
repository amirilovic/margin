//! What the core does for an exporter module beyond reading files: `host.figure`, which draws a
//! diagram with the extension's own figure module, and `host.highlight`, which highlights code
//! in any language a loaded extension contributes.
//!
//! Both run on the export thread. Nothing here needs the GPUI thread. The pieces that do, the
//! diagram themes, the SVG measurer and the language table, are taken once when the export
//! starts ([`Imports::current`]) and travel with the request.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use gpui::{App, HighlightStyle, Hsla, SvgRenderer};
use gpui_base::input::HighlightStyleResolver;
use gpui_component::Rope;
use gpui_component::highlighter::SyntaxHighlighter;

use super::figure::{Figure, FigureError};
use crate::editors::blocks::diagram::{self, DiagramTheme};
use crate::languages::{self, Names};
use crate::theme::{Appearance, tokens_for};

/// One capture of highlighted code: a byte range of the code and the capture's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub start: u32,
    pub end: u32,
    pub name: String,
}

/// What an export may ask the core for. Taken when the export starts, and `Send + Sync`, so the
/// export thread uses it without the GPUI thread.
pub struct Imports {
    figures: Vec<(String, Arc<Figure>)>,
    light: DiagramTheme,
    dark: DiagramTheme,
    /// Measures the text of a diagram as the blocks view does. Without it the figure module
    /// measures with its own metrics.
    svg: Option<SvgRenderer>,
    languages: Vec<Names>,
}

impl Imports {
    pub fn new(
        figures: Vec<(String, Arc<Figure>)>,
        themes: (DiagramTheme, DiagramTheme),
        svg: Option<SvgRenderer>,
        languages: Vec<Names>,
    ) -> Self {
        Self {
            figures,
            light: themes.0,
            dark: themes.1,
            svg,
            languages,
        }
    }

    /// The imports for an export of a tab of `editor`, from the app's state now. Needs the GPUI
    /// thread. The diagram themes come from the light and dark tokens with the person's accent,
    /// as the blocks view builds its own.
    pub fn current(editor: &crate::extensions::manifest::FileEditor, cx: &App) -> Self {
        let theme = |appearance| {
            let tokens = tokens_for(appearance, cx);
            DiagramTheme::from_tokens(&tokens, crate::editors::blocks::view::code_surface(&tokens))
        };
        let figures = crate::component::shared()
            .map(|runtime| crate::editors::blocks::view::figure_modules(editor, &runtime))
            .unwrap_or_default();
        Self::new(
            figures,
            (theme(Appearance::Light), theme(Appearance::Dark)),
            Some(cx.svg_renderer()),
            languages::names(cx),
        )
    }

    /// The SVG of `source` drawn by the figure module named `lang`, in any case. The error is
    /// the module's message for a source it rejects, or a sentence that says why nothing drew.
    pub fn figure(&self, lang: &str, source: &str, dark: bool) -> Result<String, String> {
        let Some((_, figure)) = self
            .figures
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(lang.trim()))
        else {
            return Err(format!(
                "this extension has no figure module named {}",
                lang.trim()
            ));
        };
        let theme = if dark { &self.dark } else { &self.light };
        let drawn = diagram::render_svg(figure, source, theme, self.svg.clone());
        diagram::release_freed_memory_soon();
        drawn.map_err(|e| match e {
            FigureError::Source(message) => message,
            FigureError::TooSlow => format!(
                "drawing {} took longer than {} seconds",
                lang.trim(),
                diagram::DEADLINE.as_secs()
            ),
            FigureError::Failed(why) => {
                format!("{} could not be drawn: {why}", lang.trim())
            }
        })
    }

    /// The captures of `code` in the language `lang` (an id, an alias or a file extension), or
    /// `None` when no loaded extension contributes it or `code` is empty. `pool` keeps one
    /// highlighter per language for the export, because building one compiles the language's
    /// queries.
    pub fn highlight(
        &self,
        pool: &mut Highlighters,
        lang: &str,
        code: &str,
    ) -> Option<Vec<Capture>> {
        let id = languages::resolve_in(&self.languages, lang)?;
        if code.is_empty() {
            return None;
        }
        let highlighter = pool
            .0
            .entry(id.clone())
            .or_insert_with(|| SyntaxHighlighter::new(&id));
        let rope = Rope::from(code);
        highlighter.update(
            Some(crate::editors::blocks::view::replace_all(
                highlighter.text(),
                &rope,
            )),
            &rope,
            None,
        );
        let names = CaptureNames::default();
        let styles = highlighter.styles(&(0..code.len()), &names);
        Some(
            styles
                .into_iter()
                .filter_map(|(range, style)| {
                    Some(Capture {
                        start: u32::try_from(range.start).ok()?,
                        end: u32::try_from(range.end).ok()?,
                        name: names.name_of(style.color?)?,
                    })
                })
                .collect(),
        )
    }
}

/// The highlighters of one export, one per language.
#[derive(Default)]
pub struct Highlighters(HashMap<String, SyntaxHighlighter>);

/// A [`HighlightStyleResolver`] that gives each capture name a style of its own, so the styles
/// the highlighter returns say which capture each range is.
#[derive(Default)]
struct CaptureNames(Mutex<Vec<String>>);

impl CaptureNames {
    /// Capture names are few, and the hue has 12 bits to tell them apart.
    const STEPS: f32 = 4096.;

    fn name_of(&self, color: Hsla) -> Option<String> {
        let index = (color.h * Self::STEPS).round() as usize;
        let names = self.0.lock().unwrap_or_else(|e| e.into_inner());
        names.get(index.checked_sub(1)?).cloned()
    }
}

impl HighlightStyleResolver for CaptureNames {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let mut names = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let index = match names.iter().position(|n| n == name) {
            Some(index) => index,
            None => {
                names.push(name.to_string());
                names.len() - 1
            }
        };
        Some(HighlightStyle {
            color: Some(Hsla {
                h: (index + 1) as f32 / Self::STEPS,
                s: 1.,
                l: 0.5,
                a: 1.,
            }),
            ..Default::default()
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::export::text::Themes;
    use crate::extensions::init_fixtures;
    use crate::theme::{Tokens, css_hex, highlight_theme};

    fn imports(cx: &mut TestAppContext) -> Imports {
        cx.update(|cx| {
            init_fixtures(&["code"], cx);
            let theme = |t: Tokens| DiagramTheme::from_tokens(&t, Hsla::default());
            Imports::new(
                Vec::new(),
                (theme(Tokens::light()), theme(Tokens::dark())),
                None,
                languages::names(cx),
            )
        })
    }

    #[gpui::test]
    fn highlight_names_the_captures_by_byte_offset_for_an_id_an_alias_or_an_extension(
        cx: &mut TestAppContext,
    ) {
        let imports = imports(cx);
        let mut pool = Highlighters::default();
        let code = "{\"é\": true, \"n\": 12}";
        let by_id = imports.highlight(&mut pool, "json", code).unwrap();
        assert!(!by_id.is_empty());
        for capture in &by_id {
            assert!(capture.start < capture.end && capture.end as usize <= code.len());
            assert!(code.is_char_boundary(capture.start as usize));
            assert!(code.is_char_boundary(capture.end as usize));
        }
        let number = by_id.iter().find(|c| c.name == "number").unwrap();
        assert_eq!(&code[number.start as usize..number.end as usize], "12");
        let key = by_id.iter().find(|c| c.name == "property").unwrap();
        assert_eq!(&code[key.start as usize..key.end as usize], "\"é\"");
        // The same highlighter takes new code, and a name in any case gives the same answer.
        assert_eq!(imports.highlight(&mut pool, "JSONC", code), Some(by_id));
        let other = imports.highlight(&mut pool, "json", "[1]").unwrap();
        assert!(other.iter().any(|c| c.name == "number"), "{other:?}");
    }

    #[gpui::test]
    fn highlight_gives_none_for_an_unknown_language_and_for_empty_code(cx: &mut TestAppContext) {
        let imports = imports(cx);
        let mut pool = Highlighters::default();
        assert_eq!(imports.highlight(&mut pool, "klingon", "x"), None);
        assert_eq!(imports.highlight(&mut pool, "", "x"), None);
        assert_eq!(imports.highlight(&mut pool, "json", ""), None);
    }

    #[gpui::test]
    fn a_capture_has_the_colour_the_request_gives_its_name_in_light_and_dark(
        cx: &mut TestAppContext,
    ) {
        let themes = cx.update(|cx| Themes::current(cx));
        for (json, tokens) in [
            (&themes.light, Tokens::light()),
            (&themes.dark, Tokens::dark()),
        ] {
            let json: serde_json::Value = serde_json::from_str(json).unwrap();
            let theme = highlight_theme(&tokens);
            let expect = css_hex(theme.style("keyword").unwrap().color.unwrap());
            assert_eq!(json["syntax"]["keyword"], expect.as_str());
            assert!(expect.starts_with('#') && expect.len() == 7, "{expect}");
            // Every name the highlighter reports has its theme colour, or none.
            for (name, colour) in json["syntax"].as_object().unwrap() {
                let style = theme.style(name).and_then(|s| s.color).unwrap();
                assert_eq!(colour.as_str().unwrap(), css_hex(style), "{name}");
            }
        }
        let light: serde_json::Value = serde_json::from_str(&themes.light).unwrap();
        let dark: serde_json::Value = serde_json::from_str(&themes.dark).unwrap();
        assert_ne!(light["syntax"]["keyword"], dark["syntax"]["keyword"]);
        assert_eq!(light["syntax"]["keyword"], "#9b2393");
    }
}
