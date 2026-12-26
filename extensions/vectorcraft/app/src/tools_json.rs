//! Prints `tools.json` for Margin: the `tools/list` answer of VectorCraft's MCP server. It builds
//! the same `vectorcraft_mcp::Server` the editor runs, over a backend that answers nothing,
//! because `tools/list` needs none.
//!
//! - `"agent": false` on the tools that open, save, export or list files, take a path or drive the
//!   window.
//! - `"agent": true` on every other tool, so Margin's name rules (which hide a tool whose name
//!   starts with `inspect` or `type`) keep `inspect_document`.
//!
//! `cargo run -p vectorcraft-margin --bin tools-json > tools.json`

#[path = "mcp.rs"]
#[allow(dead_code)]
mod mcp;

use margin_editor::tools_json;
use serde_json::Value;
use vectorcraft_mcp::{Backend, Server};

/// Tools that only read, for any VectorCraft tool that does not say so itself.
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
    let rendered = tools_json::render(&reply, mcp::NOT_FOR_AGENTS, READ_ONLY)?;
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
