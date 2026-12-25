//! Exports: PDF, a web page and CSV of the current sheet.
//!
//! The work is in GridCraft's own printing (`gridcraft_engine::cmd::print`), its HTML writer
//! (`gridcraft_engine::io::to_html`) and its CSV writer. This module runs on the worker thread
//! that `Editor::export_job` returns, so it takes a snapshot of the workbook and never the app.
//!
//! Hidden content is never exported: a hidden sheet is left out, and so are hidden rows and
//! columns, with a warning that says what was left out.

use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_engine::cmd::print::{PrintOptions, layouts, render_pdf};
use gridcraft_engine::core::RangeRef;
use gridcraft_engine::io::{base64_decode, save_bytes, to_html};
use gridcraft_engine::model::{Anchor, Image, Sheet, Visibility, Workbook};
use margin_editor::Exported;

pub const PDF: &str = "pdf";
pub const HTML: &str = "html";
pub const CSV: &str = "csv";

/// Whether `format` is one of the manifest's export ids.
pub fn knows(format: &str) -> bool {
    matches!(format, PDF | HTML | CSV)
}

/// Exports `wb` in `format`. `stem` is the file's name without its extension, used as the title.
pub fn export(wb: &Workbook, format: &str, stem: &str) -> Result<Exported, String> {
    match format {
        PDF => pdf(wb, stem),
        HTML => html(wb, stem),
        CSV => csv(wb),
        other => Err(format!("GridCraft cannot export to {other}")),
    }
}

fn is_visible(sheet: &Sheet) -> bool {
    sheet.visibility == Visibility::Visible
}

// ---------------------------------------------------------------- CSV

/// The active sheet, with the workbook's own separator.
fn csv(wb: &Workbook) -> Result<Exported, String> {
    let bytes = save_bytes(wb, "export.csv").map_err(|e| e.to_string())?;
    let mut warnings = Vec::new();
    let others = wb.sheets.len().saturating_sub(1);
    if others > 0 {
        let name = wb.active().map_or("", |s| s.name.as_str());
        let left = if others == 1 {
            "The workbook's other sheet was left out.".to_string()
        } else {
            format!("The workbook's {others} other sheets were left out.")
        };
        warnings.push(format!("Only the sheet {name} is in the CSV file. {left}"));
    }
    Ok(Exported {
        bytes,
        warnings,
        ..Exported::default()
    })
}

// ---------------------------------------------------------------- warnings

/// "Notes", "Notes and Rates", "A, B and C".
fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn hidden_sheets_warning(wb: &Workbook) -> Option<String> {
    let names: Vec<&str> = wb
        .sheets
        .iter()
        .filter(|s| !is_visible(s))
        .map(|s| s.name.as_str())
        .collect();
    match names.len() {
        0 => None,
        1 => Some(format!("The hidden sheet {} was left out.", names[0])),
        _ => Some(format!(
            "The hidden sheets {} were left out.",
            join_names(&names)
        )),
    }
}

/// The hidden rows and columns of `sheet` inside `area`.
fn hidden_lines(sheet: &Sheet, area: RangeRef) -> (usize, usize) {
    let rows = sheet
        .rows
        .range(area.start.row..=area.end.row)
        .filter(|(_, info)| info.hidden)
        .count();
    let cols = sheet
        .cols
        .range(area.start.col..=area.end.col)
        .filter(|(_, info)| info.hidden)
        .count();
    (rows, cols)
}

