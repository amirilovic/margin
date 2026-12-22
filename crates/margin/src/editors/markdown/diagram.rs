//! Mermaid diagrams in Markdown code blocks (Plan T17).
//!
//! The Markdown extension's diagram module parses the diagram, lays it out and writes SVG
//! ([`crate::component::figure`]). GPUI's SVG renderer, the resvg that later draws that SVG,
//! measures every label for it, so the boxes fit the text as drawn. Rendering and rasterizing
//! run off the main thread; [`Cache`] keeps each result by source and
//! theme, so scrolling and typing elsewhere never render a diagram again.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{Hsla, RenderImage, Rgba, SvgRenderer, SvgTextFont};
use serde::Serialize;

use crate::component::figure::{Figure, FigureError, Measure};
use crate::theme::Tokens;

/// A diagram that takes longer than this shows a message instead.
pub const DEADLINE: Duration = Duration::from_secs(5);
/// Typing in a diagram's source redraws it after this pause.
pub const DEBOUNCE: Duration = Duration::from_millis(300);
/// The longest side of a rasterized diagram, in device pixels.
const MAX_PIXELS: f32 = 4096.;

/// Whether a fence's language names a Mermaid diagram, in any case.
pub fn is_mermaid(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("mermaid")
}

/// The diagram types the diagram module draws, by their first keyword.
const SUPPORTED: &[&str] = &[
    "flowchart",
    "flowchart-v2",
    "graph",
    "sequenceDiagram",
    "classDiagram",
    "classDiagram-v2",
    "stateDiagram",
    "stateDiagram-v2",
    "erDiagram",
    "gantt",
    "pie",
    "mindmap",
    "architecture-beta",
    "architecture",
    "block-beta",
    "block",
    "C4Context",
    "C4Container",
    "C4Component",
    "C4Dynamic",
    "C4Deployment",
    "xychart-beta",
    "xychart",
];

/// The keyword that names the diagram's type: the first word after any front matter,
/// `%%` comments and directives, and blank lines.
pub fn diagram_type(source: &str) -> Option<&str> {
    let mut lines = source.lines().map(str::trim).peekable();
    if lines.peek() == Some(&"---") {
        lines.next();
        for line in lines.by_ref() {
            if line == "---" {
                break;
            }
        }
    }
    lines
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .and_then(|l| l.split(|c: char| c.is_whitespace() || c == ';').next())
        .filter(|w| !w.is_empty())
}

/// Whether the diagram module draws the diagram in `source`. `None` for an empty source.
pub fn is_supported(source: &str) -> Option<bool> {
    diagram_type(source).map(|kind| SUPPORTED.contains(&kind))
}

/// Margin's colours and fonts for a diagram, from the theme tokens.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DiagramTheme {
    pub dark: bool,
    /// The code block's surface, which the diagram sits on.
    #[serde(skip)]
    surface: String,
    node: String,
    container: String,
    callout: String,
    emphasis: String,
    text: String,
    muted: String,
    border: String,
    connector: String,
    guide: String,
    accent: String,
    sans: Vec<String>,
    mono: Vec<String>,
    size: f32,
}

impl DiagramTheme {
    pub fn from_tokens(t: &Tokens, surface: Hsla) -> Self {
        let over = |c: Hsla, under: Hsla| hex(blend(c, under));
        let node: Hsla = blend(t.bg_editor, surface).into();
        Self {
            dark: t.is_dark(),
            surface: hex(blend(surface, surface)),
            node: hex(node.into()),
            container: over(t.fill, surface),
            callout: hex(blend(t.bg_elevated, surface)),
            emphasis: over(t.fill_strong, node),
            text: over(t.text, node),
            muted: over(t.text_2, node),
            border: over(t.border_strong, surface),
            connector: over(t.text_2, surface),
            guide: over(t.border, surface),
            accent: hex(blend(t.accent, surface)),
            sans: font_stack(&t.ui_font, "sans-serif"),
            mono: font_stack(&t.mono_font, "monospace"),
            size: t.prose_size.as_f32(),
        }
    }

    /// A short key for the cache.
    pub fn key(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{self:?}").hash(&mut h);
        h.finish()
    }

