//! Markdown to a web page or a printable page, from the blocks the editor draws. The text goes
//! through [`crate::parse::parse`], so the export shows what the blocks view shows, and raw HTML
//! stays text. The module that calls this (`export.wasm`) has no files, network or clock, so
//! images, diagrams and highlighting come through [`Host`].

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use margin_blocks::{Align, Block, Doc, Field, Kind, Style, WrapKind};
use serde_json::Value;

use crate::parse::parse;

/// One capture of highlighted code: a byte range of the code and the capture's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub start: usize,
    pub end: usize,
    pub name: String,
}

/// What the core does for the exporter.
pub trait Host {
    fn read(&self, path: &str) -> Result<Vec<u8>, String>;
    fn figure(&self, lang: &str, source: &str, dark: bool) -> Result<String, String>;
    fn highlight(&self, lang: &str, code: &str) -> Option<Vec<Capture>>;
}

pub struct Request<'a> {
    pub format: &'a str,
    pub text: &'a str,
    pub name: &'a str,
    pub light: &'a str,
    pub dark: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Output {
    /// A web page for a file.
    Page {
        markup: String,
        warnings: Vec<String>,
    },
    /// A page for the core to print.
    Print {
        markup: String,
        warnings: Vec<String>,
    },
}

/// The fence languages that name a figure module of this extension.
const FIGURES: [&str; 1] = ["mermaid"];

pub fn export(host: &dyn Host, request: &Request) -> Result<Output, String> {
    let print = match request.format {
        "html" => false,
        "pdf" => true,
        other => return Err(format!("Markdown has no export format \"{other}\".")),
    };
    let light = Theme::parse(request.light, false)?;
    let dark = if print {
        None
    } else {
        Some(Theme::parse(request.dark, true)?)
    };
    let doc = parse(request.text);
    let mut writer = Writer {
        host,
        doc: &doc,
        light: &light,
        print,
        warnings: Vec::new(),
        images: HashMap::new(),
        figures: HashMap::new(),
        ids: HashMap::new(),
        used_ids: std::collections::HashSet::new(),
        out: String::new(),
    };
    let body = writer.body();
    let mut markup = String::with_capacity(body.len() + 4096);
    markup.push_str("<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">");
    markup.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    let scheme = if print { "light" } else { "light dark" };
    let _ = write!(markup, "<meta name=\"color-scheme\" content=\"{scheme}\">");
    let _ = write!(markup, "<title>{}</title>", escape(&title(request.name)));
    markup.push_str("<style>");
    markup.push_str(&stylesheet(&light, dark.as_ref(), print));
    markup.push_str("</style></head><body><main class=\"page\">");
    markup.push_str(&body);
    markup.push_str("</main></body></html>\n");
    let warnings = writer.warnings;
    Ok(if print {
        Output::Print { markup, warnings }
    } else {
        Output::Page { markup, warnings }
    })
}

fn title(name: &str) -> String {
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    };
    if stem.trim().is_empty() {
        "Document".into()
    } else {
        stem.to_string()
    }
}

// ---- Theme ----------------------------------------------------------------------------------

const VARS: [&str; 11] = [
    "bg-editor",
    "bg-panel",
    "bg-elevated",
    "fill",
    "border",
    "text",
    "text-2",
    "text-3",
    "accent",
    "danger",
    "warn",
];

struct Theme {
    dark: bool,
    vars: BTreeMap<String, String>,
    syntax: BTreeMap<String, String>,
    prose: f32,
    code: f32,
    ui_font: String,
    mono_font: String,
}

