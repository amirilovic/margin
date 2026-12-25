//! Source code to a web page or a printable page. The colours come from the core's highlighter
//! through [`Host::highlight`], and the line numbers are CSS generated content, so a copy of the
//! code holds the source and nothing else. The module that calls this (`export.wasm`) has no
//! files, network or clock.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde_json::Value;

/// One capture of highlighted code: a byte range of the code and the capture's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    pub start: usize,
    pub end: usize,
    pub name: String,
}

/// What the core does for the exporter.
pub trait Host {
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
    Page { markup: String },
    /// A page for the core to print.
    Print { markup: String },
}

const MANIFEST: &str = include_str!("../../margin-extension.json");

pub fn export(host: &dyn Host, request: &Request) -> Result<Output, String> {
    let print = match request.format {
        "html" => false,
        "pdf" => true,
        other => return Err(format!("Code has no export format \"{other}\".")),
    };
    let light = Theme::parse(request.light, false)?;
    let dark = if print {
        None
    } else {
        Some(Theme::parse(request.dark, true)?)
    };
    // The editor's lines end at a line feed, and a carriage return before it is not text.
    let text = request.text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();

    let captures = language_of(request.name)
        .filter(|_| !text.is_empty())
        .and_then(|lang| host.highlight(&lang, &text))
        .unwrap_or_default();
    let painted = Painted::new(&text, &captures, &light, dark.as_ref());

    let mut code = String::with_capacity(text.len() + lines.len() * 24);
    let mut at = 0;
    for (i, line) in lines.iter().enumerate() {
        code.push_str("<span class=\"l\">");
        painted.line(&mut code, at, at + line.len());
        // A printed line is a block, so it needs no line feed. The last line has none either.
        if !print && i + 1 < lines.len() {
            code.push('\n');
        } else if !print && i > 0 && line.is_empty() {
            // Browsers drop a line feed at the very end of a block when they copy, so the empty
            // line after the last line feed ends in a break that holds the feed.
            code.push_str("<br>");
        }
        code.push_str("</span>");
        at += line.len() + 1;
    }

    let mut markup = String::with_capacity(code.len() + 4096);
    markup.push_str("<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">");
    markup.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    let scheme = if print { "light" } else { "light dark" };
    let _ = write!(markup, "<meta name=\"color-scheme\" content=\"{scheme}\">");
    let _ = write!(markup, "<title>{}</title>", escape(&title(request.name)));
    markup.push_str("<style>");
    markup.push_str(&stylesheet(
        &light,
        dark.as_ref(),
        print,
        lines.len(),
        &painted,
    ));
    markup.push_str("</style></head><body><pre class=\"code\"><code>");
    markup.push_str(&code);
    markup.push_str("</code></pre></body></html>\n");
    Ok(if print {
        Output::Print { markup }
    } else {
        Output::Page { markup }
    })
}

fn title(name: &str) -> String {
    let stem = match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    };
    if stem.trim().is_empty() {
        "Code".into()
    } else {
        stem.to_string()
    }
}

// ---- Language -------------------------------------------------------------------------------

/// The language id for a file name: the first language of the manifest whose selector matches the
/// name (an exact name, or `*.ext` in any case), else the file's own extension.
pub fn language_of(name: &str) -> Option<String> {
    let manifest: Value = serde_json::from_str(MANIFEST).ok()?;
    let lower = name.to_lowercase();
    for language in manifest["contributes"]["languages"].as_array()? {
        let selectors = language["selector"].as_array().into_iter().flatten();
        for selector in selectors.filter_map(Value::as_str) {
            let selector = selector.to_lowercase();
            let hit = match selector.strip_prefix('*') {
                Some(suffix) => lower.len() > suffix.len() && lower.ends_with(&suffix),
                None => lower == selector,
            };
            if hit {
                return language["id"].as_str().map(str::to_string);
            }
        }
    }
    match lower.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => Some(ext.to_string()),
        _ => None,
    }
}