    /// The theme as the renderer module reads it.
    fn json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// The SVG name of a GPUI font, then fallbacks. resvg's font database knows SF Pro as
/// "System Font", not by GPUI's `.SystemUIFont`.
fn font_stack(font: &str, generic: &str) -> Vec<String> {
    let mut stack = Vec::new();
    if font.starts_with(".SystemUIFont") || font.is_empty() {
        stack.extend(["System Font".to_string(), ".SF NS".to_string()]);
    } else {
        stack.push(font.to_string());
    }
    if generic == "sans-serif" {
        stack.push("Helvetica Neue".into());
    } else {
        stack.extend(["SF Mono".to_string(), "Menlo".to_string()]);
    }
    stack.push(generic.into());
    stack
}

/// `color` drawn over an opaque `under`, as an opaque colour.
fn blend(color: Hsla, under: Hsla) -> Rgba {
    let c = Rgba::from(color);
    let u = Rgba::from(under);
    let mix = |a: f32, b: f32| a * c.a + b * (1. - c.a);
    Rgba {
        r: mix(c.r, u.r),
        g: mix(c.g, u.g),
        b: mix(c.b, u.b),
        a: 1.,
    }
}

fn hex(c: Rgba) -> String {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02X}{:02X}{:02X}", byte(c.r), byte(c.g), byte(c.b))
}

/// A diagram ready to draw.
#[derive(Clone)]
pub struct Diagram {
    /// The whole diagram, rasterized at twice its own size.
    pub image: Arc<RenderImage>,
    /// The diagram's own size in logical pixels.
    pub width: f32,
    pub height: f32,
    /// The SVG, to draw a part of it again at another size.
    pub markup: Arc<str>,
    /// The root's `viewBox`: x, y, width, height.
    view_box: [f32; 4],
}

impl Diagram {
    /// The SVG for the part of the diagram in `rect`, given in the diagram's own logical
    /// pixels, drawn `size` logical pixels big. Text stays text, so it is sharp at any zoom.
    pub fn crop(&self, rect: [f32; 4], size: (f32, f32)) -> Option<String> {
        let [vx, vy, vw, vh] = self.view_box;
        let (sx, sy) = (vw / self.width, vh / self.height);
        let view = [
            vx + rect[0] * sx,
            vy + rect[1] * sy,
            rect[2] * sx,
            rect[3] * sy,
        ];
        with_root(&self.markup, view, size)
    }
}

/// `markup` with its root `<svg>` showing `view` at `size`.
fn with_root(markup: &str, view: [f32; 4], size: (f32, f32)) -> Option<String> {
    let start = markup.find("<svg")?;
    let end = start + markup[start..].find('>')?;
    let head = &markup[start + 4..end];
    let self_closing = head.ends_with('/');
    let mut root = String::from("<svg");
    let mut rest = head.trim_end_matches('/');
    // Keep every attribute but the size, the view and the style that caps the width.
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let close = after[1..].find(quote)? + 1;
        let value = &after[1..close];
        if !matches!(name, "width" | "height" | "viewBox" | "style") {
            root.push_str(&format!(" {name}={quote}{value}{quote}"));
        }
        rest = &after[close + 1..];
    }
    let [x, y, w, h] = view;
    root.push_str(&format!(
        " width=\"{}\" height=\"{}\" viewBox=\"{x} {y} {w} {h}\"",
        size.0, size.1
    ));
    root.push_str(if self_closing { "/>" } else { ">" });
    Some(format!("{}{root}{}", &markup[..start], &markup[end + 1..]))
}

/// Draws `markup` at its own size, at twice the pixels for Retina. Runs off the main thread.
pub fn rasterize_markup(markup: &str, svg: &SvgRenderer) -> Option<Arc<RenderImage>> {
    svg.render_single_frame(markup.as_bytes(), 1.).ok()
}

/// What rendering a diagram gave.
#[derive(Clone)]
pub enum Outcome {
    Drawn(Diagram),
    /// The source has an error; the parser's message.
    Error(String),
    /// The diagram module does not draw this diagram type, named.
    Unsupported(String),
    /// Rendering took longer than [`DEADLINE`].
    TooSlow,
}

/// Renders `source` to SVG with Margin's theme in the extension's diagram module. Text is
/// measured by `measure`, or by the renderer's own metrics without it (tests).
pub fn render_svg(
    figure: &Figure,
    source: &str,
    theme: &DiagramTheme,
    measure: Option<SvgRenderer>,
) -> Result<String, FigureError> {
    let memo: Mutex<HashMap<MeasureKey, Option<f64>>> = Mutex::default();
    let measure: Measure = Arc::new(move |text, family, size, weight, style| {
        let svg = measure.as_ref()?;
        let key = (
            text.to_string(),
            family.to_string(),
            (size * 64.) as u32,
            weight.to_string(),
            style.to_string(),
        );
        if let Ok(memo) = memo.lock()
            && let Some(hit) = memo.get(&key)
        {
            return *hit;
        }
        let width = svg
            .measure_text_width(
                text,
                &SvgTextFont {
                    family,
                    size: size as f32,
                    weight,
                    style,
                },
            )
            .ok()
            .map(f64::from)
            .filter(|w| w.is_finite() && *w >= 0.);
        if let Ok(mut memo) = memo.lock() {
            memo.insert(key, width);
        }
        width
    });
    figure.render(source, &theme.json(), measure, DEADLINE)
}

