//! The exporter module of a component or web extension (`exporter` world): a WebAssembly
//! component, apart from the editor, that turns the core's text into a file. The core loads it
//! on the export thread and gives each export a store of its own, so an export that traps, runs
//! out of memory or hangs costs that export only.
//!
//! The module asks the core for what it cannot do alone through the `host` interface: `read`
//! (a file the document refers to), `figure` and `highlight`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use wasmtime::component::{Component, HasSelf};

use super::imports::{Capture, Highlighters, Imports};
use super::runtime::{Ctx, GuestError, Runtime, ticks};

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "exporter",
    });
}

use bindings::Exporter as Instance;
use bindings::exports::margin::ext::document_export as wit;

/// The most `read` gives for one file.
pub const MAX_READ_BYTES: u64 = 50 * 1024 * 1024;

/// What an exporter module asked of the core to make, and the core answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// A format id of the editor's `exports`.
    pub format: String,
    pub text: String,
    /// The document's file name, or the name of an untitled tab.
    pub name: String,
    /// The light and dark theme, as JSON.
    pub light: String,
    pub dark: String,
}

/// What an export gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// A finished file.
    File {
        bytes: Vec<u8>,
        warnings: Vec<String>,
        script_hashes: Vec<String>,
    },
    /// A page for the core to print.
    Print {
        markup: String,
        warnings: Vec<String>,
    },
}

/// Why an export gave no output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportFailure {
    /// The module returned an error: its sentence.
    Guest(String),
    /// The module did not finish within the deadline and was stopped.
    TimedOut(Duration),
    /// The module did not load, trapped or ran out of memory.
    Failed(String),
}

/// What the module's calls into the core may do: the document's place, the extension's
/// permission and the core's figure and highlighting. One per export.
#[derive(Default)]
pub struct HostState {
    /// The document's folder, or `None` for an untitled document.
    pub folder: Option<PathBuf>,
    /// The manifest lists `files.read-sibling`.
    pub may_read: bool,
    /// What `figure` and `highlight` use. Without it both answer as if nothing is available.
    pub imports: Option<Arc<Imports>>,
    highlighters: Highlighters,
}

impl HostState {
    pub fn new(folder: Option<PathBuf>, may_read: bool, imports: Option<Arc<Imports>>) -> Self {
        Self {
            folder,
            may_read,
            imports,
            highlighters: Highlighters::default(),
        }
    }

    /// The SVG of a diagram for the module's `figure` call, or the sentence that says why not.
    pub fn figure(&self, lang: &str, source: &str, dark: bool) -> Result<String, String> {
        match &self.imports {
            Some(imports) => imports.figure(lang, source, dark),
            None => Err("this export has no figure modules to draw with".into()),
        }
    }

    /// The captures of `code` for the module's `highlight` call.
    pub fn highlight(&mut self, lang: &str, code: &str) -> Option<Vec<Capture>> {
        self.imports
            .as_ref()?
            .highlight(&mut self.highlighters, lang, code)
    }

    /// The bytes of `path` for the module, or the sentence that says why not.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        if !self.may_read {
            return Err(
                "this extension does not have the files.read-sibling permission, so it cannot read \
                 files"
                    .into(),
            );
        }
        let path = path.trim();
        if path.is_empty() {
            return Err("a file name is needed to read a file".into());
        }
        let local = path.strip_prefix("file://").unwrap_or(path);
        if local.contains("://") {
            return Err(format!("{path} is a web address; only files can be read"));
        }
        let local = Path::new(local);
        let full = if local.is_absolute() {
            local.to_path_buf()
        } else if let Some(folder) = &self.folder {
            folder.join(local)
        } else {
            return Err(format!(
                "{path} is relative to the document's folder, and the document is untitled and \
                 has none; use an absolute path"
            ));
        };
        let meta = std::fs::metadata(&full).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => format!("{path} does not exist"),
            _ => format!("cannot read {path}: {e}"),
        })?;
        if !meta.is_file() {
            return Err(format!("{path} is not a file"));
        }
        if meta.len() > MAX_READ_BYTES {
            return Err(format!(
                "{path} is larger than {} MB",
                MAX_READ_BYTES / (1024 * 1024)
            ));
        }
        std::fs::read(&full).map_err(|e| format!("cannot read {path}: {e}"))
    }
}