impl Theme {
    fn parse(json: &str, dark: bool) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json)
            .map_err(|e| format!("The {} theme is not JSON: {e}", mode(dark)))?;
        let defaults: [&str; 11] = if dark {
            [
                "#1e1e1e",
                "#252526",
                "#2a2a2c",
                "rgba(255,255,255,0.07)",
                "rgba(255,255,255,0.10)",
                "rgba(255,255,255,0.88)",
                "rgba(255,255,255,0.55)",
                "rgba(255,255,255,0.35)",
                "#0a84ff",
                "#ff453a",
                "#ff9f0a",
            ]
        } else {
            [
                "#ffffff",
                "#f6f6f6",
                "#fbfbfb",
                "rgba(0,0,0,0.06)",
                "rgba(0,0,0,0.10)",
                "rgba(0,0,0,0.85)",
                "rgba(0,0,0,0.50)",
                "rgba(0,0,0,0.30)",
                "#007aff",
                "#c9302c",
                "#b25e00",
            ]
        };
        let string_of = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
        let mut vars = BTreeMap::new();
        for (key, fallback) in VARS.iter().zip(defaults) {
            let set = string_of(value["vars"].get(*key)).filter(|v| safe_css(v));
            vars.insert(
                (*key).to_string(),
                set.unwrap_or_else(|| fallback.to_string()),
            );
        }
        let mut syntax = BTreeMap::new();
        if let Some(map) = value["syntax"].as_object() {
            for (name, colour) in map {
                if let Some(c) = colour.as_str().filter(|c| safe_css(c)) {
                    syntax.insert(name.clone(), c.to_string());
                }
            }
        }
        let size = |key: &str| {
            value["sizes"][key]
                .as_f64()
                .map(|n| n as f32)
                .filter(|n| (4.0..=96.0).contains(n))
                .unwrap_or(14.)
        };
        Ok(Self {
            dark,
            vars,
            syntax,
            prose: size("prose"),
            code: size("code"),
            ui_font: string_of(value["vars"].get("ui-font")).unwrap_or_default(),
            mono_font: string_of(value["vars"].get("mono-font")).unwrap_or_default(),
        })
    }

    fn var(&self, key: &str) -> &str {
        self.vars.get(key).map(String::as_str).unwrap_or("#808080")
    }

    /// The link colour: the accent as the blocks view draws it for text.
    fn accent_text(&self) -> String {
        match (rgb_of(self.var("accent")), self.dark) {
            (Some((0, 122, 255)), false) => "#0068da".into(),
            (Some((10, 132, 255)), true) => "#419cff".into(),
            _ => self.var("accent").to_string(),
        }
    }

    fn border_strong(&self) -> &'static str {
        if self.dark {
            "rgba(255,255,255,0.16)"
        } else {
            "rgba(0,0,0,0.16)"
        }
    }

    fn code_bg(&self) -> String {
        if self.dark {
            "#252527".into()
        } else {
            self.var("bg-panel").to_string()
        }
    }

    /// The custom properties of the theme, for `:root`.
    fn properties(&self) -> String {
        let mut css = String::new();
        for (key, value) in &self.vars {
            let _ = write!(css, "--{key}:{value};");
        }
        let _ = write!(
            css,
            "--border-strong:{};--accent-text:{};--code-bg:{};",
            self.border_strong(),
            self.accent_text(),
            self.code_bg()
        );
        for (name, colour) in &self.syntax {
            let _ = write!(css, "--s-{}:{colour};", class_name(name));
        }
        css
    }
}

/// The red, green and blue of `#rrggbb` or `rgb(a)(r, g, b, ...)`.
fn rgb_of(value: &str) -> Option<(u8, u8, u8)> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.is_char_boundary(6) {
            return None;
        }
        let byte = |at: usize| {
            hex.get(at..at + 2)
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
        };
        return Some((byte(0)?, byte(2)?, byte(4)?));
    }
    let inner = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))?
        .trim_end_matches(')');
    let mut parts = inner.split(',').map(|p| p.trim().parse::<f32>().ok());
    let (r, g, b) = (parts.next()??, parts.next()??, parts.next()??);
    Some((r.round() as u8, g.round() as u8, b.round() as u8))
}

