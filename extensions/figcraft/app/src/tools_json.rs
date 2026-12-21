//! Prints `tools.json` for Margin: the `tools/list` answer of FigCraft's MCP server, with
//! `"agent": false` on the tools an agent must not call. It builds the same `figcraft_mcp::Server`
//! the editor runs, over a backend that answers nothing, because `tools/list` needs none.
//!
//! `cargo run -p figcraft-margin --bin tools-json > tools.json`

use figcraft_mcp::{Backend, Server};
use margin_editor::tools_json;
use serde_json::Value;

/// These read or write a path. Margin owns the file and saves it after each agent turn.
const NOT_FOR_AGENTS: &[&str] = &["open_file", "save_file"];

/// Tools that only read, for any FigCraft tool that does not say so itself.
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
    println!("{}", tools_json::render(&reply, NOT_FOR_AGENTS, READ_ONLY)?);
    Ok(())
}
