//! The commands: one registry that the parser, the server and `margin schema` all read, so the
//! schema cannot drift from what is accepted.
//!
//! Each group of commands has its own module (`files`, `chat`, `document`; `app` later),
//! so tasks that add commands touch different files.

pub mod app;
pub mod chat;
pub mod document;
pub mod export;
pub mod files;
pub mod schema;
pub mod tools;

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::envelope::{ControlError, ErrorCode};

/// A validated command, ready for the app. Paths are absolute and checked.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Open {
        path: PathBuf,
        focus: bool,
    },
    List,
    Read {
        path: PathBuf,
        lines: Option<files::LineRange>,
    },
    Send(chat::SendCall),
    Wait {
        path: PathBuf,
        /// Seconds.
        timeout: u64,
    },
    Stop {
        path: PathBuf,
    },
    Chat(chat::ChatCall),
    /// `approve` (`allow` true) or `deny`: answer a permission request.
    Answer(chat::AnswerCall),
    New {
        path: PathBuf,
    },
    Save {
        path: PathBuf,
    },
    Close {
        path: PathBuf,
    },
    Revert {
        path: PathBuf,
    },
    Export(export::ExportCall),
    Agents,
    /// The agent's id, or `None` for the agent new files start with.
    Models(app::ModelsCall),
    Extensions(app::ExtensionsCall),
    Settings(app::SettingsCall),
    Selection(PathBuf),
    Screenshot(document::ScreenshotCall),
    History(PathBuf),
    Undo(document::UndoCall),
    Tools(tools::ToolsCall),
    CallTool(tools::CallToolCall),
}

/// What a command takes and gives, for `margin schema` and the parser.
pub struct CommandDef {
    pub name: &'static str,
    pub summary: &'static str,
    /// Takes `--dry-run`: it changes something.
    pub dry_run: bool,
    /// Runs in the CLI itself and never reaches the app.
    pub local: bool,
    /// Input fields that hold a path, which the CLI makes absolute.
    pub path_fields: &'static [&'static str],
    /// The codes this command returns besides the ones every command can.
    pub errors: &'static [ErrorCode],
    input: fn() -> Value,
    output: fn() -> Value,
}

impl CommandDef {
    pub fn input_schema(&self) -> Value {
        (self.input)()
    }

    pub fn output_schema(&self) -> Value {
        (self.output)()
    }

    /// The top-level field names of the result, for `--fields`.
    pub fn output_fields(&self) -> Vec<String> {
        self.output_schema()
            .get("properties")
            .and_then(Value::as_object)
            .map(|props| props.keys().cloned().collect())
            .unwrap_or_default()
    }
}

pub(crate) fn schema_of<T: JsonSchema>() -> Value {
    serde_json::to_value(schemars::schema_for!(T)).unwrap_or(Value::Null)
}

/// Every command, in the order `margin schema` lists them.
pub fn all() -> &'static [CommandDef] {
    static ALL: [CommandDef; 25] = [
        files::OPEN,
        files::LIST,
        files::READ,
        chat::SEND,
        chat::WAIT,
        chat::STOP,
        chat::CHAT,
        chat::APPROVE,
        chat::DENY,
        files::NEW,
        files::SAVE,
        files::CLOSE,
        files::REVERT,
        export::EXPORT,
        app::AGENTS,
        app::MODELS,
        app::EXTENSIONS,
        app::SETTINGS,
        document::SELECTION,
        document::SCREENSHOT,
        document::HISTORY,
        document::UNDO,
        tools::TOOLS,
        tools::CALL,
        schema::SCHEMA,
    ];
    &ALL
}

pub fn find(name: &str) -> Option<&'static CommandDef> {
    all().iter().find(|def| def.name == name)
}

/// What a request's parser needs besides the input.
#[derive(Debug, Clone, Default)]
pub struct ParseContext {
    pub cwd: Option<PathBuf>,
}

impl ParseContext {
    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }
}

/// Reads a command's input, mapping serde's errors to codes: an unknown field is
/// `unknown_field`, anything else is `bad_input`.
pub fn from_input<T: DeserializeOwned>(input: Value) -> Result<T, ControlError> {
    serde_json::from_value(input).map_err(|err| {
        let message = err.to_string();
        let code = if message.starts_with("unknown field") {
            ErrorCode::UnknownField
        } else {
            ErrorCode::BadInput
        };
        ControlError::new(code, message)
    })
}