/// A measured line: text, font family, size in 64ths of a pixel, weight and style.
type MeasureKey = (String, String, u32, String, String);

/// Renders and rasterizes `source`. Runs off the main thread.
pub fn render(figure: &Figure, source: &str, theme: &DiagramTheme, svg: &SvgRenderer) -> Outcome {
    match is_supported(source) {
        None => return Outcome::Error("The diagram is empty.".into()),
        Some(false) => {
            let kind = diagram_type(source).unwrap_or_default();
            return Outcome::Unsupported(kind.to_string());
        }
        Some(true) => {}
    }
    let markup = match render_svg(figure, source, theme, Some(svg.clone())) {
        // usvg reads no `normal` spacing and warns about it once per text.
        Ok(markup) => markup
            .replace("letter-spacing:normal;", "")
            .replace("word-spacing:normal;", ""),
        Err(FigureError::TooSlow) => return Outcome::TooSlow,
        Err(FigureError::Source(message)) => return Outcome::Error(error_line(&message)),
        Err(FigureError::Failed(why)) => {
            log::error!("markdown: the diagram module failed: {why}");
            return Outcome::Error("The diagram renderer is not available.".into());
        }
    };
    rasterize(&markup, svg)
}

fn rasterize(markup: &str, svg: &SvgRenderer) -> Outcome {
    let Some((width, height)) = svg_size(markup) else {
        return Outcome::Error("The diagram has no size.".into());
    };
    // GPUI draws at twice the size for Retina; very large diagrams draw smaller.
    let longest = width.max(height) * gpui::SMOOTH_SVG_SCALE_FACTOR;
    let scale = if longest > MAX_PIXELS {
        MAX_PIXELS / longest
    } else {
        1.
    };
    match svg.render_single_frame(markup.as_bytes(), scale) {
        Ok(image) => Outcome::Drawn(Diagram {
            image,
            width,
            height,
            view_box: view_box(markup).unwrap_or([0., 0., width, height]),
            markup: markup.into(),
        }),
        Err(e) => Outcome::Error(format!("The diagram could not be drawn: {e}")),
    }
}

/// The size of the root `<svg>` element: its `width` and `height`, or its `viewBox` when
/// those are relative.
fn svg_size(markup: &str) -> Option<(f32, f32)> {
    let end = markup.find('>')?;
    let head = &markup[..end];
    let attr = |name: &str| -> Option<&str> {
        let pat = format!(" {name}=\"");
        let start = head.find(&pat)? + pat.len();
        let len = head[start..].find('"')?;
        Some(&head[start..start + len])
    };
    let number = |name: &str| attr(name)?.trim_end_matches("px").parse::<f32>().ok();
    let valid = |w: f32, h: f32| w > 0. && h > 0. && w.is_finite() && h.is_finite();
    if let (Some(w), Some(h)) = (number("width"), number("height"))
        && valid(w, h)
    {
        return Some((w, h));
    }
    let view: Vec<f32> = attr("viewBox")?
        .split([' ', ','])
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    match view[..] {
        [_, _, w, h] if valid(w, h) => Some((w, h)),
        _ => None,
    }
}

/// The root's `viewBox`.
fn view_box(markup: &str) -> Option<[f32; 4]> {
    let head = &markup[markup.find("<svg")?..];
    let head = &head[..head.find('>')?];
    let start = head.find(" viewBox=\"")? + " viewBox=\"".len();
    let value = &head[start..start + head[start..].find('"')?];
    let parts: Vec<f32> = value
        .split([' ', ','])
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    match parts[..] {
        [x, y, w, h] if w > 0. && h > 0. => Some([x, y, w, h]),
        _ => None,
    }
}

/// The first line of a parser message.
fn error_line(message: &str) -> String {
    let line = message.lines().next().unwrap_or(message).trim();
    if line.is_empty() {
        "The diagram has an error.".into()
    } else {
        line.to_string()
    }
}

/// What a cache holds for one source and theme.
#[derive(Clone)]
pub enum Slot<V> {
    /// A render is running.
    Pending,
    Done(V),
}

/// A cache key: the diagram's source and the theme's key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub source: String,
    pub theme: u64,
}

/// Rendered diagrams by source and theme. The oldest entry goes first once it holds `cap`.
pub struct Cache<V> {
    slots: HashMap<Key, Slot<V>>,
    order: VecDeque<Key>,
    cap: usize,
}

