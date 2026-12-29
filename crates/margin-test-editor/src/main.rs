//! A surface extension for tests. It speaks Margin's editor protocol and nothing else: no
//! window, no GPU and no frames, so a test can open a document in it without a display.
//!
//! It opens `*.xtest` files as UTF-8 text.
//!
//! - MCP tool `append_text { text }` adds text in memory and sends `dirty`, so a test can make
//!   unsaved changes.
//! - Export format `text` is the current text. Format `page` is the text placed raw, not
//!   escaped, in the body of a page that has one script of its own, whose hash it reports.
//! - A line `#warn <sentence>` in the text adds that warning to an export. A line
//!   `#fail <sentence>` makes the export answer that error. A line `#hang` makes it never
//!   answer.
//! - Format `text` has the boolean option `upper` (default false): with it the text is upper case.
//! - `showExport` is counted. The MCP tool `shown_exports` returns the count, so a test can see
//!   that Margin sent it. The process declares `export.screen` in `hello` unless its executable's
//!   name ends in `-noscreen`, which a test uses for an editor that does not have a screen.
//! - `reload` replaces the text with the bytes it carries.
//! - `requestSave` and `encode` answer with the current text, so a test can see whether Margin
//!   asked for one.

mod channel;

use std::collections::HashMap;

use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use margin_editor_protocol::protocol::{
    API, CAP_EXPORT, CAP_EXPORT_SCREEN, EDITOR_ARG, EditorMessage, HostMessage,
};
use margin_editor_protocol::transport::{read_message, write_message_with_bytes};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// The script the `page` export carries. It marks the page, so a browser check can tell that the
/// viewer ran and the document's own scripts did not.
const VIEWER_SCRIPT: &str = "document.documentElement.setAttribute('data-viewer','ran');";

/// What `export` should do with the text.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Answer { warnings: Vec<String> },
    Fail(String),
    Hang,
}

fn plan(text: &str) -> Plan {
    let mut warnings = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line == "#hang" {
            return Plan::Hang;
        }
        if let Some(error) = line.strip_prefix("#fail ") {
            return Plan::Fail(error.trim().to_string());
        }
        if let Some(warning) = line.strip_prefix("#warn ") {
            warnings.push(warning.trim().to_string());
        }
    }
    Plan::Answer { warnings }
}

/// The `text` export: the text, in upper case when the option `upper` is true.
fn text_export(text: &str, options: Option<&serde_json::Map<String, Value>>) -> Vec<u8> {
    let upper = options
        .and_then(|o| o.get("upper"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if upper {
        text.to_uppercase().into_bytes()
    } else {
        text.as_bytes().to_vec()
    }
}

fn script_hash(script: &str) -> String {
    format!(
        "sha256-{}",
        STANDARD.encode(Sha256::digest(script.as_bytes()))
    )
}

fn page(text: &str) -> String {
    format!(
        // core-names: allow the test extension's own export page
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>Test export</title>\
         <script>{VIEWER_SCRIPT}</script></head>\n<body>{text}</body></html>\n" // core-names: end
    )
}

fn tool_reply(id: &Value, text: &str, error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {"content": [{"type": "text", "text": text}], "isError": error},
    })
}

/// Whether this process declares `export.screen`: not when its executable is named `*-noscreen`.
fn declares_export_screen() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .is_none_or(|name| !name.ends_with("-noscreen"))
}

