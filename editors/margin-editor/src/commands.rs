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

/// The tool that replaces a blocked import command.
pub const IMPORT_INSTEAD: &str = "import_files";

/// How Margin treats one command id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocking {
    /// The command runs as usual.
    Allowed,
    /// Margin blocks the command, and the agent has no replacement for it.
    Blocked,
    /// Margin blocks the command because it exports a file. The agent calls `export_document`.
    BlockedExport,
    /// Margin blocks the command because it brings files into the document, by path or through a
    /// panel. The agent calls `import_files`.
    BlockedImport,
}

/// The sentence for the agent when it runs a blocked export command.
pub fn export_refusal() -> String {
    "Margin writes export files. Call export_formats to see the formats, then export_document \
     with the format. A person exports from File > Export."
        .into()
}

/// The sentence for the agent when it runs a blocked import command.
pub fn import_refusal() -> String {
    "Margin imports files for the agent. Call import_files with the paths. A person imports with \
     the tab's Import button."
        .into()
}

/// The sentence for the agent when it runs a blocked command that is neither an export nor an
/// import.
pub fn blocked_refusal(label: &str) -> String {
    format!("Margin blocks the command \"{label}\" for the agent.")
}

/// Marks each row whose id `blocking` does not allow. A blocked row keeps its `id` and `label`
/// and gets `enabled: false`, `blockedBy: "margin"`, a `reason`, and, for an export command,
/// `instead: "export_document"` or, for an import command, `instead: "import_files"`. With
/// `enabled_only` the blocked rows are dropped. Rows that are not JSON objects pass through
/// unchanged.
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
    match kind {
        Blocking::BlockedExport => {
            row.insert("reason".into(), json!(export_refusal()));
            row.insert("instead".into(), json!(EXPORT_INSTEAD));
        }
        Blocking::BlockedImport => {
            row.insert("reason".into(), json!(import_refusal()));
            row.insert("instead".into(), json!(IMPORT_INSTEAD));
        }
        Blocking::Allowed | Blocking::Blocked => {
            row.insert("reason".into(), json!(blocked_refusal(&label)));
        }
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
            json!({"id": "file.import", "label": "Import", "enabled": true}),
        ]
    }

    fn blocking(id: &str) -> Blocking {
        match id {
            "file.export" => Blocking::BlockedExport,
            "file.open" => Blocking::Blocked,
            "file.import" => Blocking::BlockedImport,
            _ => Blocking::Allowed,
        }
    }

    #[test]
    fn a_blocked_row_keeps_its_id_and_label_and_says_who_blocks_it() {
        let marked = mark_blocked(rows(), blocking, false);
        assert_eq!(marked.len(), 4);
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
        let import = &marked[3];
        assert_eq!(import["id"], "file.import");
        assert_eq!(import["enabled"], false);
        assert_eq!(import["blockedBy"], "margin");
        assert_eq!(import["instead"], "import_files");
        assert_eq!(import["reason"], import_refusal());
    }

    #[test]
    fn enabled_only_drops_the_blocked_rows() {
        let marked = mark_blocked(rows(), blocking, true);
        assert_eq!(marked, vec![rows()[0].clone()]);
    }

    #[test]
    fn the_import_refusal_names_the_tool_and_the_button() {
        let sentence = import_refusal();
        for needle in ["import_files", "Import button"] {
            assert!(sentence.contains(needle), "{needle} in {sentence}");
        }
    }

    #[test]
    fn the_export_refusal_names_the_tools_and_the_menu() {
        let sentence = export_refusal();
        for needle in ["export_formats", "export_document", "File > Export"] {
            assert!(sentence.contains(needle), "{needle} in {sentence}");
        }
    }
}
