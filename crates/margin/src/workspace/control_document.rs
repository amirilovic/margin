//! The window's side of `margin selection`, `screenshot`, `history` and `undo`. They run the code
//! the window runs: the chat's selection chip, the history popover's entries and the Edited
//! card's Undo. Each handler does a bounded amount of work on the GPUI thread. Encoding and
//! writing a picture happen on the background executor.

use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use futures::FutureExt as _;
use futures::channel::oneshot;
use gpui::{AppContext as _, Context, Window};
use margin_agent::history::{Author, HistoryEntry};
use margin_control::commands::document::{
    HistoryOutput, ScreenshotCall, ScreenshotOutput, SelectionOutput, StepInfo, UndoCall,
    UndoOutput, iso_utc,
};
use margin_control::{ControlError, ErrorCode, Reply};
use serde_json::Value;

use super::control::{answer, not_open, to_value};
use super::{MarginWindow, TabEditor, file_name};
use crate::chat::ChatPanelEvent;
use crate::chat::control::saved_history_entries;
use crate::chat::history::{StepState, step_states};
use crate::window_shot::{self, ShotError};

/// How long `undo` waits for the history to answer.
const UNDO_TIMEOUT: Duration = Duration::from_secs(20);

/// How long a screenshot after `--focus` waits for the window to draw the tab it switched to.
const DRAW_WAIT: Duration = Duration::from_millis(600);

/// How long a picture of a tab that was never shown waits for its editor's first frame, and how
/// often it looks.
const FRAME_WAIT: Duration = Duration::from_secs(3);
const FRAME_POLL: Duration = Duration::from_millis(50);

/// Where a picture came from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The window as the window server composed it.
    Window,
    /// An extension editor's last frame.
    Frame,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Window => "window",
            Source::Frame => "frame",
        }
    }
}

impl MarginWindow {
    pub(super) fn control_selection(
        &self,
        path: &Path,
        cx: &Context<Self>,
    ) -> Result<Value, ControlError> {
        let ix = self.tab_for_file(path).ok_or_else(|| not_open(path))?;
        let selection = self.tabs[ix].chat.read(cx).selection_info(cx);
        to_value(SelectionOutput {
            path: path.to_string_lossy().into_owned(),
            selection,
        })
    }

    pub(super) fn control_history(
        &self,
        path: &Path,
        cx: &Context<Self>,
    ) -> Result<Value, ControlError> {
        let (entries, source) = match self.tab_for_file(path) {
            Some(ix) => (self.tabs[ix].chat.read(cx).history_entries(cx), "tab"),
            None => {
                let entries = saved_history_entries(path, cx);
                if entries.is_empty() && !path.exists() {
                    return Err(ControlError::new(
                        ErrorCode::NotFound,
                        format!("{} does not exist and has no history.", path.display()),
                    ));
                }
                (entries, "saved")
            }
        };
        let states = step_states(&entries);
        to_value(HistoryOutput {
            path: path.to_string_lossy().into_owned(),
            source: source.to_string(),
            entries: entries
                .iter()
                .zip(&states)
                .map(|(entry, state)| step_info(entry, *state))
                .collect(),
        })
    }

