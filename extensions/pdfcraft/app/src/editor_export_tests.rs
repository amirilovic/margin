//! PNG, text and flattened PDF exports through `PdfcraftEditor::export` and `export_job`.

use std::io::Read;
use std::sync::Arc;

use margin_editor::{Editor, Exported, FileInfo, MarginFiles};
use pdfcraft_engine::export::Exporter;
use pdfcraft_engine::{Edit, FieldValue, Markup, NewAnnotation, NewField, NoteIcon, Protection};
use pdfcraft_engine::{Session, Shape, Style};

use super::*;

/// A PDF with one page per `(width, height, content stream)`, set in Helvetica.
fn pdf(pages: &[(f64, f64, &str)]) -> Vec<u8> {
    let n = pages.len();
    let mut objs: Vec<Vec<u8>> = vec![b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()];
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    for (i, (w, h, body)) in pages.iter().enumerate() {
        objs.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Contents {} 0 R /Resources << /Font << /F1 3 0 R >> >> >>",
                5 + 2 * i
            )
            .into_bytes(),
        );
        objs.push(format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len()).into_bytes());
    }
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn text_page(text: &str) -> String {
    format!("BT /F1 24 Tf 20 150 Td ({text}) Tj ET")
}

/// A page that draws a shape and no text, like a scanned picture.
const PICTURE: &str = "0.2 0.4 0.8 rg 20 20 100 100 re f";

fn three_pages() -> Vec<u8> {
    pdf(&[
        (200.0, 300.0, &text_page("Page one")),
        (300.0, 200.0, &text_page("Page two")),
        (200.0, 300.0, &text_page("Page three")),
    ])
}

fn editor_with(name: &str, bytes: Vec<u8>) -> PdfcraftEditor {
    let ctx = egui::Context::default();
    let mut editor = PdfcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    let file = FileInfo {
        name: name.into(),
        ..FileInfo::default()
    };
    editor.open(&file, bytes).unwrap();
    editor
}

fn editor(bytes: Vec<u8>) -> PdfcraftEditor {
    editor_with("contract.pdf", bytes)
}

impl PdfcraftEditor {
    fn apply(&self, edit: Edit) {
        let mut app = self.app.borrow_mut();
        let id = app.host_document().unwrap();
        app.session.apply(id, edit).unwrap();
    }

    /// Every save stamps `/ModDate` from the clock, so two saves a second apart differ.
    fn pin_clock(&self) {
        let mut app = self.app.borrow_mut();
        let session = std::mem::replace(&mut app.session, Session::new());
        app.session = session.with_clock(|| 1_700_000_000);
    }

    fn set_current(&self, page: usize) {
        self.app.borrow_mut().views[0].view.current = page;
    }

    fn select(&self, pages: &[usize]) {
        self.app.borrow_mut().views[0].selected.items = pages.to_vec();
    }
}

/// The pixel size in a PNG's header.
fn png_size(bytes: &[u8]) -> (u32, u32) {
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "a PNG");
    let at = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    (at(16), at(20))
}

/// The entries of a ZIP, in order, with their bytes.
fn unzip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            assert_eq!(entry.compression(), zip::CompressionMethod::Stored);
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            (entry.name().unwrap().to_string(), data)
        })
        .collect()
}

/// The reading-order text of every page of `bytes`, as the exporter reads it.
fn page_texts(bytes: Vec<u8>) -> Vec<String> {
    let mut session = Session::new();
    let id = session
        .open("out.pdf", None, Arc::new(bytes), None)
        .unwrap();
    let mut exporter = Exporter::new(session.get(id).unwrap());
    let count = session.get(id).unwrap().info.pages.len();
    (0..count).map(|p| exporter.text(p).unwrap()).collect()
}

