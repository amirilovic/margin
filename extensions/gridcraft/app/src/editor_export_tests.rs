//! PDF, web page and CSV exports through `GridcraftEditor::export` and `export_job`.

use gridcraft_engine::cmd::print::PrintOptions;
use margin_editor::{Editor, Exported, FileInfo, MarginFiles};
use serde_json::{Value, json};

use super::*;

const EMPTY: &[u8] = include_bytes!("../../templates/empty.xlsx");

/// An editor opened on an empty workbook named `budget.xlsx`, built up through the session's own
/// commands, the way the person's edits are.
struct Fixture {
    editor: GridcraftEditor,
}

impl Fixture {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let mut editor = GridcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
        let file = FileInfo {
            name: "budget.xlsx".into(),
            ..FileInfo::default()
        };
        editor.open(&file, EMPTY.to_vec()).unwrap();
        Self { editor }
    }

    fn run(&self, command: &str, params: Value) -> Value {
        let mut app = self.editor.app.borrow_mut();
        app.session
            .execute(command, params.clone())
            .unwrap_or_else(|e| panic!("{command} {params}: {e}"))
    }

    fn set(&self, sheet: &str, cell: &str, input: &str) {
        self.run(
            "cell.set",
            json!({"sheet": sheet, "cell": cell, "input": input}),
        );
    }

    /// Adds sheets named `names` after the first, which is renamed `first`.
    fn sheets(&self, first: &str, names: &[&str]) {
        self.run("sheet.rename", json!({"sheet": 0, "name": first}));
        for name in names {
            self.run("home.insertSheet", json!({"name": name}));
        }
        self.run("sheet.activate", json!({"sheet": 0}));
    }

    fn export(&mut self, format: &str) -> Exported {
        self.editor.export(format).unwrap()
    }

    fn html(&mut self) -> (String, Vec<String>) {
        let out = self.export("html");
        (String::from_utf8(out.bytes).unwrap(), out.warnings)
    }

    fn workbook(&self) -> Arc<Workbook> {
        self.editor
            .app
            .borrow()
            .session
            .active()
            .unwrap()
            .wb
            .clone()
    }
}

/// `page.html` with the opening and closing of the sheet sections counted.
fn sections(page: &str) -> usize {
    page.matches("<section id=\"sheet-").count()
}

/// The section of sheet `n`, without the sections that follow it.
fn section(page: &str, n: usize) -> &str {
    let start = page
        .find(&format!("<section id=\"sheet-{n}\""))
        .unwrap_or_else(|| panic!("no section {n}"));
    let end = page[start..]
        .find("</section>")
        .map_or(page.len(), |e| start + e);
    &page[start..end]
}

/// PDF bytes without the creation and modification dates.
fn strip_dates(bytes: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        if line.contains("/CreationDate") || line.contains("/ModDate") {
            continue;
        }
        out.push_str(line);
    }
    out.into_bytes()
}

fn pdf_pages(bytes: &[u8]) -> usize {
    String::from_utf8_lossy(bytes)
        .matches("/Type /Page\n")
        .count()
        + String::from_utf8_lossy(bytes)
            .matches("/Type /Page ")
            .count()
        + String::from_utf8_lossy(bytes)
            .matches("/Type/Page/")
            .count()
        + String::from_utf8_lossy(bytes)
            .matches("/Type /Page/")
            .count()
}

// ---------------------------------------------------------------- S1

fn styled() -> Fixture {
    let f = Fixture::new();
    f.sheets("Budget", &["Costs", "Notes"]);
    f.set("Budget", "A1", "Item");
    f.set("Budget", "A2", "Rent");
    f.set("Budget", "B2", "1234");
    f.set("Budget", "B3", "=B2*1");
    f.set("Budget", "C2", "0.12");
    f.set("Budget", "D2", "45000");
    f.run(
        "home.numberFormat",
        json!({"range": "B2:B3", "format": "Currency"}),
    );
    f.run("home.numberFormat", json!({"range": "C2", "format": "0%"}));
    f.run(
        "home.numberFormat",
        json!({"range": "D2", "format": "Short Date"}),
    );
    f.run("home.fillColor", json!({"range": "A1", "color": "#FFCC00"}));
    f.run("home.fontColor", json!({"range": "A1", "color": "#C00000"}));
    f.run("home.mergeCells", json!({"range": "A5:C6"}));
    f.set("Budget", "A5", "Merged");
    f.set("Budget", "A7", "after the merge");
    f.set("Costs", "A1", "Costs sheet");
    f.set("Notes", "A1", "Notes sheet");
    f
}

