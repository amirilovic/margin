//! wasmtime with the component model. One engine for every guest. A background thread advances
//! the engine's epoch every millisecond, and each call into a guest gets a deadline in epochs,
//! so a guest that never returns is stopped without the host waiting on it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, Trap};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

/// How long one epoch lasts. A deadline is a whole number of epochs.
pub const EPOCH: Duration = Duration::from_millis(1);

/// Why a call into a guest did not give an answer.
#[derive(Debug)]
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
            GuestError::TimedOut(after) => {
                write!(
                    f,
                    "the extension did not answer within {after:?} and was stopped"
                )
            }
            GuestError::Dead => write!(f, "the extension is stopped"),
            GuestError::Failed(why) => write!(f, "the extension failed: {why}"),
        }
    }
}

impl std::error::Error for GuestError {}

impl GuestError {
    pub fn classify(err: wasmtime::Error, deadline: Duration) -> Self {
        match err.downcast_ref::<Trap>() {
            Some(Trap::Interrupt) => GuestError::TimedOut(deadline),
            Some(trap) => GuestError::Trapped(trap.to_string()),
            None => GuestError::Failed(format!("{err:#}")),
        }
    }
}

/// What a guest's store holds: the WASI state the wasm32-wasip2 target needs to start, and the
/// resource table.
pub struct Ctx {
    wasi: WasiCtx,
    table: ResourceTable,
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
}

impl Runtime {
    pub fn new() -> Result<Self> {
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
        Ok(Self { engine, stop })
    }

    /// Compiles a component from its bytes.
    pub fn compile(&self, bytes: &[u8]) -> Result<Component> {
        Component::new(&self.engine, bytes).map_err(wa)
    }

    /// Loads a component from `path`, through `<path>.cwasm`, the machine code from an earlier
    /// compile, when there is one and it is newer. Without it, compiles and writes it.
    pub fn load(&self, path: &Path) -> Result<Component> {
        let cache = path.with_extension("cwasm");
        let fresh = || -> Option<bool> {
            Some(path.metadata().ok()?.modified().ok()? <= cache.metadata().ok()?.modified().ok()?)
        };
        if fresh() == Some(true) {
            // SAFETY: the file is this engine's own output from an earlier run.
            if let Ok(component) = unsafe { Component::deserialize_file(&self.engine, &cache) } {
                return Ok(component);
            }
        }
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let component = self.compile(&bytes)?;
        if let Ok(serialized) = component.serialize() {
            let _ = std::fs::write(&cache, serialized);
        }
        Ok(component)
    }

    pub fn linker(&self) -> Result<Linker<Ctx>> {
        let mut linker = Linker::new(&self.engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker).map_err(wa)?;
        Ok(linker)
    }

    pub fn store(&self) -> Store<Ctx> {
        let mut store = Store::new(
            &self.engine,
            Ctx {
                wasi: WasiCtx::builder().build(),
                table: ResourceTable::new(),
            },
        );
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
