//! The export service: one code path that turns a tab's editor into a file, for the File menu,
//! the chat tools and the CLI. No GPUI, so any thread may run it. Call [`export`] off the GPUI
//! thread, because it waits for the editor.
//!
//! The service holds no list of formats. The tab's [`Producer`] says what it can export (from
//! the manifest) and makes the bytes. The service checks the target, applies the page rule
//! ([`page`]) and writes the file ([`write`]).

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::extensions::manifest::ExportFormat;
use crate::extensions::process::Produced;

pub mod agent;
pub mod page;
pub mod print;
pub mod surface;
pub mod text;
pub mod write;

#[cfg(test)]
mod tests;

/// The test exporter, which the tests of the text producer and its entry points share with the
/// integration tests.
#[cfg(test)]
#[path = "../../tests/support/exporter.rs"]
pub(crate) mod test_exporter;

/// How long an export may take, unless the caller says otherwise.
pub const EXPORT_TIMEOUT: Duration = Duration::from_secs(300);

/// What went wrong, as a stable kind that the entry points map to their own codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// No such format, or the editor declares none.
    NotSupported,
    /// The target exists and `overwrite` is false.
    FileExists,
    /// The target is the document's own file, or its folder does not exist.
    BadPath,
    /// The editor answered an error, or its answer could not be written.
    ExportFailed,
    /// The editor did not answer in time.
    Timeout,
    /// The editor process is not running.
    NotRunning,
}

impl ErrorKind {
    /// The code the CLI and the chat tool report.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotSupported => "not_supported",
            Self::FileExists => "file_exists",
            Self::BadPath => "bad_path",
            Self::ExportFailed => "export_failed",
            Self::Timeout => "timeout",
            Self::NotRunning => "not_running",
        }
    }
}

/// An export that produced no file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportError {
    pub kind: ErrorKind,
    /// A sentence for the person.
    pub message: String,
}

impl ExportError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExportError {}

/// A finished export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    /// The file that was written.
    pub path: PathBuf,
    /// The format id.
    pub format: String,
    /// The size of the file in bytes.
    pub bytes: usize,
    /// Sentences for the person, one per thing that could not be exported faithfully, exactly as
    /// the editor gave them.
    pub warnings: Vec<String>,
}

/// What a tab can export, and the way to make the bytes.
pub trait Producer {
    /// The formats the tab's editor declares, in manifest order. Empty when it declares none.
    fn formats(&self) -> Vec<ExportFormat>;

    /// The file the tab shows, or `None` for an untitled document.
    fn document_path(&self) -> Option<PathBuf>;

    /// The document as it is now, unsaved changes included, in the format `format`. Blocks until
    /// the editor answers or `timeout` passes. Changes nothing in the document.
    fn produce(&self, format: &ExportFormat, timeout: Duration) -> Result<Produced, ExportError>;
}

/// Exports the tab's document in the format `format` (an id from [`Producer::formats`]) to
/// `target`. With `overwrite` false an existing target is an error and is never touched. A failure
/// leaves no file behind, and an existing target keeps its bytes.
pub fn export(
    producer: &dyn Producer,
    format: &str,
    target: &Path,
    overwrite: bool,
    timeout: Duration,
) -> Result<Exported, ExportError> {
    let formats = producer.formats();
    let Some(chosen) = formats.iter().find(|f| f.id == format) else {
        let message = if formats.is_empty() {
            "this document's editor does not export to any format".to_string()
        } else {
            let known: Vec<&str> = formats.iter().map(|f| f.id.as_str()).collect();
            format!(
                "no export format {format:?}; the formats are {}",
                known.join(", ")
            )
        };
        return Err(ExportError::new(ErrorKind::NotSupported, message));
    };
    write::check_target(target, producer.document_path().as_deref(), overwrite)?;
    let produced = producer.produce(chosen, timeout)?;
    let Produced {
        bytes,
        warnings,
        script_hashes,
    } = produced;
    let bytes = if page::is_page_media_type(&chosen.media_type) {
        page::apply_policy(&bytes, &script_hashes)
            .map_err(|message| ExportError::new(ErrorKind::ExportFailed, message))?
    } else {
        bytes
    };
    write::write_file(target, &bytes, overwrite)?;
    Ok(Exported {
        path: target.to_path_buf(),
        format: chosen.id.clone(),
        bytes: bytes.len(),
        warnings,
    })
}