    pub(super) fn control_undo(
        &mut self,
        call: UndoCall,
        dry_run: bool,
        reply: Sender<Reply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let UndoCall { path, step } = call;
        let Some(ix) = self.tab_for_file(&path) else {
            return answer(&reply, Err(not_open(&path)));
        };
        let chat = self.tabs[ix].chat.clone();
        let (entries, running, can_edit) = {
            let chat = chat.read(cx);
            (
                chat.history_entries(cx),
                chat.is_running(),
                chat.can_edit_history(),
            )
        };
        let states = step_states(&entries);
        let target = match &step {
            Some(id) => match entries.iter().position(|e| e.id == *id) {
                Some(at) => at,
                None => {
                    return answer(
                        &reply,
                        Err(ControlError::new(
                            ErrorCode::UnknownStep,
                            format!("The history of {} has no step {id:?}.", file_name(&path)),
                        )),
                    );
                }
            },
            None => 0,
        };
        let Some((entry, state)) = entries.get(target).zip(states.get(target)) else {
            return answer(
                &reply,
                Err(ControlError::new(
                    ErrorCode::NotSupported,
                    format!(
                        "{} has no history, so there is nothing to undo.",
                        file_name(&path)
                    ),
                )),
            );
        };
        if let Some(reason) = refusal(entry, *state, target, step.is_some()) {
            return answer(
                &reply,
                Err(ControlError::new(ErrorCode::NotSupported, reason)),
            );
        }
        if running {
            return answer(
                &reply,
                Err(ControlError::new(
                    ErrorCode::NotSupported,
                    "The agent is running a turn. Undo works once the turn ends.",
                )),
            );
        }
        if !can_edit {
            return answer(
                &reply,
                Err(ControlError::new(
                    ErrorCode::NotSupported,
                    "This tab has no editor the history can write to.",
                )),
            );
        }
        let output = |action: &str, undo_step: Option<String>, message: String| UndoOutput {
            path: path.to_string_lossy().into_owned(),
            step: entry.id.clone(),
            summary: entry.summary.clone(),
            undo_step,
            action: action.to_string(),
            dry_run,
            message,
        };
        if dry_run {
            let message = format!("A step of {} would be undone.", file_name(&path));
            return answer(&reply, to_value(output("would_undo", None, message)));
        }
        let name = file_name(&path);
        let summary_of = output("undone", None, String::new());
        // Wait for the chat's own answer: the history runs on the chat's thread.
        let (done, answered) = oneshot::channel();
        let done = Rc::new(RefCell::new(Some(done)));
        let subscription = cx.subscribe(&chat, move |_, _, event: &ChatPanelEvent, _| {
            if let ChatPanelEvent::UndoFinished(result) = event
                && let Some(done) = done.borrow_mut().take()
            {
                let _ = done.send(result.clone());
            }
        });
        let id = entry.id.clone();
        chat.update(cx, |chat, cx| chat.undo(Some(id), cx));
        cx.spawn_in(window, async move |_, cx| {
            let timer = cx.background_executor().timer(UNDO_TIMEOUT);
            let result = futures::select! {
                result = answered.fuse() => result.ok(),
                _ = timer.fuse() => None,
            };
            drop(subscription);
            let result = match result {
                Some(Ok(undo)) => to_value(UndoOutput {
                    undo_step: Some(undo.id),
                    message: format!("Undid a step of {name}."),
                    ..summary_of
                }),
                Some(Err(err)) => Err(ControlError::new(
                    ErrorCode::NotSupported,
                    format!("{name} was not changed. {err}"),
                )),
                None => Err(ControlError::new(
                    ErrorCode::Timeout,
                    "The history did not answer in time. Run `margin history` to see whether the undo happened.",
                )),
            };
            answer(&reply, result);
        })
        .detach();
    }