fn mode(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// A value that can sit in a style sheet without ending the rule or the sheet.
fn safe_css(value: &str) -> bool {
    !value.is_empty()
        && value.len() < 200
        && !value.contains(['{', '}', ';', '<', '>', '\\', '"', '\''])
}

fn class_name(capture: &str) -> String {
    capture
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn num(n: f32) -> String {
    let text = format!("{:.2}", n);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn font_stack(name: &str, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name.starts_with('.') || !name.chars().all(font_char) {
        fallback.to_string()
    } else {
        format!("\"{name}\", {fallback}")
    }
}

fn font_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+')
}

const UI_FALLBACK: &str = "-apple-system, BlinkMacSystemFont, \"Segoe UI\", system-ui, sans-serif";
const MONO_FALLBACK: &str = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";

fn stylesheet(light: &Theme, dark: Option<&Theme>, print: bool) -> String {
    let prose = light.prose;
    let scale = |f: f32| prose * (f / 15.);
    let line = (21. * prose / 14.).round();
    let code = light.code;
    let code_line = (21. * code / 14.).round();
    let ui = font_stack(&light.ui_font, UI_FALLBACK);
    let mono = font_stack(&light.mono_font, MONO_FALLBACK);
    let mut css = String::new();
    let _ = write!(css, ":root{{{}}}", light.properties());
    if let Some(dark) = dark {
        let _ = write!(
            css,
            "@media (prefers-color-scheme:dark){{:root{{{}}}}}",
            dark.properties()
        );
    }
    let _ = write!(
        css,
        "*{{box-sizing:border-box}}\
html{{color-scheme:{scheme}}}\
body{{margin:0;background:var(--bg-editor);color:var(--text);font-family:{ui};\
font-size:{prose}px;line-height:{line}px;-webkit-text-size-adjust:100%}}\
.page{{max-width:720px;margin:0 auto;padding:{pad}}}\
.b{{padding:3px 0}}.b.g{{margin-top:12px}}.b.e{{height:{eh}px;padding:0}}\
.b.h1{{padding:6px 0 4px}}.b.h2{{padding:14px 0 2px}}.b.h3{{padding:10px 0 0}}.b.h4{{padding:8px 0 0}}\
.q{{border-left:3px solid var(--border-strong);padding-left:14px}}\
.t{{position:relative;white-space:pre-wrap;overflow-wrap:anywhere}}\
h1,h2,h3,h4,h5,h6{{margin:0;font-weight:600;color:var(--text)}}\
h1{{font-size:{h1}px;line-height:{h1l}px}}h2{{font-size:{h2}px;line-height:{h2l}px}}\
h3{{font-size:{h3}px;line-height:{h3l}px}}h4{{font-size:{prose}px;line-height:{line}px}}\
h5{{font-size:{h5}px;line-height:{line}px}}h6{{font-size:{h6}px;line-height:{line}px;color:var(--text-2)}}\
p{{margin:0}}\
.item{{position:relative;padding-left:24px}}.item.done>.t{{color:var(--text-2)}}\
.m{{position:absolute;top:0;color:var(--text-2)}}.m.o{{left:0}}.m.u{{left:6px}}\
.tk{{position:absolute;left:1px;top:{tk}px;width:14px;height:14px;border:1.5px solid var(--text-3);\
border-radius:4px;display:flex;align-items:center;justify-content:center}}\
.tk.on{{background:var(--accent);border-color:var(--accent);color:#fff;font-size:10px;line-height:10px;font-weight:700}}\
hr{{border:0;height:1px;background:var(--border-strong);margin:10px 0}}\
a{{color:var(--accent-text);text-decoration:underline;\
text-decoration-color:color-mix(in srgb,var(--accent-text) 40%,transparent);text-decoration-thickness:1px}}\
s{{color:var(--text-2)}}.qt{{color:var(--text-2)}}\
code{{font-family:{mono};background:var(--fill);border-radius:4px;padding:0 3px;margin:0 -3px}}\
.code{{position:relative;background:var(--code-bg);border:1px solid var(--border);border-radius:8px;\
padding:12px 16px;font-family:{mono};font-size:{cs}px;line-height:{cl}px;color:var(--text);\
white-space:pre-wrap;overflow-wrap:anywhere}}\
.code .lang{{position:absolute;top:8px;right:10px;font-family:{ui};font-size:11px;line-height:14px;color:var(--text-3)}}\
.raw{{position:relative;background:var(--fill);border-radius:6px;padding:8px 12px;font-family:{mono};\
font-size:{rs}px;line-height:{cl}px;color:var(--text-2);white-space:pre-wrap;overflow-wrap:anywhere}}\
.raw .lang{{position:absolute;top:8px;right:10px;font-family:{ui};font-size:11px;line-height:14px;color:var(--text-3)}}\
.tw{{padding:4px 0;overflow-x:auto;font-size:{ts}px;line-height:20px}}\
.tb{{display:block;width:max-content;border-left:1px solid var(--border);border-top:1px solid var(--border)}}\
.tr{{display:flex;break-inside:avoid}}\
.td{{flex:none;padding:6px 12px;border-right:1px solid var(--border);border-bottom:1px solid var(--border);overflow-wrap:break-word;white-space:pre-wrap}}\
.th{{background:var(--bg-panel);font-weight:600}}\
.img{{padding:4px 0}}.img img{{max-width:min(100%,680px);max-height:480px;border-radius:6px;display:block}}\
.ph{{display:inline-block;padding:8px 12px;border-radius:6px;background:var(--fill);color:var(--text-2)}}\
.cap{{margin-top:6px;font-size:12px;line-height:16px;color:var(--text-3);overflow-wrap:anywhere}}\
.ii{{max-width:100%;vertical-align:middle;border-radius:4px}}\
.fig{{padding-top:14px;display:flex;justify-content:center}}.fig img{{max-width:100%;height:auto}}\
.x-comment,.x-comment-doc,.x-emphasis{{font-style:italic}}.x-title,.x-emphasis-strong{{font-weight:700}}",
        scheme = if print { "light" } else { "light dark" },
        pad = if print { "0 10px" } else { "24px 10px 48px" },
        eh = line + 6.,
        h1 = num(scale(28.)),
        h1l = num(scale(36.)),
        h2 = num(scale(21.)),
        h2l = num(scale(28.)),
        h3 = num(scale(17.)),
        h3l = num(scale(24.)),
        h5 = num(scale(14.)),
        h6 = num(scale(13.)),
        prose = num(prose),
        line = num(line),
        tk = num((line - 14.) / 2.),
        cs = num(code * (12.5 / 14.)),
        cl = num(code_line * (20. / 21.)),
        rs = num(code * 0.9),
        ts = num(prose * (14. / 15.)),
    );
    for name in light
        .syntax
        .keys()
        .chain(dark.into_iter().flat_map(|d| d.syntax.keys()))
        .collect::<std::collections::BTreeSet<_>>()
    {
        let class = class_name(name);
        let _ = write!(css, ".x-{class}{{color:var(--s-{class})}}");
    }
    if print {
        css.push_str(
            "*{-webkit-print-color-adjust:exact;print-color-adjust:exact}\
.tw{overflow:visible}.tb{max-width:100%}.td{flex:0 1 auto;min-width:0}\
img,picture,svg,.tr,.fig,.tk,.img{break-inside:avoid}\
h1,h2,h3,h4,h5,h6{break-after:avoid}",
        );
    }
    css
}

// ---- Escaping and encoding ------------------------------------------------------------------

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(char::from(ALPHABET[(n >> 18) as usize & 63]));
        out.push(char::from(ALPHABET[(n >> 12) as usize & 63]));
        out.push(if chunk.len() > 1 {
            char::from(ALPHABET[(n >> 6) as usize & 63])
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            char::from(ALPHABET[n as usize & 63])
        } else {
            '='
        });
    }
    out
}