/// The expected pixel size of a `width` by `height` point page at `dpi`, give or take a pixel
/// for the renderer's rounding.
fn near(size: (u32, u32), width: f64, height: f64, dpi: f64) -> bool {
    let k = dpi / 72.0;
    (f64::from(size.0) - width * k).abs() <= 1.0 && (f64::from(size.1) - height * k).abs() <= 1.0
}

#[test]
fn the_current_page_is_one_png_at_the_chosen_resolution() {
    let mut editor = editor(three_pages());
    editor.set_current(1);
    // The second page is 300 by 200 points.
    let at150 = editor.export("png").unwrap();
    assert!(
        near(png_size(&at150.bytes), 300.0, 200.0, 150.0),
        "{:?}",
        png_size(&at150.bytes)
    );
    let at300 = editor.export("png-300").unwrap();
    assert!(
        near(png_size(&at300.bytes), 300.0, 200.0, 300.0),
        "{:?}",
        png_size(&at300.bytes)
    );
    assert!(at150.warnings.is_empty() && at300.warnings.is_empty());
    // The first page is the default current page, and it is portrait.
    editor.set_current(0);
    let first = editor.export("png").unwrap();
    assert!(near(png_size(&first.bytes), 200.0, 300.0, 150.0));
}

#[test]
fn selected_pages_are_a_zip_of_pngs_named_by_page() {
    let mut editor = editor_with("My plan.pdf", three_pages());
    editor.select(&[2, 0]);
    let out = editor.export("png-selected").unwrap();
    let entries = unzip(&out.bytes);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["My plan_page_1.png", "My plan_page_3.png"]);
    for (_, data) in &entries {
        assert!(near(png_size(data), 200.0, 300.0, 150.0));
    }
    let at300 = editor.export("png-selected-300").unwrap();
    for (_, data) in unzip(&at300.bytes) {
        assert!(near(png_size(&data), 200.0, 300.0, 300.0));
    }
}

#[test]
fn all_pages_are_one_entry_each_in_page_order() {
    let mut editor = editor(three_pages());
    // The selection does not matter to "all pages".
    editor.select(&[1]);
    let out = editor.export("png-all").unwrap();
    let entries = unzip(&out.bytes);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "contract_page_1.png",
            "contract_page_2.png",
            "contract_page_3.png"
        ]
    );
    assert!(near(png_size(&entries[1].1), 300.0, 200.0, 150.0));
    let at300 = editor.export("png-all-300").unwrap();
    assert_eq!(unzip(&at300.bytes).len(), 3);
}

#[test]
fn selected_pages_without_a_selection_fail_with_the_sentence() {
    let mut editor = editor(three_pages());
    for id in ["png-selected", "png-selected-300"] {
        assert_eq!(editor.export(id).unwrap_err(), crate::export::NO_SELECTION);
    }
    assert!(crate::export::NO_SELECTION.starts_with("No pages are selected."));
}

#[test]
fn a_page_too_large_for_300_dpi_is_drawn_smaller_with_one_warning() {
    // 14400 points wide is 60000 pixels at 300 dpi, past what the renderer draws.
    let big = pdf(&[
        (200.0, 300.0, &text_page("Small")),
        (14400.0, 100.0, &text_page("Wide")),
    ]);
    let mut editor = editor(big);
    editor.set_current(1);
    let out = editor.export("png-300").unwrap();
    let (width, _) = png_size(&out.bytes);
    assert!(width < 60000, "drawn at less than 300 dpi: {width}");
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    let warning = &out.warnings[0];
    assert!(
        warning.starts_with("Page 2 is too large to draw at 300 dpi, so it was drawn at "),
        "{warning}"
    );
    assert!(warning.ends_with(" dpi."), "{warning}");
    // The number names the resolution the picture has.
    let dpi: f64 = warning
        .trim_end_matches(" dpi.")
        .rsplit(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (f64::from(width) / 14400.0 * 72.0 - dpi).abs() < 2.0,
        "{width} px at {dpi} dpi"
    );
    // A small page in the same export has no warning.
    let all = editor.export("png-all-300").unwrap();
    assert_eq!(all.warnings.len(), 1);
    assert!(all.warnings[0].starts_with("Page 2 "));
    let small = editor.export("png-all").unwrap();
    assert!(small.warnings.len() <= 1);
}

