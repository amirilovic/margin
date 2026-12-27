//! Prints `tools.json` for Margin: the `tools/list` answer of the PhotoCraft MCP host in
//! `mcp.rs`, which needs no running app to list its tools.
//!
//! - `"agent": false` on the tools that open, save, export, close, create or select documents,
//!   take a path or drive the window. The build fails when one of those names is not a listed
//!   tool.
//! - `"agent": true` on every other tool, so Margin's name rules (which hide a tool whose name
//!   starts with `inspect` or `type`) keep `doc_inspect`.
//!
//! `cargo run -p photocraft-margin --bin tools-json > tools.json`

#[path = "mcp.rs"]
#[allow(dead_code)]
mod mcp;

use margin_editor::tools_json;
use serde_json::{Value, json};

fn main() -> Result<(), String> {
    let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": mcp::tools()}}).to_string();
    let rendered = tools_json::render(&reply, mcp::NOT_FOR_AGENTS, mcp::READ_ONLY)?;
    let mut list: Value = serde_json::from_str(&rendered).map_err(|e| e.to_string())?;
    let tools = list
        .get_mut("tools")
        .and_then(Value::as_array_mut)
        .ok_or("tools.json has no tools")?;
    for tool in tools {
        if let Some(object) = tool.as_object_mut() {
            object.entry("agent").or_insert(Value::Bool(true));
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?
    );
    Ok(())
}