fn plural(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

fn hidden_lines_warning(name: &str, rows: usize, cols: usize) -> Option<String> {
    let rows_text = plural(rows, "hidden row", "hidden rows");
    let cols_text = plural(cols, "hidden column", "hidden columns");
    match (rows, cols) {
        (0, 0) => None,
        (1, 0) => Some(format!("{name}: {rows_text} was left out.")),
        (_, 0) => Some(format!("{name}: {rows_text} were left out.")),
        (0, 1) => Some(format!("{name}: {cols_text} was left out.")),
        (0, _) => Some(format!("{name}: {cols_text} were left out.")),
        _ => Some(format!(
            "{name}: {rows_text} and {cols_text} were left out."
        )),
    }
}

// ---------------------------------------------------------------- PDF

fn pdf(wb: &Workbook, stem: &str) -> Result<Exported, String> {
    let options = PrintOptions {
        all_sheets: true,
        ..PrintOptions::default()
    };
    let mut lays = layouts(wb, &options);
    // With nothing to print GridCraft lays out the active sheet, whatever its visibility.
    lays.retain(|l| wb.sheet(l.sheet).is_some_and(is_visible));
    if lays.is_empty() {
        return Err("there is nothing to print".to_string());
    }
    let rendered = render_pdf(wb, &lays, stem, "").map_err(|e| e.to_string())?;
    let mut warnings = Vec::new();
    warnings.extend(hidden_sheets_warning(wb));
    for lay in &lays {
        let Some(sheet) = wb.sheet(lay.sheet) else {
            continue;
        };
        let (rows, cols) = hidden_lines(sheet, lay.area);
        warnings.extend(hidden_lines_warning(&sheet.name, rows, cols));
        // The PDF draws pictures, shapes, charts and sparklines, but not these.
        if !sheet.controls.is_empty() {
            warnings.push(format!(
                "{}: form controls are not in the PDF file.",
                sheet.name
            ));
        }
        if !sheet.slicers.is_empty() {
            warnings.push(format!("{}: slicers are not in the PDF file.", sheet.name));
        }
    }
    if rendered.missing_arabic_font {
        warnings.push(
            "Some Arabic text could not be drawn because no Noto Sans Arabic font was found."
                .to_string(),
        );
    }
    Ok(Exported {
        bytes: rendered.bytes,
        warnings,
        ..Exported::default()
    })
}

// ---------------------------------------------------------------- HTML

/// A 1x1 transparent PNG, as base64.
const PLACEHOLDER_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/// How the placeholder's `<img` element starts in `to_html`'s output.
fn placeholder_prefix() -> String {
    format!("<img src=\"data:image/png;base64,{PLACEHOLDER_B64}\"")
}

/// `to_html` leaves out hidden columns and counts a merge's spans over visible lines only in its
/// fixed layout, which it uses for a sheet that has a picture or a chart. So a sheet without
/// either gets an invisible picture, which [`strip_placeholder`] removes again.
fn with_placeholder(wb: &Workbook, index: usize) -> Workbook {
    let mut copy = wb.clone();
    if let Some(slot) = copy.sheets.get_mut(index) {
        let sheet = Arc::make_mut(slot);
        let cell = sheet.used_range().map(|r| r.start).unwrap_or_default();
        sheet.images.push(Image {
            id: u32::MAX,
            anchor: Anchor {
                cell,
                dx: 0.0,
                dy: 0.0,
                width: 0.0,
                height: 0.0,
                ..Anchor::default()
            },
            data: Arc::new(base64_decode(PLACEHOLDER_B64).unwrap_or_default()),
            mime: "image/png".to_string(),
            alt: String::new(),
        });
    }
    copy
}

/// Removes the placeholder picture's element. Fails when it is not there, so a change in how
/// GridCraft writes pictures cannot leave it in the page.
fn strip_placeholder(body: &str) -> Result<String, String> {
    let prefix = placeholder_prefix();
    let missing =
        || "couldn't prepare the web page: the placeholder picture was not found".to_string();
    let start = body.find(&prefix).ok_or_else(missing)?;
    let end = body[start..].find('>').ok_or_else(missing)? + start + 1;
    let mut out = String::with_capacity(body.len());
    out.push_str(&body[..start]);
    out.push_str(&body[end..]);
    Ok(out)
}

/// What is between `<body>` and `</body>`.
fn body_of(page: &str) -> Result<&str, String> {
    let bad = || "couldn't read GridCraft's web page: no body".to_string();
    let start = page.find("<body>").ok_or_else(bad)? + "<body>".len();
    let end = page.rfind("</body>").ok_or_else(bad)?;
    page.get(start..end).ok_or_else(bad)
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

const STYLE: &str = "\
body{margin:0;font-family:-apple-system,Helvetica,Arial,sans-serif}\
.bar{display:flex;gap:2px;padding:6px 8px 0;background:#f3f3f3;border-bottom:1px solid #d4d4d4;position:sticky;top:0}\
.bar a{padding:4px 12px;border:1px solid #d4d4d4;border-bottom:0;border-radius:4px 4px 0 0;background:#e6e6e6;color:#333;text-decoration:none;font-size:13px}\
.bar a.current{background:#fff;font-weight:600}\
.sheet{display:none}\
.sheet:target{display:block}\
.sheet.default{display:block}\
.sheet:target ~ .sheet.default{display:none}\
.cells{padding:8px}\
.sheet table{border-collapse:collapse;font-family:Calibri,Carlito,Arial,sans-serif;font-size:11pt;table-layout:fixed}\
.sheet td{border:1px solid #d4d4d4;padding:0 4px;white-space:nowrap;overflow:hidden;line-height:1}";

fn html(wb: &Workbook, stem: &str) -> Result<Exported, String> {
    let visible: Vec<usize> = (0..wb.sheets.len())
        .filter(|i| wb.sheet(*i).is_some_and(is_visible))
        .collect();
    if visible.is_empty() {
        return Err("there is no visible sheet to export".to_string());
    }
    // The sheet the person sees, or the first visible one when that is hidden.
    let active = Some(wb.active_sheet())
        .filter(|a| visible.contains(a))
        .or_else(|| visible.first().copied())
        .unwrap_or_default();

    let mut warnings = Vec::new();
    warnings.extend(hidden_sheets_warning(wb));
    let mut bodies = Vec::with_capacity(visible.len());
    for &index in &visible {
        let Some(sheet) = wb.sheet(index) else {
            continue;
        };
        if let Some(used) = sheet.used_range() {
            let (rows, cols) = hidden_lines(sheet, used);
            warnings.extend(hidden_lines_warning(&sheet.name, rows, cols));
        }
        let drawn_by_html = !(sheet.images.is_empty() && sheet.charts.is_empty());
        let copy = if drawn_by_html {
            None
        } else {
            Some(with_placeholder(wb, index))
        };
        let source = copy.as_ref().unwrap_or(wb);
        let page = to_html(source, index).map_err(|e| e.to_string())?;
        let body = body_of(&page)?;
        let body = if drawn_by_html {
            body.to_string()
        } else {
            strip_placeholder(body)?
        };
        for (what, count) in [
            ("shapes and text boxes", sheet.shapes.len()),
            ("sparklines", sheet.sparklines.len()),
            ("form controls", sheet.controls.len()),
            ("slicers", sheet.slicers.len()),
        ] {
            if count > 0 {
                warnings.push(format!("{}: {what} are not in the web page.", sheet.name));
            }
        }
        bodies.push((index, body));
    }

    // The active sheet's section comes last, so `.sheet.default` shows it until a link targets
    // another one. Each section's number is its place among the visible sheets.
    let number = |index: usize| {
        visible
            .iter()
            .position(|v| *v == index)
            .map_or(1, |p| p + 1)
    };
    let mut order: Vec<&(usize, String)> = bodies.iter().filter(|(i, _)| *i != active).collect();
    order.extend(bodies.iter().filter(|(i, _)| *i == active));

    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>{}</title><style>{STYLE}</style></head><body>",
        escape(stem)
    );
    for (index, body) in order {
        let n = number(*index);
        let class = if *index == active {
            "sheet default"
        } else {
            "sheet"
        };
        let _ = write!(out, "<section id=\"sheet-{n}\" class=\"{class}\">");
        if visible.len() > 1 {
            out.push_str("<nav class=\"bar\">");
            for &other in &visible {
                let name = wb.sheet(other).map_or("", |s| s.name.as_str());
                let current = if other == *index {
                    " class=\"current\""
                } else {
                    ""
                };
                let _ = write!(
                    out,
                    "<a href=\"#sheet-{}\"{current}>{}</a>",
                    number(other),
                    escape(name)
                );
            }
            out.push_str("</nav>");
        }
        let _ = write!(out, "<div class=\"cells\">{body}</div></section>");
    }
    out.push_str("</body></html>");
    Ok(Exported {
        bytes: out.into_bytes(),
        warnings,
        ..Exported::default()
    })
}