/// The media type of an image from its first bytes.
fn media_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") && bytes.len() > 14 {
        Some("image/bmp")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"avif" {
        Some("image/avif")
    } else if is_svg(bytes) {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    (text.starts_with("<svg")
        || text.starts_with("<?xml")
        || text.starts_with("<!--")
        || text.starts_with("<!DOCTYPE svg"))
        && text.contains("<svg")
}

/// The size an SVG draws at, from its root element.
fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let start = svg.find("<svg")?;
    let end = svg[start..].find('>')? + start;
    let tag = &svg[start..end];
    let attr = |name: &str| -> Option<String> {
        let mut from = 0;
        while let Some(at) = tag[from..].find(name) {
            let at = from + at;
            let before = tag[..at].chars().last();
            let rest = &tag[at + name.len()..];
            if before.is_some_and(char::is_whitespace) && rest.trim_start().starts_with('=') {
                let rest = rest.trim_start()[1..].trim_start();
                let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                let inner = &rest[1..];
                return inner.find(quote).map(|e| inner[..e].to_string());
            }
            from = at + name.len();
        }
        None
    };
    let number = |v: String| -> Option<f32> {
        let v = v.trim();
        if v.ends_with('%') {
            return None;
        }
        v.trim_end_matches("px").trim().parse::<f32>().ok()
    };
    let by_box = attr("viewBox").and_then(|v| {
        let parts: Vec<f32> = v
            .split([' ', ','])
            .filter(|p| !p.is_empty())
            .filter_map(|p| p.parse().ok())
            .collect();
        match parts.as_slice() {
            [_, _, w, h] if *w > 0. && *h > 0. => Some((*w, *h)),
            _ => None,
        }
    });
    let width = attr("width").and_then(number);
    let height = attr("height").and_then(number);
    match (width, height) {
        (Some(w), Some(h)) if w > 0. && h > 0. => Some((w, h)),
        _ => by_box,
    }
}

fn is_web(src: &str) -> bool {
    let lower = src.trim().to_ascii_lowercase();
    lower.starts_with("//")
        || lower
            .split_once("://")
            .is_some_and(|(scheme, _)| scheme != "file" && !scheme.is_empty())
}

/// A link target the page may carry. A `javascript:` target never runs under the page's policy,
/// and is left out anyway.
fn safe_href(url: &str) -> bool {
    let lower: String = url
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
        .collect::<String>()
        .to_ascii_lowercase();
    !(lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:"))
}

/// The id GitHub gives a heading: lower case, spaces to hyphens, punctuation dropped.
pub fn slug(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            if c == ' ' || c == '-' {
                Some('-')
            } else if c == '_' || c.is_alphanumeric() {
                Some(c)
            } else {
                None
            }
        })
        .collect()
}

// ---- Blocks ---------------------------------------------------------------------------------

enum Image {
    Data { media: &'static str, base64: String },
    Missing,
}

struct Writer<'a> {
    host: &'a dyn Host,
    doc: &'a Doc,
    light: &'a Theme,
    print: bool,
    warnings: Vec<String>,
    images: HashMap<String, Image>,
    figures: HashMap<String, Result<Figure, String>>,
    ids: HashMap<String, usize>,
    used_ids: std::collections::HashSet<String>,
    out: String,
}