// ---- Theme ----------------------------------------------------------------------------------

struct Theme {
    bg_editor: String,
    text: String,
    text_2: String,
    syntax: BTreeMap<String, String>,
    code: f32,
    mono_font: String,
}

impl Theme {
    fn parse(json: &str, dark: bool) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json)
            .map_err(|e| format!("The {} theme is not JSON: {e}", mode(dark)))?;
        let (bg, text, text_2) = if dark {
            (
                "#1e1e1e",
                "rgba(255,255,255,0.88)",
                "rgba(255,255,255,0.55)",
            )
        } else {
            ("#ffffff", "rgba(0,0,0,0.85)", "rgba(0,0,0,0.50)")
        };
        let var = |key: &str, fallback: &str| {
            value["vars"][key]
                .as_str()
                .filter(|v| safe_css(v))
                .unwrap_or(fallback)
                .to_string()
        };
        let mut syntax = BTreeMap::new();
        if let Some(map) = value["syntax"].as_object() {
            for (name, colour) in map {
                if let Some(c) = colour.as_str().filter(|c| safe_css(c)) {
                    syntax.insert(name.clone(), c.to_string());
                }
            }
        }
        let code = value["sizes"]["code"]
            .as_f64()
            .map(|n| n as f32)
            .filter(|n| (4.0..=96.0).contains(n))
            .unwrap_or(14.);
        Ok(Self {
            bg_editor: var("bg-editor", bg),
            text: var("text", text),
            text_2: var("text-2", text_2),
            syntax,
            code,
            mono_font: value["vars"]["mono-font"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    /// The colour of a capture: its own entry in `syntax`, or the entry of the longest dotted
    /// prefix of its name.
    fn colour(&self, capture: &str) -> Option<&str> {
        let mut name = capture;
        loop {
            if let Some(colour) = self.syntax.get(name) {
                return Some(colour);
            }
            name = name.rsplit_once('.')?.0;
        }
    }

    fn properties(&self, names: &BTreeSet<String>) -> String {
        let mut css = format!(
            "--bg-editor:{};--text:{};--text-2:{};",
            self.bg_editor, self.text, self.text_2
        );
        for name in names {
            if let Some(colour) = self.colour(name) {
                let _ = write!(css, "--s-{}:{colour};", class_name(name));
            }
        }
        css
    }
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

fn font_stack(name: &str) -> String {
    const FALLBACK: &str = "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace";
    let name = name.trim();
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+');
    if name.is_empty() || name.starts_with('.') || !name.chars().all(plain) {
        FALLBACK.to_string()
    } else {
        format!("\"{name}\", {FALLBACK}")
    }
}

// ---- Painting -------------------------------------------------------------------------------

/// The code with the capture that colours each byte.
struct Painted<'a> {
    code: &'a str,
    /// For each byte, an index into `names`.
    classes: Vec<Option<usize>>,
    names: Vec<String>,
}

impl<'a> Painted<'a> {
    fn new(code: &'a str, captures: &[Capture], light: &Theme, dark: Option<&Theme>) -> Self {
        let coloured = |name: &str| {
            light.colour(name).is_some() || dark.is_some_and(|d| d.colour(name).is_some())
        };
        let mut classes: Vec<Option<usize>> = vec![None; code.len()];
        let mut names: Vec<String> = Vec::new();
        // The innermost capture colours a byte: paint the large ranges first.
        let mut order: Vec<&Capture> = captures.iter().collect();
        order.sort_by_key(|c| std::cmp::Reverse(c.end.saturating_sub(c.start)));
        for capture in order {
            let end = capture.end.min(code.len());
            let start = capture.start;
            if start >= end
                || !code.is_char_boundary(start)
                || !code.is_char_boundary(end)
                || !coloured(&capture.name)
            {
                continue;
            }
            let index = match names.iter().position(|n| *n == capture.name) {
                Some(index) => index,
                None => {
                    names.push(capture.name.clone());
                    names.len() - 1
                }
            };
            for slot in &mut classes[start..end] {
                *slot = Some(index);
            }
        }
        Self {
            code,
            classes,
            names,
        }
    }

    fn used(&self) -> BTreeSet<String> {
        self.classes
            .iter()
            .flatten()
            .map(|i| self.names[*i].clone())
            .collect()
    }

    /// Writes the bytes `start..end` (one line, with no line feed) as escaped text and spans.
    fn line(&self, out: &mut String, start: usize, end: usize) {
        let mut at = start;
        while at < end {
            let class = self.classes[at];
            let mut next = at + 1;
            while next < end && (self.classes[next] == class || !self.code.is_char_boundary(next)) {
                next += 1;
            }
            let piece = &self.code[at..next];
            match class {
                Some(index) => {
                    let _ = write!(
                        out,
                        "<span class=\"x-{}\">{}</span>",
                        class_name(&self.names[index]),
                        escape(piece)
                    );
                }
                None => out.push_str(&escape(piece)),
            }
            at = next;
        }
    }
}

fn stylesheet(
    light: &Theme,
    dark: Option<&Theme>,
    print: bool,
    lines: usize,
    painted: &Painted,
) -> String {
    let used = painted.used();
    let code = light.code;
    let line = (21. * code / 14.).round();
    let mono = font_stack(&light.mono_font);
    // The editor's gutter holds at least three digits. A gap of 6px and the 18px lane for the fold
    // arrow follow them, which is the 24px between the numbers and the code in Margin.
    let digits = lines.to_string().len().max(3);
    let mut css = String::new();
    let _ = write!(css, ":root{{{}}}", light.properties(&used));
    if let Some(dark) = dark {
        let _ = write!(
            css,
            "@media (prefers-color-scheme:dark){{:root{{{}}}}}",
            dark.properties(&used)
        );
    }
    let _ = write!(
        css,
        "*{{box-sizing:border-box}}\
html{{color-scheme:{scheme}}}\
body{{margin:0;background:var(--bg-editor);color:var(--text);font-family:{mono};\
font-size:{size}px;line-height:{line}px;-webkit-text-size-adjust:100%}}\
.code{{margin:0;padding:12px 10px;font:inherit;tab-size:4;counter-reset:n}}\
code{{font:inherit}}\
.l{{counter-increment:n}}\
.l::before{{content:counter(n);display:inline-block;width:{digits}ch;margin-right:24px;\
text-align:right;text-indent:0;color:var(--text-2);font-style:normal;\
-webkit-user-select:none;user-select:none}}",
        scheme = if print { "light" } else { "light dark" },
        size = num(code),
        line = num(line),
    );
    if print {
        // The number sits outside the text flow, so a long unbroken token cannot be pushed to a
        // line of its own, and a wrapped line continues at the code column. A line with no text
        // still has the height of one line.
        let _ = write!(
            css,
            ".code{{white-space:pre-wrap;overflow-wrap:anywhere}}\
.l{{display:block;position:relative;min-height:{line}px;padding-left:calc({digits}ch + 24px);break-inside:avoid}}\
.l::before{{position:absolute;left:0;top:0}}\
*{{-webkit-print-color-adjust:exact;print-color-adjust:exact}}",
            line = num(line)
        );
    } else {
        css.push_str(
            ".code{white-space:pre;overflow-x:auto}\
code{display:block;width:max-content;min-width:100%}",
        );
    }
    for name in &used {
        let class = class_name(name);
        let _ = write!(css, ".x-{class}{{color:var(--s-{class})}}");
        if name == "comment" || name.starts_with("comment.") || name.starts_with("comment_") {
            let _ = write!(css, ".x-{class}{{font-style:italic}}");
        }
    }
    css
}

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

#[cfg(test)]
mod tests;
