//! `schema`: describes the commands. It runs in the CLI and needs no running Margin.

use clap::Args;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CommandDef, all, find, schema_of};
use crate::envelope::{ControlError, ErrorCode};

pub const SCHEMA: CommandDef = CommandDef {
    name: "schema",
    summary: "Print the input, output and errors of a command as JSON.",
    dry_run: false,
    local: true,
    path_fields: &[],
    errors: &[ErrorCode::UnknownCommand],
    input: schema_of::<SchemaInput>,
    output: schema_of::<SchemaOutput>,
};

/// Input of `schema`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Args)]
#[serde(deny_unknown_fields)]
pub struct SchemaInput {
    /// The command to describe. Without it, every command and the error table.
    #[serde(default)]
    pub command: Option<String>,
}

/// Result of `schema`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SchemaOutput {
    pub command: Option<String>,
    pub summary: Option<String>,
    pub dry_run: Option<bool>,
    /// The JSON Schema of the input object.
    pub input: Option<Value>,
    /// The JSON Schema of the result object.
    pub output: Option<Value>,
    /// The error codes with their exit codes.
    pub errors: Vec<Value>,
    /// Without a command: every command's name and summary.
    pub commands: Option<Vec<Value>>,
    /// The exit codes, including those that are not errors.
    pub exit_codes: Vec<Value>,
}

/// Codes any command can return.
const COMMON: [ErrorCode; 6] = [
    ErrorCode::Internal,
    ErrorCode::BadInput,
    ErrorCode::UnknownField,
    ErrorCode::UnknownCommand,
    ErrorCode::StartFailed,
    ErrorCode::UnsupportedPlatform,
];

fn error_entry(code: ErrorCode) -> Value {
    json!({"code": code.as_str(), "exit_code": code.exit_code(), "meaning": code.meaning()})
}

fn exit_codes() -> Vec<Value> {
    vec![
        json!({"exit_code": 0, "meaning": "Success. Also `wait` that ends in `done`."}),
        json!({"exit_code": 1, "meaning": "internal"}),
        json!({"exit_code": 2, "meaning": "bad_input, unknown_field, bad_path, unknown_command"}),
        json!({"exit_code": 3, "meaning": "not_found, not_open, unknown_request, unknown_agent, unknown_model, unknown_extension, unknown_step, unknown_tool"}),
        json!({"exit_code": 4, "meaning": "unsaved_changes, file_exists, inside_agent, no_agent, not_supported, export_failed, install_failed, busy, tool_failed"}),
        json!({"exit_code": 5, "meaning": "start_failed, timeout, unsupported_platform"}),
        json!({"exit_code": 6, "meaning": "A turn ended failed or stopped (`wait`, `send --wait`)."}),
        json!({"exit_code": 7, "meaning": "A turn needs approval (`wait`, `send --wait`)."}),
    ]
}

/// The answer to `margin schema [command]`.
pub fn describe(command: Option<&str>) -> Result<Value, ControlError> {
    let Some(name) = command else {
        let commands: Vec<Value> = all()
            .iter()
            .map(|d| json!({"name": d.name, "summary": d.summary}))
            .collect();
        return Ok(json!({
            "command": null,
            "summary": null,
            "dry_run": null,
            "input": null,
            "output": null,
            "errors": ErrorCode::ALL.map(error_entry),
            "commands": commands,
            "exit_codes": exit_codes(),
        }));
    };
    let Some(def) = find(name) else {
        return Err(ControlError::new(
            ErrorCode::UnknownCommand,
            format!("No command named {name:?}."),
        ));
    };
    let mut codes: Vec<ErrorCode> = COMMON.to_vec();
    for code in def.errors {
        if !codes.contains(code) {
            codes.push(*code);
        }
    }
    Ok(json!({
        "command": def.name,
        "summary": def.summary,
        "dry_run": def.dry_run,
        "input": def.input_schema(),
        "output": def.output_schema(),
        "errors": codes.into_iter().map(error_entry).collect::<Vec<_>>(),
        "commands": null,
        "exit_codes": exit_codes(),
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn describes_one_command() {
        let value = describe(Some("open")).unwrap();
        assert_eq!(value["command"], "open");
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["input"]["required"], json!(["file"]));
        assert!(
            value["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["code"] == "bad_path" && e["exit_code"] == 2)
        );
    }

    #[test]
    fn lists_every_command_and_the_error_table() {
        let value = describe(None).unwrap();
        assert_eq!(value["commands"].as_array().unwrap().len(), all().len());
        assert_eq!(
            value["errors"].as_array().unwrap().len(),
            ErrorCode::ALL.len()
        );
    }

    #[test]
    fn an_unknown_command_is_refused() {
        assert_eq!(
            describe(Some("nope")).unwrap_err().code,
            ErrorCode::UnknownCommand
        );
    }
}
