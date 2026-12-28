//! Figures in fenced code blocks: a fence naming a figure module of the extension (Plan T17).
//!
//! The extension's figure module parses the diagram, lays it out and writes SVG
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
/// The longest side of a rasterized diagram, in device pixels. A diagram that would need more
/// is drawn smaller.
pub const MAX_PIXELS: f32 = 8192.;
/// A raster's width is rounded up to a multiple of this many device pixels, so a window that
/// resizes does not draw every diagram again at each pixel of width.
pub const RASTER_STEP: f32 = 32.;
/// What the rasters of one view may hold, in bytes. Rasters drawn in the last two frames stay
/// even when they are over this.
pub const RASTER_CAP: usize = 32 * 1024 * 1024;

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

/// A rendered diagram's SVG and size, without pixels. Small: the markup is some kilobytes.
#[derive(Clone)]
pub struct Svg {
    /// The diagram's own size in logical pixels.
    pub width: f32,
    pub height: f32,
    /// The SVG, drawn again at any size.
    pub markup: Arc<str>,
    /// The root's `viewBox`: x, y, width, height.
    view_box: [f32; 4],
}

impl Svg {
    /// The memory this holds, in bytes: its markup.
    pub fn bytes(&self) -> usize {
        self.markup.len()
    }

    /// This diagram with `image` as its pixels.
    pub fn with_image(&self, image: Arc<RenderImage>) -> Diagram {
        Diagram {
            image,
            width: self.width,
            height: self.height,
            markup: self.markup.clone(),
            view_box: self.view_box,
        }
    }
}

/// A diagram ready to draw: an [`Svg`] with pixels.
#[derive(Clone)]
pub struct Diagram {
    /// The diagram drawn at some size.
    pub image: Arc<RenderImage>,
    /// The diagram's own size in logical pixels.
    pub width: f32,
    pub height: f32,
    /// The SVG, to draw a part of it again at another size.
    pub markup: Arc<str>,
    /// The root's `viewBox`: x, y, width, height.
    view_box: [f32; 4],
}

/// The memory an image holds: width × height × 4.
pub fn image_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
}

impl Diagram {
    /// A picture from a file: its decoded pixels at their original size, with no SVG, so the
    /// dialog never sharpens it ([`Diagram::crop`] is `None`).
    pub fn picture(image: Arc<RenderImage>) -> Diagram {
        let size = image.size(0);
        Diagram {
            width: size.width.0 as f32,
            height: size.height.0 as f32,
            image,
            markup: Arc::from(""),
            view_box: [0.; 4],
        }
    }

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
/// The dialog's sharp crops use it; the blocks use [`rasterize_at`].
pub fn rasterize_markup(markup: &str, svg: &SvgRenderer) -> Option<Arc<RenderImage>> {
    svg.render_single_frame(markup.as_bytes(), 1.).ok()
}

/// What rendering a diagram gave.
#[derive(Clone)]
pub enum Outcome {
    Drawn(Svg),
    /// The source has an error; the parser's message.
    Error(String),
    /// The diagram module does not draw this diagram type, named.
    Unsupported(String),
    /// Rendering took longer than [`DEADLINE`].
    TooSlow,
}

impl Outcome {
    /// The memory this outcome holds, in bytes. Pixels are in [`Rasters`], not here.
    pub fn bytes(&self) -> usize {
        match self {
            Outcome::Drawn(d) => d.bytes(),
            Outcome::Error(m) | Outcome::Unsupported(m) => m.len(),
            Outcome::TooSlow => 0,
        }
    }
}

/// Renders `source` to SVG with Margin's theme in the extension's diagram module. Text is
/// measured by `measure`, or by the renderer's own metrics without it (tests).
pub fn render_svg(
    figure: &Figure,
    source: &str,
    theme: &DiagramTheme,
    measure: Option<SvgRenderer>,
) -> Result<String, FigureError> {
    // The renderer reads the system's fonts the first time it measures text. The render's clock
    // runs while the module waits on a measurement, so a slow first read (every font file on a
    // Windows machine) would count against the deadline and the diagram would never draw.
    if let Some(svg) = measure.as_ref() {
        warm_fonts(svg);
    }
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

/// Measures one short line, so the renderer has loaded its fonts when the caller's clock starts.
fn warm_fonts(svg: &SvgRenderer) {
    let font = SvgTextFont {
        family: "sans-serif",
        size: 12.,
        weight: "400",
        style: "normal",
    };
    let _ = svg.measure_text_width("Ag", &font);
}

/// A measured line: text, font family, size in 64ths of a pixel, weight and style.
type MeasureKey = (String, String, u32, String, String);

/// Renders `source` to SVG. Runs off the main thread. The pixels come from [`rasterize_at`],
/// at the size the block shows.
pub fn render(figure: &Figure, source: &str, theme: &DiagramTheme, svg: &SvgRenderer) -> Outcome {
    match is_supported(source) {
        None => return Outcome::Error("The diagram is empty.".into()),
        Some(false) => {
            let kind = diagram_type(source).unwrap_or_default();
            return Outcome::Unsupported(kind.to_string());
        }
        Some(true) => {}
    }
    let started = std::time::Instant::now();
    let markup = match render_svg(figure, source, theme, Some(svg.clone())) {
        // usvg reads no `normal` spacing and warns about it once per text.
        Ok(markup) => markup
            .replace("letter-spacing:normal;", "")
            .replace("word-spacing:normal;", ""),
        Err(FigureError::TooSlow) => {
            log::warn!("blocks: a diagram took longer than {DEADLINE:?} to draw");
            return Outcome::TooSlow;
        }
        Err(FigureError::Source(message)) => return Outcome::Error(error_line(&message)),
        Err(FigureError::Failed(why)) => {
            log::error!("blocks: the diagram module failed: {why}");
            return Outcome::Error("The diagram renderer is not available.".into());
        }
    };
    log::info!("blocks: a diagram drawn in {:?}", started.elapsed());
    svg_of(&markup)
}

fn svg_of(markup: &str) -> Outcome {
    let Some((width, height)) = svg_size(markup) else {
        return Outcome::Error("The diagram has no size.".into());
    };
    Outcome::Drawn(Svg {
        width,
        height,
        view_box: view_box(markup).unwrap_or([0., 0., width, height]),
        markup: markup.into(),
    })
}

/// A blue rectangle `width` × `height` as a drawn diagram. For tests.
#[cfg(test)]
pub(crate) fn test_diagram(width: u32, height: u32, svg: &SvgRenderer) -> Option<Diagram> {
    let markup = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} {height}" width="{width}" height="{height}"><rect width="{width}" height="{height}" fill="blue"/></svg>"#
    );
    let Outcome::Drawn(drawn) = svg_of(&markup) else {
        return None;
    };
    Some(drawn.with_image(rasterize_at(&markup, width, height, svg)?))
}

