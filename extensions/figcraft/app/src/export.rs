//! Exports: PNG, SVG and PDF of the selected layers, or of the current page.
//!
//! The work is in FigCraft's own exporter (`figcraft_engine::cmd::file`). This module picks the
//! PNG scale, finds the fonts the computer lacks, and runs on the worker thread that
//! `Editor::export_job` returns, so it takes a snapshot (`Arc<Document>`) and never the app.

use std::collections::BTreeSet;

use figcraft_doc::{Document, ExportFormat, ExportSetting, FileKind, NodeId, NodeKind};
use figcraft_engine::cmd::file::{drawn_layers, export_area, export_file};
use margin_editor::Exported;

/// The PNG scale: FigCraft's Copy as PNG scale.
pub const PNG_SCALE: f64 = 2.0;

/// The longest side FigCraft renders, in pixels (`figcraft_render::MAX_AREA_SIDE`).
pub const MAX_SIDE: f64 = 16_384.0;

/// The scale a PNG of an area `width` by `height` is rendered at: 2x, or less when 2x would pass
/// [`MAX_SIDE`] on the longest side. The second value is whether the scale was cut. A cut scale
/// is rounded down to two decimals, so the pixels never pass the limit and the warning can name
/// the scale exactly.
pub fn png_scale(width: f64, height: f64) -> (f64, bool) {
    let longest = width.max(height);
    if !longest.is_finite() || longest * PNG_SCALE <= MAX_SIDE {
        return (PNG_SCALE, false);
    }
    let fit = (MAX_SIDE / longest * 100.0).floor() / 100.0;
    (fit.max(0.01), true)
}

/// The font families `ids` and their descendants use that are not in `installed` (compared
/// without case and surrounding spaces), sorted. A text layer uses its style's family for
/// characters no run covers, and each run's own family.
pub fn missing_families(doc: &Document, ids: &[NodeId], installed: &[String]) -> Vec<String> {
    let known: BTreeSet<String> = installed.iter().map(|s| s.trim().to_lowercase()).collect();
    let mut missing = BTreeSet::new();
    for id in ids {
        // A hidden layer hides its whole subtree, so its text is not exported.
        let mut stack = vec![*id];
        while let Some(current) = stack.pop() {
            let Some(node) = doc.node(current) else {
                continue;
            };
            if !node.visible {
                continue;
            }
            stack.extend(node.children.iter().copied());
            let NodeKind::Text(text) = &node.kind else {
                continue;
            };
            let len = text.characters.chars().count();
            if len == 0 {
                continue;
            }
            let mut used = BTreeSet::new();
            let mut covered = vec![false; len];
            for run in &text.runs {
                let (start, end) = (run.start.min(len), run.end.min(len));
                if start >= end {
                    continue;
                }
                covered[start..end].fill(true);
                used.insert(run.style.font_family.trim().to_string());
            }
            if covered.contains(&false) {
                used.insert(text.style.font_family.trim().to_string());
            }
            for family in used {
                if !family.is_empty() && !known.contains(&family.to_lowercase()) {
                    missing.insert(family);
                }
            }
        }
    }
    missing.into_iter().collect()
}

/// The format `format` (a manifest export id) as FigCraft names it.
fn format_of(format: &str) -> Option<ExportFormat> {
    match format {
        "png" => Some(ExportFormat::Png),
        "svg" => Some(ExportFormat::Svg),
        "pdf" => Some(ExportFormat::Pdf),
        _ => None,
    }
}

/// Whether `format` is one of the manifest's export ids.
pub fn knows(format: &str) -> bool {
    format_of(format).is_some()
}

/// A board's PDF: every layer in one page. FigCraft's own PDF export gives each top-level frame a
/// page, and a board's stickies and shapes are frames, so a board page would come out as one PDF
/// page per layer.
fn board_pdf(doc: &Document, ids: &[NodeId], setting: &ExportSetting) -> Result<Vec<u8>, String> {
    let nothing = || "nothing to export".to_string();
    let exported = doc.for_export();
    let srgb = exported.in_srgb();
    let doc = &*srgb;
    let area = export_area(doc, ids, setting).ok_or_else(nothing)?;
    let drawn = drawn_layers(doc, ids, setting);
    let options = figcraft_pdf::PdfOptions {
        title: Some(doc.name.clone()),
        print: setting.print,
        area: Some(area),
        ..Default::default()
    };
    figcraft_pdf::export_groups(doc, &[drawn], &options).map_err(|e| e.to_string())
}

/// Exports `ids` of `doc` as `format`, with a warning for each missing font family, and one for
/// a PNG that had to be scaled down.
pub fn export(doc: &Document, ids: &[NodeId], format: &str) -> Result<Exported, String> {
    let format = format_of(format).ok_or_else(|| format!("FigCraft cannot export to {format}"))?;
    // The fonts are indexed on a background thread at start. Text laid out before the scan ends
    // uses fallback fonts, so wait for it (this returns at once when it is done).
    figcraft_text::scan_system_fonts();
    let nothing = || "nothing to export".to_string();
    if !ids.iter().any(|i| doc.node(*i).is_some_and(|n| n.visible)) {
        return Err(nothing());
    }
    let setting = ExportSetting {
        format,
        ..ExportSetting::default()
    };
    let mut warnings = Vec::new();
    let mut scale = 1.0;
    if format == ExportFormat::Png {
        let area = export_area(doc, ids, &setting).ok_or_else(nothing)?;
        let (fit, cut) = png_scale(area.width(), area.height());
        scale = fit;
        if cut {
            warnings.push(format!(
                "The PNG is exported at {fit}x instead of {PNG_SCALE}x, because its longest side would pass {MAX_SIDE} pixels."
            ));
        }
    }
    let (bytes, notes) = if format == ExportFormat::Pdf && doc.kind == FileKind::Board {
        (board_pdf(doc, ids, &setting)?, Vec::new())
    } else {
        export_file(doc, ids, &setting, scale).map_err(|e| e.to_string())?
    };
    warnings.extend(notes);
    for family in missing_families(doc, ids, &figcraft_text::family_names()) {
        warnings.push(format!(
            "The font \"{family}\" is not installed on this Mac, so its text uses a fallback font."
        ));
    }
    Ok(Exported {
        bytes,
        warnings,
        script_hashes: Vec::new(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_small_area_exports_at_2x() {
        assert_eq!(png_scale(800.0, 600.0), (2.0, false));
        assert_eq!(png_scale(8192.0, 10.0), (2.0, false));
    }

    #[test]
    fn a_large_area_is_cut_so_its_longest_side_fits() {
        let (scale, cut) = png_scale(20_000.0, 500.0);
        assert!(cut);
        assert_eq!(scale, 0.81);
        assert!(20_000.0 * scale <= MAX_SIDE);
        let (scale, cut) = png_scale(300.0, 8193.0);
        assert!(cut);
        assert!(8193.0 * scale <= MAX_SIDE);
        assert_eq!(png_scale(8193.0, 1.0).0, 1.99);
    }

    #[test]
    fn the_scale_never_reaches_zero() {
        assert_eq!(png_scale(1e9, 1.0), (0.01, true));
    }
}
