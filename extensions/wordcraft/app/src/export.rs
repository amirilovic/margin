//! Exports: PDF, a web page and Markdown of the document as it is in memory.
//!
//! The work is in WordCraft's own writers (`wordcraft_engine::io::save_bytes_opts`). This module
//! picks what the screen shows (Review > Show Markup), turns what a format could not keep into
//! short warnings, and runs on the worker thread that `WordcraftEditor::export_job` returns, so
//! it takes a `Document` clone and never the app or its session.
//!
//! A scratch `Session` is built on the worker thread for the two things only the engine's commands
//! do: the PDF's strict report and accepting every tracked change. It is private to the job.

use margin_editor::Exported;
use serde_json::{Value, json};
use wordcraft_doc::para::InlineObject;
use wordcraft_doc::{Document, PartKind, StoryRef};
use wordcraft_engine::Session;
use wordcraft_engine::io::ExportOptions;

pub const PDF: &str = "pdf";
pub const HTML: &str = "html";
pub const MD: &str = "md";

/// Whether `format` is one of the manifest's export ids.
pub fn knows(format: &str) -> bool {
    matches!(format, PDF | HTML | MD)
}

/// How a copy is written, from what the screen shows. `markup` is always passed: without it the
/// engine falls back to the File > Print preference, which is not what the person sees.
pub fn options(session: &Session) -> ExportOptions {
    wordcraft_engine::cmd::file::export_options(
        session,
        &json!({"markup": session.view.show_markup}),
    )
}

/// `doc` in `format`, named `<stem>.<format>` for the engine. A password on the document does not
/// apply: these are copies, and `save_bytes_opts` encrypts nothing.
pub fn export(
    doc: Document,
    stem: &str,
    format: &str,
    opts: ExportOptions,
) -> Result<Exported, String> {
    match format {
        PDF => pdf(doc, stem, &opts),
        HTML | MD => text_format(doc, stem, format, &opts),
        other => Err(format!("WordCraft cannot export to {other}")),
    }
}

fn pdf(doc: Document, stem: &str, opts: &ExportOptions) -> Result<Exported, String> {
    let name = format!("{stem}.{PDF}");
    let warnings = pdf_warnings(&doc, opts);
    let bytes = wordcraft_engine::io::save_bytes_opts(&name, &doc, opts)
        .map_err(|e| format!("couldn't export {name}: {e}"))?;
    Ok(Exported {
        bytes,
        warnings,
        script_hashes: Vec::new(),
    })
}

/// What the PDF is missing: characters no font could draw and pictures the file did not hold or
/// that cannot be decoded. The engine's strict report finds both on the layout the PDF uses.
fn pdf_warnings(doc: &Document, opts: &ExportOptions) -> Vec<String> {
    let mut scratch = Session::new(doc.clone());
    let Ok(report) = scratch.run("file.strictReport", &json!({"markup": opts.markup})) else {
        return Vec::new();
    };
    let count = |key: &str| report.get(key).and_then(Value::as_u64).unwrap_or(0);
    let mut warnings = Vec::new();
    let glyphs = count("total_missing_glyphs");
    if glyphs > 0 {
        warnings.push(format!(
            "{} could not be drawn and {} missing from the PDF.",
            plural(glyphs, "character"),
            if glyphs == 1 { "is" } else { "are" }
        ));
    }
    let pictures = count("total_missing_pictures");
    if pictures > 0 {
        warnings.push(format!(
            "{} could not be drawn and {} left out of the PDF.",
            plural(pictures, "picture"),
            if pictures == 1 { "was" } else { "were" }
        ));
    }
    warnings
}

fn text_format(
    doc: Document,
    stem: &str,
    format: &str,
    opts: &ExportOptions,
) -> Result<Exported, String> {
    let name = format!("{stem}.{format}");
    let mut warnings = Vec::new();
    // HTML and Markdown have no marks for tracked changes, so both get the final text. Accepting
    // every change on a scratch session leaves the clone's comments alone.
    let mut scratch = Session::new(doc);
    let changes = scratch
        .run("review.changes", &json!({}))
        .ok()
        .and_then(|v| v.as_array().map(Vec::len))
        .unwrap_or(0);
    if changes > 0 {
        scratch
            .run("review.acceptAll", &json!({}))
            .map_err(|e| format!("couldn't write the final text of {name}: {e}"))?;
        if opts.markup {
            warnings.push("Tracked changes are written as the final text.".to_string());
        }
    }
    let doc = scratch.doc;
    let mut bytes = wordcraft_engine::io::save_bytes_opts(&name, &doc, opts)
        .map_err(|e| format!("couldn't export {name}: {e}"))?;
    if format == MD {
        bytes = markdown(&doc, bytes, &mut warnings)?;
    } else if format == HTML {
        bytes = with_small_screen_style(bytes);
    }
    Ok(Exported {
        bytes,
        warnings,
        script_hashes: Vec::new(),
    })
}

