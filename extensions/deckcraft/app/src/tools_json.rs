//! Prints `tools.json` for Margin: the `tools/list` answer of DeckCraft's MCP server, with
//! `"agent": false` on the tools an agent must not call and `"agent": true` on the document tools
//! whose names Margin's filter would otherwise take for window driving. It builds the same
//! `deckcraft_mcp::Server` the editor runs, over a backend that answers nothing, because
//! `tools/list` needs none.
//!
//! `cargo run -p deckcraft-margin --bin tools-json > tools.json`

use deckcraft_mcp::{Backend, Server};
use margin_editor::tools_json;
use serde_json::Value;

/// Tools that take a path, replace the open presentation, reach the whole control channel
/// (`call_app`) or drive the window (`pointer`, `key`, `select_tool`, `screenshot`). Margin owns
/// the file and saves it after each agent turn.
const NOT_FOR_AGENTS: &[&str] = &[
    "new_presentation",
    "open_presentation",
    "save_presentation",
    "export",
    "call_app",
    "pointer",
    "key",
    "select_tool",
    "screenshot",
];

/// Tools that work on the presentation although Margin's name rules would hide them: the
/// `inspect_*` tools read the model, and `type_text` types into the selected shape's text.
const FOR_AGENTS: &[&str] = &["inspect_document", "inspect_slide", "type_text"];

/// Tools that only read, for any DeckCraft tool that does not say so itself.
const READ_ONLY: &[&str] = &[];

struct NoBackend;

impl Backend for NoBackend {
    fn call(&mut self, method: &str, _params: Value) -> Result<Value, String> {
        Err(format!("{method}: tools.json generation runs no tools"))
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "tools.json generation".to_string()
    }
}

fn main() -> Result<(), String> {
    let mut server = Server::new(Box::new(NoBackend));
    let reply = server
        .handle_line(&tools_json::tools_list_request())
        .ok_or("tools/list got no reply")?;
    let rendered = tools_json::render(&reply, NOT_FOR_AGENTS, READ_ONLY)?;
    let mut doc: Value = serde_json::from_str(&rendered).map_err(|e| e.to_string())?;
    let tools = doc
        .get_mut("tools")
        .and_then(Value::as_array_mut)
        .ok_or("tools.json has no tools")?;
    for name in FOR_AGENTS {
        let tool = tools
            .iter_mut()
            .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
            .ok_or_else(|| format!("DeckCraft has no tool {name}"))?;
        tool["agent"] = Value::Bool(true);
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?
    );
    Ok(())
}
