//! The window's side of `margin tools` and `margin call`. Both run the tools the file's own agent
//! gets, through the same `FilteredTools` the chat keeps (`ChatPanel::document_tools`).
//!
//! A tool call blocks: the text tools wait for the GPUI thread to answer an edit, and an extension
//! tool waits for its editor. So the GPUI thread never runs one. A tool that only reads runs on a
//! thread of its own, since it cannot disturb a turn. A tool that changes the document is refused
//! while the agent is in a turn and otherwise runs in the file's chat actor, which takes commands
//! one at a time. Either way the connection thread waits for the answer (`WaitPlan::Job`), and a
//! second thread enforces the call's time limit.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use base64::Engine as _;
use gpui::{Context, Window};
use margin_agent::tool_input;
use margin_agent::tools::{CONTENT_RESULT, FilteredTools, IMAGE_RESULT, ToolError, is_read_only};
use margin_control::commands::tools::{
    CallOutput, CallToolCall, ToolDetail, ToolSummary, ToolsCall, ToolsOutput,
};
use margin_control::{ControlError, ErrorCode, Reply};
use serde_json::Value;

use super::control::{answer, to_value};
use super::control_chat::require_file;
use super::control_document::write_new_file;
use super::{MarginWindow, file_name};
use crate::chat::actor::CALL_NOT_STARTED;
use crate::chat::control::{WaitPlan, Waiter};

/// The longest `summary` of a tool, in characters.
const SUMMARY_CHARS: usize = 120;

/// A file's tab, whether this request opened it, and the tools its chat holds.
struct Target {
    ix: usize,
    opened: bool,
    tools: Arc<FilteredTools>,
}

impl MarginWindow {
    pub(super) fn control_tools(
        &mut self,
        call: ToolsCall,
        reply: Sender<Reply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.tools_inner(call, window, cx);
        answer(&reply, result);
    }