    pub(super) fn control_screenshot(
        &mut self,
        call: ScreenshotCall,
        dry_run: bool,
        reply: Sender<Reply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ScreenshotCall { path, out, focus } = call;
        let name = file_name(&path);
        let Some(ix) = self.tab_for_file(&path) else {
            return answer(&reply, Err(not_open(&path)));
        };
        let in_front = self.active == Some(ix);
        let extension = matches!(self.tabs[ix].editor, TabEditor::Extension(_));
        if !in_front && !extension && !focus {
            return answer(
                &reply,
                Err(ControlError::new(
                    ErrorCode::NotSupported,
                    format!("{name} is not the tab in front, and its editor can only be taken while it shows."),
                )
                .with_hint("Add `--focus` to bring the tab to the front first.")),
            );
        }
        let bring_front = !in_front && focus;
        // An extension tab behind keeps its last frame. One that was never shown has none, so
        // Margin starts its editor behind the front tab and waits a moment for the first frame.
        if !in_front
            && !focus
            && let TabEditor::Extension(view) = &self.tabs[ix].editor
            && view.read(cx).frame_rgba().is_none()
        {
            let view = view.clone();
            let no_frame = move |hint: &'static str| {
                ControlError::new(
                    ErrorCode::NotSupported,
                    format!("The editor of {name} has not drawn a frame yet."),
                )
                .with_hint(hint)
            };
            if !dry_run {
                self.start_editor(ix, window, cx);
            }
            let link = view.read(cx).link();
            if dry_run || !link.is_opening() {
                return answer(
                    &reply,
                    Err(no_frame("Add `--focus` to bring the tab to the front.")),
                );
            }
            let id = self.tabs[ix].id;
            let meta = ShotMeta {
                path: path.to_string_lossy().into_owned(),
                out: out.to_string_lossy().into_owned(),
                focused: false,
            };
            cx.spawn_in(window, async move |this, cx| {
                let deadline = std::time::Instant::now() + FRAME_WAIT;
                while view.read_with(cx, |view, _| view.frame_rgba().is_none())
                    && link.is_opening_or_running()
                    && std::time::Instant::now() < deadline
                {
                    cx.background_executor().timer(FRAME_POLL).await;
                }
                this.update_in(cx, |this, window, cx| {
                    let result = if view.read(cx).frame_rgba().is_some() {
                        this.take_picture(id, Source::Frame, window, cx)
                    } else {
                        Err(no_frame(
                            "Margin started its editor behind the front tab. Try again in a moment, or add `--focus`.",
                        ))
                    };
                    this.write_picture(result, out, meta, reply, cx);
                })
                .ok();
            })
            .detach();
            return;
        }
        let source = if in_front || bring_front {
            Source::Window
        } else {
            Source::Frame
        };
        let meta = ShotMeta {
            path: path.to_string_lossy().into_owned(),
            out: out.to_string_lossy().into_owned(),
            focused: bring_front,
        };
        if dry_run {
            let message = format!(
                "A picture of {name} would be written to {}{}.",
                out.display(),
                if bring_front {
                    ", after the tab comes to the front"
                } else {
                    ""
                }
            );
            return answer(&reply, to_value(meta.output(source, None, true, message)));
        }
        let id = self.tabs[ix].id;
        if !bring_front {
            let result = self.take_picture(id, source, window, cx);
            return self.write_picture(result, out, meta, reply, cx);
        }
        self.activate(ix, window, cx);
        window.activate_window();
        cx.activate(true);
        // The window draws the tab it switched to on one of the next frames.
        let (drawn, drawn_rx) = oneshot::channel();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                let _ = drawn.send(());
            });
        });
        window.refresh();
        cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().timer(DRAW_WAIT);
            futures::select! {
                _ = drawn_rx.fuse() => {}
                _ = timer.fuse() => {}
            }
            this.update_in(cx, |this, window, cx| {
                let result = this.take_picture(id, Source::Window, window, cx);
                this.write_picture(result, out, meta, reply, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Reads the picture of tab `id` on the GPUI thread. A tab in front is read from the window,
    /// and an extension editor falls back to its last frame where the window cannot be read.
    fn take_picture(
        &self,
        id: super::TabId,
        source: Source,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<(window_shot::Frame, Source), ControlError> {
        let ix = self
            .index_of(id)
            .ok_or_else(|| ControlError::internal("The tab closed before the picture."))?;
        let from_frame = |view: &gpui::Entity<crate::extensions::view::ExtensionView>,
                          cx: &Context<Self>| {
            match view.read(cx).frame_rgba() {
                Some(Ok((width, height, rgba))) => Ok((
                    window_shot::Frame {
                        width,
                        height,
                        rgba,
                    },
                    Source::Frame,
                )),
                Some(Err(err)) => Err(ControlError::internal(format!("{err:#}"))),
                None => Err(ControlError::new(
                    ErrorCode::NotSupported,
                    "The editor has not drawn a frame yet.",
                )),
            }
        };
        if source == Source::Frame {
            return match &self.tabs[ix].editor {
                TabEditor::Extension(view) => from_frame(view, cx),
                _ => Err(ControlError::new(
                    ErrorCode::NotSupported,
                    "Only an extension editor keeps a frame while it is behind.",
                )),
            };
        }
        match window_shot::capture_window(window) {
            Ok(frame) => Ok((frame, Source::Window)),
            Err(err) => match &self.tabs[ix].editor {
                TabEditor::Extension(view) if matches!(err, ShotError::Unavailable(_)) => {
                    from_frame(view, cx)
                }
                _ => Err(match err {
                    ShotError::Unavailable(text) => {
                        ControlError::new(ErrorCode::NotSupported, text)
                    }
                    ShotError::Failed(text) => ControlError::internal(text),
                }),
            },
        }
    }

    /// Encodes and writes the picture off the GPUI thread, then answers.
    fn write_picture(
        &self,
        picture: Result<(window_shot::Frame, Source), ControlError>,
        out: PathBuf,
        meta: ShotMeta,
        reply: Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        let (frame, source) = match picture {
            Ok(picture) => picture,
            Err(err) => return answer(&reply, Err(err)),
        };
        cx.background_spawn(async move {
            let result = encode_png(&frame)
                .and_then(|png| write_new_file(&out, &png).map(|()| png.len() as u64))
                .map_err(|err| ControlError::internal(format!("{}: {err}", out.display())))
                .and_then(|bytes| {
                    let message = format!(
                        "Wrote {} ({}x{}).",
                        out.display(),
                        frame.width,
                        frame.height
                    );
                    to_value(meta.output(
                        source,
                        Some((frame.width, frame.height, bytes)),
                        false,
                        message,
                    ))
                });
            answer(&reply, result);
        })
        .detach();
    }
}

/// What a screenshot's result says besides the picture.
struct ShotMeta {
    path: String,
    out: String,
    focused: bool,
}

impl ShotMeta {
    fn output(
        &self,
        source: Source,
        size: Option<(u32, u32, u64)>,
        dry_run: bool,
        message: String,
    ) -> ScreenshotOutput {
        ScreenshotOutput {
            path: self.path.clone(),
            out: self.out.clone(),
            source: source.as_str().to_string(),
            focused: self.focused,
            width: size.map(|s| s.0),
            height: size.map(|s| s.1),
            bytes: size.map(|s| s.2),
            dry_run,
            message,
        }
    }
}

/// Why `undo` refuses a step, or `None` when it works on it.
fn refusal(entry: &HistoryEntry, state: StepState, at: usize, named: bool) -> Option<String> {
    if state.can_undo {
        return None;
    }
    let reason = if state.undone {
        "That step was undone already."
    } else if matches!(entry.kind, margin_agent::history::EntryKind::Undo { .. }) {
        "That step is an undo. Undo works on a change."
    } else if !entry.is_agent() {
        "That step is the person's own edit. Undo works on an agent's step."
    } else if at > 0 {
        "A later step changed the file, so undoing this one would discard it too. Undo works on the newest step."
    } else {
        "That step cannot be undone."
    };
    Some(if named {
        reason.to_string()
    } else {
        format!("The newest step cannot be undone. {reason}")
    })
}

fn step_info(entry: &HistoryEntry, state: StepState) -> StepInfo {
    let (kind, agent) = match &entry.by {
        Author::Agent { agent } => ("agent", Some(agent.clone())),
        Author::Person => ("person", None),
    };
    StepInfo {
        id: entry.id.clone(),
        kind: kind.to_string(),
        agent,
        action: match entry.kind {
            margin_agent::history::EntryKind::Change => "change",
            margin_agent::history::EntryKind::Undo { .. } => "undo",
        }
        .to_string(),
        summary: entry.summary.clone(),
        when: iso_utc(entry.time_ms),
        undone: state.undone,
        can_undo: state.can_undo,
    }
}

fn encode_png(frame: &window_shot::Frame) -> Result<Vec<u8>, std::io::Error> {
    let mut png = Vec::new();
    let mut encoder = ::png::Encoder::new(&mut png, frame.width, frame.height);
    encoder.set_color(::png::ColorType::Rgba);
    encoder.set_depth(::png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer
        .write_image_data(&frame.rgba)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)?;
    Ok(png)
}

/// Writes `bytes` to a new file next to `target` and renames it over `target`. The temporary
/// file is created exclusively, so a link planted at its name is refused, and the rename replaces
/// a link at `target` instead of writing through it.
pub(super) fn write_new_file(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = target.parent().unwrap_or(Path::new("."));
    let name = file_name(target);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        ".{name}.{}-{nanos}.margin-shot",
        std::process::id()
    ));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, target)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
