//! FilmCraft's video export through Margin's shared export (`export.file`).
//!
//! Margin names a hidden temporary file in the target's folder. The export writes H.264 and AAC in
//! an MP4 into it, as FilmCraft's Export screen does with its default preset, and Margin moves it
//! to the target. The render is FilmCraft's own background job (`file.exportMedia`), so the tab
//! stays responsive and the strip of `filmcraft_ui_egui::embedded` shows its progress and Cancel.
//!
//! - The whole active sequence is exported, whatever In and Out marks it has.
//! - The project is not changed. Nothing here saves, edits, or touches the undo stack.
//! - An export that fails or is cancelled leaves no file: the engine removes what a cancelled
//!   export wrote, and this module removes what a failed one kept.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use filmcraft_export::presets::DEFAULT_PRESET;
use filmcraft_os_codecs::SystemCodecs;
use filmcraft_project::{ItemKind, MediaRef};
use filmcraft_ui_egui::FilmcraftApp;
use margin_editor::{ExportRequest, ExportStatus};
use serde_json::json;

use crate::formats;

/// The one format id of the manifest's `exports`.
pub const FORMAT: &str = "mp4";

/// What the agent and the CLI get when the sequence has captions and `captions` was not asked for.
pub const CAPTIONS_LEFT_OUT: &str = "The captions were left out of the video. Export with options {\"captions\": true} to burn them in.";

/// An export that has started, for [`poll`] and [`cancel`].
pub struct Running {
    /// The engine's job.
    job: u64,
    /// The file the engine writes. The engine puts the format's extension on the name Margin
    /// gave, so it is not the request's file, which [`poll`] moves it to.
    written: PathBuf,
    /// The request's file, which Margin names and later moves to the target.
    file: PathBuf,
    /// What the person is told besides the file.
    warnings: Vec<String>,
}

