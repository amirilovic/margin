//! The producer of a text tab whose extension has an exporter module: runs the module on the
//! core's text, unsaved changes included. The module is a component, so the tab needs no running
//! editor, and the export reads and changes nothing in the document.
//!
//! The module's store is made on the thread that calls [`Producer::produce`], never on the GPUI
//! thread, so the caller is on a background thread as for every export.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{ErrorKind, ExportError, Producer};
use crate::component::exporter::{ExportFailure, Exporter, HostState, Output, Request};
use crate::component::imports::Imports;
use crate::extensions::manifest::{ExportFormat, FileEditor};
use crate::extensions::process::Produced;

/// The permission that lets an exporter module read the files a document refers to.
pub const READ_PERMISSION: &str = "files.read-sibling";

/// The document's text at the moment an export reads it. It runs on the export thread.
pub type TextSource = Arc<dyn Fn() -> String + Send + Sync>;

/// The light and the dark theme as the JSON an exporter module gets: `{ mode, vars, sizes,
/// syntax }`, with the person's accent and text size. `syntax` maps each highlight capture name
/// to the `#rrggbb` colour Margin's highlight theme gives it in that appearance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Themes {
    pub light: String,
    pub dark: String,
}

impl Themes {
    /// The themes from the settings now. Needs the GPUI thread, so a caller on another thread
    /// takes them first.
    pub fn current(cx: &gpui::App) -> Self {
        use crate::theme::{Appearance, tokens_for};
        let json = |appearance| {
            let tokens = tokens_for(appearance, cx);
            let mut theme = crate::webext::bridge::theme_vars(&tokens);
            theme["sizes"] = json!({
                "prose": tokens.prose_size.as_f32(),
                "code": tokens.code_size.as_f32(),
            });
            theme["syntax"] = crate::theme::syntax_colors(&crate::theme::highlight_theme(&tokens));
            theme.to_string()
        };
        Self {
            light: json(Appearance::Light),
            dark: json(Appearance::Dark),
        }
    }
}

/// A text tab of a component or web extension that has an exporter module.
pub struct TextProducer {
    formats: Vec<ExportFormat>,
    document: Option<PathBuf>,
    name: String,
    text: TextSource,
    themes: Themes,
    exporter: Arc<Exporter>,
    may_read: bool,
    imports: Option<Arc<Imports>>,
}

impl TextProducer {
    /// The producer for a tab of `editor`, or `None` when the editor exports nothing, has no
    /// exporter module or the component runtime did not start. `document` is the tab's file,
    /// `None` for an untitled tab, and `name` is the tab's name. `text` gives the document's text
    /// when the export starts. `imports` is what `figure` and `highlight` use, taken on the
    /// GPUI thread with [`Imports::current`]. Without it both answer as if nothing is available.
    pub fn for_editor(
        editor: &FileEditor,
        document: Option<PathBuf>,
        name: String,
        text: TextSource,
        themes: Themes,
        imports: Option<Arc<Imports>>,
    ) -> Option<Self> {
        let spec = editor.exporter.as_ref()?;
        if editor.exports.is_empty() {
            return None;
        }
        let runtime = crate::component::shared()?;
        let version = editor
            .folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let exporter = Exporter::shared(
            &runtime,
            &editor.extension,
            &version,
            spec.module.clone(),
            spec.memory_mb,
        );
        Some(Self {
            formats: editor.exports.clone(),
            document,
            name,
            text,
            themes,
            exporter,
            may_read: editor.permissions.iter().any(|p| p == READ_PERMISSION),
            imports,
        })
    }
}

impl Producer for TextProducer {
    fn formats(&self) -> Vec<ExportFormat> {
        self.formats.clone()
    }

    fn document_path(&self) -> Option<PathBuf> {
        self.document.clone()
    }

    /// The exporter modules take no options yet. [`super::resolve_options`] has already refused
    /// any option for a format that declares none.
    fn produce(
        &self,
        format: &ExportFormat,
        _options: &Map<String, Value>,
        timeout: Duration,
    ) -> Result<Produced, ExportError> {
        let request = Request {
            format: format.id.clone(),
            text: (self.text)(),
            name: self.name.clone(),
            light: self.themes.light.clone(),
            dark: self.themes.dark.clone(),
        };
        let host = HostState::new(
            self.document
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_path_buf),
            self.may_read,
            self.imports.clone(),
        );
        match self.exporter.export(&request, host, timeout) {
            Ok(Output::File {
                bytes,
                warnings,
                script_hashes,
            }) => Ok(Produced {
                bytes,
                warnings,
                script_hashes,
                written: false,
            }),
            Ok(Output::Print { markup, warnings }) => {
                if !super::print::is_pdf_media_type(&format.media_type) {
                    return Err(ExportError::new(
                        ErrorKind::ExportFailed,
                        format!(
                            "the exporter answered a page to print for the format {:?}, whose media type {:?} is not application/pdf",
                            format.id, format.media_type
                        ),
                    ));
                }
                let bytes = super::print::print_page(&markup, timeout)?;
                Ok(Produced {
                    bytes,
                    warnings,
                    script_hashes: Vec::new(),
                    written: false,
                })
            }
            Err(ExportFailure::Guest(message)) => {
                Err(ExportError::new(ErrorKind::ExportFailed, message))
            }
            Err(ExportFailure::TimedOut(_)) => Err(ExportError::new(
                ErrorKind::Timeout,
                format!("the exporter did not finish within {timeout:?}"),
            )),
            Err(ExportFailure::Failed(message)) => {
                Err(ExportError::new(ErrorKind::ExportFailed, message))
            }
        }
    }
}
