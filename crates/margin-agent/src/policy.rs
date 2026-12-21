//! Permission policy: answers `session/request_permission` and decides which
//! paths outside the open document the agent may read and write through the
//! client's file system methods.

use std::path::{Path, PathBuf};
use std::pin::Pin;

use agent_client_protocol::v1::schema::{
    PermissionOptionKind, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, ToolKind,
};

use crate::mcp::SERVER_NAME;

/// A boxed future, so the policy trait stays object safe.
pub type BoxFuture<T> = Pin<Box<dyn std::future::Future<Output = T> + Send>>;

/// The policy's answer to a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Reject,
    /// Cancel the request, for example when the person closed the prompt.
    Cancel,
}

/// What the policy knows about a permission request.
#[derive(Debug, Clone)]
pub struct PermissionAsk {
    /// The open document's path, canonical.
    pub document: PathBuf,
    pub request: RequestPermissionRequest,
    /// True when the request edits only the open document, or calls one of
    /// Margin's own MCP tools.
    pub is_document_edit: bool,
}

/// Decides permission requests and file access outside the open document.
pub trait PermissionPolicy: Send + Sync {
    /// Answer a permission request. May wait for the person.
    fn decide(&self, ask: PermissionAsk) -> BoxFuture<Decision>;

    /// Whether the agent may read `path`, which is not the open document,
    /// through `fs/read_text_file`. `path` is canonical. The default allows
    /// files in the document's folder and below.
    fn allow_read(&self, document: &Path, path: &Path) -> bool {
        document.parent().is_some_and(|dir| path.starts_with(dir))
    }

    /// Whether the agent may write `path`, which is not the open document,
    /// through `fs/write_text_file`.
    fn allow_write(&self, _document: &Path, _path: &Path) -> bool {
        false
    }
}

/// The CLI's policy: allow edits to the open document and calls to Margin's
/// MCP tools. Reject everything else, and every write outside the document.
/// Reads through `fs/read_text_file` are limited to the document's folder.
#[derive(Debug, Default, Clone, Copy)]
pub struct AutoPolicy;

impl PermissionPolicy for AutoPolicy {
    fn decide(&self, ask: PermissionAsk) -> BoxFuture<Decision> {
        let decision = if ask.is_document_edit {
            Decision::Allow
        } else {
            Decision::Reject
        };
        Box::pin(async move { decision })
    }
}

/// Whether a permission request edits only `document` or calls a Margin tool.
pub fn is_document_edit(document: &Path, request: &RequestPermissionRequest) -> bool {
    let fields = &request.tool_call.fields;
    // The title is free text from the agent, so a Margin tool name in it only
    // counts for kinds that cannot run commands or touch other files.
    if matches!(
        fields.kind,
        Some(ToolKind::Execute | ToolKind::Delete | ToolKind::Move | ToolKind::Fetch)
    ) {
        return false;
    }
    let margin_prefix = format!("mcp__{SERVER_NAME}__");
    let names = [fields.title.as_deref(), fields.name.as_deref()];
    if names
        .iter()
        .flatten()
        .any(|n| n.starts_with(&margin_prefix))
    {
        return true;
    }
    if fields.kind != Some(ToolKind::Edit) {
        return false;
    }
    let mut paths: Vec<PathBuf> = fields
        .locations
        .iter()
        .flatten()
        .map(|l| l.path.clone())
        .collect();
    if paths.is_empty()
        && let Some(raw) = &fields.raw_input
    {
        for key in ["file_path", "path", "filePath"] {
            if let Some(p) = raw.get(key).and_then(|v| v.as_str()) {
                paths.push(PathBuf::from(p));
            }
        }
    }
    !paths.is_empty() && paths.iter().all(|p| same_file(document, p))
}

/// Build the response for a decision, picking the option by its kind.
pub fn response_for(
    request: &RequestPermissionRequest,
    decision: Decision,
) -> RequestPermissionResponse {
    let kinds: &[PermissionOptionKind] = match decision {
        Decision::Allow => &[
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
        ],
        Decision::Reject => &[
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ],
        Decision::Cancel => &[],
    };
    let chosen = kinds.iter().find_map(|kind| {
        request
            .options
            .iter()
            .find(|o| o.kind == *kind)
            .map(|o| o.option_id.clone())
    });
    RequestPermissionResponse::new(match chosen {
        Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
        None => RequestPermissionOutcome::Cancelled,
    })
}

/// Canonical form of a path that may not exist yet: canonicalize the longest
/// existing ancestor and append the rest.
pub fn canonical(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    let mut rest = Vec::new();
    let mut current = path;
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            rest.push(name.to_os_string());
        }
        if let Ok(base) = parent.canonicalize() {
            let mut out = base;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        current = parent;
    }
    path.to_path_buf()
}

/// Whether two paths name the same file. `document` must already be canonical.
pub fn same_file(document: &Path, other: &Path) -> bool {
    document == other || document == canonical(other)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        PermissionOption, ToolCallLocation, ToolCallUpdate, ToolCallUpdateFields,
    };

    fn request(fields: ToolCallUpdateFields) -> RequestPermissionRequest {
        RequestPermissionRequest::new(
            "s1",
            ToolCallUpdate::new("t1", fields),
            vec![
                PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
                PermissionOption::new("reject", "Reject", PermissionOptionKind::RejectOnce),
            ],
        )
    }

    #[test]
    fn document_edits_are_recognised() {
        let tmp = tempfile::tempdir().unwrap();
        let doc = tmp.path().join("notes.md");
        std::fs::write(&doc, "x").unwrap();
        let doc = canonical(&doc);
        let edit_doc = request(
            ToolCallUpdateFields::new()
                .kind(ToolKind::Edit)
                .locations(vec![ToolCallLocation::new(tmp.path().join("notes.md"))]),
        );
        assert!(is_document_edit(&doc, &edit_doc));
        let edit_other = request(
            ToolCallUpdateFields::new()
                .kind(ToolKind::Edit)
                .locations(vec![ToolCallLocation::new(tmp.path().join("other.md"))]),
        );
        assert!(!is_document_edit(&doc, &edit_other));
        let margin_tool =
            request(ToolCallUpdateFields::new().title("mcp__margin__replace_text".to_string()));
        assert!(is_document_edit(&doc, &margin_tool));
        let shell = request(ToolCallUpdateFields::new().kind(ToolKind::Execute));
        assert!(!is_document_edit(&doc, &shell));
        let disguised = request(
            ToolCallUpdateFields::new()
                .kind(ToolKind::Execute)
                .title("mcp__margin__insert_text; rm -rf ~".to_string()),
        );
        assert!(!is_document_edit(&doc, &disguised));
    }

    #[test]
    fn response_picks_by_kind() {
        let req = request(ToolCallUpdateFields::new());
        let allow = response_for(&req, Decision::Allow);
        assert_eq!(
            allow.outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("allow"))
        );
        let reject = response_for(&req, Decision::Reject);
        assert_eq!(
            reject.outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("reject"))
        );
        assert_eq!(
            response_for(&req, Decision::Cancel).outcome,
            RequestPermissionOutcome::Cancelled
        );
    }
}
