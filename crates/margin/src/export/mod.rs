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

use serde_json::{Map, Value};

use crate::extensions::manifest::{ExportFormat, ExportOption, ExportOptionKind};
use crate::extensions::process::{ExportFile, Produced};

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
    /// the editor answers or `timeout` passes. Changes nothing in the document. `options` is the
    /// checked map from [`resolve_options`]: every option of the format, defaults filled in, and
    /// empty for a format without options.
    fn produce(
        &self,
        format: &ExportFormat,
        options: &Map<String, Value>,
        timeout: Duration,
    ) -> Result<Produced, ExportError>;

    /// Like [`Self::produce`], for an editor that writes the export into `file.temp` itself and
    /// answers [`Produced::written`]. `Ok(None)` means the tab's editor does not do that, and
    /// nothing was started: the service then calls [`Self::produce`]. `timeout` is the longest
    /// wait with no progress from the editor. On a timeout the editor is told to stop.
    fn produce_to_file(
        &self,
        _format: &ExportFormat,
        _options: &Map<String, Value>,
        _file: &ExportFile<'_>,
        _timeout: Duration,
    ) -> Result<Option<Produced>, ExportError> {
        Ok(None)
    }
}

/// Exports the tab's document in the format `format` (an id from [`Producer::formats`]) to
/// `target`. With `overwrite` false an existing target is an error and is never touched. A failure
/// leaves no file behind, and an existing target keeps its bytes.
pub fn export(
    producer: &dyn Producer,
    format: &str,
    options: &Map<String, Value>,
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
    let options = resolve_options(chosen, options)?;
    write::check_target(target, producer.document_path().as_deref(), overwrite)?;
    // A temporary file the editor writes into, if it can. The guard removes it on every return
    // below that does not move it to the target.
    let temp = write::temp_for(target)?;
    let target_info = ExportFile {
        temp: &temp,
        target,
    };
    let produced = match producer.produce_to_file(chosen, &options, &target_info, timeout)? {
        Some(produced) => produced,
        None => producer.produce(chosen, &options, timeout)?,
    };
    let Produced {
        bytes,
        warnings,
        script_hashes,
        written,
    } = produced;
    if written {
        let bytes = if page::is_page_media_type(&chosen.media_type) {
            // A page needs its policy first in the head, so it is read back and written anew.
            let page = std::fs::read(&temp).map_err(|error| {
                ExportError::new(
                    ErrorKind::ExportFailed,
                    format!("couldn't read the editor's file: {error}"),
                )
            })?;
            let page = page::apply_policy(&page, &script_hashes)
                .map_err(|message| ExportError::new(ErrorKind::ExportFailed, message))?;
            write::write_file(target, &page, overwrite)?;
            page.len() as u64
        } else {
            write::finish_file(temp, target, overwrite)?
        };
        return Ok(Exported {
            path: target.to_path_buf(),
            format: chosen.id.clone(),
            bytes: usize::try_from(bytes).unwrap_or(usize::MAX),
            warnings,
        });
    }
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

/// Checks the options a caller gave for `format` and returns the map to export with: every
/// declared option, a given value first and the default otherwise. A string that parses as the
/// option's type is accepted, because the CLI sends strings. An unknown id or a wrong value is
/// `NotSupported`, and the message lists the format's options.
pub fn resolve_options(
    format: &ExportFormat,
    given: &Map<String, Value>,
) -> Result<Map<String, Value>, ExportError> {
    let refuse = |why: String| {
        ExportError::new(
            ErrorKind::NotSupported,
            format!("{why}; {}", describe_options(format)),
        )
    };
    for id in given.keys() {
        if !format.options.iter().any(|o| &o.id == id) {
            return Err(refuse(format!(
                "the format {:?} has no option {id:?}",
                format.id
            )));
        }
    }
    let mut resolved = Map::new();
    for option in &format.options {
        let value = match given.get(&option.id) {
            Some(value) => check_option_value(&option.kind, value)
                .map_err(|why| refuse(format!("option {:?}: {why}", option.id)))?,
            None => option.default.clone(),
        };
        resolved.insert(option.id.clone(), value);
    }
    Ok(resolved)
}

/// One sentence on the options of `format`, for an error message.
fn describe_options(format: &ExportFormat) -> String {
    if format.options.is_empty() {
        return format!("the format {:?} takes no options", format.id);
    }
    let list: Vec<String> = format.options.iter().map(describe_option).collect();
    format!("the options of {:?} are {}", format.id, list.join(", "))
}

fn describe_option(option: &ExportOption) -> String {
    let limits = match &option.kind {
        ExportOptionKind::Boolean => String::new(),
        ExportOptionKind::Integer { min, max } => {
            range(min.map(|n| n.to_string()), max.map(|n| n.to_string()))
        }
        ExportOptionKind::Number { min, max } => {
            range(min.map(|n| n.to_string()), max.map(|n| n.to_string()))
        }
        ExportOptionKind::Choice { choices } => format!(" ({})", choices.join("|")),
    };
    format!("{} ({}{limits})", option.id, option.kind.name())
}

fn range(min: Option<String>, max: Option<String>) -> String {
    match (min, max) {
        (None, None) => String::new(),
        (Some(min), None) => format!(" from {min}"),
        (None, Some(max)) => format!(" up to {max}"),
        (Some(min), Some(max)) => format!(" from {min} to {max}"),
    }
}

/// Checks `value` against the option's type and limits and returns it in its own type. A string
/// that parses as the type is converted.
pub fn check_option_value(kind: &ExportOptionKind, value: &Value) -> Result<Value, String> {
    match kind {
        ExportOptionKind::Boolean => match value {
            Value::Bool(b) => Ok(Value::Bool(*b)),
            Value::String(s) if s == "true" => Ok(Value::Bool(true)),
            Value::String(s) if s == "false" => Ok(Value::Bool(false)),
            _ => Err("expected true or false".into()),
        },
        ExportOptionKind::Integer { min, max } => {
            let number = match value {
                Value::Number(n) => n.as_i64().or_else(|| {
                    n.as_f64()
                        .filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15)
                        .map(|f| f as i64)
                }),
                Value::String(s) => s.trim().parse::<i64>().ok(),
                _ => None,
            }
            .ok_or("expected a whole number")?;
            if min.is_some_and(|m| number < m) || max.is_some_and(|m| number > m) {
                return Err(format!(
                    "{number} is outside the allowed range{}",
                    range(min.map(|n| n.to_string()), max.map(|n| n.to_string()))
                ));
            }
            Ok(Value::from(number))
        }
        ExportOptionKind::Number { min, max } => {
            let number = match value {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            }
            .filter(|n| n.is_finite())
            .ok_or("expected a number")?;
            if min.is_some_and(|m| number < m) || max.is_some_and(|m| number > m) {
                return Err(format!(
                    "{number} is outside the allowed range{}",
                    range(min.map(|n| n.to_string()), max.map(|n| n.to_string()))
                ));
            }
            serde_json::Number::from_f64(number)
                .map(Value::Number)
                .ok_or_else(|| "expected a number".to_string())
        }
        ExportOptionKind::Choice { choices } => match value {
            Value::String(s) if choices.contains(s) => Ok(Value::String(s.clone())),
            _ => Err(format!("expected one of {}", choices.join(", "))),
        },
    }
}
