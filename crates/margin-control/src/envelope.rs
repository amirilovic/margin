//! The request and reply lines, and the error codes.
//!
//! Newline-delimited JSON over the socket, one request per connection. A request is one line. The
//! reply is zero or more `{"event":{...}}` lines and then one final line, either
//! `{"ok":true,"result":{...}}` or `{"ok":false,"error":{"code","message","hint"}}`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The protocol version a request carries in `v`.
pub const VERSION: u32 = 1;

/// Who sends a request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Client {
    /// The name shown with messages from outside. Empty means the CLI's own default.
    #[serde(default)]
    pub sender: Option<String>,
    /// The CLI saw `MARGIN_AGENT=1`: it runs inside an agent that Margin started.
    #[serde(default)]
    pub inside_agent: bool,
}

/// One request line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub v: u32,
    pub command: String,
    #[serde(default = "empty_object")]
    pub input: Value,
    #[serde(default)]
    pub dry_run: bool,
    /// Top-level fields of the result to keep. `None` keeps all.
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    /// The caller's current folder, to resolve relative paths.
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub client: Client,
}

fn empty_object() -> Value {
    json!({})
}

impl Request {
    pub fn new(command: &str, input: Value) -> Self {
        Self {
            v: VERSION,
            command: command.to_string(),
            input,
            dry_run: false,
            fields: None,
            cwd: None,
            client: Client::default(),
        }
    }

    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).unwrap_or_default();
        line.push('\n');
        line
    }
}

/// Every error code. A code is never renamed or renumbered; tasks only add to the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Internal,
    BadInput,
    UnknownField,
    BadPath,
    UnknownCommand,
    NotFound,
    NotOpen,
    UnknownRequest,
    UnknownAgent,
    UnknownModel,
    UnsavedChanges,
    FileExists,
    InsideAgent,
    NoAgent,
    NotSupported,
    StartFailed,
    Timeout,
    UnsupportedPlatform,
    ExportFailed,
    UnknownExtension,
    InstallFailed,
    UnknownStep,
    UnknownTool,
    Busy,
    ToolFailed,
}

impl ErrorCode {
    pub const ALL: [ErrorCode; 25] = [
        ErrorCode::Internal,
        ErrorCode::BadInput,
        ErrorCode::UnknownField,
        ErrorCode::BadPath,
        ErrorCode::UnknownCommand,
        ErrorCode::NotFound,
        ErrorCode::NotOpen,
        ErrorCode::UnknownRequest,
        ErrorCode::UnknownAgent,
        ErrorCode::UnknownModel,
        ErrorCode::UnsavedChanges,
        ErrorCode::FileExists,
        ErrorCode::InsideAgent,
        ErrorCode::NoAgent,
        ErrorCode::NotSupported,
        ErrorCode::StartFailed,
        ErrorCode::Timeout,
        ErrorCode::UnsupportedPlatform,
        ErrorCode::ExportFailed,
        ErrorCode::UnknownExtension,
        ErrorCode::InstallFailed,
        ErrorCode::UnknownStep,
        ErrorCode::UnknownTool,
        ErrorCode::Busy,
        ErrorCode::ToolFailed,
    ];

