//! The window's side of `margin export`. The handler on the GPUI thread checks everything that can
//! be refused, opens the file when it has no tab, and starts the export on its own thread. The job
//! may wait for the editor to start, and that wait must not block an executor thread: in tests the
//! background executor runs on the thread that handles the editor's `ready` message. The
//! connection thread waits for the result (`WaitPlan::Job`), so the window is never blocked and a
//! slow editor does not hit the handler's own time limit.

use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use margin_control::commands::export::{ExportCall, ExportOutput, FormatInfo, OptionInfo};
use margin_control::{ControlError, ErrorCode, Reply};
use serde_json::Value;

use super::control_chat::require_file;
use super::{MarginWindow, file_name};
use crate::chat::control::{WaitPlan, Waiter};
use crate::editors::EditorKind;
use crate::export::{ErrorKind, ExportError, Producer, export, resolve_options, write};
use crate::extensions::ExtensionHost;
use crate::extensions::catalog::human_size;
use crate::extensions::manifest::{ExportFormat, ExportOption, ExportOptionKind};

/// How the handler ends: with the answer, or with a job whose answer comes later.
enum Started {
    Done(Value),
    Job(mpsc::Receiver<Reply>),
}

impl MarginWindow {
    pub(super) fn control_export(
        &mut self,
        call: ExportCall,
        dry_run: bool,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply_with = |result: Result<Value, ControlError>| {
            let _ = reply.send(match result {
                Ok(value) => Reply::Ok(value),
                Err(err) => Reply::Err(err),
            });
        };
        match self.export_inner(call, dry_run, window, cx) {
            Ok(Started::Done(value)) => reply_with(Ok(value)),
            Ok(Started::Job(result)) => {
                // The connection thread replaces this answer with the job's.
                let (_unused, feed) = mpsc::channel();
                let _ = wait.send(Waiter {
                    feed,
                    plan: WaitPlan::Job { result },
                });
                reply_with(Ok(Value::Null));
            }
            Err(err) => reply_with(Err(err)),
        }
    }

    /// The formats of the editor that shows, or would show, `path`. Nothing opens.
    fn export_formats_of(
        &self,
        path: &Path,
        tab: Option<usize>,
        cx: &gpui::App,
    ) -> Vec<ExportFormat> {
        if let Some(ix) = tab {
            return self.export_formats_at(ix, cx);
        }
        let head = super::read_head(path).ok();
        let spec = self.resolve(path, head.as_deref(), cx);
        let index = match spec.kind {
            EditorKind::Extension(index) => Some(index),
            // A text tab exports through the editor that claimed its file.
            EditorKind::Text(_) => spec.claimed_by,
            _ => None,
        };
        index
            .and_then(|index| ExtensionHost::editor(index, cx))
            .map(|editor| editor.exports.clone())
            .unwrap_or_default()
    }

