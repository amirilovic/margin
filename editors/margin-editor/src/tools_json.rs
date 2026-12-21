//! Builds an extension's `tools.json`: the `tools/list` answer of its MCP server, with
//! `"agent": false` on the tools an agent must not call. Every tool must carry the standard MCP
//! annotation `readOnlyHint`, because Margin reads it to tell which calls change the document.

use serde_json::{Value, json};

/// The JSON-RPC request whose reply [`render`] reads.
pub fn tools_list_request() -> String {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string()
}

/// `tools.json` (`{ "tools": [...] }`, pretty printed) from a `tools/list` reply.
///
/// Fails if a name in `not_for_agents` is not among the tools, so a renamed tool cannot become
/// callable by accident, and if a tool has no `readOnlyHint` and is not in `read_only`. Tools
/// in `read_only` get `readOnlyHint: true`; any other tool without the hint fails the build.
pub fn render(reply: &str, not_for_agents: &[&str], read_only: &[&str]) -> Result<String, String> {
    let reply: Value = serde_json::from_str(reply).map_err(|e| e.to_string())?;
    let mut tools = reply
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .cloned()
        .ok_or("tools/list returned no tools")?;
    let name_of = |tool: &Value| {
        tool.get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    for name in not_for_agents.iter().chain(read_only) {
        if !tools.iter().any(|t| name_of(t) == *name) {
            return Err(format!("the server lists no tool named {name}"));
        }
    }
    for tool in &mut tools {
        let name = name_of(tool);
        let Some(object) = tool.as_object_mut() else {
            return Err("a tool is not a JSON object".into());
        };
        if not_for_agents.contains(&name.as_str()) {
            object.insert("agent".into(), Value::Bool(false));
        }
        let annotations = object
            .entry("annotations")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| format!("{name}: annotations is not an object"))?;
        if read_only.contains(&name.as_str()) {
            annotations.insert("readOnlyHint".into(), Value::Bool(true));
        }
        if !annotations
            .get("readOnlyHint")
            .is_some_and(Value::is_boolean)
        {
            return Err(format!("{name} sets no readOnlyHint"));
        }
    }
    serde_json::to_string_pretty(&json!({"tools": tools})).map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const REPLY: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"tools":[
        {"name":"set_cell","annotations":{"readOnlyHint":false}},
        {"name":"get_cell"},
        {"name":"save_workbook","annotations":{"readOnlyHint":false}}]}}"#;

    #[test]
    fn marks_the_named_tools() {
        let out: Value =
            serde_json::from_str(&render(REPLY, &["save_workbook"], &["get_cell"]).unwrap())
                .unwrap();
        assert_eq!(out.pointer("/tools/2/agent"), Some(&Value::Bool(false)));
        assert_eq!(out.pointer("/tools/0/agent"), None);
        assert_eq!(
            out.pointer("/tools/1/annotations/readOnlyHint"),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn rejects_unknown_names_and_missing_hints() {
        assert!(render(REPLY, &["open_workbook"], &["get_cell"]).is_err());
        assert!(render(REPLY, &[], &[]).is_err());
    }
}