#[test]
fn text_reads_top_to_bottom_with_form_feeds_between_pages() {
    // The lower paragraph is drawn first.
    let order = "BT /F1 12 Tf 20 100 Td (Lower paragraph) Tj ET BT /F1 12 Tf 20 250 Td (Upper paragraph) Tj ET";
    let mut editor = editor(pdf(&[
        (200.0, 300.0, order),
        (200.0, 300.0, &text_page("Second page")),
    ]));
    let out = editor.export("txt").unwrap();
    let text = String::from_utf8(out.bytes).unwrap();
    let upper = text.find("Upper paragraph").unwrap();
    let lower = text.find("Lower paragraph").unwrap();
    assert!(upper < lower, "{text:?}");
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert_eq!(pages.len(), 2, "{text:?}");
    assert!(pages[1].contains("Second page"));
    assert!(out.warnings.is_empty());
}

#[test]
fn a_pdf_without_any_text_fails_and_a_page_without_text_warns() {
    let mut scan = editor(pdf(&[(200.0, 300.0, PICTURE), (200.0, 300.0, PICTURE)]));
    assert_eq!(
        scan.export("txt").unwrap_err(),
        "This PDF has no text to export. Its pages look like scanned pictures."
    );

    let mut one = editor(pdf(&[
        (200.0, 300.0, &text_page("First")),
        (200.0, 300.0, PICTURE),
        (200.0, 300.0, &text_page("Third")),
    ]));
    let out = one.export("txt").unwrap();
    assert_eq!(
        out.warnings,
        ["Page 2 has no text, so it is empty in the export."]
    );
    let text = String::from_utf8(out.bytes).unwrap();
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert_eq!(pages.len(), 3);
    assert!(pages[0].contains("First") && pages[1].trim().is_empty() && pages[2].contains("Third"));

    let mut many = editor(pdf(&[
        (200.0, 300.0, &text_page("A")),
        (200.0, 300.0, PICTURE),
        (200.0, 300.0, &text_page("C")),
        (200.0, 300.0, &text_page("D")),
        (200.0, 300.0, PICTURE),
    ]));
    assert_eq!(
        many.export("txt").unwrap().warnings,
        ["Pages 2 and 5 have no text, so they are empty in the export."]
    );
}

/// A tab with a sticky note, a highlight, a text box and filled text and checkbox fields, none
/// of them saved.
fn marked_up() -> PdfcraftEditor {
    let editor = editor(pdf(&[
        (300.0, 300.0, &text_page("Contract terms")),
        (300.0, 300.0, &text_page("Signatures")),
    ]));
    let annotation = |shape, contents: &str| {
        Edit::AddAnnotation(NewAnnotation {
            page: 0,
            shape,
            style: Style {
                color: [1.0, 0.8, 0.0],
                opacity: 1.0,
                width: 1.0,
                ..Style::default()
            },
            contents: contents.into(),
            author: "Reviewer".into(),
        })
    };
    editor.apply(annotation(
        Shape::Note {
            at: [200.0, 280.0],
            icon: NoteIcon::Comment,
        },
        "Sticky words",
    ));
    editor.apply(annotation(
        Shape::TextMarkup {
            kind: Markup::Highlight,
            quads: vec![[20.0, 180.0, 160.0, 180.0, 20.0, 150.0, 160.0, 150.0]],
        },
        "",
    ));
    editor.apply(annotation(
        Shape::TextBox {
            rect: [20.0, 40.0, 220.0, 100.0],
            font_size: 14.0,
        },
        "Boxed words",
    ));
    editor.apply(Edit::AddField {
        page: 0,
        rect: [20.0, 220.0, 220.0, 245.0],
        kind: NewField::Text { multiline: false },
        name: Some("who".into()),
    });
    editor.apply(Edit::AddField {
        page: 0,
        rect: [240.0, 220.0, 262.0, 242.0],
        kind: NewField::CheckBox,
        name: Some("agree".into()),
    });
    editor.apply(Edit::SetFieldValue {
        name: "who".into(),
        value: FieldValue::Text("Ada Lovelace".into()),
    });
    editor.apply(Edit::SetFieldValue {
        name: "agree".into(),
        value: FieldValue::Check(true),
    });
    editor
}