#[test]
fn the_web_page_has_a_section_and_a_link_per_visible_sheet() {
    let mut f = styled();
    let (page, warnings) = f.html();
    assert_eq!(sections(&page), 3);
    assert!(warnings.is_empty(), "{warnings:?}");
    for n in 1..=3 {
        assert!(page.contains(&format!("href=\"#sheet-{n}\"")));
    }
    // The active sheet is the last section, shown by default; the others need their link.
    assert!(section(&page, 1).contains("class=\"sheet default\""));
    assert!(page.find("id=\"sheet-2\"") < page.find("id=\"sheet-1\""));
    assert!(section(&page, 1).contains("class=\"current\">Budget</a>"));
    assert!(section(&page, 2).contains("class=\"current\">Costs</a>"));
    assert!(page.contains(".sheet:target{display:block}"));
    assert!(page.starts_with("<!doctype html>"));
    assert!(page.contains("<title>budget</title>"));
}

#[test]
fn the_web_page_shows_calculated_formatted_values_colours_and_merges() {
    let mut f = styled();
    let (page, _) = f.html();
    let budget = section(&page, 1);
    assert!(budget.contains(">$1,234.00</td>"), "{budget}");
    assert!(budget.matches("$1,234.00").count() == 2, "formula cell too");
    assert!(budget.contains(">12%</td>"), "{budget}");
    assert!(budget.contains("background:"), "fill colour");
    assert!(budget.to_lowercase().contains("#ffcc00"));
    assert!(budget.to_lowercase().contains("#c00000"));
    assert!(budget.contains("rowspan=\"2\" colspan=\"3\""));
    // The date shows as a date, not the serial number.
    assert!(!budget.contains(">45000<"));
    // The fixed layout's rules, once, scoped to the sheets, and no placeholder picture.
    assert!(page.contains(".sheet td{"));
    assert!(!page.contains("<img"));
    assert!(!page.contains("<script"));
}

#[test]
fn a_one_sheet_workbook_has_no_sheet_bar() {
    let mut f = Fixture::new();
    f.set("Sheet1", "A1", "Only");
    let (page, _) = f.html();
    assert_eq!(sections(&page), 1);
    assert!(!page.contains("<nav"));
}

// ---------------------------------------------------------------- S2

#[test]
fn a_chart_is_drawn_in_the_page_and_in_the_pdf() {
    let mut f = Fixture::new();
    f.sheets("Budget", &["Other"]);
    for (i, v) in [3, 5, 4].iter().enumerate() {
        f.set("Budget", &format!("A{}", i + 1), &v.to_string());
    }
    f.set("Other", "A1", "no chart here");
    let plain_pdf = f.export("pdf").bytes;
    f.run(
        "insert.chart",
        json!({"range": "A1:A3", "type": "column", "at": "C2"}),
    );
    let (page, _) = f.html();
    assert!(section(&page, 1).contains("<svg"));
    assert!(!section(&page, 2).contains("<svg"));
    let charted_pdf = f.export("pdf").bytes;
    assert_ne!(plain_pdf, charted_pdf, "the chart changes the page");
    assert!(charted_pdf.len() > plain_pdf.len());
}

// ---------------------------------------------------------------- S3

#[test]
fn the_pdf_follows_the_print_setup() {
    let mut f = Fixture::new();
    f.sheets("Budget", &["Costs"]);
    f.set("Budget", "A1", "near");
    f.set("Budget", "Z400", "far");
    f.set("Costs", "A1", "other sheet");
    f.run(
        "pageLayout.pageSetup",
        json!({"sheet": 0, "orientation": "landscape", "fitToPage": true, "fitWidth": 1, "fitHeight": 0, "printArea": "A1:H60"}),
    );
    let wb = f.workbook();
    let options = PrintOptions {
        all_sheets: true,
        ..PrintOptions::default()
    };
    let lays = gridcraft_engine::cmd::print::layouts(&wb, &options);
    let expected: usize = lays.iter().map(|l| l.pages.len()).sum();
    let out = f.export("pdf");
    assert_eq!(pdf_pages(&out.bytes), expected);
    let first = lays.first().unwrap();
    assert!(first.page_w > first.page_h, "landscape");
    let media = format!("/MediaBox [0 0 {} {}]", first.page_w, first.page_h);
    let text = String::from_utf8_lossy(&out.bytes).into_owned();
    assert!(
        text.contains(&media) || text.contains(&media.replace(' ', "")),
        "{media}"
    );
    // The far cell is outside the print area; without the area the page count grows.
    f.run("pageLayout.pageSetup", json!({"sheet": 0, "printArea": ""}));
    let all = f.export("pdf");
    assert_ne!(pdf_pages(&all.bytes), expected);
}