/// Starts the export of the open project's active sequence. Nothing in the project changes.
pub fn start(
    app: &mut FilmcraftApp,
    request: &ExportRequest,
    project_path: &str,
    codecs: &SystemCodecs,
) -> Result<Running, String> {
    if request.format != FORMAT {
        return Err(format!("FilmCraft cannot export to {}", request.format));
    }
    if let Some(notice) = formats::export_notice(codecs) {
        return Err(notice);
    }
    let captions = request
        .options
        .get("captions")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let has_captions = check_sequence(app)?;
    if let Some(why) = refuses_target(app, project_path, &request.target) {
        return Err(why);
    }
    let params = json!({
        "path": request.file,
        "preset": DEFAULT_PRESET,
        "format": "h264",
        "range": "entire",
        "burnCaptions": captions,
    });
    let started = app
        .session
        .execute("file.exportMedia", params)
        .map_err(|why| why.to_string())?;
    let job = started["job"]
        .as_u64()
        .ok_or("FilmCraft did not start the export")?;
    let written = started["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("FilmCraft did not say where it writes the export")?;
    // The tab's strip and a failure in the status line name the file the person asked for, not
    // Margin's temporary one.
    let name = request
        .target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(started) = app.session.jobs.iter_mut().find(|j| j.id == job) {
        started.label = format!("Export {name}");
    }
    let warnings = if has_captions && !captions {
        vec![CAPTIONS_LEFT_OUT.to_string()]
    } else {
        Vec::new()
    };
    Ok(Running {
        job,
        written,
        file: request.file.clone(),
        warnings,
    })
}

/// Refuses a project with no sequence or nothing in it. Says whether the sequence has captions
/// that an export without `captions` leaves out.
fn check_sequence(app: &FilmcraftApp) -> Result<bool, String> {
    let Some(sequence) = app.session.active_sequence() else {
        return Err("There is nothing to export: the project has no sequence.".into());
    };
    if sequence.duration().0 <= 0 {
        return Err("There is nothing to export: the sequence is empty.".into());
    }
    Ok(sequence
        .caption_tracks
        .iter()
        .any(|track| track.enabled && track.end().0 > 0))
}

/// Where the export is. A finished one is moved to the file Margin named.
pub fn poll(app: &FilmcraftApp, running: &Running) -> ExportStatus {
    let Some(job) = app.session.jobs.iter().find(|job| job.id == running.job) else {
        remove(&running.written);
        return ExportStatus::Failed("FilmCraft lost track of the export".into());
    };
    let result = job
        .result
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    match result {
        None => ExportStatus::Running(Some(job.progress.fraction().clamp(0.0, 1.0))),
        Some(Ok(report)) => match std::fs::rename(&running.written, &running.file) {
            Ok(()) => {
                let mut warnings: Vec<String> = report
                    .warnings
                    .into_iter()
                    .filter(|warning| !is_encoder_fallback(warning))
                    .collect();
                warnings.extend(running.warnings.iter().cloned());
                ExportStatus::Written(warnings)
            }
            Err(error) => {
                remove(&running.written);
                ExportStatus::Failed(format!(
                    "FilmCraft exported the video but could not move it into place: {error}"
                ))
            }
        },
        Some(Err(why)) => {
            // A failed export keeps what it wrote, and a cancelled one has removed it already.
            remove(&running.written);
            ExportStatus::Failed(if why == "cancelled" {
                "The export was cancelled.".into()
            } else {
                why
            })
        }
    }
}

/// Whether a warning of the engine only says that the software H.264 encoder ran where a hardware
/// one was asked for or declined. The video is the same H.264 either way, so Margin does not pass
/// this on as something that could not be exported faithfully. It also keeps the result the same
/// on a machine without a hardware encoder, such as a CI runner.
fn is_encoder_fallback(warning: &str) -> bool {
    warning.starts_with("hardware encoding ") && warning.contains("the software")
}

/// Stops the export. The engine removes the file it was writing once it notices.
pub fn cancel(app: &FilmcraftApp, running: &Running) {
    if let Some(job) = app.session.jobs.iter().find(|job| job.id == running.job) {
        job.progress.cancel.store(true, Ordering::Relaxed);
    }
}

/// For an export that was cancelled: when its job has ended, removes the file it wrote and says
/// so. The engine removes it for a cancel it noticed in time, but a job that finished or failed
/// first leaves it.
pub fn sweep(app: &FilmcraftApp, running: &Running) -> bool {
    let ended = app
        .session
        .jobs
        .iter()
        .find(|job| job.id == running.job)
        .is_none_or(|job| {
            job.result
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some()
        });
    if ended {
        remove(&running.written);
    }
    ended
}

/// For exports still running when their document closes: stops them all, waits up to three
/// seconds in total for the jobs to notice, and removes the files they wrote. Nobody polls for
/// them after the close, so nothing else would. A file whose job outlasts the wait is unlinked
/// anyway.
pub fn abandon<'a>(app: &FilmcraftApp, running: impl IntoIterator<Item = &'a Running>) {
    let mut pending: Vec<&Running> = running.into_iter().collect();
    for export in &pending {
        cancel(app, export);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        pending.retain(|export| !sweep(app, export));
        if pending.is_empty() || std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for export in pending {
        remove(&export.written);
    }
}

fn remove(path: &Path) {
    let _ = std::fs::remove_file(path);
}

/// The sentence for a `target` that is the project file or a media file the project reads, or
/// `None` when the export may write there. FilmCraft's own check (vendor patch 9) compares the
/// file it writes, which here is Margin's temporary one, so Margin's target is checked here.
fn refuses_target(app: &FilmcraftApp, project_path: &str, target: &Path) -> Option<String> {
    let home = Path::new(project_path).parent();
    let project = Path::new(project_path);
    let media = app
        .session
        .project
        .items
        .values()
        .filter_map(|item| match &item.kind {
            ItemKind::Media(clip) => match &clip.media {
                MediaRef::File { path } => Some(path.as_str()),
                _ => None,
            },
            _ => None,
        })
        .map(|path| match home {
            Some(home) if Path::new(path).is_relative() => home.join(path),
            _ => PathBuf::from(path),
        });
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if same_file(target, project) {
        return Some(format!(
            "{name} is the project file. Choose another name or folder for the video."
        ));
    }
    if media.into_iter().any(|path| same_file(target, &path)) {
        return Some(format!(
            "{name} is a file this project uses, and the export would write over it. Choose another name or folder."
        ));
    }
    None
}

/// Whether two paths are one file, whatever the spelling: symbolic links and `..` resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        // One of them does not exist, so it is not the other, unless they are spelled alike.
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::is_encoder_fallback;

    #[test]
    fn only_the_software_encoder_fallback_is_dropped() {
        assert!(is_encoder_fallback(
            "hardware encoding declined (NVENC: no NVIDIA encoder driver); the software H.264 encoder ran"
        ));
        assert!(is_encoder_fallback(
            "hardware encoding is Auto, but no hardware H.264 encoder is available here; the software encoder ran"
        ));
        assert!(!is_encoder_fallback(
            "The captions were left out of the video."
        ));
        assert!(!is_encoder_fallback("the audio was resampled"));
    }
}