/// What the tab shows of its state, to compare before and after an export.
fn tab_state(editor: &PdfcraftEditor) -> (bool, Option<String>, usize, Option<u64>, Vec<u8>) {
    let app = editor.app.borrow();
    let id = app.host_document().unwrap();
    let doc = app.session.get(id).unwrap();
    (
        editor.is_dirty(),
        doc.can_undo().map(str::to_string),
        doc.info.annotations.len(),
        app.host_generation(),
        app.host_snapshot_bytes().unwrap().as_ref().clone(),
    )
}

#[test]
fn a_flattened_pdf_has_the_comments_and_fields_in_the_page_and_changes_nothing() {
    let mut editor = marked_up();
    editor.pin_clock();
    let before = tab_state(&editor);
    assert!(before.0, "the edits are unsaved");
    assert!(before.2 >= 3);

    let out = editor.export("flattened").unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert!(out.bytes.starts_with(b"%PDF-"));
    // One revision: a full rewrite, not an update appended to the original.
    let eof = out.bytes.windows(5).filter(|w| *w == b"%%EOF").count();
    assert_eq!(eof, 1, "one end-of-file marker");

    let mut session = Session::new();
    let id = session
        .open("flat.pdf", None, Arc::new(out.bytes.clone()), None)
        .unwrap();
    let doc = session.get(id).unwrap();
    assert!(doc.form.is_empty(), "no form fields to fill");
    let left: Vec<&str> = doc
        .info
        .annotations
        .iter()
        .map(|a| a.subtype.as_str())
        .collect();
    assert!(
        left.iter()
            .all(|s| *s != "Widget" && *s != "Text" && *s != "Highlight" && *s != "FreeText"),
        "{left:?}"
    );

    // The field values and the text box are page content now.
    let texts = page_texts(out.bytes.clone());
    assert!(texts[0].contains("Ada Lovelace"), "{:?}", texts[0]);
    assert!(texts[0].contains("Boxed words"), "{:?}", texts[0]);
    assert!(texts[0].contains("Contract terms"));

    // The tab is as it was: not dirtier, not changed, nothing saved.
    assert_eq!(tab_state(&editor), before);
    assert!(editor.sent.is_empty(), "no save was sent");
}

/// The flattened export of `bytes`, opened with `password`.
fn flatten_with(bytes: Arc<Vec<u8>>, password: Option<&str>) -> Result<Exported, String> {
    let mut session = Session::new();
    let id = session
        .open("p.pdf", None, bytes.clone(), password)
        .unwrap();
    let src = session.get(id).unwrap().export_source();
    crate::export::run(
        crate::export::Format::Flattened,
        crate::export::Snapshot {
            src,
            pages: vec![0],
            stem: "p".into(),
            bytes,
            password: password.map(str::to_string),
            name: "p.pdf".into(),
        },
    )
}

fn protected(protection: Protection) -> Arc<Vec<u8>> {
    let mut session = Session::new();
    let id = session
        .open("p.pdf", None, Arc::new(three_pages()), None)
        .unwrap();
    session.apply(id, Edit::Protect(protection)).unwrap();
    session.save_bytes(id).unwrap()
}

