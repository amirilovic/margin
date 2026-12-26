//! The diagram renderer module of a block editor (`figure` world). It is a module of its own,
//! about 22 MB, that the core loads the first time a diagram needs drawing. Each render gets a
//! store of its own, so a render that hangs or runs out of memory costs that diagram only.
//!
//! The renderer asks the core how wide each label is (`metrics.measure`), so the boxes fit the
//! text as the core draws it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use wasmtime::component::{Component, HasSelf};

use super::runtime::{Ctx, GuestError, Runtime, ticks};

mod bindings {
    wasmtime::component::bindgen!({
        path: "wit",
        world: "figure",
    });
}

use bindings::Figure as Instance;

/// Measures one line of text: text, font family, size, weight and style, as in CSS. The width
/// in pixels, or none.
pub type Measure = Arc<dyn Fn(&str, &str, f64, &str, &str) -> Option<f64> + Send + Sync>;

/// What a render gave when it did not give SVG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FigureError {
    /// The diagram has an error: the parser's message.
    Source(String),
    /// The render did not finish within its deadline.
    TooSlow,
    /// The module did not load or crashed.
    Failed(String),
}

/// A renderer module of an extension.
pub struct Figure {
    runtime: Arc<Runtime>,
    id: String,
    version: String,
    module: PathBuf,
    memory_mb: Option<u32>,
    component: OnceLock<Result<Component, String>>,
    /// One render at a time: a render's memory is tens of megabytes, and a document with many
    /// diagrams would otherwise hold that many stores at once.
    one_at_a_time: Mutex<()>,
}

impl Figure {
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
            one_at_a_time: Mutex::new(()),
        }
    }

    /// Draws `source` as SVG with `theme` (JSON). Blocks until it is done, so call it off the
    /// main thread.
    pub fn render(
        &self,
        source: &str,
        theme: &str,
        measure: Measure,
        deadline: Duration,
    ) -> Result<String, FigureError> {
        #[cfg(test)]
        if self.module.file_name().is_some_and(|n| n == fake::MODULE) {
            return fake::render(source);
        }
        let failed = |e: GuestError| match e {
            GuestError::TimedOut(_) => FigureError::TooSlow,
            other => FigureError::Failed(other.to_string()),
        };
        let _turn = self.one_at_a_time.lock().unwrap_or_else(|e| e.into_inner());
        let component = self
            .component
            .get_or_init(|| {
                self.runtime
                    .load(&self.id, &self.version, &self.module)
                    .map_err(|e| format!("{e:#}"))
            })
            .as_ref()
            .map_err(|e| FigureError::Failed(e.clone()))?;
        let mut linker = self
            .runtime
            .linker()
            .map_err(|e| FigureError::Failed(format!("{e:#}")))?;
        bindings::margin::ext::metrics::add_to_linker::<Ctx, HasSelf<Ctx>>(&mut linker, |c| c)
            .map_err(|e| FigureError::Failed(format!("{e:#}")))?;
        let mut store = self.runtime.store(self.memory_mb);
        store.data_mut().measure = Some(measure);
        // Loading the module can take longer than the deadline the first time it compiles. The
        // clock for the render starts here.
        store.set_epoch_deadline(ticks(deadline));
        let classify = |e: wasmtime::Error| failed(GuestError::classify(e, deadline));
        let instance = Instance::instantiate(&mut store, component, &linker).map_err(classify)?;
        instance
            .margin_ext_diagram()
            .call_render(&mut store, source, theme)
            .map_err(classify)?
            .map_err(FigureError::Source)
    }
}

impl bindings::margin::ext::metrics::Host for Ctx {
    fn measure(
        &mut self,
        text: String,
        family: String,
        size: f64,
        weight: String,
        style: String,
    ) -> Option<f64> {
        self.measure
            .as_ref()
            .and_then(|measure| measure(&text, &family, size, &weight, &style))
    }
}

/// A figure module in plain Rust for the core's own tests, which need no built module. The
/// source decides the answer: a source containing `error` is a parser error, one containing
/// `slow` runs past the deadline, anything else draws a box 200 by 100 holding the source.
#[cfg(test)]
pub mod fake {
    use super::FigureError;

    pub const MODULE: &str = "fake.module";

    pub fn render(source: &str) -> Result<String, FigureError> {
        if source.contains("error") {
            return Err(FigureError::Source(format!(
                "Parse error on line 1: {}\nsecond line",
                source.lines().next().unwrap_or_default()
            )));
        }
        if source.contains("slow") {
            return Err(FigureError::TooSlow);
        }
        let label = source.replace('&', "&amp;").replace('<', "&lt;");
        Ok(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"100\" viewBox=\"0 0 200 100\"><rect width=\"200\" height=\"100\" fill=\"#ccd\"/><text x=\"10\" y=\"50\">{label}</text></svg>"
        ))
    }
}
