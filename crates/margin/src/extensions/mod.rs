//! Extension editors: native processes that draw into IOSurfaces Margin shows, speaking the
//! editor protocol (`designs/PROTOCOL.md`, crate `margin-editor-protocol`).
//!
//! - [`manifest`]: the extensions in the development folder `MARGIN_EXTENSIONS_DIR`.
//! - [`process`]: one running process per editor type, serving every tab of that type.
//! - [`view`]: the tab's view, which shows frames and forwards input, IME and the file lifecycle.
//! - [`agent`]: the agent core's way in: the editor's MCP tools and its document as bytes.

pub mod agent;
pub mod manifest;
pub mod process;
pub mod view;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Global};

use manifest::FileEditor;
use process::ExtensionProcess;
pub use view::{ExtensionView, ExtensionViewEvent};

/// The extension editors Margin knows and their running processes.
#[derive(Default)]
pub struct ExtensionHost {
    editors: Vec<Arc<FileEditor>>,
    /// By editor id.
    processes: HashMap<String, Arc<ExtensionProcess>>,
    next_doc: u64,
}

impl Global for ExtensionHost {}

impl ExtensionHost {
    /// Reads the extensions from `MARGIN_EXTENSIONS_DIR`.
    pub fn init(cx: &mut App) {
        Self::init_with(manifest::from_env(), cx);
    }

    pub fn init_with(editors: Vec<FileEditor>, cx: &mut App) {
        cx.set_global(Self {
            editors: editors.into_iter().map(Arc::new).collect(),
            ..Self::default()
        });
    }

    /// The known extension editors. [`crate::editors::EditorKind::Extension`] indexes this.
    pub fn editors(cx: &App) -> Vec<Arc<FileEditor>> {
        cx.try_global::<Self>()
            .map(|host| host.editors.clone())
            .unwrap_or_default()
    }

    pub fn editor(index: usize, cx: &App) -> Option<Arc<FileEditor>> {
        cx.try_global::<Self>()?.editors.get(index).cloned()
    }

    /// The running process of `editor`, started when there is none or the last one stopped.
    pub fn process_for(editor: &FileEditor, cx: &mut App) -> Result<Arc<ExtensionProcess>> {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let host = cx.global_mut::<Self>();
        if let Some(process) = host.processes.get(&editor.id)
            && process.is_alive()
        {
            return Ok(process.clone());
        }
        let process = ExtensionProcess::spawn(&editor.executable)?;
        host.processes.insert(editor.id.clone(), process.clone());
        Ok(process)
    }

    /// The running process of `editor_id`, if any.
    pub fn running(editor_id: &str, cx: &App) -> Option<Arc<ExtensionProcess>> {
        cx.try_global::<Self>()?
            .processes
            .get(editor_id)
            .filter(|p| p.is_alive())
            .cloned()
    }

    /// A new document id, unique in this Margin.
    pub fn next_doc_id(cx: &mut App) -> String {
        if !cx.has_global::<Self>() {
            cx.set_global(Self::default());
        }
        let host = cx.global_mut::<Self>();
        host.next_doc += 1;
        format!("doc-{}", host.next_doc)
    }

    /// Lets the process of `editor_id` go once it serves no document: dropping the last handle
    /// closes its control channel, and the editor exits.
    pub fn release_if_idle(editor_id: &str, cx: &mut App) {
        let Some(host) = cx.try_global::<Self>() else {
            return;
        };
        if host
            .processes
            .get(editor_id)
            .is_some_and(|p| p.documents() == 0)
        {
            cx.global_mut::<Self>().processes.remove(editor_id);
        }
    }
}