impl<V> Cache<V> {
    pub fn new(cap: usize) -> Self {
        Self {
            slots: HashMap::new(),
            order: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    pub fn get(&self, key: &Key) -> Option<&Slot<V>> {
        self.slots.get(key)
    }

    /// Marks `key` as rendering. True when it was not there, so the caller starts the render.
    pub fn begin(&mut self, key: Key) -> bool {
        if self.slots.contains_key(&key) {
            return false;
        }
        self.slots.insert(key.clone(), Slot::Pending);
        self.order.push_back(key);
        self.trim();
        true
    }

    /// Stores a finished render.
    pub fn finish(&mut self, key: Key, value: V) {
        if !self.slots.contains_key(&key) {
            self.order.push_back(key.clone());
        }
        self.slots.insert(key, Slot::Done(value));
        self.trim();
    }

    /// Forgets a render that was dropped before it finished.
    pub fn forget(&mut self, key: &Key) {
        if matches!(self.slots.get(key), Some(Slot::Pending)) {
            self.slots.remove(key);
            self.order.retain(|k| k != key);
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    fn trim(&mut self) {
        while self.slots.len() > self.cap {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            self.slots.remove(&old);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const ER: &str = include_str!("fixtures/mermaid-er.mmd");

    fn key(source: &str, theme: u64) -> Key {
        Key {
            source: source.into(),
            theme,
        }
    }

    #[test]
    fn cache_renders_each_source_and_theme_once() {
        let mut cache: Cache<u32> = Cache::new(8);
        // The first request starts a render; asking again while it runs does not.
        assert!(cache.begin(key("graph TD\nA-->B", 1)));
        assert!(!cache.begin(key("graph TD\nA-->B", 1)));
        assert!(matches!(
            cache.get(&key("graph TD\nA-->B", 1)),
            Some(Slot::Pending)
        ));
        cache.finish(key("graph TD\nA-->B", 1), 7);
        assert!(!cache.begin(key("graph TD\nA-->B", 1)));
        assert!(matches!(
            cache.get(&key("graph TD\nA-->B", 1)),
            Some(Slot::Done(7))
        ));
        // Another theme, or another source, is another render.
        assert!(cache.begin(key("graph TD\nA-->B", 2)));
        assert!(cache.begin(key("graph TD\nA-->C", 1)));
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn cache_drops_the_oldest_past_its_size() {
        let mut cache: Cache<u32> = Cache::new(2);
        cache.finish(key("a", 0), 1);
        cache.finish(key("b", 0), 2);
        cache.finish(key("c", 0), 3);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&key("a", 0)).is_none());
        assert!(cache.get(&key("c", 0)).is_some());
    }

    #[test]
    fn cache_forgets_only_pending_renders() {
        let mut cache: Cache<u32> = Cache::new(4);
        cache.begin(key("a", 0));
        cache.forget(&key("a", 0));
        assert!(cache.get(&key("a", 0)).is_none());
        cache.finish(key("b", 0), 1);
        cache.forget(&key("b", 0));
        assert!(cache.get(&key("b", 0)).is_some());
    }

    #[test]
    fn diagram_types() {
        assert_eq!(diagram_type(ER), Some("erDiagram"));
        assert_eq!(diagram_type("\n%% note\ngraph LR;A-->B"), Some("graph"));
        assert_eq!(
            diagram_type("---\ntitle: Plan\n---\nsequenceDiagram\n"),
            Some("sequenceDiagram")
        );
        assert_eq!(diagram_type("  \n"), None);
        assert_eq!(is_supported("journey\n title Day"), Some(false));
        assert_eq!(is_supported("flowchart TD\nA-->B"), Some(true));
        assert!(is_mermaid("Mermaid"));
        assert!(!is_mermaid("mermaidjs"));
    }

    #[test]
    fn crop_shows_a_part_at_a_new_size() {
        let markup = r#"<svg xmlns="http://www.w3.org/2000/svg" id="m" viewBox="-8 -8 200 100" width="200" height="100" style="max-width:200px"><rect x="0" y="0" width="10" height="10"/></svg>"#;
        let vb = view_box(markup).unwrap_or_default();
        assert_eq!(vb, [-8., -8., 200., 100.]);
        // The diagram's logical pixels are its viewBox units here.
        let view = [vb[0] + 50., vb[1] + 25., 100., 50.];
        let crop = with_root(markup, view, (400., 200.)).unwrap_or_default();
        assert_eq!(
            crop,
            r#"<svg xmlns="http://www.w3.org/2000/svg" id="m" width="400" height="200" viewBox="42 17 100 50"><rect x="0" y="0" width="10" height="10"/></svg>"#
        );
    }

    #[test]
    fn svg_size_reads_the_root() {
        assert_eq!(
            svg_size(r#"<svg xmlns="x" viewBox="0 0 10 20" width="10.5" height="20"><g/></svg>"#),
            Some((10.5, 20.))
        );
        assert_eq!(
            svg_size(r#"<svg width="100%" viewBox="-8 -8 300 120.5" style="max-width: 300px">"#),
            Some((300., 120.5))
        );
        assert_eq!(svg_size("<svg><g/></svg>"), None);
    }
}