// ---------------------------------------------------------------- S4

#[test]
fn the_csv_is_the_active_sheet_and_says_what_was_left_out() {
    let mut f = Fixture::new();
    f.sheets("Budget", &["Costs", "Notes"]);
    f.set("Budget", "A1", "budget-cell");
    f.set("Costs", "A1", "costs-cell");
    f.set("Notes", "A1", "notes-cell");
    let out = f.export("csv");
    let text = String::from_utf8(out.bytes).unwrap();
    assert!(text.contains("budget-cell"));
    assert!(!text.contains("costs-cell") && !text.contains("notes-cell"));
    assert_eq!(
        out.warnings,
        vec![
            "Only the sheet Budget is in the CSV file. The workbook's 2 other sheets were left out."
        ]
    );
    // Switching sheets the way the person does.
    f.run("sheet.activate", json!({"sheet": 1}));
    let out = f.export("csv");
    let text = String::from_utf8(out.bytes).unwrap();
    assert!(text.contains("costs-cell") && !text.contains("budget-cell"));
    assert!(out.warnings[0].starts_with("Only the sheet Costs is in the CSV file."));
}

#[test]
fn a_one_sheet_csv_has_no_warning_and_two_sheets_say_other_sheet() {
    let mut f = Fixture::new();
    f.set("Sheet1", "A1", "x");
    assert!(f.export("csv").warnings.is_empty());
    f.run("home.insertSheet", json!({"name": "Two"}));
    f.run("sheet.activate", json!({"sheet": 0}));
    assert_eq!(
        f.export("csv").warnings,
        vec!["Only the sheet Sheet1 is in the CSV file. The workbook's other sheet was left out."]
    );
}

// ---------------------------------------------------------------- S5

fn with_hidden() -> Fixture {
    let f = Fixture::new();
    f.sheets("Budget", &["Notes", "Plain"]);
    f.set("Budget", "A1", "shown-top");
    f.set("Budget", "A2", "shown-two");
    f.set("Budget", "A3", "HIDDENROWTEXT");
    f.set("Budget", "B1", "HIDDENCOLTEXT");
    f.set("Budget", "C1", "shown-c");
    f.set("Budget", "C5", "shown-end");
    f.set("Notes", "A1", "HIDDENSHEETTEXT");
    f.set("Plain", "A1", "plain-top");
    f.set("Plain", "A2", "PLAINHIDDENROW");
    f.set("Plain", "A3", "plain-three");
    f.set("Plain", "C1", "plain-c");
    f.set("Plain", "C2", "PLAINHIDDENROW2");
    // A merged cell that spans the hidden row 3.
    f.run("home.mergeCells", json!({"range": "D2:D4"}));
    f.set("Budget", "D2", "shown-merge");
    f.run("home.hideRows", json!({"sheet": 0, "rows": "3:3"}));
    f.run("home.hideColumns", json!({"sheet": 0, "cols": "B:B"}));
    f.run("home.hideRows", json!({"sheet": 2, "rows": "2:2"}));
    f.run("sheet.hide", json!({"sheet": 1}));
    f
}

const HIDDEN: [&str; 4] = [
    "HIDDENROWTEXT",
    "HIDDENCOLTEXT",
    "HIDDENSHEETTEXT",
    "PLAINHIDDENROW",
];

#[test]
fn hidden_sheets_rows_and_columns_are_not_in_the_web_page() {
    let mut f = with_hidden();
    let (page, warnings) = f.html();
    for text in HIDDEN {
        assert!(!page.contains(text), "{text} leaked");
    }
    assert!(page.contains("shown-top") && page.contains("plain-three"));
    assert!(!page.contains("Notes"), "no link to the hidden sheet");
    assert_eq!(sections(&page), 2);
    assert!(warnings.contains(&"The hidden sheet Notes was left out.".to_string()));
    assert!(
        warnings.contains(&"Budget: 1 hidden row and 1 hidden column were left out.".to_string()),
        "{warnings:?}"
    );
    assert!(warnings.contains(&"Plain: 1 hidden row was left out.".to_string()));
    // The merge over the hidden row spans the two visible rows.
    assert!(section(&page, 1).contains("rowspan=\"2\""));
}

