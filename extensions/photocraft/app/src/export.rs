//! Export formats, their options, and exports that write into a file Margin names.
//!
//! `plan` turns a format and its option values into the file name `photocraft_io::export` picks
//! the format from and the codec options. Both export paths use it. `Running` is one export into
//! a file: a worker thread encodes the snapshot and writes the bytes, and the main thread only
//! looks at a result slot, so `poll_export` and `cancel_export` never wait.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use photocraft_doc::Document;
use photocraft_io::ExportOptions;
use serde_json::Value;

/// The sentence for a JPEG quality outside 1 to 100.
const QUALITY_SENTENCE: &str = "JPEG quality must be a whole number from 1 to 100.";

/// The lowest and highest JPEG quality. The manifest's `min` and `max` are the same numbers.
pub(crate) const QUALITY_MIN: u8 = 1;
pub(crate) const QUALITY_MAX: u8 = 100;

/// The file name `photocraft_io::export` picks the format from, and the codec options, for export
/// format `format` with option values `options`.
pub(crate) fn plan(format: &str, options: &Value) -> Result<(&'static str, ExportOptions), String> {
    let name = match format {
        "png" => "export.png",
        "jpeg" => "export.jpg",
        "psd" => "export.psd",
        _ => return Err(format!("PhotoCraft cannot export to {format}")),
    };
    let mut export = ExportOptions::default();
    if format == "jpeg"
        && let Some(quality) = options.get("quality").filter(|v| !v.is_null())
    {
        export.encode.jpeg_quality = quality
            .as_u64()
            .and_then(|q| u8::try_from(q).ok())
            .filter(|q| (QUALITY_MIN..=QUALITY_MAX).contains(q))
            .ok_or_else(|| QUALITY_SENTENCE.to_string())?;
    }
    Ok((name, export))
}

/// What a finished worker stored: PhotoCraft's warnings, or a sentence.
type Outcome = Result<Vec<String>, String>;

/// The encode step of an export: the file's bytes and PhotoCraft's warnings.
pub(crate) type Encode = Box<dyn FnOnce() -> Result<(Vec<u8>, Vec<String>), String> + Send>;

/// One export writing into a file, started by `begin_export`.
pub(crate) struct Running {
    slot: Arc<Mutex<Option<Outcome>>>,
    cancel: Arc<AtomicBool>,
}

impl Running {
    /// Runs `encode` on a worker thread and writes its bytes to `file`.
    pub(crate) fn start(file: PathBuf, encode: Encode) -> Result<Self, String> {
        let slot = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let (worker_slot, worker_cancel) = (slot.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("photocraft-export".into())
            .spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&file, &worker_cancel, encode)
                }))
                .unwrap_or_else(|_| {
                    let _ = std::fs::remove_file(&file);
                    Err("PhotoCraft failed while exporting".to_string())
                });
                if let Ok(mut held) = worker_slot.lock() {
                    *held = Some(outcome);
                }
            })
            .map_err(|e| format!("couldn't start the export: {e}"))?;
        Ok(Self { slot, cancel })
    }

    /// The outcome once the worker has stored it, taken out. `None` while it works.
    pub(crate) fn finished(&self) -> Option<Outcome> {
        self.slot.try_lock().ok()?.take()
    }

    /// Tells the worker to stop. It removes `file` if it already wrote it.
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

fn work(file: &Path, cancel: &AtomicBool, encode: Encode) -> Outcome {
    let cancelled = || "the export was cancelled".to_string();
    if cancel.load(Ordering::SeqCst) {
        return Err(cancelled());
    }
    let (bytes, warnings) = encode()?;
    if cancel.load(Ordering::SeqCst) {
        return Err(cancelled());
    }
    let written = write(file, &bytes);
    drop(bytes);
    if let Err(error) = written {
        let _ = std::fs::remove_file(file);
        return Err(error);
    }
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(file);
        return Err(cancelled());
    }
    Ok(warnings)
}

fn write(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut out =
        std::fs::File::create(file).map_err(|e| format!("couldn't write the export: {e}"))?;
    out.write_all(bytes)
        .and_then(|()| out.sync_all())
        .map_err(|e| format!("couldn't write the export: {e}"))
}

/// The encode step of an export of `doc`.
pub(crate) fn encoder(doc: Arc<Document>, name: &'static str, options: ExportOptions) -> Encode {
    Box::new(move || {
        let result = photocraft_io::export(&doc, name, &options)
            .map_err(|e| format!("couldn't export {name}: {e}"))?;
        Ok((result.bytes, result.warnings))
    })
}
