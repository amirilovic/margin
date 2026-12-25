//! The component runtime: WebAssembly guests in wasmtime, one instance per tab on a worker
//! thread of its own (`designs/EXTENSIONS.md`, "Component type").
//!
//! - [`runtime`]: the engine, the epoch ticker that enforces deadlines, the compiled module
//!   cache and the error classes.
//! - [`worker`]: the thread a guest runs on, versioned changes and answers.
//! - [`blocks`]: the guest of a block editor (`blocks-editor` world).
//! - [`exporter`]: the module that turns a text document into a file (`exporter` world).
//! - [`figure`]: the diagram renderer module of a block editor.
//! - [`media`]: the guest of the media controls (`media-view` world).

pub mod blocks;
pub mod exporter;
pub mod figure;
pub mod imports;
pub mod media;
pub mod runtime;
pub mod worker;

pub use runtime::{
    Ctx, DEFAULT_MEMORY_MB, EDIT_DEADLINE, GuestError, MAX_MEMORY_MB, OPEN_DEADLINE, Runtime,
};
pub use worker::{Deadlines, Guest, Update, Worker};

/// The runtime every component extension of this process shares: one engine, one epoch ticker
/// and one compiled module cache under the support folder. Tests compile without a cache, so
/// they never write to a person's folder.
pub fn shared() -> Option<std::sync::Arc<Runtime>> {
    shared_with(|| (!cfg!(test)).then(|| crate::session::support_dir().join("cache")))
}

/// The shared runtime, made with `cache` (none: no compiled module cache) if it was not made
/// yet. An integration test calls this first, with a folder of its own, because the library is
/// not built with `cfg(test)` for it.
pub fn shared_with(
    cache: impl FnOnce() -> Option<std::path::PathBuf>,
) -> Option<std::sync::Arc<Runtime>> {
    static RUNTIME: std::sync::OnceLock<Option<std::sync::Arc<Runtime>>> =
        std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| match Runtime::new(cache()) {
            Ok(runtime) => Some(std::sync::Arc::new(runtime)),
            Err(err) => {
                log::error!("the component runtime did not start: {err:#}");
                None
            }
        })
        .clone()
}

/// Compiles the main module of each component extension in `editors` on a thread of its own,
/// so the first file a person opens finds it in the cache. A module compiles in about a second
/// and a half, once per version and engine.
pub fn warm(editors: Vec<std::sync::Arc<crate::extensions::manifest::FileEditor>>) {
    let mut seen = std::collections::HashSet::new();
    let editors: Vec<_> = editors
        .into_iter()
        .filter(|e| e.component.is_some() && seen.insert(e.folder.clone()))
        .collect();
    if editors.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("component-warm".into())
        .spawn(move || {
            let Some(runtime) = shared() else { return };
            for editor in editors {
                let Some(spec) = &editor.component else {
                    continue;
                };
                let version = editor
                    .folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let module = editor.folder.join(&spec.module);
                if let Err(err) = runtime.load(&editor.extension, &version, &module) {
                    log::warn!("could not prepare {}: {err:#}", editor.extension);
                }
            }
        });
    if let Err(err) = spawned {
        log::warn!("could not start the module warm-up: {err}");
    }
}