#[test]
fn hidden_content_does_not_reach_the_pdf() {
    let mut f = with_hidden();
    let out = f.export("pdf");
    assert!(
        out.warnings
            .contains(&"The hidden sheet Notes was left out.".to_string())
    );
    assert!(
        out.warnings
            .contains(&"Budget: 1 hidden row and 1 hidden column were left out.".to_string()),
        "{:?}",
        out.warnings
    );
    // The text is shaped glyphs, so compare with the same workbook where it is empty.
    let with = strip_dates(&out.bytes);
    for cell in [
        ("Budget", "A3"),
        ("Budget", "B1"),
        ("Notes", "A1"),
        ("Plain", "A2"),
    ] {
        f.set(cell.0, cell.1, "");
    }
    f.set("Plain", "C2", "");
    let without = strip_dates(&f.export("pdf").bytes);
    assert_eq!(with, without, "hidden text changed the PDF");
    // The hidden sheet adds no page.
    let wb = f.workbook();
    let lays = gridcraft_engine::cmd::print::layouts(
        &wb,
        &PrintOptions {
            all_sheets: true,
            ..PrintOptions::default()
        },
    );
    assert!(lays.iter().all(|l| l.sheet != 1));
}

#[test]
fn an_active_hidden_sheet_is_still_left_out() {
    let mut f = Fixture::new();
    f.sheets("Budget", &["Secret"]);
    f.set("Budget", "A1", "open");
    f.set("Secret", "A1", "SECRETTEXT");
    f.run("sheet.hide", json!({"sheet": 1}));
    {
        let app = f.editor.app.borrow();
        app.session.active().unwrap().wb.set_active_sheet(1);
    }
    let (page, _) = f.html();
    assert!(!page.contains("SECRETTEXT"));
    assert!(page.contains("open"));
}

// ---------------------------------------------------------------- S6

#[test]
fn exporting_keeps_the_edits_and_leaves_the_tab_as_it_was() {
    let mut f = Fixture::new();
    f.set("Sheet1", "A1", "unsaved-edit");
    assert!(f.editor.is_dirty());
    let undo = |f: &Fixture| f.editor.app.borrow().session.active().unwrap().undo.len();
    let before = undo(&f);
    assert!(before > 0);
    for format in ["pdf", "html", "csv"] {
        let out = f.export(format);
        if format != "pdf" {
            assert!(
                String::from_utf8(out.bytes)
                    .unwrap()
                    .contains("unsaved-edit"),
                "{format}"
            );
        }
        assert!(f.editor.is_dirty(), "{format}");
        assert!(!f.editor.take_save_request(), "{format}");
        assert_eq!(undo(&f), before, "{format}");
    }
}

// ---------------------------------------------------------------- S7

#[test]
fn cell_text_is_escaped_in_the_web_page() {
    let mut f = Fixture::new();
    f.set("Sheet1", "A1", "<script>alert(1)</script>");
    f.set("Sheet1", "A2", "<img src=x onerror=alert(1)>");
    let (page, _) = f.html();
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(page.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(!page.contains("<script"));
    assert!(!page.contains("<img"));
    // No tag carries an event attribute or a web address.
    let mut rest = page.as_str();
    while let Some(open) = rest.find('<') {
        let close = rest[open..].find('>').map_or(rest.len(), |c| open + c);
        let tag = &rest[open..close];
        assert!(!tag.contains(" on"), "{tag}");
        assert!(!tag.contains("http:") && !tag.contains("https:"), "{tag}");
        rest = &rest[close..];
    }
}

#[test]
fn sheet_names_are_escaped_in_the_sheet_bar() {
    let f = Fixture::new();
    f.run("sheet.rename", json!({"sheet": 0, "name": "A&B"}));
    f.run("home.insertSheet", json!({"name": "Two"}));
    let mut f = f;
    let (page, _) = f.html();
    assert!(page.contains(">A&amp;B</a>"));
}

// ---------------------------------------------------------------- S9

#[test]
fn a_workbook_that_did_not_open_does_not_export() {
    let ctx = egui::Context::default();
    let mut editor = GridcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: "bad.xlsx".into(),
        ..FileInfo::default()
    };
    assert!(
        editor
            .open(&file, b"PK\x03\x04 not a workbook".to_vec())
            .is_err()
    );
    for format in ["pdf", "html", "csv"] {
        assert!(editor.export(format).is_err(), "{format}");
    }
    assert!(editor.export("docx").is_err());
}

#[test]
fn the_export_can_run_on_another_thread() {
    let mut f = Fixture::new();
    f.set("Sheet1", "A1", "threaded");
    let job = f.editor.export_job("html").unwrap().unwrap();
    let out = std::thread::spawn(job).join().unwrap().unwrap();
    assert!(String::from_utf8(out.bytes).unwrap().contains("threaded"));
}
