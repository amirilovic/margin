//! An optional per-frame log, for measuring an editor: one JSON line per frame, written only when
//! `MARGIN_EDITOR_FRAME_LOG=<path>` is set. Off, a frame pays one atomic load.

use std::fs::File;
use std::io::Write as _;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

fn log() -> Option<&'static Mutex<File>> {
    LOG.get_or_init(|| {
        let path = std::env::var_os("MARGIN_EDITOR_FRAME_LOG")?;
        match File::create(&path) {
            Ok(file) => Some(Mutex::new(file)),
            Err(error) => {
                log::warn!("cannot write the frame log {path:?}: {error}");
                None
            }
        }
    })
    .as_ref()
}

fn wall_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn write(line: &serde_json::Value) {
    let Some(file) = log() else { return };
    if let Ok(mut file) = file.lock() {
        let _ = writeln!(file, "{line}");
    }
}

/// `Editor::open` returned after `took`.
pub(crate) fn open(doc: &str, took: Duration) {
    if log().is_none() {
        return;
    }
    write(&serde_json::json!({
        "kind": "open",
        "doc": doc,
        "wall_ms": wall_ms(),
        "open_ms": ms(took),
    }));
}

/// One frame was drawn. `egui_ms` is `Context::run_ui` with the editor's `ui`. `render_ms` is
/// the tessellated shapes' upload, the render pass, the submit and the wait for the GPU.
/// `total_ms` is the whole frame from the start of the draw. `since_open_ms` is the time since the
/// editor's `open` returned.
pub(crate) fn frame(
    doc: &str,
    frame: u64,
    events: usize,
    egui: Duration,
    render: Duration,
    total: Duration,
    since_open: Option<Duration>,
) {
    if log().is_none() {
        return;
    }
    write(&serde_json::json!({
        "kind": "frame",
        "doc": doc,
        "frame": frame,
        "wall_ms": wall_ms(),
        "egui_ms": ms(egui),
        "render_ms": ms(render),
        "total_ms": ms(total),
        "events": events,
        "since_open_ms": since_open.map(ms),
    }));
}
