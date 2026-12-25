//! Exports: PDF (slides, notes pages, with or without hidden slides), a web page that presents
//! the slides, and PNG (the current slide, or every slide in a ZIP).
//!
//! The work is in DeckCraft's own PDF writer and slide renderer. This module picks the slides,
//! builds the web page and the ZIP, and finds what could not be exported faithfully. It runs on
//! the worker thread that `Editor::export_job` returns, so it takes a snapshot
//! (`Arc<Presentation>`) and never the app.

use std::io::{Cursor, Write};

use deckcraft_model::{Presentation, ShapeKind};
use deckcraft_pdf::{PageLayout, PdfOptions};
use deckcraft_render::{RenderOpts, render_slide};
use margin_editor::Exported;

pub const PDF: &str = "pdf";
pub const PDF_NOTES: &str = "pdf-notes";
pub const PDF_HIDDEN: &str = "pdf-hidden";
pub const HTML: &str = "html";
pub const HTML_HIDDEN: &str = "html-hidden";
pub const PNG: &str = "png";
pub const PNG_ALL: &str = "png-all";

/// The PNG scale: DeckCraft's own export scale for a picture of a slide.
const PNG_SCALE: f64 = 2.0;

/// Whether `format` is one of the manifest's export ids.
pub fn knows(format: &str) -> bool {
    matches!(
        format,
        PDF | PDF_NOTES | PDF_HIDDEN | HTML | HTML_HIDDEN | PNG | PNG_ALL
    )
}

/// The viewer script, one inline script whose hash goes in the export's CSP.
const VIEWER: &str = include_str!("viewer.js");

const STYLE: &str = "\
html,body{margin:0;height:100%;overflow:hidden;background:#000;overscroll-behavior:none}\
body{font:13px -apple-system,BlinkMacSystemFont,\"Segoe UI\",system-ui,sans-serif;color:#fff}\
#stage{position:fixed;inset:0;display:flex;align-items:center;justify-content:center;background:#000;user-select:none;-webkit-user-select:none;touch-action:pan-y}\
#stage img{display:none;max-width:100%;max-height:100%;object-fit:contain;pointer-events:none}\
#stage img.on{display:block}\
#bar{position:fixed;bottom:12px;left:50%;transform:translateX(-50%);display:flex;gap:8px;align-items:center;padding:4px 6px;border-radius:999px;background:rgba(40,40,44,.85);transition:opacity .3s}\
#bar.idle{opacity:0;pointer-events:none}\
#bar button{font:inherit;color:inherit;background:transparent;border:0;border-radius:999px;padding:4px 10px;cursor:pointer;white-space:nowrap}\
#bar button:hover{background:rgba(255,255,255,.15)}\
#count{min-width:4.5em;text-align:center;font-variant-numeric:tabular-nums}\
body.idle{cursor:none}\
";

/// `text` safe in HTML text and in a double-quoted attribute.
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

/// A PNG of slide `index` at DeckCraft's export scale.
fn slide_png(doc: &Presentation, index: usize) -> Result<Vec<u8>, String> {
    if index >= doc.slides.len() {
        return Err("no current slide".to_string());
    }
    let scale = deckcraft_engine::cmd::file::image_scale(doc, PNG_SCALE);
    let opts = RenderOpts {
        scale,
        ..Default::default()
    };
    let image = render_slide(doc, index, &opts);
    if image.width == 0 || image.height == 0 {
        return Err(format!("slide {} did not render", index + 1));
    }
    Ok(image.to_png_at(deckcraft_render::dpi_for_scale(scale)))
}

/// `1, 2 and 5`.
fn join(numbers: &[usize]) -> String {
    match numbers {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => {
            let head: Vec<String> = rest.iter().map(usize::to_string).collect();
            format!("{} and {last}", head.join(", "))
        }
    }
}

/// The warnings for what the web page cannot show, over the slides at `indices` (0-based).
fn page_warnings(doc: &Presentation, indices: &[usize]) -> Vec<String> {
    let mut animated = Vec::new();
    let mut moved = Vec::new();
    let mut videos = Vec::new();
    let mut audio = Vec::new();
    for &i in indices {
        let Some(slide) = doc.slides.get(i) else {
            continue;
        };
        let n = i + 1;
        if !slide.animations.is_empty() {
            animated.push(n);
        }
        if slide.transition.as_ref().is_some_and(|t| t.kind != "none") {
            moved.push(n);
        }
        let (mut has_video, mut has_audio) = (false, false);
        deckcraft_model::walk(&slide.shapes, &mut |shape, _| {
            if let ShapeKind::Media(clip) = &shape.kind {
                if clip.video {
                    has_video = true;
                } else {
                    has_audio = true;
                }
            }
        });
        if has_video {
            videos.push(n);
        }
        if has_audio {
            audio.push(n);
        }
    }
    let mut out = Vec::new();
    match animated.len() {
        0 => {}
        1 => out.push(format!(
            "Slide {} has animations. The web page shows each slide's final state.",
            join(&animated)
        )),
        _ => out.push(format!(
            "Slides {} have animations. The web page shows each slide's final state.",
            join(&animated)
        )),
    }
    match moved.len() {
        0 => {}
        1 => out.push(format!(
            "Slide {} has a transition, which the web page leaves out.",
            join(&moved)
        )),
        _ => out.push(format!(
            "Slides {} have transitions, which the web page leaves out.",
            join(&moved)
        )),
    }
    match videos.len() {
        0 => {}
        1 => out.push(format!(
            "The video on slide {} is shown as a still picture.",
            join(&videos)
        )),
        _ => out.push(format!(
            "The videos on slides {} are shown as still pictures.",
            join(&videos)
        )),
    }
    match audio.len() {
        0 => {}
        1 => out.push(format!("The audio on slide {} is left out.", join(&audio))),
        _ => out.push(format!("The audio on slides {} is left out.", join(&audio))),
    }
    out
}

