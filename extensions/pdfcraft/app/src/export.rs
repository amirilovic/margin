//! Exports: PNG of pages, plain text and a flattened PDF.
//!
//! The work is in PdfCraft's own exporter (`pdfcraft_engine::Exporter`) and its flatten edit. This
//! module reads the format id, picks the pages, builds the ZIP and the sentences Margin shows,
//! and runs on the worker thread that `Editor::export_job` returns. It takes a [`Snapshot`]
//! of plain values and never the app, so nothing that is not `Send` crosses threads.

use std::io::{Cursor, Write};
use std::sync::Arc;

use margin_editor::Exported;
use pdfcraft_engine::export::{ExportSource, Exporter, ImageFormat};
use pdfcraft_engine::{Edit, EditError, Session};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Shown when a page export is asked for selected pages and none are selected.
pub const NO_SELECTION: &str = "No pages are selected. Select pages in the Pages sidebar or the page grid, or export the current page or all pages.";

/// Shown when the file's owner forbids copying.
pub const NO_COPYING: &str =
    "The PDF's owner does not allow copying its content, so it cannot be exported.";

/// Shown when no page has a text layer.
pub const NO_TEXT: &str = "This PDF has no text to export. Its pages look like scanned pictures.";

/// Shown when a signed PDF is flattened.
pub const SIGNED: &str = "The PDF is signed. Flattening changes its pages, so viewers will show the signatures as no longer valid.";

/// Which pages a PNG export covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Current,
    Selected,
    All,
}

/// A manifest export id, parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png { scope: Scope, dpi: u32 },
    Text,
    Flattened,
}

impl Format {
    /// The format of manifest export id `id`.
    pub fn parse(id: &str) -> Option<Self> {
        let (base, dpi) = match id.strip_suffix("-300") {
            Some(base) => (base, 300),
            None => (id, 150),
        };
        let scope = match base {
            "png" => Scope::Current,
            "png-selected" => Scope::Selected,
            "png-all" => Scope::All,
            "txt" if dpi == 150 => return Some(Self::Text),
            "flattened" if dpi == 150 => return Some(Self::Flattened),
            _ => return None,
        };
        Some(Self::Png { scope, dpi })
    }
}

/// Everything the worker needs, taken on the editor thread.
pub struct Snapshot {
    /// What the renderer draws: the displayed bytes, for PNG and text.
    pub src: ExportSource,
    /// The 0-based pages a PNG export covers.
    pub pages: Vec<usize>,
    /// The file name without its extension.
    pub stem: String,
    /// The document's working bytes, which a flattened PDF starts from.
    pub bytes: Arc<Vec<u8>>,
    /// The password the document was opened with.
    pub password: Option<String>,
    /// The name Margin gave the file.
    pub name: String,
}

/// The 0-based pages `format` covers in a document of `count` pages, whose current page is
/// `current` and whose selected pages are `selected`.
pub fn pages_for(
    format: Format,
    current: usize,
    selected: &[usize],
    count: usize,
) -> Result<Vec<usize>, String> {
    match format {
        Format::Png {
            scope: Scope::Current,
            ..
        } => Ok(vec![current.min(count.saturating_sub(1))]),
        Format::Png {
            scope: Scope::Selected,
            ..
        } => {
            let mut pages: Vec<usize> = selected.iter().copied().filter(|p| *p < count).collect();
            pages.sort_unstable();
            pages.dedup();
            if pages.is_empty() {
                Err(NO_SELECTION.to_string())
            } else {
                Ok(pages)
            }
        }
        Format::Png {
            scope: Scope::All, ..
        }
        | Format::Text
        | Format::Flattened => Ok((0..count).collect()),
    }
}

