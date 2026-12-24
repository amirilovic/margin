//! The transport: a Unix socket in the support folder, the server loop with its same-user check,
//! and the shared request preparation. Every request that arrives, from the CLI or from anything
//! else, goes through [`prepare`], so the app validates what it is given.

use std::path::PathBuf;

use serde_json::Value;

use crate::commands::{self, Call, ParseContext};
use crate::envelope::{Client, ControlError, ErrorCode, Reply, Request, VERSION};
use crate::validate;

#[cfg(unix)]
pub mod unix;
#[cfg(unix)]
pub use unix::{Stream, connect, request, serve, socket_path};

#[cfg(not(unix))]
mod other;
#[cfg(not(unix))]
pub use other::{Stream, connect, request, serve, socket_path};

/// The longest request line the server reads.
pub const MAX_REQUEST_BYTES: usize = 4 * 1024 * 1024;

/// The process on the other end of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub uid: u32,
    /// `None` when the system could not tell.
    pub pid: Option<u32>,
}

/// A request that passed validation.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub call: Call,
    pub dry_run: bool,
    pub fields: Option<Vec<String>>,
    pub cwd: Option<PathBuf>,
    pub client: Client,
}

/// Parses and validates one request line.
pub fn prepare(line: &str) -> Result<Prepared, ControlError> {
    let request: Request = serde_json::from_str(line.trim()).map_err(|err| {
        let message = err.to_string();
        let code = if message.starts_with("unknown field") {
            ErrorCode::UnknownField
        } else {
            ErrorCode::BadInput
        };
        ControlError::new(code, format!("The request is not valid: {message}"))
    })?;
    prepare_request(request)
}

pub fn prepare_request(request: Request) -> Result<Prepared, ControlError> {
    if request.v != VERSION {
        return Err(ControlError::bad_input(format!(
            "Protocol version {} is not supported. Margin speaks version {VERSION}.",
            request.v
        )));
    }
    let def = commands::find(&request.command).ok_or_else(|| {
        ControlError::new(
            ErrorCode::UnknownCommand,
            format!("No command named {:?}.", request.command),
        )
    })?;
    if !request.input.is_object() {
        return Err(ControlError::bad_input("`input` must be a JSON object."));
    }
    if request.dry_run && !def.dry_run {
        return Err(ControlError::bad_input(format!(
            "`{}` changes nothing, so it has no dry run.",
            def.name
        )));
    }
    if let Some(fields) = &request.fields {
        let known = def.output_fields();
        if let Some(bad) = fields.iter().find(|f| !known.contains(f)) {
            return Err(ControlError::bad_input(format!(
                "`{}` has no result field {bad:?}. Its fields are: {}.",
                def.name,
                known.join(", ")
            )));
        }
    }
    if let Some(sender) = &request.client.sender {
        validate::check_name(sender)?;
    }
    let cwd = match &request.cwd {
        Some(cwd) => {
            validate::check_path_text(cwd)?;
            Some(PathBuf::from(cwd))
        }
        None => None,
    };
    let ctx = ParseContext { cwd: cwd.clone() };
    let call = commands::parse_call(&request.command, request.input, &ctx)?;
    Ok(Prepared {
        call,
        dry_run: request.dry_run,
        fields: request.fields,
        cwd,
        client: request.client,
    })
}

/// Keeps only `fields` of a result object.
pub fn project(result: Value, fields: &[String]) -> Value {
    match result {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| fields.contains(key))
                .collect(),
        ),
        other => other,
    }
}

/// Applies `fields` to a successful reply.
pub fn finish(reply: Reply, fields: Option<&[String]>) -> Reply {
    match (reply, fields) {
        (Reply::Ok(result), Some(fields)) => Reply::Ok(project(result, fields)),
        (reply, _) => reply,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use serde_json::json;

    fn line(value: Value) -> String {
        value.to_string()
    }

    // Unix paths (`/tmp`, `/work`) are not absolute on Windows, where the control client is off.
    #[cfg(unix)]
    #[test]
    fn a_good_request_is_prepared() {
        let prepared = prepare(&line(json!({
            "v": 1, "command": "open", "input": {"file": "n.md"}, "dry_run": true,
            "cwd": "/work", "client": {"sender": "claude", "inside_agent": false}
        })))
        .unwrap();
        assert_eq!(
            prepared.call,
            Call::Open {
                path: PathBuf::from("/work/n.md"),
                focus: false
            }
        );
        assert!(prepared.dry_run);
        assert_eq!(prepared.client.sender.as_deref(), Some("claude"));
    }

    #[test]
    fn the_server_refuses_what_the_cli_would() {
        let code = |value: Value| prepare(&line(value)).unwrap_err().code;
        // A path with a control character, a percent escape, an unknown field, a bad version.
        assert_eq!(
            code(json!({"v":1,"command":"open","input":{"file":"a\u{1}b.md"},"cwd":"/w"})),
            ErrorCode::BadPath
        );
        assert_eq!(
            code(json!({"v":1,"command":"read","input":{"file":"%2e%2e/x"},"cwd":"/w"})),
            ErrorCode::BadPath
        );
        assert_eq!(
            code(json!({"v":1,"command":"open","input":{"file":"a.md","x":1},"cwd":"/w"})),
            ErrorCode::UnknownField
        );
        assert_eq!(
            code(json!({"v":1,"command":"open","input":{"file":"a.md"},"cwd":"/w","extra":1})),
            ErrorCode::UnknownField
        );
        assert_eq!(code(json!({"v":2,"command":"list"})), ErrorCode::BadInput);
        assert_eq!(
            code(json!({"v":1,"command":"nope"})),
            ErrorCode::UnknownCommand
        );
        assert_eq!(
            code(json!({"v":1,"command":"list","input":[]})),
            ErrorCode::BadInput
        );
        // A relative path without cwd.
        assert_eq!(
            code(json!({"v":1,"command":"open","input":{"file":"a.md"}})),
            ErrorCode::BadInput
        );
        // A dry run of a command that changes nothing.
        assert_eq!(
            code(json!({"v":1,"command":"list","dry_run":true})),
            ErrorCode::BadInput
        );
        // An unknown result field.
        assert_eq!(
            code(json!({"v":1,"command":"list","fields":["nope"]})),
            ErrorCode::BadInput
        );
        assert_eq!(prepare("not json").unwrap_err().code, ErrorCode::BadInput);
        assert_eq!(
            code(json!({"v":1,"command":"list","client":{"sender":"a\nb"}})),
            ErrorCode::BadInput
        );
    }

    #[test]
    fn fields_keep_only_the_named_keys() {
        let result = json!({"a": 1, "b": 2});
        assert_eq!(project(result, &["b".to_string()]), json!({"b": 2}));
        assert_eq!(
            finish(Reply::Ok(json!({"a": 1, "b": 2})), Some(&["a".to_string()])),
            Reply::Ok(json!({"a": 1}))
        );
    }
}