/// The rules that let the web page fit a phone. The HTML writer sizes pictures and table cells
/// in fixed units, so on a screen narrower than they are the page scrolls sideways. The table
/// rule is limited to the page's own width (48em), because a block table fills its line and
/// would stretch every table on a wide screen.
const SMALL_SCREEN_STYLE: &str = "<style>img{max-width:100%;height:auto}\
pre{overflow-x:auto}body{overflow-wrap:break-word}\
@media(max-width:48em){table{display:block;max-width:100%;overflow-x:auto}}</style>\n";

/// `html` with [`SMALL_SCREEN_STYLE`] right before the first `</head>`, in any case. A page
/// without one stays as it is.
fn with_small_screen_style(html: Vec<u8>) -> Vec<u8> {
    const END: &[u8] = b"</head>";
    let Some(at) = html
        .windows(END.len())
        .position(|w| w.eq_ignore_ascii_case(END))
    else {
        return html;
    };
    let mut out = Vec::with_capacity(html.len() + SMALL_SCREEN_STYLE.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(SMALL_SCREEN_STYLE.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// The Markdown without its picture references, and the warnings for what it keeps no trace of.
///
/// `craft_markdown` writes `![alt](image.png)` for a picture and `![alt]()` for a chart or
/// figure, files that do not exist next to the export. A raw `![` in its output is always one of
/// those, because it escapes `[` in text. Each is replaced by its alt text.
fn markdown(doc: &Document, bytes: Vec<u8>, warnings: &mut Vec<String>) -> Result<Vec<u8>, String> {
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let (text, pictures) = strip_pictures(&text);
    if pictures > 0 {
        warnings.push(format!(
            "{} {} left out: Markdown keeps text only.",
            plural(pictures as u64, "picture"),
            if pictures == 1 { "was" } else { "were" }
        ));
    }
    let (header, footer) = header_footer(doc);
    match (header, footer) {
        (true, true) => warnings.push("The header and footer were left out.".to_string()),
        (true, false) => warnings.push("The header was left out.".to_string()),
        (false, true) => warnings.push("The footer was left out.".to_string()),
        (false, false) => {}
    }
    let dropped = dropped_objects(doc);
    if dropped.notes > 0 {
        warnings.push(format!(
            "{} {} left out.",
            plural(dropped.notes, "footnote or endnote"),
            if dropped.notes == 1 { "was" } else { "were" }
        ));
    }
    if dropped.shapes > 0 {
        warnings.push(format!(
            "{} {} left out.",
            plural(dropped.shapes, "shape or text box"),
            if dropped.shapes == 1 { "was" } else { "were" }
        ));
    }
    Ok(text.into_bytes())
}

/// `text` with every `![alt](target)` replaced by `alt`, and how many there were.
fn strip_pictures(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut count = 0;
    while let Some(at) = rest.find("![") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        match picture_end(after) {
            Some((alt, end)) => {
                out.push_str(alt);
                rest = &after[end..];
                count += 1;
            }
            None => {
                out.push_str("![");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, count)
}

/// For text after `![`: the alt text (up to the first unescaped `]`) and the offset after the
/// `(target)` that follows it.
fn picture_end(after: &str) -> Option<(&str, usize)> {
    let mut escaped = false;
    for (i, c) in after.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == ']' {
            let target = after[i + 1..].strip_prefix('(')?;
            let close = target.find(')')?;
            return Some((&after[..i], i + 1 + 1 + close + 1));
        }
    }
    None
}

/// Whether the document has a header and a footer with text in it.
fn header_footer(doc: &Document) -> (bool, bool) {
    let has = |kind: PartKind| {
        doc.parts.iter().any(|(id, part)| {
            part.kind == kind && !doc.plain_text(StoryRef::Part(*id)).trim().is_empty()
        })
    };
    (has(PartKind::Header), has(PartKind::Footer))
}

#[derive(Default)]
struct Dropped {
    notes: u64,
    shapes: u64,
}

/// Footnotes, endnotes, shapes and text boxes in the body, which Markdown writes nothing for.
fn dropped_objects(doc: &Document) -> Dropped {
    let mut dropped = Dropped::default();
    for path in doc.para_paths(StoryRef::Body) {
        let Some(para) = doc.para(StoryRef::Body, &path) else {
            continue;
        };
        for object in &para.objects {
            match object {
                InlineObject::NoteRef { .. } => dropped.notes += 1,
                InlineObject::Shape { .. } | InlineObject::Group { .. } => dropped.shapes += 1,
                _ => {}
            }
        }
    }
    dropped
}

/// `1 picture`, `2 pictures`.
fn plural(n: u64, noun: &str) -> String {
    if n == 1 {
        format!("1 {noun}")
    } else {
        format!("{n} {noun}s")
    }
}
