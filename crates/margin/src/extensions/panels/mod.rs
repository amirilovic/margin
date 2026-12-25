//! The Open and Save panels an extension asks for (`files/pick`). On macOS they are AppKit's,
//! shown as a sheet on Margin's own window (`macos.rs`). On Windows they are the common item
//! dialogs, modal to the window (`windows.rs`).
//!
//! GPUI's `prompt_for_paths` and `prompt_for_new_path` show a free-standing panel with no type
//! filter and, for Open, no starting folder. An extension's pick needs all three, so Margin shows
//! the system panels itself on macOS: `beginSheetModalForWindow:` ties the panel to the window, so it
//! cannot open behind it or take focus from another window.
//!
//! [`FilePanels`] is a global, so a test answers the panels with a stub instead.

use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::SystemPanels;
#[cfg(windows)]
mod windows;
use std::rc::Rc;
#[cfg(windows)]
use windows::SystemPanels;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux::SystemPanels;

use futures::channel::oneshot;
use gpui::{App, Global, Window};
use margin_editor_protocol::protocol::{FileFilter, PickKind};

/// One panel to show.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelRequest {
    pub kind: PickKind,
    pub title: Option<String>,
    pub filters: Vec<FileFilter>,
    /// Where the panel starts.
    pub directory: Option<PathBuf>,
    /// The suggested name of a save panel.
    pub file_name: Option<String>,
}

/// Shows file panels. The answer is the chosen paths, or `None` when the panel was cancelled or
/// could not show.
pub trait FilePanels: 'static {
    fn show(
        &self,
        request: PanelRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> oneshot::Receiver<Option<Vec<PathBuf>>>;
}

struct Panels(Rc<dyn FilePanels>);

impl Global for Panels {}

/// Shows `request` with the panels in use: the system's, unless a test set others.
pub fn show(
    request: PanelRequest,
    window: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Option<Vec<PathBuf>>> {
    match cx.try_global::<Panels>().map(|p| p.0.clone()) {
        Some(panels) => panels.show(request, window, cx),
        None => SystemPanels.show(request, window, cx),
    }
}

/// Uses `panels` instead of the system's, for tests.
pub fn set_panels(panels: Rc<dyn FilePanels>, cx: &mut App) {
    cx.set_global(Panels(panels));
}

/// Shows the system's panels again after [`set_panels`].
pub fn clear_panels(cx: &mut App) {
    if cx.has_global::<Panels>() {
        cx.remove_global::<Panels>();
    }
}

/// The extensions of every filter, lowercase, without dots and repeats.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn extensions(filters: &[FileFilter]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for ext in filters.iter().flat_map(|f| &f.extensions) {
        let ext = ext.trim_start_matches('.').to_ascii_lowercase();
        if !ext.is_empty() && ext != "*" && !all.contains(&ext) {
            all.push(ext);
        }
    }
    all
}

/// Where a panel starts: the folder the extension asked for, else the folder of the tab's file.
pub fn start_directory(asked: Option<&str>, file: &Path) -> Option<PathBuf> {
    asked
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .or_else(|| file.parent().map(Path::to_path_buf))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_become_one_list_of_extensions() {
        let filters = vec![
            FileFilter {
                name: "Image".into(),
                extensions: vec!["png".into(), ".JPG".into()],
            },
            FileFilter {
                name: "Any".into(),
                extensions: vec!["*".into(), "png".into()],
            },
        ];
        assert_eq!(extensions(&filters), vec!["png", "jpg"]);
    }

    #[test]
    fn panels_start_where_asked_or_by_the_file() {
        let dir = std::env::temp_dir();
        let file = Path::new("/Users/someone/Documents/contract.pdf");
        assert_eq!(
            start_directory(Some(&dir.to_string_lossy()), file),
            Some(dir.clone())
        );
        assert_eq!(
            start_directory(Some("/no/such/folder"), file),
            Some(PathBuf::from("/Users/someone/Documents"))
        );
        assert_eq!(
            start_directory(None, file),
            Some(PathBuf::from("/Users/someone/Documents"))
        );
    }
}