#[test]
fn flattening_keeps_the_open_password_of_the_original() {
    let encrypted = protected(Protection {
        open_password: Some("open".into()),
        ..Protection::default()
    });
    let out = flatten_with(encrypted, Some("open")).unwrap();
    let mut again = Session::new();
    assert!(
        again
            .open("o.pdf", None, Arc::new(out.bytes.clone()), None)
            .is_err(),
        "the flattened copy still needs the password"
    );
    assert!(
        again
            .open("o.pdf", None, Arc::new(out.bytes), Some("open"))
            .is_ok()
    );
}

#[test]
fn flattening_passes_the_engines_refusal_on_when_changes_are_not_permitted() {
    let locked = protected(Protection {
        permissions_password: Some("owner".into()),
        changes: pdfcraft_engine::Changes::None,
        ..Protection::default()
    });
    let error = flatten_with(locked, None).unwrap_err();
    assert!(
        error.starts_with("The document's security settings don't allow changes"),
        "{error}"
    );
}

#[test]
fn a_field_with_no_stored_appearance_stays_a_field_and_the_export_says_so() {
    // A text field with a value and no /AP, as some other programs write it.
    let mut objs = vec![
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [6 0 R] /DA (/Helv 12 Tf 0 g) /DR << /Font << /Helv 3 0 R >> >> >> >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 300 300] >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> >> /Annots [6 0 R] >>".to_string(),
    ];
    let body = text_page("Form");
    objs.push(format!(
        "<< /Length {} >>\nstream\n{body}\nendstream",
        body.len()
    ));
    objs.push("<< /Type /Annot /Subtype /Widget /FT /Tx /T (who) /V (Ada) /DA (/Helv 14 Tf 0 g) /Rect [20 200 220 230] /F 4 /P 4 0 R >>".to_string());
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = bytes.len();
    bytes
        .extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        bytes.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    bytes.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    let mut editor = editor(bytes);
    let out = editor.export("flattened").unwrap();
    assert_eq!(
        out.warnings,
        ["A form field was not flattened and can still be edited."]
    );
}

/// A tab on a PDF whose owner forbids copying.
fn no_copying() -> PdfcraftEditor {
    let mut session = Session::new();
    let id = session
        .open("p.pdf", None, Arc::new(three_pages()), None)
        .unwrap();
    session
        .apply(
            id,
            Edit::Protect(Protection {
                permissions_password: Some("owner".into()),
                copy: false,
                ..Protection::default()
            }),
        )
        .unwrap();
    let bytes = session.save_bytes(id).unwrap().as_ref().clone();
    editor(bytes)
}

#[test]
fn a_pdf_that_forbids_copying_is_refused_in_every_format() {
    let mut editor = no_copying();
    editor.select(&[0]);
    for id in [
        "png",
        "png-300",
        "png-selected",
        "png-selected-300",
        "png-all",
        "png-all-300",
        "txt",
        "flattened",
    ] {
        assert_eq!(
            editor.export(id).unwrap_err(),
            "The PDF's owner does not allow copying its content, so it cannot be exported.",
            "{id}"
        );
    }
}

#[test]
fn an_unknown_format_and_a_closed_document_are_refused() {
    let mut editor = editor(three_pages());
    assert_eq!(
        editor.export("html").unwrap_err(),
        "PdfCraft cannot export to html"
    );
    let ctx = egui::Context::default();
    let mut closed = PdfcraftEditor::new(&ctx, MarginFiles::new(ctx.clone()));
    assert!(closed.export("png").unwrap_err().contains("not open"));
}

#[test]
fn the_job_runs_on_another_thread() {
    fn is_send<T: Send>(_: &T) {}
    let mut editor = editor(three_pages());
    let job = editor.export_job("png-all").unwrap().unwrap();
    is_send(&job);
    let out: Exported = std::thread::spawn(job).join().unwrap().unwrap();
    assert_eq!(unzip(&out.bytes).len(), 3);
}
