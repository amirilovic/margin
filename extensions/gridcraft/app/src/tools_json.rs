//! Prints `tools.json` for Margin: the `tools/list` answer of GridCraft's MCP server, with
//! `"agent": false` on the tools an agent must not call. It builds the same `gridcraft_mcp::Server`
//! the editor runs, over a backend that answers nothing, because `tools/list` needs none.
//!
//! `cargo run -p gridcraft-margin --bin tools-json > tools.json`

use gridcraft_mcp::{Backend, Server};
use margin_editor::tools_json;
use serde_json::Value;

/// Hidden from the agent:
///
/// - `open_workbook`, `save_workbook` and `new_workbook` open, save or make a file. Margin owns the
///   file and saves it after each agent turn.
/// - `list_windows` lists the app's windows, and there is one; `screenshot` captures the window.
/// - `select`, `undo` and `redo` act on the person's selection and edit history. The agent edits
///   ranges by address, and Margin undoes an agent turn as a whole.
const NOT_FOR_AGENTS: &[&str] = &[
    "open_workbook",
    "save_workbook",
    "new_workbook",
    "list_windows",
    "screenshot",
    "select",
    "undo",
    "redo",
];

/// Tools that only read, for any GridCraft tool that does not say so itself.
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
    let mut reply: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    // One editor serves one workbook: the editor drops these arguments (see `mcp.rs`).
    if let Some(tools) = reply
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    {
        for tool in tools {
            if let Some(props) = tool
                .pointer_mut("/inputSchema/properties")
                .and_then(Value::as_object_mut)
            {
                props.remove("window");
                props.remove("doc");
            }
        }
    }
    println!(
        "{}",
        tools_json::render(&reply.to_string(), NOT_FOR_AGENTS, READ_ONLY)?
    );
    Ok(())
}