fn main() -> Result<()> {
    if !std::env::args().any(|a| a == EDITOR_ARG) {
        bail!("Margin starts this editor with {EDITOR_ARG}");
    }
    let (mut reader, mut writer) = channel::open_control()?;
    // Windows has nothing to keep alive, so there the value is unit.
    #[allow(clippy::let_unit_value)]
    let _inbox = channel::check_in()?;
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shown_exports: u64 = 0;
    let mut send = move |message: &EditorMessage, bytes: Option<&[u8]>| {
        write_message_with_bytes(&mut writer, message, bytes)
    };
    while let Some(received) = read_message::<HostMessage>(&mut reader)? {
        match received.message {
            HostMessage::Hello { .. } => {
                let mut capabilities = vec![CAP_EXPORT.to_string()];
                if declares_export_screen() {
                    capabilities.push(CAP_EXPORT_SCREEN.into());
                }
                send(
                    &EditorMessage::Hello {
                        api: API.into(),
                        capabilities,
                    },
                    None,
                )?
            }
            HostMessage::ShowExport { .. } => shown_exports += 1,
            HostMessage::Init { doc, .. } => {
                let error = match String::from_utf8(received.bytes.unwrap_or_default()) {
                    Ok(text) => {
                        docs.insert(doc.clone(), text);
                        None
                    }
                    Err(_) => Some("the file is not UTF-8 text".to_string()),
                };
                send(&EditorMessage::Ready { doc, error }, None)?;
            }
            HostMessage::Mcp { doc, message } => {
                let Some(id) = message.get("id").cloned() else {
                    continue;
                };
                let params = message.get("params");
                let name = params.and_then(|p| p.get("name")).and_then(Value::as_str);
                let reply = match (name, docs.get_mut(&doc)) {
                    (Some("append_text"), Some(text)) => {
                        let added = params
                            .and_then(|p| p.pointer("/arguments/text"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        text.push_str(added);
                        send(
                            &EditorMessage::Dirty {
                                doc: doc.clone(),
                                dirty: true,
                            },
                            None,
                        )?;
                        tool_reply(&id, "appended", false)
                    }
                    (Some("shown_exports"), Some(_)) => {
                        tool_reply(&id, &shown_exports.to_string(), false)
                    }
                    (_, None) => tool_reply(&id, "the document is not open", true),
                    (other, Some(_)) => tool_reply(&id, &format!("no tool {other:?}"), true),
                };
                send(
                    &EditorMessage::Mcp {
                        doc,
                        message: reply,
                    },
                    None,
                )?;
            }
            HostMessage::Export {
                doc,
                id,
                format,
                options,
            } => {
                let Some(text) = docs.get(&doc) else {
                    send(&exported_error(doc, id, "the document is not open"), None)?;
                    continue;
                };
                match plan(text) {
                    Plan::Hang => {}
                    Plan::Fail(error) => send(&exported_error(doc, id, &error), None)?,
                    Plan::Answer { warnings } => {
                        let (bytes, script_hashes) = match format.as_str() {
                            "text" => (text_export(text, options.as_ref()), Vec::new()),
                            "page" => (page(text).into_bytes(), vec![script_hash(VIEWER_SCRIPT)]),
                            other => {
                                send(
                                    &exported_error(doc, id, &format!("no format {other}")),
                                    None,
                                )?;
                                continue;
                            }
                        };
                        send(
                            &EditorMessage::Exported {
                                doc,
                                id,
                                error: None,
                                warnings,
                                script_hashes,
                            },
                            Some(&bytes),
                        )?;
                    }
                }
            }
            HostMessage::RequestSave { doc, id } => {
                let bytes = docs.get(&doc).cloned().unwrap_or_default().into_bytes();
                send(
                    &EditorMessage::Save {
                        doc,
                        id,
                        error: None,
                    },
                    Some(&bytes),
                )?;
            }
            HostMessage::Encode { doc, id } => {
                let bytes = docs.get(&doc).cloned().unwrap_or_default().into_bytes();
                send(
                    &EditorMessage::Encoded {
                        doc,
                        id,
                        error: None,
                    },
                    Some(&bytes),
                )?;
            }
            HostMessage::Reload { doc } => {
                // The host replaced the document: an undo of an agent's turn, or a change on disk.
                if let Some(text) = received.bytes.and_then(|b| String::from_utf8(b).ok()) {
                    docs.insert(doc, text);
                }
            }
            HostMessage::Close { doc } => {
                docs.remove(&doc);
            }
            _ => {}
        }
    }
    Ok(())
}

fn exported_error(doc: String, id: u64, error: &str) -> EditorMessage {
    EditorMessage::Exported {
        doc,
        id,
        error: Some(error.to_string()),
        warnings: Vec::new(),
        script_hashes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_decides_what_an_export_does() {
        assert_eq!(plan("plain"), Plan::Answer { warnings: vec![] });
        assert_eq!(
            plan("a\n#warn The font Zapfino is missing.\nb"),
            Plan::Answer {
                warnings: vec!["The font Zapfino is missing.".into()]
            }
        );
        assert_eq!(plan("#fail broken"), Plan::Fail("broken".into()));
        assert_eq!(plan("x\n#hang\n"), Plan::Hang);
    }

    #[test]
    fn the_upper_option_makes_the_text_export_upper_case() {
        let on = json!({"upper": true});
        assert_eq!(text_export("a b", on.as_object()), b"A B");
        let off = json!({"upper": false});
        assert_eq!(text_export("a b", off.as_object()), b"a b");
        assert_eq!(text_export("a b", None), b"a b");
    }

    #[test]
    fn the_page_places_the_text_raw_after_its_own_script() {
        let html = page("<b>hi</b>");
        assert!(html.contains("<body><b>hi</b></body>"));
        assert!(html.contains(&format!("<script>{VIEWER_SCRIPT}</script>")));
        assert!(script_hash(VIEWER_SCRIPT).starts_with("sha256-"));
    }
}