struct Figure {
    light: String,
    dark: Option<String>,
    size: Option<(f32, f32)>,
}

impl Writer<'_> {
    fn warn(&mut self, sentence: String) {
        if !self.warnings.contains(&sentence) {
            self.warnings.push(sentence);
        }
    }

    fn body(&mut self) -> String {
        let doc = self.doc;
        // Blank lines at the end are the caret's place in the blocks view, not content.
        let shown = doc
            .blocks
            .iter()
            .rposition(|b| b.kind != Kind::Empty)
            .map_or(0, |last| last + 1);
        for (ix, block) in doc.blocks.iter().enumerate().take(shown) {
            self.block(ix, block);
        }
        std::mem::take(&mut self.out)
    }

    fn block(&mut self, ix: usize, block: &Block) {
        let mut classes = String::from("b");
        match block.kind {
            Kind::Heading(level) => {
                let _ = write!(classes, " h{}", level.min(4));
            }
            Kind::Empty => classes.push_str(" e"),
            _ => {}
        }
        if block.gap_before && ix > 0 && block.kind != Kind::Empty {
            classes.push_str(" g");
        }
        let indent = match block.kind {
            Kind::Item { .. } => block.indent.saturating_sub(1),
            _ => block.indent,
        };
        let style = if indent > 0 {
            format!(" style=\"padding-left:{}px\"", 24 * indent)
        } else {
            String::new()
        };
        let _ = write!(self.out, "<div class=\"{classes}\"{style}>");
        for _ in 0..block.quote {
            self.out.push_str("<div class=\"q\">");
        }
        self.content(block);
        for _ in 0..block.quote {
            self.out.push_str("</div>");
        }
        self.out.push_str("</div>");
    }

    fn field<'b>(&self, block: &'b Block, ix: usize) -> Option<&'b Field> {
        block.fields.get(ix)
    }

    fn content(&mut self, block: &Block) {
        match &block.kind {
            Kind::Empty => {}
            Kind::Paragraph => {
                let text = self.inline_of(block, 0);
                let _ = write!(self.out, "<p class=\"t\">{text}</p>");
            }
            Kind::Heading(level) => {
                let level = (*level).clamp(1, 6);
                let plain = self
                    .field(block, 0)
                    .map(|f| f.text.clone())
                    .unwrap_or_default();
                let base = slug(&plain);
                let id = if base.is_empty() {
                    String::new()
                } else {
                    // GitHub numbers repeats; skip a number a heading already used by name.
                    let id = loop {
                        let count = self.ids.entry(base.clone()).or_insert(0);
                        let candidate = if *count == 0 {
                            base.clone()
                        } else {
                            format!("{base}-{count}")
                        };
                        *count += 1;
                        if self.used_ids.insert(candidate.clone()) {
                            break candidate;
                        }
                    };
                    format!(" id=\"{}\"", escape(&id))
                };
                let text = self.inline_of(block, 0);
                let _ = write!(self.out, "<h{level}{id} class=\"t\">{text}</h{level}>");
            }
            Kind::Item {
                ordered,
                marker,
                task,
            } => {
                let text = self.inline_of(block, 0);
                let done = matches!(task, Some((true, _)));
                let _ = write!(
                    self.out,
                    "<div class=\"item{}\">",
                    if done { " done" } else { "" }
                );
                match task {
                    Some((true, _)) => self.out.push_str(
                        "<span class=\"tk on\" role=\"checkbox\" aria-checked=\"true\">\u{2713}</span>",
                    ),
                    Some((false, _)) => self.out.push_str(
                        "<span class=\"tk\" role=\"checkbox\" aria-checked=\"false\"></span>",
                    ),
                    None => {
                        let _ = write!(
                            self.out,
                            "<span class=\"m {}\">{}</span>",
                            if *ordered { "o" } else { "u" },
                            escape(marker)
                        );
                    }
                }
                let _ = write!(self.out, "<div class=\"t\">{text}</div></div>");
            }
            Kind::Code { fenced, lang } => self.code(block, *fenced, lang),
            Kind::Table { aligns, rows } => self.table(block, aligns, rows),
            Kind::Rule => self.out.push_str("<hr>"),
            Kind::Image { src, alt } => self.image_block(src, alt),
            Kind::Raw { .. }
                if self
                    .field(block, 0)
                    .is_some_and(|f| f.text.chars().all(|c| c == '>' || c.is_whitespace())) =>
            {
                // A quote line with nothing after the sign. The blocks view shows it as a
                // raw line, and the page has nothing to show for it.
            }
            Kind::Raw { label } => {
                let text = self
                    .field(block, 0)
                    .map(|f| f.text.trim_end_matches('\n').to_string())
                    .unwrap_or_default();
                let _ = write!(
                    self.out,
                    "<div class=\"raw\">{}<span class=\"lang\">{}</span></div>",
                    escape(&text),
                    escape(label)
                );
            }
        }
    }

    fn inline_of(&mut self, block: &Block, ix: usize) -> String {
        match block.fields.get(ix) {
            Some(field) => self.inline(field),
            None => String::new(),
        }
    }

    /// The shown text of a field with its styles and inline images.
    fn inline(&mut self, field: &Field) -> String {
        let len = field.text.len();
        let doc = self.doc;
        let mut images: Vec<(usize, usize, String, String)> = Vec::new();
        for wrap in field.wraps.iter().filter(|w| w.kind == WrapKind::Image) {
            let Some(source) = doc.src.get(wrap.source.clone()) else {
                continue;
            };
            let Some(dest) = image_destination(source) else {
                continue;
            };
            let alt = field
                .text
                .get(wrap.display.clone())
                .unwrap_or_default()
                .to_string();
            images.push((wrap.display.start, wrap.display.end, alt, dest));
        }
        images.sort_by_key(|i| i.0);
        let mut out = String::new();
        let mut at = 0;
        let mut next_image = 0;
        loop {
            while let Some((start, end, alt, dest)) = images.get(next_image) {
                if *start > at {
                    break;
                }
                let tag = self.inline_image(dest, alt);
                out.push_str(&tag);
                at = at.max(*end);
                next_image += 1;
            }
            if at >= len {
                break;
            }
            let span = field
                .spans
                .iter()
                .find(|s| s.range.start <= at && at < s.range.end);
            let mut end = match span {
                Some(s) => s.range.end,
                None => field
                    .spans
                    .iter()
                    .map(|s| s.range.start)
                    .filter(|s| *s > at)
                    .min()
                    .unwrap_or(len),
            };
            if let Some((start, ..)) = images.get(next_image) {
                end = end.min(*start);
            }
            end = end.min(len);
            while end < len && !field.text.is_char_boundary(end) {
                end += 1;
            }
            let Some(piece) = field.text.get(at..end).filter(|p| !p.is_empty()) else {
                at = end.max(at + 1);
                continue;
            };
            match span {
                Some(s) => styled(&mut out, piece, s.style, s.url.as_deref()),
                None => out.push_str(&escape(piece)),
            }
            at = end;
        }
        out
    }

    fn inline_image(&mut self, src: &str, alt: &str) -> String {
        match self.load_image(src) {
            Some((media, data)) => format!(
                "<img class=\"ii\" src=\"data:{media};base64,{data}\" alt=\"{}\">",
                escape(alt)
            ),
            None => format!("<span class=\"qt\">{}</span>", escape(alt)),
        }
    }

    /// The media type and base64 of an image, or `None` with the warning added.
    fn load_image(&mut self, src: &str) -> Option<(&'static str, String)> {
        if !self.images.contains_key(src) {
            let loaded = self.read_image(src);
            self.images.insert(src.to_string(), loaded);
        }
        match self.images.get(src) {
            Some(Image::Data { media, base64 }) => Some((*media, base64.clone())),
            _ => None,
        }
    }

    fn read_image(&mut self, src: &str) -> Image {
        let path = src.trim();
        if path.is_empty() {
            self.warn("An image has no address, so its alt text is shown.".into());
            return Image::Missing;
        }
        if is_web(path) {
            self.warn(format!(
                "The image at {path} is on the web, so it was left out and its alt text is shown."
            ));
            return Image::Missing;
        }
        if path.starts_with("data:") {
            self.warn(
                "An image given as a data address was left out and its alt text is shown.".into(),
            );
            return Image::Missing;
        }
        let decoded = percent_decode(path);
        let bytes = match self.host.read(&decoded).or_else(|first| {
            if decoded == path {
                Err(first)
            } else {
                self.host.read(path)
            }
        }) {
            Ok(bytes) => bytes,
            Err(why) => {
                if why.ends_with("does not exist") {
                    self.warn(format!(
                        "The image {path} was not found, so its alt text is shown."
                    ));
                } else {
                    self.warn(format!(
                        "The image {path} could not be read ({why}), so its alt text is shown."
                    ));
                }
                return Image::Missing;
            }
        };
        match media_type(&bytes) {
            Some(media) => Image::Data {
                media,
                base64: base64(&bytes),
            },
            None => {
                self.warn(format!(
                    "The image {path} is not a PNG, JPEG, GIF, WebP, BMP, AVIF or SVG file, so its alt text is shown."
                ));
                Image::Missing
            }
        }
    }

    fn image_block(&mut self, src: &str, alt: &str) {
        let shown = match self.load_image(src) {
            Some((media, data)) => format!(
                "<img src=\"data:{media};base64,{data}\" alt=\"{}\">",
                escape(alt)
            ),
            None => format!(
                "<div class=\"ph\">{}</div>",
                escape(if alt.is_empty() { "Image" } else { alt })
            ),
        };
        let _ = write!(
            self.out,
            "<div class=\"img\">{shown}<div class=\"cap\">{}</div></div>",
            escape(src)
        );
    }

    fn code(&mut self, block: &Block, fenced: bool, lang: &str) {
        let info = if fenced {
            self.field(block, 0)
                .map(|f| f.text.trim().to_string())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let code_text = self
            .field(block, usize::from(fenced))
            .map(|f| f.text.clone())
            .unwrap_or_default();
        let language = first_word(if lang.is_empty() { &info } else { lang });
        let figure = fenced && FIGURES.contains(&language.to_ascii_lowercase().as_str());
        if figure && self.figure(block, &language, &code_text) {
            return;
        }
        let code_text = code_text.strip_suffix('\n').unwrap_or(&code_text);
        let body = self.highlighted(&language, code_text);
        let label = if info.is_empty() {
            String::new()
        } else {
            format!("<span class=\"lang\">{}</span>", escape(&info))
        };
        let _ = write!(self.out, "<div class=\"code\">{body}{label}</div>");
    }

    /// Draws a diagram block. False when it could not be drawn, with the warning added.
    fn figure(&mut self, block: &Block, lang: &str, source: &str) -> bool {
        if !self.figures.contains_key(source) {
            let drawn = self.draw(lang, source);
            self.figures.insert(source.to_string(), drawn);
        }
        let line = self.doc.line_of(block.range.start) + 1;
        let markup = match self.figures.get(source) {
            Some(Ok(figure)) => figure.markup(),
            Some(Err(why)) => {
                let sentence = format!(
                    "The {lang} diagram on line {line} could not be drawn ({}), so its source is shown as code.",
                    why.trim().trim_end_matches('.')
                );
                self.warn(sentence);
                return false;
            }
            None => return false,
        };
        self.out.push_str(&markup);
        true
    }

    fn draw(&self, lang: &str, source: &str) -> Result<Figure, String> {
        let light = self.host.figure(lang, source, false)?;
        let dark = if self.print {
            None
        } else {
            Some(self.host.figure(lang, source, true)?)
        };
        let size = svg_size(&light);
        Ok(Figure { light, dark, size })
    }

    /// The code as HTML, with a span around each highlighted range.
    fn highlighted(&self, lang: &str, code: &str) -> String {
        let captures = if lang.is_empty() || code.is_empty() {
            None
        } else {
            self.host.highlight(lang, code)
        };
        let Some(captures) = captures else {
            return escape(code);
        };
        // The innermost capture colours a byte: paint the large ranges first.
        let mut classes: Vec<Option<usize>> = vec![None; code.len()];
        let mut names: Vec<String> = Vec::new();
        let mut order: Vec<usize> = (0..captures.len()).collect();
        order.sort_by_key(|i| {
            std::cmp::Reverse(captures[*i].end.saturating_sub(captures[*i].start))
        });
        for i in order {
            let capture = &captures[i];
            let (start, end) = (capture.start, capture.end.min(code.len()));
            if start >= end || !code.is_char_boundary(start) || !code.is_char_boundary(end) {
                continue;
            }
            let Some(key) = self.capture_key(&capture.name) else {
                continue;
            };
            let index = match names.iter().position(|n| *n == key) {
                Some(index) => index,
                None => {
                    names.push(key);
                    names.len() - 1
                }
            };
            for slot in &mut classes[start..end] {
                *slot = Some(index);
            }
        }
        let mut out = String::with_capacity(code.len() + 64);
        let mut start = 0;
        while start < code.len() {
            let class = classes[start];
            let mut end = start + 1;
            while end < code.len() && (classes[end] == class || !code.is_char_boundary(end)) {
                end += 1;
            }
            let piece = &code[start..end];
            match class {
                Some(index) => {
                    let _ = write!(
                        out,
                        "<span class=\"x-{}\">{}</span>",
                        class_name(&names[index]),
                        escape(piece)
                    );
                }
                None => out.push_str(&escape(piece)),
            }
            start = end;
        }
        out
    }

    /// The theme entry for a capture: its own name, or the part before its last dot.
    fn capture_key(&self, name: &str) -> Option<String> {
        let mut name = name;
        loop {
            if self.light.syntax.contains_key(name) {
                return Some(name.to_string());
            }
            name = name.rsplit_once('.')?.0;
        }
    }

    /// A table as rows of fixed-width cells, with column widths from the longest cell text,
    /// between 60 and 320 pixels. The blocks view uses 0.55 em a character; this uses 0.7 em
    /// because the web view's font is wider and 0.55 broke words mid-word. Rows are blocks, because WebKit cuts a
    /// `<tr>` at a page break and keeps a block whole.
    fn table(&mut self, block: &Block, aligns: &[Align], rows: &[usize]) {
        let cols = aligns
            .len()
            .max(rows.iter().copied().max().unwrap_or(1))
            .max(1);
        let char_width = self.light.prose * 0.7;
        let mut widths = vec![60f32; cols];
        let mut at = 0;
        for &count in rows {
            for (col, width) in widths.iter_mut().enumerate().take(count) {
                if let Some(field) = block.fields.get(at + col) {
                    let w = (field.text.chars().count() as f32 * char_width + 24.).clamp(60., 320.);
                    *width = width.max(w);
                }
            }
            at += count;
        }
        self.out
            .push_str("<div class=\"tw\"><div class=\"tb\" role=\"table\">");
        let mut at = 0;
        for (row_ix, &count) in rows.iter().enumerate() {
            let (class, role) = if row_ix == 0 {
                ("td th", "columnheader")
            } else {
                ("td", "cell")
            };
            self.out.push_str("<div class=\"tr\" role=\"row\">");
            for (col, width) in widths.iter().enumerate() {
                let align = match aligns.get(col) {
                    Some(Align::Center) => ";text-align:center",
                    Some(Align::Right) => ";text-align:right",
                    _ => "",
                };
                let text = match block.fields.get(at + col).filter(|_| col < count) {
                    Some(field) => self.inline(field),
                    None => String::new(),
                };
                let _ = write!(
                    self.out,
                    "<div class=\"{class}\" role=\"{role}\" style=\"width:{}px{align}\">{text}</div>",
                    num(*width)
                );
            }
            self.out.push_str("</div>");
            at += count;
        }
        self.out.push_str("</div></div>");
    }
}

