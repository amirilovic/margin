//! wasmtime with the component model. One engine for every guest. A background thread advances
//! the engine's epoch every millisecond, and each call into a guest gets a deadline in epochs,
//! so a guest that never returns is stopped without the host waiting on it.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

/// How long one epoch lasts. A deadline is a whole number of epochs.
pub const EPOCH: Duration = Duration::from_millis(1);

/// The memory a guest may use when its manifest does not say, and the most it may ask for.
pub const DEFAULT_MEMORY_MB: u32 = 256;
pub const MAX_MEMORY_MB: u32 = 512;

/// The deadline for an edit or an input call, in `designs/EXTENSIONS.md`.
pub const EDIT_DEADLINE: Duration = Duration::from_millis(100);
/// The deadline for opening a document, a full parse and a diagram.
pub const OPEN_DEADLINE: Duration = Duration::from_secs(5);

/// Why a call into a guest did not give an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuestError {
    /// The guest trapped: a panic, an out of bounds access, `unreachable`.
    Trapped(String),
    /// The guest did not return within its deadline and was stopped.
    TimedOut(Duration),
    /// An earlier call failed, so the instance is gone. Open a new one.
    Dead,
    /// The call itself failed: a bad answer, a missing export.
    Failed(String),
}

impl std::fmt::Display for GuestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GuestError::Trapped(why) => write!(f, "the extension crashed: {why}"),
            GuestError::TimedOut(after) => write!(
                f,
                "the extension did not answer within {after:?} and was stopped"
            ),
            GuestError::Dead => write!(f, "the extension is stopped"),
            GuestError::Failed(why) => write!(f, "the extension failed: {why}"),
        }
    }
}

impl std::error::Error for GuestError {}

impl GuestError {
    /// Sorts a wasmtime error from a call with deadline `deadline`.
    pub fn classify(err: wasmtime::Error, deadline: Duration) -> Self {
        match err.downcast_ref::<Trap>() {
            Some(Trap::Interrupt) => GuestError::TimedOut(deadline),
            Some(trap) => GuestError::Trapped(trap.to_string()),
            None => GuestError::Failed(format!("{err:#}")),
        }
    }
}

/// What a guest's store holds: the WASI state the wasm32-wasip2 target needs to start (a clock
/// and random numbers, no files, no network, no environment) and the resource table.
pub struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    /// What a renderer module asks the core: how wide a line of text is.
    pub measure: Option<super::figure::Measure>,
    /// What an exporter module asks the core: the files it may read.
    pub host: Option<super::exporter::HostState>,
}

impl WasiView for Ctx {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

pub struct Runtime {
    pub engine: Engine,
    stop: Arc<AtomicBool>,
    /// Where compiled modules are kept between runs: `<support folder>/cache`.
    cache: Option<PathBuf>,
}

impl Runtime {
    /// An engine with its epoch ticker. `cache` is the folder for compiled modules, or `None` to
    /// compile every time.
    pub fn new(cache: Option<PathBuf>) -> Result<Self> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(wa)?;
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let engine = engine.weak();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("epoch".into())
                .spawn(move || {
                    // A sleep of one millisecond lasts about 1.5 ms on macOS, so the ticker
                    // sleeps until the next tick's time and counts the ticks that are due.
                    let mut next = std::time::Instant::now();
                    while !stop.load(Ordering::Relaxed) {
                        next += EPOCH;
                        std::thread::sleep(
                            next.saturating_duration_since(std::time::Instant::now()),
                        );
                        match engine.upgrade() {
                            Some(engine) => engine.increment_epoch(),
                            None => break,
                        }
                    }
                })
                .context("starting the epoch thread")?
        };
        drop(ticker);
        Ok(Self {
            engine,
            stop,
            cache,
        })
    }

    /// Compiles a component from its bytes.
    pub fn compile(&self, bytes: &[u8]) -> Result<Component> {
        Component::new(&self.engine, bytes).map_err(wa)
    }

    /// Where the compiled form of `module` is kept: `cache/<id>/<version>/<module>-<engine>.cwasm`.
    /// The engine part changes with the wasmtime version and settings, so a cache from another
    /// build is never read.
    pub fn cache_path(&self, id: &str, version: &str, module: &Path) -> Option<PathBuf> {
        let cache = self.cache.as_ref()?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.engine
            .precompile_compatibility_hash()
            .hash(&mut hasher);
        let name = module.file_stem()?.to_string_lossy().into_owned();
        Some(
            cache
                .join(id)
                .join(version)
                .join(format!("{name}-{:016x}.cwasm", hasher.finish())),
        )
    }

    /// Loads the component at `module` for extension `id` at `version`, from the compiled copy
    /// in the cache when there is one that is not older than the module. Otherwise compiles it
    /// and writes the copy.
    pub fn load(&self, id: &str, version: &str, module: &Path) -> Result<Component> {
        let cached = self.cache_path(id, version, module);
        if let Some(cache) = &cached {
            let fresh = (|| {
                Some(
                    module.metadata().ok()?.modified().ok()?
                        <= cache.metadata().ok()?.modified().ok()?,
                )
            })();
            if fresh == Some(true) {
                // SAFETY: the file is this engine's own output from an earlier run, in a
                // folder only Margin writes. A file from another engine fails to load.
                if let Ok(component) = unsafe { Component::deserialize_file(&self.engine, cache) } {
                    return Ok(component);
                }
            }
        }
        let bytes =
            std::fs::read(module).with_context(|| format!("reading {}", module.display()))?;
        let component = self.compile(&bytes)?;
        if let (Some(cache), Ok(serialized)) = (&cached, component.serialize()) {
            if let Some(dir) = cache.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            // Write beside the target and rename, so a crash never leaves half a file.
            let temp = cache.with_extension("cwasm.tmp");
            if std::fs::write(&temp, serialized).is_ok() {
                let _ = std::fs::rename(&temp, cache);
            }
        }
        Ok(component)
    }

    pub fn linker(&self) -> Result<Linker<Ctx>> {
        let mut linker = Linker::new(&self.engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(wa)?;
        Ok(linker)
    }

    /// A store for one tab's instance. Its deadline is set before each call. `memory_mb` is the
    /// limit the manifest asks for. A guest that grows past it traps.
    pub fn store(&self, memory_mb: Option<u32>) -> Store<Ctx> {
        let mb = memory_mb
            .unwrap_or(DEFAULT_MEMORY_MB)
            .clamp(1, MAX_MEMORY_MB);
        let mut store = Store::new(
            &self.engine,
            Ctx {
                wasi: WasiCtx::builder().build(),
                table: ResourceTable::new(),
                limits: StoreLimitsBuilder::new()
                    .memory_size(mb as usize * 1024 * 1024)
                    .build(),
                measure: None,
                host: None,
            },
        );
        store.limiter(|ctx| &mut ctx.limits);
        store.epoch_deadline_trap();
        store.set_epoch_deadline(u64::MAX / 2);
        store
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// A wasmtime error as an `anyhow` one.
pub fn wa(err: wasmtime::Error) -> anyhow::Error {
    anyhow::anyhow!("{err:#}")
}

/// The deadline in epochs for a call.
pub fn ticks(deadline: Duration) -> u64 {
    (deadline.as_millis() / EPOCH.as_millis().max(1)).max(1) as u64
}
