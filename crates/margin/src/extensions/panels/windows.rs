//! The common item dialogs (`IFileOpenDialog`, `IFileSaveDialog`), modal to Margin's window.

use std::path::PathBuf;

use anyhow::Result;
use futures::channel::oneshot;
use gpui::{App, Window};
use margin_editor_protocol::protocol::PickKind;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog,
    IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR};

use super::{FilePanels, PanelRequest, extensions};

/// Shows the dialogs on the foreground executor, because they run a message loop of their own.
pub struct SystemPanels;

impl FilePanels for SystemPanels {
    fn show(
        &self,
        request: PanelRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> oneshot::Receiver<Option<Vec<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let owner = hwnd(window);
        cx.foreground_executor()
            .spawn(async move {
                let answer = match run(owner, &request) {
                    Ok(paths) => paths.filter(|p| !p.is_empty()),
                    Err(error) => {
                        log::warn!("the file dialog did not show: {error:#}");
                        None
                    }
                };
                let _ = tx.send(answer);
            })
            .detach();
        rx
    }
}

fn hwnd(window: &Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win) => Some(HWND(win.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// Shows the dialog and returns the chosen paths, or `None` when it was cancelled.
fn run(owner: Option<HWND>, request: &PanelRequest) -> Result<Option<Vec<PathBuf>>> {
    let save = request.kind == PickKind::Save;
    // SAFETY: COM calls on the main thread, which GPUI initialised for COM, with objects that
    // live until the end of this function.
    unsafe {
        let dialog: IFileDialog = if save {
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL)?
        } else {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?
        };
        let mut options = dialog.GetOptions()?;
        match request.kind {
            PickKind::Folder => options |= FOS_PICKFOLDERS,
            PickKind::OpenMany => options |= FOS_ALLOWMULTISELECT,
            _ => {}
        }
        dialog.SetOptions(options)?;
        if let Some(title) = &request.title {
            dialog.SetTitle(&HSTRING::from(title.as_str()))?;
        }
        // The filter names and patterns must outlive the dialog's `Show`.
        let types = extensions(&request.filters);
        let pattern = types
            .iter()
            .map(|t| format!("*.{t}"))
            .collect::<Vec<_>>()
            .join(";");
        let name = HSTRING::from(request.filters.first().map_or("Files", |f| f.name.as_str()));
        let spec = HSTRING::from(pattern);
        let all_name = HSTRING::from("All files");
        let all_spec = HSTRING::from("*.*");
        if !types.is_empty() && request.kind != PickKind::Folder {
            let specs = [
                COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(spec.as_ptr()),
                },
                COMDLG_FILTERSPEC {
                    pszName: PCWSTR(all_name.as_ptr()),
                    pszSpec: PCWSTR(all_spec.as_ptr()),
                },
            ];
            dialog.SetFileTypes(&specs)?;
        }
        if let Some(directory) = request.directory.as_deref().filter(|d| d.is_dir()) {
            let item: IShellItem = SHCreateItemFromParsingName(
                &HSTRING::from(directory.to_string_lossy().as_ref()),
                None,
            )?;
            dialog.SetFolder(&item)?;
        }
        if save && let Some(file_name) = &request.file_name {
            dialog.SetFileName(&HSTRING::from(file_name.as_str()))?;
        }
        if dialog.Show(owner).is_err() {
            // Cancelled: Show returns HRESULT_FROM_WIN32(ERROR_CANCELLED).
            return Ok(None);
        }
        let mut paths = Vec::new();
        if save || request.kind != PickKind::OpenMany {
            let item = dialog.GetResult()?;
            paths.extend(path_of(&item));
        } else {
            let open: IFileOpenDialog = windows::core::Interface::cast(&dialog)?;
            let items = open.GetResults()?;
            for index in 0..items.GetCount()? {
                paths.extend(path_of(&items.GetItemAt(index)?));
            }
        }
        Ok(Some(paths))
    }
}

/// The file system path of a shell item.
///
/// # Safety
/// Call on a thread with COM initialised.
unsafe fn path_of(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: GetDisplayName returns a string that CoTaskMemFree releases.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(name.to_string().ok()?);
        CoTaskMemFree(Some(name.0 as *const _));
        Some(path)
    }
}
