//! Prints `tools.json` for Margin: every PdfCraft agent tool (`pdfcraft-automation`), as the
//! editor's MCP server lists it.
//!
//! - `readOnlyHint` from the tool's own `read_only`, so every tool sets it.
//! - `"agent": false` on the tools that open, save, close, list, combine, split, export, print or
//!   sign files, or that take a path (`mcp::hidden`), and `"agent": true` on every other one.
//!
//! `cargo run -p pdfcraft-margin --bin tools-json > tools.json`

#[path = "mcp.rs"]
#[allow(dead_code)]
mod mcp;

use margin_editor::tools_json;
use serde_json::json;

fn main() -> Result<(), String> {
    let reply =
        json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": mcp::tools_list()}}).to_string();
    // No name list: `hidden` marks them, and `render` checks every tool has its hint.
    let rendered = tools_json::render(&reply, &[], &[])?;
    println!("{rendered}");
    Ok(())
}