/// The device pixels to draw a diagram `width` × `height` logical pixels big on a screen with
/// `scale` device pixels per logical pixel: at least as many as it covers, the width rounded up
/// to [`RASTER_STEP`], and no side past [`MAX_PIXELS`].
pub fn raster_size(width: f32, height: f32, scale: f32) -> (u32, u32) {
    let covered = (width * scale).max(1.);
    let mut w = (covered / RASTER_STEP).ceil() * RASTER_STEP;
    let mut h = (w * height / width.max(1.)).ceil().max(1.);
    let longest = w.max(h);
    if longest > MAX_PIXELS {
        let shrink = MAX_PIXELS / longest;
        w = (w * shrink).floor().max(1.);
        h = (h * shrink).floor().max(1.);
    }
    (w as u32, h as u32)
}

/// Draws `markup` exactly `width` × `height` device pixels big. Runs off the main thread.
pub fn rasterize_at(
    markup: &str,
    width: u32,
    height: u32,
    svg: &SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let size = gpui::size(
        gpui::DevicePixels(width.min(i32::MAX as u32) as i32),
        gpui::DevicePixels(height.min(i32::MAX as u32) as i32),
    );
    let parsed = svg.parse_svg(markup.as_bytes()).ok()?;
    svg.render_parsed(&parsed, gpui::SvgSize::ExactSize(size))
        .ok()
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
    /// The fence language, which picks the figure module.
    pub lang: String,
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

    /// The bytes the finished entries hold, by `weigh`.
    pub fn bytes(&self, weigh: impl Fn(&V) -> usize) -> usize {
        self.slots
            .values()
            .map(|slot| match slot {
                Slot::Done(v) => weigh(v),
                Slot::Pending => 0,
            })
            .sum()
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

/// A raster's key: the diagram and the width in device pixels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RasterKey {
    pub key: Key,
    pub width: u32,
}

enum RasterSlot {
    Pending,
    Done {
        image: Arc<RenderImage>,
        bytes: usize,
        /// The frame that last drew it.
        used: u64,
    },
}

/// Pixels of diagrams by source, theme and width, with a cap in bytes. What the last two
/// frames drew stays, so a diagram on screen never goes away; the rest goes oldest first once
/// the cap is passed, and is drawn again off the main thread when its block shows again.
pub struct Rasters {
    slots: HashMap<RasterKey, RasterSlot>,
    cap: usize,
    bytes: usize,
}

impl Rasters {
    pub fn new(cap: usize) -> Self {
        Self {
            slots: HashMap::new(),
            cap,
            bytes: 0,
        }
    }

    /// The raster for `key`, marked as drawn in `frame`.
    pub fn get(&mut self, key: &RasterKey, frame: u64) -> Option<Arc<RenderImage>> {
        match self.slots.get_mut(key)? {
            RasterSlot::Done { image, used, .. } => {
                *used = frame;
                Some(image.clone())
            }
            RasterSlot::Pending => None,
        }
    }

    /// The widest raster of the same diagram, at another width, to show while the right one
    /// draws. The widest is the same one every frame, so the stand-in does not flicker.
    pub fn any_for(&mut self, key: &Key, frame: u64) -> Option<Arc<RenderImage>> {
        let widest = self
            .slots
            .iter()
            .filter(|(k, slot)| k.key == *key && matches!(slot, RasterSlot::Done { .. }))
            .max_by_key(|(k, _)| k.width)
            .map(|(k, _)| k.clone())?;
        self.get(&widest, frame)
    }

    /// Marks `key` as drawing. True when it was not there, so the caller starts the draw.
    pub fn begin(&mut self, key: RasterKey) -> bool {
        if self.slots.contains_key(&key) {
            return false;
        }
        self.slots.insert(key, RasterSlot::Pending);
        true
    }

    /// Forgets a draw that failed or was dropped.
    pub fn forget(&mut self, key: &RasterKey) {
        if matches!(self.slots.get(key), Some(RasterSlot::Pending)) {
            self.slots.remove(key);
        }
    }

    /// Stores a finished raster, then evicts what no recent frame drew until the cap holds.
    /// `frame` is the frame now drawing.
    pub fn finish(&mut self, key: RasterKey, image: Arc<RenderImage>, frame: u64) {
        let bytes = image_bytes(&image);
        let slot = RasterSlot::Done {
            image,
            bytes,
            used: frame,
        };
        if let Some(RasterSlot::Done { bytes: old, .. }) = self.slots.insert(key, slot) {
            self.bytes -= old;
        }
        self.bytes += bytes;
        self.trim(frame);
    }

    /// Evicts rasters no frame drew since `frame - 1`, the oldest first, while over the cap.
    pub fn trim(&mut self, frame: u64) {
        if self.bytes <= self.cap {
            return;
        }
        let mut old: Vec<(u64, RasterKey)> = self
            .slots
            .iter()
            .filter_map(|(k, slot)| match slot {
                RasterSlot::Done { used, .. } if used.saturating_add(1) < frame => {
                    Some((*used, k.clone()))
                }
                _ => None,
            })
            .collect();
        old.sort_by_key(|(used, _)| *used);
        for (_, key) in old {
            if self.bytes <= self.cap {
                break;
            }
            if let Some(RasterSlot::Done { bytes, .. }) = self.slots.remove(&key) {
                self.bytes -= bytes;
            }
        }
    }

    /// Drops every raster, as an eviction of all of them would.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.bytes = 0;
    }

    /// The bytes of pixels held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// A weak reference to every image held, to check that dropping the cache frees them.
    pub fn images(&self) -> Vec<std::sync::Weak<RenderImage>> {
        self.slots
            .values()
            .filter_map(|slot| match slot {
                RasterSlot::Done { image, .. } => Some(Arc::downgrade(image)),
                RasterSlot::Pending => None,
            })
            .collect()
    }
}