/// An exporter module of one extension version.
pub struct Exporter {
    runtime: Arc<Runtime>,
    id: String,
    version: String,
    module: PathBuf,
    memory_mb: Option<u32>,
    component: OnceLock<Result<Component, String>>,
}

impl Exporter {
    pub fn new(
        runtime: Arc<Runtime>,
        id: String,
        version: String,
        module: PathBuf,
        memory_mb: Option<u32>,
    ) -> Self {
        Self {
            runtime,
            id,
            version,
            module,
            memory_mb,
            component: OnceLock::new(),
        }
    }

    /// The exporter of this extension version and module, shared by every tab and every export:
    /// the module compiles once. `memory_mb` is the manifest's `exporter.memoryMb`.
    pub fn shared(
        runtime: &Arc<Runtime>,
        id: &str,
        version: &str,
        module: PathBuf,
        memory_mb: Option<u32>,
    ) -> Arc<Self> {
        type Key = (String, String, PathBuf);
        static EXPORTERS: OnceLock<Mutex<HashMap<Key, Arc<Exporter>>>> = OnceLock::new();
        let mut map = EXPORTERS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.entry((id.to_string(), version.to_string(), module.clone()))
            .or_insert_with(|| {
                Arc::new(Self::new(
                    runtime.clone(),
                    id.to_string(),
                    version.to_string(),
                    module,
                    memory_mb,
                ))
            })
            .clone()
    }

    /// Runs the module's `export` for `request`. Blocks until it is done, so call it off the
    /// GPUI thread: the first call compiles the module. `deadline` counts from the start of the
    /// call into the module.
    pub fn export(
        &self,
        request: &Request,
        host: HostState,
        deadline: Duration,
    ) -> Result<Output, ExportFailure> {
        let failed = |e: String| ExportFailure::Failed(e);
        let component = self
            .component
            .get_or_init(|| {
                self.runtime
                    .load(&self.id, &self.version, &self.module)
                    .map_err(|e| format!("{e:#}"))
            })
            .as_ref()
            .map_err(|e| failed(e.clone()))?;
        let mut linker = self
            .runtime
            .linker()
            .map_err(|e| failed(format!("{e:#}")))?;
        bindings::margin::ext::host::add_to_linker::<Ctx, HasSelf<Ctx>>(&mut linker, |c| c)
            .map_err(|e| failed(format!("{e:#}")))?;
        let mut store = self.runtime.store(self.memory_mb);
        store.data_mut().host = Some(host);
        store.set_epoch_deadline(ticks(deadline));
        let classify = |e: wasmtime::Error| match GuestError::classify(e, deadline) {
            GuestError::TimedOut(after) => ExportFailure::TimedOut(after),
            other => ExportFailure::Failed(other.to_string()),
        };
        let instance = Instance::instantiate(&mut store, component, &linker).map_err(classify)?;
        let request = wit::Request {
            format: request.format.clone(),
            text: request.text.clone(),
            name: request.name.clone(),
            light: request.light.clone(),
            dark: request.dark.clone(),
        };
        let output = instance
            .margin_ext_document_export()
            .call_export(&mut store, &request)
            .map_err(classify)?
            .map_err(ExportFailure::Guest)?;
        Ok(match output {
            wit::Output::File(file) => Output::File {
                bytes: file.bytes,
                warnings: file.warnings,
                script_hashes: file.script_hashes,
            },
            wit::Output::Print(page) => Output::Print {
                markup: page.markup,
                warnings: page.warnings,
            },
        })
    }
}

impl bindings::margin::ext::host::Host for Ctx {
    fn read(&mut self, path: String) -> Result<Vec<u8>, String> {
        match &self.host {
            Some(host) => host.read(&path),
            None => Err("this call has no document to read files for".into()),
        }
    }

    fn figure(&mut self, lang: String, source: String, dark: bool) -> Result<String, String> {
        match &self.host {
            Some(host) => host.figure(&lang, &source, dark),
            None => Err("this call has no figure modules to draw with".into()),
        }
    }

    fn highlight(
        &mut self,
        lang: String,
        code: String,
    ) -> Option<Vec<bindings::margin::ext::host::Capture>> {
        let captures = self.host.as_mut()?.highlight(&lang, &code)?;
        Some(
            captures
                .into_iter()
                .map(|c| bindings::margin::ext::host::Capture {
                    start: c.start,
                    end: c.end,
                    name: c.name,
                })
                .collect(),
        )
    }
}