/// `pages` (0-based) as people count them, as "2", "2 and 5" or "2, 3 and 5".
pub fn page_list(pages: &[usize]) -> String {
    let numbers: Vec<String> = pages.iter().map(|p| (p + 1).to_string()).collect();
    match numbers.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// The warning for pages without text.
pub fn empty_pages_warning(pages: &[usize]) -> String {
    if pages.len() == 1 {
        format!(
            "Page {} has no text, so it is empty in the export.",
            page_list(pages)
        )
    } else {
        format!(
            "Pages {} have no text, so they are empty in the export.",
            page_list(pages)
        )
    }
}

/// The warning for pages drawn at less than `asked` dpi. `lowered` holds each such page with the
/// resolution it was drawn at.
pub fn lowered_warning(lowered: &[(usize, f64)], asked: u32) -> Option<String> {
    let lowest = lowered.iter().map(|(_, used)| *used).reduce(f64::min)?;
    let pages: Vec<usize> = lowered.iter().map(|(page, _)| *page).collect();
    // Rounded down, so the number is never more than the page was drawn at.
    let used = lowest.floor();
    Some(if pages.len() == 1 {
        format!(
            "Page {} is too large to draw at {asked} dpi, so it was drawn at {used} dpi.",
            page_list(&pages)
        )
    } else {
        format!(
            "Pages {} are too large to draw at {asked} dpi, so they were drawn at {used} dpi or less.",
            page_list(&pages)
        )
    })
}

/// The warning for form fields the flatten left as fields.
pub fn fields_left_warning(count: usize) -> String {
    if count == 1 {
        "A form field was not flattened and can still be edited.".to_string()
    } else {
        format!("{count} form fields were not flattened and can still be edited.")
    }
}

/// `message` as a sentence: it starts with a capital letter and ends with a full stop.
pub fn sentence(message: &str) -> String {
    let message = message.trim();
    let mut chars = message.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Runs the export of `format` on `snapshot`.
pub fn run(format: Format, snapshot: Snapshot) -> Result<Exported, String> {
    match format {
        Format::Png { scope, dpi } => png(scope, dpi, snapshot),
        Format::Text => text(snapshot),
        Format::Flattened => flattened(snapshot),
    }
}

/// Each page of `pages` that the renderer draws below `dpi`, with the dpi it uses, in page order.
fn lowered_pages(ex: &Exporter, pages: &[usize], dpi: u32) -> Vec<(usize, f64)> {
    let asked = f64::from(dpi).clamp(18.0, 1200.0);
    pages
        .iter()
        .map(|p| (*p, ex.dpi_used(*p, asked)))
        .filter(|(_, used)| *used < asked - 0.5)
        .collect()
}

fn png(scope: Scope, dpi: u32, snapshot: Snapshot) -> Result<Exported, String> {
    let Snapshot {
        src, pages, stem, ..
    } = snapshot;
    let mut ex = Exporter::from_source(src);
    let asked = f64::from(dpi);
    let bytes = if scope == Scope::Current {
        let page = *pages.first().ok_or("There is no page to export.")?;
        ex.png(page, asked).map_err(|e| sentence(&e))?
    } else {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        ex.images(&pages, asked, ImageFormat::Png, |page, image| {
            zip.start_file(format!("{stem}_page_{}.png", page + 1), options)
                .map_err(|e| e.to_string())?;
            zip.write_all(&image).map_err(|e| e.to_string())
        })
        .map_err(|e| sentence(&e))?;
        zip.finish()
            .map_err(|e| sentence(&e.to_string()))?
            .into_inner()
    };
    let warnings = lowered_warning(&lowered_pages(&ex, &pages, dpi), dpi)
        .into_iter()
        .collect();
    Ok(Exported {
        bytes,
        warnings,
        ..Exported::default()
    })
}

fn text(snapshot: Snapshot) -> Result<Exported, String> {
    let Snapshot { src, pages, .. } = snapshot;
    let mut ex = Exporter::from_source(src);
    let mut out = String::new();
    let mut empty = Vec::new();
    for (k, page) in pages.iter().enumerate() {
        if k > 0 {
            out.push('\u{c}');
        }
        // A page without a text layer is empty here, and does not stop the pages after it.
        let text = match ex.text(*page) {
            Ok(text) => text,
            Err(e) if e.contains("no text layer") => String::new(),
            Err(e) => return Err(sentence(&e)),
        };
        if text.trim().is_empty() {
            empty.push(*page);
        } else {
            out.push_str(text.trim_end());
            out.push('\n');
        }
    }
    if empty.len() == pages.len() {
        return Err(NO_TEXT.to_string());
    }
    let warnings = if empty.is_empty() {
        Vec::new()
    } else {
        vec![empty_pages_warning(&empty)]
    };
    Ok(Exported {
        bytes: out.into_bytes(),
        warnings,
        ..Exported::default()
    })
}

fn flattened(snapshot: Snapshot) -> Result<Exported, String> {
    let Snapshot {
        bytes,
        password,
        name,
        ..
    } = snapshot;
    let engine = |e: EditError| sentence(&e.to_string());
    let mut session = Session::new();
    let id = session
        .open(name, None, bytes, password.as_deref())
        .map_err(|e| sentence(&e.to_string()))?;
    session
        .apply(
            id,
            Edit::Flatten {
                comments: true,
                fields: true,
            },
        )
        .map_err(engine)?;
    let mut warnings = Vec::new();
    // A field with no stored appearance has nothing to draw into the page, so it stays a field.
    let left = session.get(id).map_or(0, |doc| doc.form.len());
    if left > 0 {
        warnings.push(fields_left_warning(left));
    }
    // A full rewrite would break a signature, so a signed file is saved as an update.
    let out = match session.save_full_bytes(id) {
        Ok(bytes) => bytes,
        Err(EditError::Signed) => {
            warnings.push(SIGNED.to_string());
            session.save_bytes(id).map_err(engine)?
        }
        Err(e) => return Err(engine(e)),
    };
    session.check_save(id, &out).map_err(engine)?;
    Ok(Exported {
        bytes: out.as_ref().clone(),
        warnings,
        ..Exported::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_eight_ids() {
        use Scope::*;
        let ids = [
            (
                "png",
                Format::Png {
                    scope: Current,
                    dpi: 150,
                },
            ),
            (
                "png-300",
                Format::Png {
                    scope: Current,
                    dpi: 300,
                },
            ),
            (
                "png-selected",
                Format::Png {
                    scope: Selected,
                    dpi: 150,
                },
            ),
            (
                "png-selected-300",
                Format::Png {
                    scope: Selected,
                    dpi: 300,
                },
            ),
            (
                "png-all",
                Format::Png {
                    scope: All,
                    dpi: 150,
                },
            ),
            (
                "png-all-300",
                Format::Png {
                    scope: All,
                    dpi: 300,
                },
            ),
            ("txt", Format::Text),
            ("flattened", Format::Flattened),
        ];
        for (id, format) in ids {
            assert_eq!(Format::parse(id), Some(format), "{id}");
        }
        for bad in ["pdf", "txt-300", "flattened-300", "png-all-150", "html", ""] {
            assert_eq!(Format::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn page_lists_read_as_sentences() {
        assert_eq!(page_list(&[1]), "2");
        assert_eq!(page_list(&[1, 4]), "2 and 5");
        assert_eq!(page_list(&[1, 2, 4]), "2, 3 and 5");
        assert_eq!(
            empty_pages_warning(&[1]),
            "Page 2 has no text, so it is empty in the export."
        );
        assert_eq!(
            empty_pages_warning(&[1, 4]),
            "Pages 2 and 5 have no text, so they are empty in the export."
        );
    }

    #[test]
    fn lowered_resolution_names_the_pages_and_rounds_down() {
        assert_eq!(
            lowered_warning(&[(3, 212.9)], 300).as_deref(),
            Some("Page 4 is too large to draw at 300 dpi, so it was drawn at 212 dpi.")
        );
        assert_eq!(
            lowered_warning(&[(3, 250.0), (8, 212.9)], 300).as_deref(),
            Some(
                "Pages 4 and 9 are too large to draw at 300 dpi, so they were drawn at 212 dpi or less."
            )
        );
        assert_eq!(lowered_warning(&[], 300), None);
    }

    #[test]
    fn fields_left_are_counted() {
        assert_eq!(
            fields_left_warning(1),
            "A form field was not flattened and can still be edited."
        );
        assert_eq!(
            fields_left_warning(3),
            "3 form fields were not flattened and can still be edited."
        );
    }

    #[test]
    fn engine_messages_become_sentences() {
        assert_eq!(sentence("page 2: bad stream"), "Page 2: bad stream.");
        assert_eq!(sentence("Already one."), "Already one.");
    }

    #[test]
    fn pages_follow_the_scope() {
        let png = |scope| Format::Png { scope, dpi: 150 };
        assert_eq!(pages_for(png(Scope::Current), 1, &[], 3), Ok(vec![1]));
        assert_eq!(
            pages_for(png(Scope::Selected), 0, &[2, 0, 2, 9], 3),
            Ok(vec![0, 2])
        );
        assert_eq!(
            pages_for(png(Scope::Selected), 0, &[], 3),
            Err(NO_SELECTION.to_string())
        );
        assert_eq!(pages_for(png(Scope::All), 1, &[], 3), Ok(vec![0, 1, 2]));
        assert_eq!(pages_for(Format::Text, 1, &[1], 2), Ok(vec![0, 1]));
    }
}
