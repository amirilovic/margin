//! The producer of a surface extension's tab: asks the editor process over the control channel.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value};

use super::{ErrorKind, ExportError, Producer};
use crate::extensions::agent::DocLink;
use crate::extensions::manifest::ExportFormat;
use crate::extensions::process::{ExportError as ProcessError, ExportFile, Produced};

/// A tab whose editor is a surface extension.
pub struct SurfaceProducer {
    formats: Vec<ExportFormat>,
    link: DocLink,
    document: Option<PathBuf>,
}

impl SurfaceProducer {
    /// `formats` are the manifest's, `link` follows the tab's running editor and `document` is
    /// the tab's file.
    pub fn new(formats: Vec<ExportFormat>, link: DocLink, document: Option<PathBuf>) -> Self {
        Self {
            formats,
            link,
            document,
        }
    }
}

impl SurfaceProducer {
    fn running(
        &self,
        timeout: Duration,
    ) -> Result<
        (
            std::sync::Arc<crate::extensions::process::ExtensionProcess>,
            String,
        ),
        ExportError,
    > {
        // This runs on a thread of its own. An editor that has not started (a tab showing its
        // Preview) is started behind the Preview, and one that is starting is waited for.
        self.link
            .wait_running(timeout.min(crate::extensions::agent::START_WAIT))
            .ok_or_else(not_running)
    }
}

fn not_running() -> ExportError {
    ExportError::new(
        ErrorKind::NotRunning,
        "the editor is not running; restart it from the tab",
    )
}

fn map_error(error: ProcessError, timeout: Duration) -> ExportError {
    match error {
        ProcessError::NotDeclared => ExportError::new(
            ErrorKind::NotSupported,
            "the editor did not declare the export capability",
        ),
        ProcessError::NotRunning => not_running(),
        ProcessError::Timeout => ExportError::new(
            ErrorKind::Timeout,
            format!("the editor sent no news about the export for {timeout:?}"),
        ),
        ProcessError::Failed(message) => ExportError::new(ErrorKind::ExportFailed, message),
    }
}

impl Producer for SurfaceProducer {
    fn formats(&self) -> Vec<ExportFormat> {
        self.formats.clone()
    }

    fn document_path(&self) -> Option<PathBuf> {
        self.document.clone()
    }

    fn produce(
        &self,
        format: &ExportFormat,
        options: &Map<String, Value>,
        timeout: Duration,
    ) -> Result<Produced, ExportError> {
        let (process, doc) = self.running(timeout)?;
        process
            .export(&doc, &format.id, options, timeout)
            .map_err(|error| map_error(error, timeout))
    }

    fn produce_to_file(
        &self,
        format: &ExportFormat,
        options: &Map<String, Value>,
        file: &ExportFile<'_>,
        timeout: Duration,
    ) -> Result<Option<Produced>, ExportError> {
        let (process, doc) = self.running(timeout)?;
        if !process.has_export_file() {
            return Ok(None);
        }
        process
            .export_to_file(&doc, &format.id, options, *file, timeout)
            .map(Some)
            .map_err(|error| map_error(error, timeout))
    }
}