/// [`release_freed_memory`] a second from now, once for any number of calls in that second. A
/// render's memory is freed after the render returns, and a draw that follows frees more.
pub fn release_freed_memory_soon() {
    static PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if PENDING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(1));
        PENDING.store(false, std::sync::atomic::Ordering::Release);
        release_freed_memory();
    });
}

/// Gives freed memory back to the system. macOS keeps what `free` released inside the process
/// (the figure module's compile and every render leave hundreds of megabytes of it), and that
/// counts as the app's footprint until the allocator is asked to return it.
pub fn release_freed_memory() {
    #[cfg(target_os = "macos")]
    {
        // core-names: allow the C ABI
        unsafe extern "C" {
            // core-names: end
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone, and a goal of 0 means as much as possible.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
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
            lang: "mermaid".into(),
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

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" width="300" height="100"><rect width="300" height="100" fill="blue"/></svg>"#;

    fn raster_key(source: &str, width: u32) -> RasterKey {
        RasterKey {
            key: key(source, 0),
            width,
        }
    }

    #[test]
    fn raster_covers_every_device_pixel_it_shows() {
        // At 2x, 300 px shows on 600 device pixels; the width rounds up to the step.
        assert_eq!(raster_size(300., 100., 2.), (608, 203));
        assert_eq!(raster_size(300., 100., 1.), (320, 107));
        for (w, h, scale) in [
            (300., 100., 2.),
            (517., 1900., 2.),
            (40., 30., 3.),
            (701., 90., 1.),
        ] {
            let (pw, ph) = raster_size(w, h, scale);
            assert!(pw as f32 >= w * scale, "{w}x{h}@{scale}: {pw}");
            assert!(
                ph as f32 >= (h * scale).floor() - 1.,
                "{w}x{h}@{scale}: {ph}"
            );
            assert_eq!(pw % RASTER_STEP as u32, 0);
        }
        // A very tall diagram draws smaller, and keeps its shape.
        let (pw, ph) = raster_size(500., 20_000., 2.);
        assert!(pw.max(ph) as f32 <= MAX_PIXELS);
        assert!((ph as f32 / pw as f32 - 40.).abs() < 1.);
    }

    #[gpui::test]
    fn rasters_stay_under_their_byte_cap_and_keep_what_was_just_drawn(
        cx: &mut gpui::TestAppContext,
    ) {
        let svg = cx.update(|cx| cx.svg_renderer());
        let one = |w: u32| rasterize_at(SVG, w, w / 3, &svg).unwrap();
        let size = image_bytes(&one(300));
        // Room for two rasters.
        let mut rasters = Rasters::new(size * 2 + 1);
        for (frame, name) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            let frame = frame as u64 + 1;
            let key = raster_key(name, 300);
            assert!(rasters.begin(key.clone()));
            assert!(!rasters.begin(key.clone()));
            rasters.finish(key.clone(), one(300), frame);
            assert!(rasters.get(&key, frame).is_some());
            // Only the last two frames' rasters are pinned, so the cap holds from the third.
            if frame >= 3 {
                assert!(rasters.bytes() <= size * 2 + 1, "frame {frame}");
            }
        }
        assert_eq!(rasters.len(), 2);
        assert!(rasters.get(&raster_key("a", 300), 9).is_none());
        // A raster drawn in the last frame is never evicted, even over the cap.
        let mut pinned = Rasters::new(1);
        pinned.finish(raster_key("x", 300), one(300), 1);
        pinned.finish(raster_key("y", 300), one(300), 1);
        assert_eq!(pinned.len(), 2);
        // The next frame draws only y: x goes, and y stays.
        pinned.get(&raster_key("y", 300), 3);
        pinned.trim(4);
        assert!(pinned.get(&raster_key("x", 300), 4).is_none());
        assert!(pinned.get(&raster_key("y", 300), 4).is_some());
    }

    #[gpui::test]
    fn evicted_and_dropped_rasters_have_no_strong_references_left(cx: &mut gpui::TestAppContext) {
        let svg = cx.update(|cx| cx.svg_renderer());
        let image = rasterize_at(SVG, 320, 107, &svg).unwrap();
        assert_eq!(image.size(0).width.0, 320);
        let mut rasters = Rasters::new(1);
        rasters.finish(raster_key("a", 320), image, 1);
        let weak = rasters.images();
        assert_eq!(weak.len(), 1);
        rasters.trim(10);
        assert!(weak[0].upgrade().is_none(), "eviction frees the image");
        let mut rasters = Rasters::new(usize::MAX);
        rasters.finish(
            raster_key("b", 320),
            rasterize_at(SVG, 320, 107, &svg).unwrap(),
            1,
        );
        let weak = rasters.images();
        drop(rasters);
        assert!(
            weak[0].upgrade().is_none(),
            "dropping the cache frees the image"
        );
    }

    #[test]
    fn cache_counts_the_bytes_of_finished_entries() {
        let mut cache: Cache<u32> = Cache::new(4);
        cache.begin(key("a", 0));
        cache.finish(key("b", 0), 5);
        cache.finish(key("c", 0), 7);
        assert_eq!(cache.bytes(|v| *v as usize), 12);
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
    fn a_picture_has_its_pixel_size_and_nothing_to_sharpen() {
        let frame = image::Frame::new(image::RgbaImage::new(40, 30));
        let picture = Diagram::picture(Arc::new(RenderImage::new(vec![frame])));
        assert_eq!((picture.width, picture.height), (40., 30.));
        assert!(picture.crop([0., 0., 10., 10.], (20., 20.)).is_none());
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
