//! The window's side of the control connection: one handler per command that `margin <command>`
//! sends. Every handler does a bounded amount of work on the GPUI thread. A request never raises
//! the window or switches the tab, except `open --focus`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{AppContext as _, Context, Window};
use margin_control::commands::files::{
    LineRange, ListOutput, OpenOutput, ReadOutput, TabInfo, slice_lines,
};
use margin_control::{Call, ControlError, ErrorCode, Reply};
use serde::Serialize;
use serde_json::Value;

use super::{MarginWindow, Tab, TabEditor, file_name};
use crate::control::ControlRequest;
use crate::editors::TextKind;

/// The largest file `read` returns from disk.
const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;

impl MarginWindow {
    /// Starts answering control requests. The window keeps the task for as long as it lives.
    pub fn attach_control(
        &mut self,
        requests: UnboundedReceiver<ControlRequest>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut requests = requests;
        let task = cx.spawn_in(window, async move |this, cx| {
            while let Some(request) = requests.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    this.handle_control(request, window, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self._tasks.push(task);
    }

    fn handle_control(
        &mut self,
        request: ControlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ControlRequest {
            prepared,
            reply,
            wait,
            ..
        } = request;
        let dry_run = prepared.dry_run;
        let sender = prepared.client.sender.clone();
        match prepared.call {
            Call::Open { path, focus } => {
                let result = self.control_open(&path, focus, dry_run, window, cx);
                answer(&reply, result);
            }
            Call::List => answer(&reply, Ok(self.control_list(cx))),
            Call::Read { path, lines } => self.control_read(path, lines, reply, cx),
            Call::Send(call) => self.control_send(call, dry_run, sender, reply, wait, window, cx),
            Call::Wait { path, timeout } => self.control_wait(path, timeout, reply, wait, cx),
            Call::Stop { path } => self.control_stop(path, dry_run, reply, window, cx),
            Call::Chat(call) => self.control_chat(call, reply, wait, cx),
        }
    }

    fn control_open(
        &mut self,
        path: &Path,
        focus: bool,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, ControlError> {
        let name = file_name(path);
        let existing = self.tab_for_path(path);
        if existing.is_none() {
            match std::fs::metadata(path) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => {
                    return Err(ControlError::new(
                        ErrorCode::NotSupported,
                        "The path is not a regular file.",
                    ));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ControlError::new(
                        ErrorCode::NotFound,
                        format!("{} does not exist.", path.display()),
                    ));
                }
                Err(err) => {
                    return Err(ControlError::internal(format!("{}: {err}", path.display())));
                }
            }
        }
        let output =
            |action: &str, focused: bool, editor: Option<String>, message: String| OpenOutput {
                path: path.to_string_lossy().into_owned(),
                name: name.clone(),
                action: action.to_string(),
                dry_run,
                focused,
                editor,
                message,
            };
        if dry_run {
            let (action, editor, message) = match existing {
                Some(ix) => (
                    "would_use_open_tab",
                    Some(editor_id(&self.tabs[ix], cx)),
                    format!("{name} is open already. Nothing would open."),
                ),
                None => (
                    "would_open",
                    None,
                    format!("{name} would open in a new tab, behind the tab in front."),
                ),
            };
            return to_value(output(action, false, editor, message));
        }
        let (action, ix) = match existing {
            Some(ix) => ("already_open", ix),
            None => {
                // With no tab in front, the new tab is the one the window shows.
                let activate = focus || self.active.is_none();
                let ix = self
                    .open_file_tab(path, activate, window, cx)
                    .map_err(|err| ControlError::internal(format!("{err:#}")))?;
                ("opened", ix)
            }
        };
        if focus {
            self.activate(ix, window, cx);
            window.activate_window();
            cx.activate(true);
        }
        let focused = self.active == Some(ix);
        let editor = editor_id(&self.tabs[ix], cx);
        let message = match (action, focused) {
            ("opened", true) => format!("Opened {name} in front."),
            ("opened", false) => format!("Opened {name} in a tab behind the tab in front."),
            (_, true) => format!("{name} is open in front."),
            _ => format!("{name} is open already."),
        };
        to_value(output(action, focused, Some(editor), message))
    }

    /// Opens `path` in a new tab. With `activate` false the tab in front stays in front.
    pub(super) fn open_file_tab(
        &mut self,
        path: &Path,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<usize> {
        let path = super::absolute(path)?;
        let (spec, text) = self.editor_for(&path, cx)?;
        self.watcher.watch(&path);
        self.note_recent(&path);
        self.push_tab_with(Some(path), String::new(), spec, text, activate, window, cx);
        Ok(self.tabs.len() - 1)
    }

    /// A tab added without activating it: its extension view stays hidden and a preview pauses,
    /// as `activate` does for every tab that is not in front.
    pub(super) fn settle_background_tab(&mut self, ix: usize, cx: &mut Context<Self>) {
        match &self.tabs[ix].editor {
            TabEditor::Extension(view) => view.update(cx, |view, cx| view.set_hidden(true, cx)),
            TabEditor::Preview(preview) => preview.update(cx, |preview, cx| preview.pause(cx)),
            _ => {}
        }
        self.save_session();
        cx.notify();
    }

    fn control_list(&self, cx: &Context<Self>) -> Value {
        let tabs = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let chat = tab.chat.read(cx);
                TabInfo {
                    path: tab.file_path().map(|p| p.to_string_lossy().into_owned()),
                    name: tab.name(),
                    dirty: tab.is_dirty(cx),
                    active: self.active == Some(ix),
                    editor: editor_id(tab, cx),
                    agent: chat.agent().map(str::to_string),
                    agent_state: chat.agent_state().to_string(),
                }
            })
            .collect();
        serde_json::to_value(ListOutput { tabs }).unwrap_or(Value::Null)
    }

    fn control_read(
        &mut self,
        path: PathBuf,
        lines: Option<LineRange>,
        reply: Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tab_for_path(&path) {
            match &self.tabs[ix].editor {
                TabEditor::Text(editor) => {
                    let text = editor.read(cx).text(cx);
                    answer(&reply, read_output(&path, "editor", &text, lines));
                    return;
                }
                // The extension keeps the document in its own process, so the file on disk is
                // what can be read.
                TabEditor::Extension(_) => {}
                TabEditor::Preview(_) | TabEditor::Install(_) | TabEditor::Unsupported => {
                    answer(
                        &reply,
                        Err(ControlError::new(
                            ErrorCode::NotSupported,
                            "This tab has no text to read.",
                        )),
                    );
                    return;
                }
            }
        }
        // A file without a text tab is read from disk, off the GPUI thread.
        cx.background_spawn(async move {
            let result = read_disk(&path).and_then(|text| read_output(&path, "disk", &text, lines));
            answer(&reply, result);
        })
        .detach();
    }
}

fn read_disk(path: &Path) -> Result<String, ControlError> {
    let meta = std::fs::metadata(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => ControlError::new(
            ErrorCode::NotFound,
            format!("{} does not exist.", path.display()),
        ),
        _ => ControlError::internal(format!("{}: {err}", path.display())),
    })?;
    if !meta.is_file() {
        return Err(ControlError::new(
            ErrorCode::NotSupported,
            "The path is not a regular file.",
        ));
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(ControlError::new(
            ErrorCode::NotSupported,
            format!("The file is larger than {} MiB.", MAX_READ_BYTES >> 20),
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|err| ControlError::internal(format!("{}: {err}", path.display())))?;
    String::from_utf8(bytes)
        .map_err(|_| ControlError::new(ErrorCode::NotSupported, "The file is not UTF-8 text."))
}

fn read_output(
    path: &Path,
    source: &str,
    text: &str,
    lines: Option<LineRange>,
) -> Result<Value, ControlError> {
    let slice = slice_lines(text, lines);
    to_value(ReadOutput {
        path: path.to_string_lossy().into_owned(),
        source: source.to_string(),
        text: slice.text,
        total_lines: slice.total_lines,
        first_line: slice.first_line,
        last_line: slice.last_line,
        truncated: slice.truncated,
    })
}

/// The id of the editor that shows a tab, as `list` reports it.
fn editor_id(tab: &Tab, cx: &gpui::App) -> String {
    match &tab.editor {
        TabEditor::Text(editor) => match editor.read(cx).kind() {
            TextKind::Markdown => "markdown",
            TextKind::Html => "html",
            TextKind::Code(_) => "code",
            TextKind::Plain => "plain",
        }
        .to_string(),
        TabEditor::Extension(view) => view.read(cx).editor().id.to_string(),
        TabEditor::Preview(_) => "preview".to_string(),
        TabEditor::Install(id) => id.clone(),
        TabEditor::Unsupported => "none".to_string(),
    }
}

fn to_value<T: Serialize>(value: T) -> Result<Value, ControlError> {
    serde_json::to_value(value).map_err(|err| ControlError::internal(err.to_string()))
}

fn answer(reply: &Sender<Reply>, result: Result<Value, ControlError>) {
    let _ = reply.send(match result {
        Ok(value) => Reply::Ok(value),
        Err(err) => Reply::Err(err),
    });
}