/// The standard base64 of `bytes`.
fn base64(bytes: &[u8]) -> String {
    deckcraft_engine::cmd::base64_encode(bytes)
}

/// The web page: every slide in `indices` as a PNG in one `<img>`, with the viewer script.
fn page(doc: &Presentation, indices: &[usize], name: &str) -> Result<Vec<u8>, String> {
    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">");
    html.push_str(&format!(
        "<title>{}</title><style>{STYLE}</style></head>\n<body>\n",
        escape(name)
    ));
    html.push_str("<div id=\"stage\">\n");
    for &i in indices {
        let png = slide_png(doc, i)?;
        html.push_str(&format!(
            "<img alt=\"Slide {}\" src=\"data:image/png;base64,{}\">\n",
            i + 1,
            base64(&png)
        ));
    }
    html.push_str("</div>\n");
    html.push_str("<div id=\"bar\"><button type=\"button\" id=\"prev\" aria-label=\"Previous slide\">&lsaquo;</button><span id=\"count\"></span><button type=\"button\" id=\"next\" aria-label=\"Next slide\">&rsaquo;</button><button type=\"button\" id=\"full\">Full screen</button></div>\n");
    html.push_str("<script>");
    html.push_str(VIEWER);
    html.push_str("</script>\n</body></html>\n");
    Ok(html.into_bytes())
}

/// A ZIP of `Slide N.png`, N the slide's place in the deck, stored without compression because a
/// PNG is already compressed.
fn zip_of(doc: &Presentation, indices: &[usize]) -> Result<Vec<u8>, String> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for &i in indices {
        let png = slide_png(doc, i)?;
        writer
            .start_file(format!("Slide {}.png", i + 1), options)
            .map_err(|e| e.to_string())?;
        writer.write_all(&png).map_err(|e| e.to_string())?;
    }
    let done = writer.finish().map_err(|e| e.to_string())?;
    Ok(done.into_inner())
}

/// Exports `doc` as `format`. `current` is the slide on screen (0-based) and `name` the file's
/// name without its extension.
pub fn export(
    doc: &Presentation,
    current: usize,
    name: &str,
    format: &str,
) -> Result<Exported, String> {
    if !knows(format) {
        return Err(format!("DeckCraft cannot export to {format}"));
    }
    if doc.slides.is_empty() {
        return Err("the presentation has no slides".to_string());
    }
    let with_hidden = matches!(format, PDF_HIDDEN | HTML_HIDDEN);
    let indices: Vec<usize> = (0..doc.slides.len())
        .filter(|&i| with_hidden || !doc.slides[i].hidden)
        .collect();
    if format != PNG && indices.is_empty() {
        return Err(
            "every slide is hidden, so there is nothing to export; choose a format with hidden slides"
                .to_string(),
        );
    }
    let mut warnings = Vec::new();
    for font in deckcraft_engine::fonts::missing_fonts(doc) {
        warnings.push(format!(
            "The font {font} is not on this Mac, so a similar font was used."
        ));
    }
    let mut script_hashes = Vec::new();
    let bytes = match format {
        PDF | PDF_NOTES | PDF_HIDDEN => {
            let options = PdfOptions {
                layout: if format == PDF_NOTES {
                    PageLayout::Notes
                } else {
                    PageLayout::Slides
                },
                include_hidden: with_hidden,
                title: Some(name.to_string()),
                ..Default::default()
            };
            deckcraft_pdf::export(doc, &options).map_err(|e| e.to_string())?
        }
        HTML | HTML_HIDDEN => {
            warnings.extend(page_warnings(doc, &indices));
            script_hashes.push(margin_editor::script_hash(VIEWER));
            page(doc, &indices, name)?
        }
        PNG => slide_png(doc, current)?,
        _ => zip_of(doc, &indices)?,
    };
    Ok(Exported {
        bytes,
        warnings,
        script_hashes,
    })
}