    /// The code as it appears in JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Internal => "internal",
            ErrorCode::BadInput => "bad_input",
            ErrorCode::UnknownField => "unknown_field",
            ErrorCode::BadPath => "bad_path",
            ErrorCode::UnknownCommand => "unknown_command",
            ErrorCode::NotFound => "not_found",
            ErrorCode::NotOpen => "not_open",
            ErrorCode::UnknownRequest => "unknown_request",
            ErrorCode::UnknownAgent => "unknown_agent",
            ErrorCode::UnknownModel => "unknown_model",
            ErrorCode::UnsavedChanges => "unsaved_changes",
            ErrorCode::FileExists => "file_exists",
            ErrorCode::InsideAgent => "inside_agent",
            ErrorCode::NoAgent => "no_agent",
            ErrorCode::NotSupported => "not_supported",
            ErrorCode::StartFailed => "start_failed",
            ErrorCode::Timeout => "timeout",
            ErrorCode::UnsupportedPlatform => "unsupported_platform",
            ErrorCode::ExportFailed => "export_failed",
            ErrorCode::UnknownExtension => "unknown_extension",
            ErrorCode::InstallFailed => "install_failed",
            ErrorCode::UnknownStep => "unknown_step",
            ErrorCode::UnknownTool => "unknown_tool",
            ErrorCode::Busy => "busy",
            ErrorCode::ToolFailed => "tool_failed",
        }
    }

    /// The process exit code of a command that fails with this code.
    pub fn exit_code(self) -> u8 {
        match self {
            ErrorCode::Internal => 1,
            ErrorCode::BadInput
            | ErrorCode::UnknownField
            | ErrorCode::BadPath
            | ErrorCode::UnknownCommand => 2,
            ErrorCode::NotFound
            | ErrorCode::NotOpen
            | ErrorCode::UnknownRequest
            | ErrorCode::UnknownAgent
            | ErrorCode::UnknownModel
            | ErrorCode::UnknownExtension
            | ErrorCode::UnknownStep
            | ErrorCode::UnknownTool => 3,
            ErrorCode::UnsavedChanges
            | ErrorCode::FileExists
            | ErrorCode::InsideAgent
            | ErrorCode::NoAgent
            | ErrorCode::NotSupported
            | ErrorCode::ExportFailed
            | ErrorCode::InstallFailed
            | ErrorCode::Busy
            | ErrorCode::ToolFailed => 4,
            ErrorCode::StartFailed | ErrorCode::Timeout | ErrorCode::UnsupportedPlatform => 5,
        }
    }

    /// What the code means, for `margin schema` and the docs.
    pub fn meaning(self) -> &'static str {
        match self {
            ErrorCode::Internal => "Margin failed in a way the request did not cause.",
            ErrorCode::BadInput => "The request is malformed or a value is out of range.",
            ErrorCode::UnknownField => "The input has a field the command does not define.",
            ErrorCode::BadPath => {
                "The path has a control character, a percent escape, an empty name or names a folder."
            }
            ErrorCode::UnknownCommand => "No command has this name.",
            ErrorCode::NotFound => "The file does not exist.",
            ErrorCode::NotOpen => "The file has no tab.",
            ErrorCode::UnknownRequest => "No approval request has this id.",
            ErrorCode::UnknownAgent => "No agent has this id.",
            ErrorCode::UnknownModel => "The agent has no model with this id.",
            ErrorCode::UnsavedChanges => "The tab has unsaved changes.",
            ErrorCode::FileExists => "The file already exists.",
            ErrorCode::InsideAgent => "An agent inside Margin may not do this.",
            ErrorCode::NoAgent => "The file's chat has no usable agent.",
            ErrorCode::NotSupported => "The command does not work on this kind of file.",
            ErrorCode::StartFailed => "Margin could not be started.",
            ErrorCode::Timeout => "The command ran out of time.",
            ErrorCode::UnsupportedPlatform => {
                "The control connection does not exist on this system."
            }
            ErrorCode::ExportFailed => "The file's editor could not export the file.",
            ErrorCode::UnknownExtension => "No extension has this id, or it is not installed.",
            ErrorCode::InstallFailed => "The extension could not be installed.",
            ErrorCode::UnknownStep => "The file's history has no step with this id.",
            ErrorCode::UnknownTool => "The file's editor has no tool with this name for agents.",
            ErrorCode::Busy => {
                "The file's agent is in a turn, so a tool that changes the file cannot run."
            }
            ErrorCode::ToolFailed => "The tool ran and reported an error.",
        }
    }

    /// The next step to suggest when the error carries no hint of its own.
    pub fn default_hint(self) -> &'static str {
        match self {
            ErrorCode::Internal => "Try again. If it keeps failing, report it with the message.",
            ErrorCode::BadInput => "Run `margin schema <command>` to see the accepted input.",
            ErrorCode::UnknownField => "Run `margin schema <command>` to see the accepted fields.",
            ErrorCode::BadPath => {
                "Pass a plain path to a file, with no control characters or %xx escapes."
            }
            ErrorCode::UnknownCommand => "Run `margin schema` to list the commands.",
            ErrorCode::NotFound => "Check the path. `margin new <file>` creates a file.",
            ErrorCode::NotOpen => "Run `margin open <file>` first.",
            ErrorCode::UnknownRequest => "Run `margin chat <file>` to see the pending requests.",
            ErrorCode::UnknownAgent => "Run `margin agents` to list the agents.",
            ErrorCode::UnknownModel => "Run `margin models` to list the models.",
            ErrorCode::UnsavedChanges => "Run `margin save <file>`, or ask the person what to do.",
            ErrorCode::FileExists => "Pick another name, or `margin open` the existing file.",
            ErrorCode::InsideAgent => "Ask the person to do this in the Margin window.",
            ErrorCode::NoAgent => "Pass `--agent`, or ask the person to set up an agent.",
            ErrorCode::NotSupported => "Read the file with your own tools instead.",
            ErrorCode::StartFailed => "Start Margin by hand, then run the command again.",
            ErrorCode::Timeout => "Run the command again, or raise `--timeout`.",
            ErrorCode::UnsupportedPlatform => {
                "Use a Mac: the control connection needs a Unix socket."
            }
            ErrorCode::ExportFailed => {
                "Read the message. Fix the file, or try another format with `margin export <file> --list`."
            }
            ErrorCode::UnknownExtension => "Run `margin extensions` to list the extensions.",
            ErrorCode::InstallFailed => {
                "Read the message. The download or its checksum failed, so run the command again."
            }
            ErrorCode::UnknownStep => "Run `margin history <file>` to list the steps.",
            ErrorCode::UnknownTool => "Run `margin tools <file>` to list the tools.",
            ErrorCode::Busy => {
                "Run `margin wait <file>` until the turn ends, then call the tool again."
            }
            ErrorCode::ToolFailed => {
                "Read the message. Fix the input, or read the file with `margin read` and try again."
            }
        }
    }
}

/// A failed request: a stable code, a message and a hint for the next step. Document and chat text
/// never go in `message` or `hint`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlError {
    pub code: ErrorCode,
    pub message: String,
    pub hint: Option<String>,
}