impl Figure {
    fn markup(&self) -> String {
        let size = match self.size {
            Some((w, h)) => format!(" width=\"{}\" height=\"{}\"", num(w), num(h)),
            None => String::new(),
        };
        let mut out = String::from("<div class=\"fig\"><picture>");
        if let Some(dark) = &self.dark {
            let _ = write!(
                out,
                "<source media=\"(prefers-color-scheme: dark)\" srcset=\"data:image/svg+xml;base64,{}\">",
                base64(dark.as_bytes())
            );
        }
        let _ = write!(
            out,
            "<img src=\"data:image/svg+xml;base64,{}\" alt=\"Diagram\"{size}></picture></div>",
            base64(self.light.as_bytes())
        );
        out
    }
}

/// Writes `piece` with the tags of `style`.
fn styled(out: &mut String, piece: &str, style: Style, url: Option<&str>) {
    let href = url
        .filter(|_| style.link)
        .filter(|u| safe_href(u))
        .map(|u| format!("<a href=\"{}\">", escape(u.trim())));
    let link = style.link && href.is_some();
    if let Some(open) = &href {
        out.push_str(open);
    }
    if style.quiet {
        out.push_str("<span class=\"qt\">");
    }
    for (on, tag) in [
        (style.bold, "strong"),
        (style.italic, "em"),
        (style.strike, "s"),
        (style.code, "code"),
    ] {
        if on {
            let _ = write!(out, "<{tag}>");
        }
    }
    out.push_str(&escape(piece));
    for (on, tag) in [
        (style.code, "code"),
        (style.strike, "s"),
        (style.italic, "em"),
        (style.bold, "strong"),
    ] {
        if on {
            let _ = write!(out, "</{tag}>");
        }
    }
    if style.quiet {
        out.push_str("</span>");
    }
    if link {
        out.push_str("</a>");
    }
}

/// The address of an image from its source `![alt](address "title")`.
fn image_destination(source: &str) -> Option<String> {
    let open = source.find("](")? + 2;
    let rest = source[open..].trim_start();
    if let Some(rest) = rest.strip_prefix('<') {
        return rest.find('>').map(|end| rest[..end].to_string());
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == ')')
        .unwrap_or(rest.len());
    let dest = &rest[..end];
    (!dest.is_empty()).then(|| dest.to_string())
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = text.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

fn first_word(info: &str) -> String {
    info.split(|c: char| c.is_whitespace() || c == '{' || c == ',')
        .next()
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
