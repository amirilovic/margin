//! The exports Margin's shared export offers for a drawing: PNG, PDF and SVG, written by
//! VectorCraft's own encoder from a snapshot of the document.

use margin_editor::Exported;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeKind, TextRun};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio::encode_with_notes;

pub const PNG: &str = "png";
pub const PDF: &str = "pdf";
pub const SVG: &str = "svg";

/// Whether `format` is one of the manifest's `exports`.
pub fn knows(format: &str) -> bool {
    matches!(format, PNG | PDF | SVG)
}

/// The encoder's parameters for `format`, all set explicitly. Left out, PNG would use the
/// document's raster resolution and its white background, SVG would write all the art with the
/// first artboard's view box, and PDF would be the only one that needs no parameter.
pub fn params(format: &str) -> Value {
    match format {
        PNG => json!({"artboard": 0, "scale": 1, "background": "transparent"}),
        SVG => json!({"artboard": 0}),
        _ => json!({}),
    }
}

/// The options `format` takes, as the manifest declares them. Margin has checked their types and
/// limits; this only refuses an option the format does not declare.
pub fn check_options(format: &str, options: &Value) -> Result<(), String> {
    let allowed: &[&str] = if format == PNG {
        &["scale", "background"]
    } else {
        &[]
    };
    let Some(object) = options.as_object() else {
        return Ok(());
    };
    match object.keys().find(|key| !allowed.contains(&key.as_str())) {
        Some(key) => Err(format!("{format} takes no option {key}")),
        None => Ok(()),
    }
}

/// [`params`] of `format` with `options` laid over them.
fn params_with(format: &str, options: &Value) -> Value {
    let mut params = params(format);
    if let (Some(into), Some(from)) = (params.as_object_mut(), options.as_object()) {
        for (key, value) in from {
            into.insert(key.clone(), value.clone());
        }
    }
    params
}

/// `format` of `doc`, with the encoder's notes as warnings. PNG and SVG hold one artboard, so a
/// drawing with more gets a warning that names the first and counts the rest.
pub fn export(doc: &Document, format: &str, options: &Value) -> Result<Exported, String> {
    if !knows(format) {
        return Err(format!("VectorCraft cannot export to {format}"));
    }
    check_options(format, options)?;
    let (bytes, notes) =
        encode_with_notes(doc, format, &params_with(format, options)).map_err(|e| e.to_string())?;
    let own = if format == SVG {
        svg_notes(doc)
    } else {
        Vec::new()
    };
    let mut warnings: Vec<String> = Vec::new();
    for text in notes.into_iter().map(|n| n.text).chain(own) {
        if !warnings.contains(&text) {
            warnings.push(text);
        }
    }
    if format != PDF
        && doc.artboards.len() > 1
        && let Some(first) = doc.artboards.first()
    {
        let left = doc.artboards.len() - 1;
        let rest = if left == 1 {
            "1 other artboard was left out".to_string()
        } else {
            format!("{left} other artboards were left out")
        };
        warnings.push(format!(
            "The {} holds the first artboard, {}. {rest}.",
            format.to_uppercase(),
            first.name
        ));
    }
    Ok(Exported {
        bytes,
        warnings,
        ..Exported::default()
    })
}

/// What the SVG encoder does not say. It writes text as text and an image as its own bytes, so it
/// is silent about a font that is not installed and an image that cannot be decoded, where PNG and
/// PDF warn. The SVG's viewer cannot draw either as the drawing shows them.
fn svg_notes(doc: &Document) -> Vec<String> {
    let mut notes = Vec::new();
    let mut runs: Vec<TextRun> = Vec::new();
    doc.walk(|node| {
        if let NodeKind::Text(text) = &node.kind {
            runs.extend(text.runs.iter().cloned());
        }
    });
    // VectorCraft's own sentence, which names the fonts.
    notes.extend(Session::text_font_warning(&runs));
    if !doc.images.is_empty() && has_unreadable_image(doc) {
        notes.push("An image couldn't be read, so it is not drawn in the SVG.".to_string());
    }
    notes
}

/// Whether an image of the first artboard cannot be decoded. The PNG encoder is the one that says
/// so, so a drawing with images is rendered once at a size of a few pixels.
fn has_unreadable_image(doc: &Document) -> bool {
    let params = json!({"artboard": 0, "scale": 0.01, "background": "transparent"});
    encode_with_notes(doc, PNG, &params)
        .is_ok_and(|(_, notes)| notes.iter().any(|n| n.text.contains("couldn't be decoded")))
}