/// Parses and validates the input of the command `name`. This is the one place the server decides
/// what it accepts.
pub fn parse_call(name: &str, input: Value, ctx: &ParseContext) -> Result<Call, ControlError> {
    let Some(def) = find(name) else {
        return Err(unknown_command(name));
    };
    if def.local {
        return Err(ControlError::new(
            ErrorCode::UnknownCommand,
            format!("`{name}` runs in the CLI, not in Margin."),
        ));
    }
    let input = match files::parse(name, input.clone(), ctx) {
        Some(call) => return call,
        None => input,
    };
    let input = match chat::parse(name, input.clone(), ctx) {
        Some(call) => return call,
        None => input,
    };
    let input = match export::parse(name, input.clone(), ctx) {
        Some(call) => return call,
        None => input,
    };
    let input = match app::parse(name, input.clone(), ctx) {
        Some(call) => return call,
        None => input,
    };
    let input = match document::parse(name, input.clone(), ctx) {
        Some(call) => return call,
        None => input,
    };
    match tools::parse(name, input, ctx) {
        Some(call) => call,
        None => Err(unknown_command(name)),
    }
}

fn unknown_command(name: &str) -> ControlError {
    // The name came from outside: show it as data, not as free text.
    ControlError::new(
        ErrorCode::UnknownCommand,
        format!("No command named {name:?}."),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Builds the smallest input a schema accepts: its required properties, each with a value of
    /// the declared type. A request built only from `margin schema` must parse.
    fn minimal(schema: &Value) -> Value {
        let mut object = serde_json::Map::new();
        let required: Vec<&str> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        for name in required {
            let prop = &schema["properties"][name];
            object.insert(name.to_string(), sample(prop));
        }
        Value::Object(object)
    }

    fn sample(prop: &Value) -> Value {
        let ty = match &prop["type"] {
            Value::String(t) => t.clone(),
            Value::Array(types) => types
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .unwrap_or("string")
                .to_string(),
            _ => "string".to_string(),
        };
        match ty.as_str() {
            "boolean" => json!(false),
            "integer" | "number" => json!(1),
            "array" => json!([]),
            "object" => json!({}),
            _ => json!("sample.md"),
        }
    }

    #[test]
    fn a_request_built_from_the_schema_parses_for_every_command() {
        // `screenshot` checks that its folder exists.
        let dir = tempfile::tempdir().unwrap();
        let ctx = ParseContext {
            cwd: Some(dir.path().canonicalize().unwrap()),
        };
        for def in all() {
            let input = minimal(&def.input_schema());
            if def.local {
                assert!(
                    serde_json::from_value::<schema::SchemaInput>(input).is_ok(),
                    "{}",
                    def.name
                );
            } else {
                assert!(
                    parse_call(def.name, input.clone(), &ctx).is_ok(),
                    "{} rejected {input}",
                    def.name
                );
            }
        }
    }

    #[test]
    fn an_extra_field_is_unknown_field_for_every_command() {
        let ctx = ParseContext {
            cwd: Some(PathBuf::from("/work")),
        };
        for def in all().iter().filter(|d| !d.local) {
            let mut input = minimal(&def.input_schema());
            input["bogus"] = json!(1);
            let err = parse_call(def.name, input, &ctx).unwrap_err();
            assert_eq!(err.code, ErrorCode::UnknownField, "{}", def.name);
            assert!(err.message.contains("bogus"));
        }
    }

    #[test]
    fn every_schema_is_an_object_with_properties_listed() {
        for def in all() {
            let input = def.input_schema();
            assert_eq!(input["type"], "object", "{}", def.name);
            let output = def.output_schema();
            assert_eq!(output["type"], "object", "{}", def.name);
            assert!(!def.output_fields().is_empty(), "{}", def.name);
            assert!(!def.summary.is_empty());
        }
    }

    #[test]
    fn unknown_and_local_commands_are_refused() {
        let ctx = ParseContext::default();
        assert_eq!(
            parse_call("frobnicate", json!({}), &ctx).unwrap_err().code,
            ErrorCode::UnknownCommand
        );
        assert_eq!(
            parse_call("schema", json!({}), &ctx).unwrap_err().code,
            ErrorCode::UnknownCommand
        );
    }
}