    fn export_inner(
        &mut self,
        call: ExportCall,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Started, ControlError> {
        let path = call.path.clone();
        let name = file_name(&path);
        let existing = self.tab_for_path(&path);
        if existing.is_none() {
            require_file(&path)?;
        }
        let formats = self.export_formats_of(&path, existing, cx);
        let output = |fill: &dyn Fn(&mut ExportOutput)| {
            let mut out = ExportOutput {
                path: path.to_string_lossy().into_owned(),
                formats: None,
                format: None,
                out: None,
                bytes: None,
                warnings: None,
                opened: false,
                dry_run,
                message: None,
            };
            fill(&mut out);
            serde_json::to_value(out).map_err(|err| ControlError::internal(err.to_string()))
        };
        if call.list {
            let infos: Vec<FormatInfo> = formats
                .iter()
                .map(|f| FormatInfo {
                    id: f.id.clone(),
                    label: f.label.clone(),
                    extension: f.extension.clone(),
                    media_type: f.media_type.clone(),
                    options: f.options.iter().map(option_info).collect(),
                })
                .collect();
            return Ok(Started::Done(output(&|out| {
                out.formats = Some(infos.clone());
            })?));
        }
        let wanted = call.format.clone().unwrap_or_default();
        let Some(chosen) = formats.iter().find(|f| f.id == wanted).cloned() else {
            let message = if formats.is_empty() {
                format!("{name} has an editor that exports to no format.")
            } else {
                let known: Vec<&str> = formats.iter().map(|f| f.id.as_str()).collect();
                format!(
                    "There is no export format {wanted:?}. The formats are {}.",
                    known.join(", ")
                )
            };
            return Err(ControlError::new(ErrorCode::NotSupported, message)
                .with_hint("Run `margin export <file> --list` to see the formats."));
        };
        // Before anything opens or starts, so a refused option leaves the window as it was and
        // writes no file.
        let given: serde_json::Map<String, Value> = call
            .options
            .iter()
            .map(|(id, value)| (id.clone(), Value::String(value.clone())))
            .collect();
        let options = resolve_options(&chosen, &given)
            .map_err(|err| control_error(&err, &name, &chosen.label))?;
        let out = call
            .out
            .clone()
            .unwrap_or_else(|| write::default_target(&path, &chosen.id, &chosen.extension));
        // Before anything opens, so a refused target leaves the window as it was.
        write::check_target(&out, Some(&path), call.overwrite)
            .map_err(|err| control_error(&err, &name, &chosen.label))?;
        let opened = existing.is_none();
        if dry_run {
            let message = format!(
                "Would export {name} as {} to {}.{}",
                chosen.label,
                out.display(),
                if opened {
                    " The file would open in a tab behind the tab in front."
                } else {
                    ""
                }
            );
            return Ok(Started::Done(output(&|o| {
                o.format = Some(chosen.id.clone());
                o.out = Some(out.to_string_lossy().into_owned());
                o.opened = opened;
                o.message = Some(message.clone());
            })?));
        }
        let ix = match existing {
            Some(ix) => ix,
            None => {
                // With no tab in front, the new tab is the one the window shows.
                let activate = self.active.is_none();
                self.open_file_tab(&path, activate, window, cx)
                    .map_err(|err| ControlError::internal(format!("{err:#}")))?
            }
        };
        // An editor opens its document only once a frame has laid it out. A tab behind the front
        // tab gets none (never shown, or restarted while hidden), and neither does the front tab
        // of a window that draws no frames, so every extension tab gets its editor started.
        self.start_editor(ix, window, cx);
        // A surface tab's editor may still be starting. A text tab has the text already, which
        // the producer takes here, on the GPUI thread.
        let link = self.extension_view_at(ix).map(|view| view.read(cx).link());
        let Some(tab_id) = self.tabs.get(ix).map(|tab| tab.id) else {
            return Err(ControlError::internal("The tab closed before the export."));
        };
        let Some(producer) = self.export_producer(tab_id, cx) else {
            return Err(ControlError::new(
                ErrorCode::NotSupported,
                format!("{name} has an editor that exports to no format."),
            )
            .with_hint("Run `margin export <file> --list` to see the formats."));
        };
        let timeout = Duration::from_secs(call.timeout);
        let overwrite = call.overwrite;
        let (tx, rx) = mpsc::channel();
        let base = output(&|o| {
            o.format = Some(chosen.id.clone());
            o.out = Some(out.to_string_lossy().into_owned());
            o.opened = opened;
        })?;
        let job = move || {
            let result = run_export(
                producer.as_ref(),
                link.as_ref(),
                &chosen,
                &options,
                &out,
                overwrite,
                timeout,
            );
            let reply = match result {
                Ok(done) => {
                    let mut value = base;
                    value["bytes"] = done.bytes.into();
                    value["warnings"] = done.warnings.into();
                    value["message"] = format!(
                        "Exported {name} as {} to {} ({}).",
                        chosen.label,
                        done.path.display(),
                        human_size(done.bytes as u64)
                    )
                    .into();
                    Reply::Ok(value)
                }
                Err(err) => Reply::Err(control_error(&err, &name, &chosen.label)),
            };
            let _ = tx.send(reply);
        };
        std::thread::Builder::new()
            .name("margin-export".into())
            .spawn(job)
            .map_err(|err| {
                ControlError::internal(format!("Couldn't start the export job: {err}."))
            })?;
        Ok(Started::Job(rx))
    }
}

/// Waits for the editor to start while it is starting, then exports. The wait counts against
/// `timeout`, and ends at once when the editor is not starting: the export then answers that the
/// editor is not running. It blocks, so it runs on a thread of its own, never on an executor.
fn run_export(
    producer: &dyn Producer,
    link: Option<&crate::extensions::agent::DocLink>,
    format: &ExportFormat,
    options: &serde_json::Map<String, Value>,
    out: &Path,
    overwrite: bool,
    timeout: Duration,
) -> Result<crate::export::Exported, ExportError> {
    let started = Instant::now();
    if let Some(link) = link
        && link.wait_running(timeout).is_none()
        && link.is_opening()
    {
        return Err(ExportError::new(
            ErrorKind::Timeout,
            "the editor did not start in time",
        ));
    }
    let left = timeout.saturating_sub(started.elapsed());
    export(producer, &format.id, options, out, overwrite, left)
}

/// The control error for a failed export, with a hint that fits the kind.
fn control_error(error: &ExportError, name: &str, label: &str) -> ControlError {
    let (code, hint) = match error.kind {
        ErrorKind::NotSupported => (
            ErrorCode::NotSupported,
            Some("Run `margin export <file> --list` to see the formats."),
        ),
        ErrorKind::FileExists => (
            ErrorCode::FileExists,
            Some("Pass `--force` to replace it, or `--out` to write another file."),
        ),
        ErrorKind::BadPath => (
            ErrorCode::BadPath,
            Some("Pass `--out` with a new file name in a folder that exists."),
        ),
        ErrorKind::ExportFailed | ErrorKind::NotRunning => (
            ErrorCode::ExportFailed,
            Some("Read the message. Fix the file, or try another format."),
        ),
        ErrorKind::Timeout => (ErrorCode::Timeout, None),
    };
    // An editor's message that is already a sentence keeps its own full stop.
    let stop = if error.message.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    let err = ControlError::new(
        code,
        format!("Couldn't export {name} as {label}: {}{stop}", error.message),
    );
    match hint {
        Some(hint) => err.with_hint(hint),
        None => err,
    }
}

/// The option as the CLI lists it.
fn option_info(option: &ExportOption) -> OptionInfo {
    let (min, max, choices) = match &option.kind {
        ExportOptionKind::Boolean => (None, None, Vec::new()),
        ExportOptionKind::Integer { min, max } => {
            (min.map(|n| n as f64), max.map(|n| n as f64), Vec::new())
        }
        ExportOptionKind::Number { min, max } => (*min, *max, Vec::new()),
        ExportOptionKind::Choice { choices } => (None, None, choices.clone()),
    };
    OptionInfo {
        id: option.id.clone(),
        label: option.label.clone(),
        description: option.description.clone(),
        kind: option.kind.name().to_string(),
        default: option.default.clone(),
        min,
        max,
        choices,
    }
}