    fn tools_inner(
        &mut self,
        call: ToolsCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, ControlError> {
        let target = self.tools_target(&call.path, window, cx)?;
        let path = call.path.to_string_lossy().into_owned();
        let output = match &call.name {
            None => ToolsOutput {
                path,
                opened: target.opened,
                tools: Some(
                    target
                        .tools
                        .visible_tools()
                        .iter()
                        .map(summary_of)
                        .collect(),
                ),
                tool: None,
            },
            Some(name) => {
                let tool = target
                    .tools
                    .visible_tool(name)
                    .ok_or_else(|| unknown_tool(name, &call.path))?;
                ToolsOutput {
                    path,
                    opened: target.opened,
                    tools: None,
                    tool: Some(detail_of(&tool)),
                }
            }
        };
        to_value(output)
    }

    /// Finds the file's tab, or opens one behind the tab in front, starts its editor and takes the
    /// tools of its chat.
    fn tools_target(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Target, ControlError> {
        let existing = self.tab_for_path(path);
        if existing.is_none() {
            require_file(path)?;
        }
        let ix = match existing {
            Some(ix) => ix,
            None => {
                // With no tab in front, the new tab is the one the window shows.
                let activate = self.active.is_none();
                self.open_file_tab(path, activate, window, cx)
                    .map_err(|err| ControlError::internal(format!("{err:#}")))?
            }
        };
        // An editor opens its document only once a frame has laid it out, and a tab behind the
        // front tab gets none.
        self.start_editor(ix, window, cx);
        let tools = self
            .tabs
            .get(ix)
            .and_then(|tab| tab.chat.read(cx).document_tools())
            .ok_or_else(|| ControlError::internal("The file's chat is not running."))?;
        Ok(Target {
            ix,
            opened: existing.is_none(),
            tools,
        })
    }

    pub(super) fn control_call(
        &mut self,
        call: CallToolCall,
        dry_run: bool,
        reply: Sender<Reply>,
        wait: Sender<Waiter>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.call_inner(call, dry_run, window, cx) {
            Ok(Started::Done(value)) => answer(&reply, Ok(value)),
            Ok(Started::Job(result)) => {
                // The connection thread replaces this answer with the job's.
                let (_unused, feed) = mpsc::channel();
                let _ = wait.send(Waiter {
                    feed,
                    plan: WaitPlan::Job { result },
                });
                answer(&reply, Ok(Value::Null));
            }
            Err(err) => answer(&reply, Err(err)),
        }
    }

    fn call_inner(
        &mut self,
        call: CallToolCall,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Started, ControlError> {
        let path = call.path.clone();
        let name = file_name(&path);
        let target = self.tools_target(&path, window, cx)?;
        let Some(tool) = target.tools.visible_tool(&call.tool) else {
            return Err(unknown_tool(&call.tool, &path));
        };
        let schema = tool.get("inputSchema").cloned().unwrap_or(Value::Null);
        if let Err(err) = tool_input::check(&schema, &call.input) {
            return Err(ControlError::bad_input(format!(
                "The input does not fit the schema of {}. {}: {}.",
                call.tool, err.field, err.message
            ))
            .with_hint(format!(
                "Run `margin tools {name} {}` to see the input schema.",
                call.tool
            )));
        }
        let read_only = is_read_only(&tool);
        let output = CallOutput {
            path: path.to_string_lossy().into_owned(),
            tool: call.tool.clone(),
            read_only,
            opened: target.opened,
            result: None,
            out: None,
            bytes: None,
            dry_run,
            message: String::new(),
        };
        if dry_run {
            let message = format!(
                "Would run {} on {name}. The input fits its schema and nothing was called.",
                call.tool
            );
            return Ok(Started::Done(to_value(CallOutput { message, ..output })?));
        }
        let Some(chat) = self.tabs.get(target.ix).map(|tab| tab.chat.clone()) else {
            return Err(ControlError::internal("The tab closed before the call."));
        };
        let deadline = Instant::now() + Duration::from_secs(call.timeout);
        let (answer_tx, answer_rx) = mpsc::channel::<Result<Value, ToolError>>();
        if read_only {
            let tools = target.tools.clone();
            let (tool_name, args) = (call.tool.clone(), call.input.clone());
            std::thread::Builder::new()
                .name("margin-call".into())
                .spawn(move || {
                    let _ = answer_tx.send(tools.call(&tool_name, args));
                })
                .map_err(|err| {
                    ControlError::internal(format!("Couldn't start the tool call: {err}."))
                })?;
        } else {
            let chat = chat.read(cx);
            if chat.in_turn() {
                return Err(ControlError::new(
                    ErrorCode::Busy,
                    format!(
                        "The agent of {name} is working, so {} cannot change the file now.",
                        call.tool
                    ),
                )
                .with_hint(format!(
                    "Run `margin wait {name}` until the turn ends, then call again. Tools that only read, marked read_only, run during a turn."
                )));
            }
            if !chat.send_tool_call(call.tool.clone(), call.input.clone(), deadline, answer_tx) {
                return Err(ControlError::internal("The file's chat is not running."));
            }
        }
        let (tx, rx) = mpsc::channel();
        let finish = Finish {
            output,
            name,
            out: call.out.clone(),
            seconds: call.timeout,
        };
        std::thread::Builder::new()
            .name("margin-call-answer".into())
            .spawn(move || {
                let left = deadline.saturating_duration_since(Instant::now());
                let reply = finish.reply(answer_rx.recv_timeout(left));
                let _ = tx.send(reply);
            })
            .map_err(|err| {
                ControlError::internal(format!("Couldn't start the tool call: {err}."))
            })?;
        Ok(Started::Job(rx))
    }
}

/// How the handler ends: with the answer, or with a job whose answer comes later.
enum Started {
    Done(Value),
    Job(mpsc::Receiver<Reply>),
}

/// What turns a tool's answer into the reply of `call`.
struct Finish {
    output: CallOutput,
    name: String,
    out: Option<std::path::PathBuf>,
    seconds: u64,
}

impl Finish {
    fn reply(self, answer: Result<Result<Value, ToolError>, mpsc::RecvTimeoutError>) -> Reply {
        match self.finish(answer) {
            Ok(value) => Reply::Ok(value),
            Err(err) => Reply::Err(err),
        }
    }

    fn finish(
        self,
        answer: Result<Result<Value, ToolError>, mpsc::RecvTimeoutError>,
    ) -> Result<Value, ControlError> {
        let tool = self.output.tool.clone();
        let timed_out = || {
            ControlError::new(
                ErrorCode::Timeout,
                format!(
                    "{tool} did not finish within {} s. The call may still finish in the editor, so read the file before calling again.",
                    self.seconds
                ),
            )
        };
        let result = match answer {
            Ok(Ok(value)) => value,
            Ok(Err(err)) if err.0 == CALL_NOT_STARTED => return Err(timed_out()),
            Ok(Err(err)) => {
                return Err(ControlError::new(
                    ErrorCode::ToolFailed,
                    format!("{tool} failed on {}: {}", self.name, err.0),
                ));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(timed_out()),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(ControlError::internal(
                    "The file's chat closed before the tool answered.",
                ));
            }
        };
        let mut output = self.output;
        let (image, text) = split_content(&result);
        if let Some(image) = image {
            let Some(out) = &self.out else {
                return Err(ControlError::bad_input(format!(
                    "{tool} returns a picture, so the call needs `-o <png>` to say where to write it."
                ))
                .with_hint("Run the call again with `-o shot.png`, inside the current folder."));
            };
            let png = decode_png(image).map_err(|err| {
                ControlError::internal(format!("{tool} sent a bad picture: {err}"))
            })?;
            write_new_file(out, &png)
                .map_err(|err| ControlError::internal(format!("{}: {err}", out.display())))?;
            output.out = Some(out.to_string_lossy().into_owned());
            output.bytes = Some(png.len() as u64);
            output.message = format!(
                "Ran {tool} on {} and wrote {} ({} bytes).",
                self.name,
                out.display(),
                png.len()
            );
            if !text.is_empty() {
                output.result = Some(Value::String(text.join("\n")));
            }
        } else {
            let result = if result.get(CONTENT_RESULT).is_some() {
                Value::String(text.join("\n"))
            } else {
                result
            };
            output.message = if self.out.is_some() {
                format!(
                    "Ran {tool} on {}. It returned no picture, so nothing was written to the `-o` file.",
                    self.name
                )
            } else if output.read_only {
                format!("Ran {tool} on {}.", self.name)
            } else {
                format!(
                    "Ran {tool} on {}. The tab has unsaved changes. Run `margin save` to write the file.",
                    self.name
                )
            };
            output.result = Some(result);
        }
        to_value(output)
    }
}

/// The picture of a tool result and its text blocks. A result without a picture has none.
fn split_content(result: &Value) -> (Option<&Value>, Vec<&str>) {
    if let Some(image) = result.get(IMAGE_RESULT) {
        return (Some(image), Vec::new());
    }
    let mut image = None;
    let mut text = Vec::new();
    for block in result
        .get(CONTENT_RESULT)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match block.get("type").and_then(Value::as_str) {
            Some("image") => {
                image = image.or(Some(block));
            }
            _ => text.extend(block.get("text").and_then(Value::as_str)),
        }
    }
    (image, text)
}

fn decode_png(image: &Value) -> Result<Vec<u8>, String> {
    let data = image
        .get("data")
        .and_then(Value::as_str)
        .ok_or("it has no data")?;
    let mime = image.get("mimeType").and_then(Value::as_str);
    if mime.is_some_and(|m| m != "image/png") {
        return Err(format!(
            "its type is {}, not a PNG",
            mime.unwrap_or_default()
        ));
    }
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|err| err.to_string())
}

fn unknown_tool(tool: &str, path: &std::path::Path) -> ControlError {
    ControlError::new(
        ErrorCode::UnknownTool,
        format!("{} has no tool named {tool:?} for agents.", file_name(path)),
    )
}

/// The first sentence of a description, cut at `SUMMARY_CHARS`.
fn first_sentence(description: &str) -> String {
    let line = description.lines().next().unwrap_or_default().trim();
    let end = line
        .char_indices()
        .find(|(at, c)| {
            matches!(c, '.' | '!' | '?')
                && line[at + c.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map_or(line.len(), |(at, c)| at + c.len_utf8());
    let sentence = line[..end].trim();
    if sentence.chars().count() <= SUMMARY_CHARS {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(SUMMARY_CHARS - 3).collect();
    format!("{}...", cut.trim_end())
}

fn summary_of(tool: &Value) -> ToolSummary {
    ToolSummary {
        name: text_of(tool, "name"),
        summary: first_sentence(&text_of(tool, "description")),
        read_only: is_read_only(tool),
    }
}

fn detail_of(tool: &Value) -> ToolDetail {
    ToolDetail {
        name: text_of(tool, "name"),
        description: text_of(tool, "description"),
        read_only: is_read_only(tool),
        input_schema: tool
            .get("inputSchema")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({"type": "object", "properties": {}})),
        title: tool
            .pointer("/annotations/title")
            .and_then(Value::as_str)
            .map(str::to_string),
    }
}

fn text_of(tool: &Value, key: &str) -> String {
    tool.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_summary_is_the_first_sentence_and_at_most_120_characters() {
        assert_eq!(
            first_sentence("Read the document. Give a range.\nMore."),
            "Read the document."
        );
        assert_eq!(first_sentence("No full stop"), "No full stop");
        assert_eq!(
            first_sentence("Reads v1.2 files. More."),
            "Reads v1.2 files."
        );
        let long = "word ".repeat(60);
        let summary = first_sentence(&long);
        assert!(summary.chars().count() <= SUMMARY_CHARS, "{summary}");
        assert!(summary.ends_with("..."));
        assert_eq!(first_sentence(""), "");
    }

    fn finish(out: Option<std::path::PathBuf>) -> Finish {
        Finish {
            output: CallOutput {
                path: "/n.html".into(),
                tool: "render_page".into(),
                read_only: true,
                opened: false,
                result: None,
                out: None,
                bytes: None,
                dry_run: false,
                message: String::new(),
            },
            name: "n.html".into(),
            out,
            seconds: 5,
        }
    }

    fn picture() -> Value {
        margin_agent::tools::png_result(&[0x89, b'P', b'N', b'G'])
    }

    #[test]
    fn a_picture_without_out_is_bad_input_with_a_hint_to_pass_it() {
        let err = finish(None).finish(Ok(Ok(picture()))).unwrap_err();
        assert_eq!(err.code, ErrorCode::BadInput);
        assert!(err.hint.unwrap_or_default().contains("-o"));
    }

    #[test]
    fn a_picture_goes_to_the_out_file() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        let value = finish(Some(out.clone())).finish(Ok(Ok(picture()))).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [0x89, b'P', b'N', b'G']);
        assert_eq!(value["out"], out.to_string_lossy().as_ref());
        assert_eq!(value["bytes"], 4);
        assert!(value.get("result").is_none());
    }

    #[test]
    fn a_picture_with_text_writes_the_first_picture_and_keeps_the_text() {
        use margin_agent::tools::content_result;
        let content = || {
            content_result(vec![
                json!({"type": "text", "text": "frame 12"}),
                json!({"type": "image", "data": "iVBORw==", "mimeType": "image/png"}),
                json!({"type": "image", "data": "AAAA", "mimeType": "image/png"}),
                json!({"type": "text", "text": "320x180"}),
            ])
        };
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("shot.png");
        let value = finish(Some(out.clone())).finish(Ok(Ok(content()))).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), [0x89, b'P', b'N', b'G']);
        assert_eq!(value["result"], "frame 12\n320x180");
        assert_eq!(value["bytes"], 4);
        let err = finish(None).finish(Ok(Ok(content()))).unwrap_err();
        assert_eq!(err.code, ErrorCode::BadInput);
        assert!(err.message.contains("-o <png>"));
    }

    #[test]
    fn a_text_result_is_data_in_result() {
        let value = finish(None).finish(Ok(Ok(json!("1\tline\n")))).unwrap();
        assert_eq!(value["result"], "1\tline\n");
        assert_eq!(value["dry_run"], false);
        let value = finish(None).finish(Ok(Ok(Value::Null))).unwrap();
        assert!(value["result"].is_null());
    }

    #[test]
    fn a_tool_error_is_tool_failed_and_a_late_answer_is_a_timeout() {
        let err = finish(None)
            .finish(Ok(Err(ToolError::new("old_text was not found"))))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::ToolFailed);
        assert!(err.message.contains("old_text was not found"));
        for answer in [
            Err(mpsc::RecvTimeoutError::Timeout),
            Ok(Err(ToolError::new(CALL_NOT_STARTED))),
        ] {
            let err = finish(None).finish(answer).unwrap_err();
            assert_eq!(err.code, ErrorCode::Timeout);
            assert!(err.message.contains("read the file before calling again"));
        }
    }
}
