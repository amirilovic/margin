//! Marking the commands Margin blocks in an extension's `command_list`.
//!
//! An extension lists its commands to the agent as JSON rows with at least `id` and `label`.
//! Some commands do work that Margin owns, such as writing an export file. The agent must not run
//! those through the extension, so the row says so and names what to call instead. Every egui
//! extension marks its rows through [`mark_blocked`], so the agent reads the same fields
//! everywhere.

use serde_json::{Map, Value, json};

/// The `blockedBy` value of a row Margin blocks.
pub const BLOCKED_BY: &str = "margin";

/// The tool that replaces a blocked export command.
pub const EXPORT_INSTEAD: &str = "export_document";

/// How Margin treats one command id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocking {
    /// The command runs as usual.
    Allowed,
    /// Margin blocks the command, and the agent has no replacement for it.
    Blocked,
    /// Margin blocks the command because it exports a file. The agent calls `export_document`.
    BlockedExport,
}

/// The sentence for the agent when it runs a blocked export command.
pub fn export_refusal() -> String {
    "Margin writes export files. Call export_formats to see the formats, then export_document \
     with the format. A person exports from File > Export."
        .into()
}

/// The sentence for the agent when it runs a blocked command that is not an export.
pub fn blocked_refusal(label: &str) -> String {
    format!("Margin blocks the command \"{label}\" for the agent.")
}

/// Marks each row whose id `blocking` does not allow. A blocked row keeps its `id` and `label`
/// and gets `enabled: false`, `blockedBy: "margin"`, a `reason`, and, for an export command,
/// `instead: "export_document"`. With `enabled_only` the blocked rows are dropped. Rows that are
/// not JSON objects pass through unchanged.
pub fn mark_blocked(
    rows: Vec<Value>,
    blocking: impl Fn(&str) -> Blocking,
    enabled_only: bool,
) -> Vec<Value> {
    rows.into_iter()
        .filter_map(|mut row| {
            let Some(object) = row.as_object_mut() else {
                return Some(row);
            };
            let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
            let kind = blocking(id);
            if kind == Blocking::Allowed {
                return Some(row);
            }
            if enabled_only {
                return None;
            }
            block(object, kind);
            Some(row)
        })
        .collect()
}

fn block(row: &mut Map<String, Value>, kind: Blocking) {
    let label = row
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    row.insert("enabled".into(), json!(false));
    row.insert("blockedBy".into(), json!(BLOCKED_BY));
    if kind == Blocking::BlockedExport {
        row.insert("reason".into(), json!(export_refusal()));
        row.insert("instead".into(), json!(EXPORT_INSTEAD));
    } else {
        row.insert("reason".into(), json!(blocked_refusal(&label)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Value> {
        vec![
            json!({"id": "edit.undo", "label": "Undo", "enabled": true}),
            json!({"id": "file.export", "label": "Export", "enabled": true}),
            json!({"id": "file.open", "label": "Open", "enabled": true}),
        ]
    }

    fn blocking(id: &str) -> Blocking {
        match id {
            "file.export" => Blocking::BlockedExport,
            "file.open" => Blocking::Blocked,
            _ => Blocking::Allowed,
        }
    }

    #[test]
    fn a_blocked_row_keeps_its_id_and_label_and_says_who_blocks_it() {
        let marked = mark_blocked(rows(), blocking, false);
        assert_eq!(marked.len(), 3);
        assert_eq!(marked[0], rows()[0]);
        let export = &marked[1];
        assert_eq!(export["id"], "file.export");
        assert_eq!(export["label"], "Export");
        assert_eq!(export["enabled"], false);
        assert_eq!(export["blockedBy"], "margin");
        assert_eq!(export["instead"], "export_document");
        assert_eq!(export["reason"], export_refusal());
        let open = &marked[2];
        assert_eq!(open["enabled"], false);
        assert_eq!(open["blockedBy"], "margin");
        assert!(open["reason"].as_str().is_some_and(|r| r.contains("Open")));
        assert!(open.get("instead").is_none());
    }

    #[test]
    fn enabled_only_drops_the_blocked_rows() {
        let marked = mark_blocked(rows(), blocking, true);
        assert_eq!(marked, vec![rows()[0].clone()]);
    }

    #[test]
    fn the_export_refusal_names_the_tools_and_the_menu() {
        let sentence = export_refusal();
        for needle in ["export_formats", "export_document", "File > Export"] {
            assert!(sentence.contains(needle), "{needle} in {sentence}");
        }
    }
}