impl ControlError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
        }
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn bad_input(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadInput, message)
    }

    pub fn bad_path(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadPath, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }

    pub fn exit_code(&self) -> u8 {
        self.code.exit_code()
    }

    /// The error as the `error` object of a reply, with the code's hint filled in.
    pub fn to_value(&self) -> Value {
        json!({
            "code": self.code.as_str(),
            "message": self.message,
            "hint": self.hint.as_deref().unwrap_or(self.code.default_hint()),
        })
    }

    pub fn from_value(value: &Value) -> Self {
        let code = value
            .get("code")
            .and_then(|c| serde_json::from_value::<ErrorCode>(c.clone()).ok())
            .unwrap_or(ErrorCode::Internal);
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        Self {
            code,
            message: text("message").unwrap_or_default(),
            hint: text("hint"),
        }
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for ControlError {}

/// The final line of an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Ok(Value),
    Err(ControlError),
}

impl Reply {
    pub fn to_value(&self) -> Value {
        match self {
            Reply::Ok(result) => json!({"ok": true, "result": result}),
            Reply::Err(err) => json!({"ok": false, "error": err.to_value()}),
        }
    }

    pub fn to_line(&self) -> String {
        let mut line = self.to_value().to_string();
        line.push('\n');
        line
    }

    /// One reply line from the server: `Ok(None)` for an event line, `Ok(Some)` for the final one.
    pub fn from_line(line: &str) -> Result<Line, ControlError> {
        let value: Value = serde_json::from_str(line.trim())
            .map_err(|err| ControlError::internal(format!("Margin sent a bad reply: {err}")))?;
        if let Some(event) = value.get("event") {
            return Ok(Line::Event(event.clone()));
        }
        match value.get("ok").and_then(Value::as_bool) {
            Some(true) => Ok(Line::Final(Reply::Ok(
                value.get("result").cloned().unwrap_or(Value::Null),
            ))),
            Some(false) => Ok(Line::Final(Reply::Err(ControlError::from_value(
                value.get("error").unwrap_or(&Value::Null),
            )))),
            None => Err(ControlError::internal("Margin sent a reply without `ok`.")),
        }
    }
}

/// A line of a reply.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Event(Value),
    Final(Reply),
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_error_code_maps_to_its_exit_code() {
        let table = [
            (ErrorCode::Internal, 1),
            (ErrorCode::BadInput, 2),
            (ErrorCode::UnknownField, 2),
            (ErrorCode::BadPath, 2),
            (ErrorCode::UnknownCommand, 2),
            (ErrorCode::NotFound, 3),
            (ErrorCode::NotOpen, 3),
            (ErrorCode::UnknownRequest, 3),
            (ErrorCode::UnknownAgent, 3),
            (ErrorCode::UnknownModel, 3),
            (ErrorCode::UnsavedChanges, 4),
            (ErrorCode::FileExists, 4),
            (ErrorCode::InsideAgent, 4),
            (ErrorCode::NoAgent, 4),
            (ErrorCode::NotSupported, 4),
            (ErrorCode::StartFailed, 5),
            (ErrorCode::Timeout, 5),
            (ErrorCode::UnsupportedPlatform, 5),
            (ErrorCode::ExportFailed, 4),
            (ErrorCode::UnknownExtension, 3),
            (ErrorCode::InstallFailed, 4),
            (ErrorCode::UnknownStep, 3),
            (ErrorCode::UnknownTool, 3),
            (ErrorCode::Busy, 4),
            (ErrorCode::ToolFailed, 4),
        ];
        assert_eq!(table.len(), ErrorCode::ALL.len());
        for (code, exit) in table {
            assert!(ErrorCode::ALL.contains(&code));
            assert_eq!(code.exit_code(), exit, "{}", code.as_str());
        }
    }

    #[test]
    fn code_names_match_their_json_form() {
        for code in ErrorCode::ALL {
            assert_eq!(
                serde_json::to_value(code).ok(),
                Some(Value::String(code.as_str().into()))
            );
            assert!(!code.meaning().is_empty());
            assert!(!code.default_hint().is_empty());
        }
    }

    #[test]
    fn replies_round_trip() {
        let ok = Reply::Ok(json!({"a": 1}));
        assert_eq!(
            Reply::from_line(&ok.to_line()).ok(),
            Some(Line::Final(ok.clone()))
        );
        let err = ControlError::new(ErrorCode::NotFound, "gone").with_hint("look again");
        let line = Reply::Err(err.clone()).to_line();
        assert_eq!(
            Reply::from_line(&line).ok(),
            Some(Line::Final(Reply::Err(err)))
        );
        assert_eq!(
            Reply::from_line("{\"event\":{\"x\":1}}").ok(),
            Some(Line::Event(json!({"x": 1})))
        );
    }

    #[test]
    fn an_error_without_a_hint_gets_the_codes_hint() {
        let value = ControlError::new(ErrorCode::NotOpen, "x").to_value();
        assert_eq!(value["hint"], ErrorCode::NotOpen.default_hint());
    }
}
