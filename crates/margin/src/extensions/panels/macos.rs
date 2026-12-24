//! AppKit's Open and Save panels, as a sheet on the window.

use std::path::PathBuf;

use futures::channel::oneshot;
use gpui::{App, Window};
use margin_editor_protocol::protocol::PickKind;

use super::{FilePanels, PanelRequest, extensions};

/// The AppKit Open and Save panels, as a sheet on the window.
pub struct SystemPanels;

impl FilePanels for SystemPanels {
    fn show(
        &self,
        request: PanelRequest,
        window: &mut Window,
        cx: &mut App,
    ) -> oneshot::Receiver<Option<Vec<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let view = ns_view(window);
        // Shown from the executor, not inside the event that asked: AppKit runs the sheet's
        // animation in its own loop.
        cx.foreground_executor()
            .spawn(async move {
                if let Err(error) = begin(view, request, tx) {
                    log::warn!("the file panel did not show: {error:#}");
                }
            })
            .detach();
        rx
    }
}

/// The window's content view, the `NSView` GPUI draws into.
fn ns_view(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => Some(appkit.ns_view),
        _ => None,
    }
}

fn ns_string(text: &str) -> objc2::rc::Retained<objc2_foundation::NSString> {
    objc2_foundation::NSString::from_str(text)
}

/// Makes the panel and begins it as a sheet on the view's window (or on its own when there is
/// none). `tx` gets the answer when the panel closes.
fn begin(
    view: Option<std::ptr::NonNull<std::ffi::c_void>>,
    request: PanelRequest,
    tx: oneshot::Sender<Option<Vec<PathBuf>>>,
) -> anyhow::Result<()> {
    use std::cell::Cell;

    use anyhow::Context as _;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{class, msg_send};
    use objc2_foundation::{NSArray, NSString, NSURL};

    const OK: isize = 1;
    let save = request.kind == PickKind::Save;
    // SAFETY: AppKit calls on the main thread (the foreground executor), with live objects: the
    // panel AppKit just made and the content view of a GPUI window that is still open.
    unsafe {
        let panel: Option<Retained<AnyObject>> = if save {
            msg_send![class!(NSSavePanel), savePanel]
        } else {
            msg_send![class!(NSOpenPanel), openPanel]
        };
        let panel = panel.context("AppKit made no panel")?;
        if !save {
            let folder = request.kind == PickKind::Folder;
            let _: () = msg_send![&panel, setCanChooseFiles: Bool::new(!folder)];
            let _: () = msg_send![&panel, setCanChooseDirectories: Bool::new(folder)];
            let many = request.kind == PickKind::OpenMany;
            let _: () = msg_send![&panel, setAllowsMultipleSelection: Bool::new(many)];
            let _: () = msg_send![&panel, setResolvesAliases: Bool::new(true)];
        }
        let _: () = msg_send![&panel, setCanCreateDirectories: Bool::new(true)];
        if let Some(title) = &request.title {
            // A sheet has no title bar: the message line inside the panel says what it is for.
            let title = ns_string(title);
            let _: () = msg_send![&panel, setTitle: &*title];
            let _: () = msg_send![&panel, setMessage: &*title];
        }
        let types = extensions(&request.filters);
        if !types.is_empty() && request.kind != PickKind::Folder {
            let types: Vec<Retained<NSString>> = types.iter().map(|t| ns_string(t)).collect();
            let types = NSArray::from_retained_slice(&types);
            // Deprecated for `allowedContentTypes`, but takes extensions as they are, which an
            // extension's filters are, and still filters on every macOS Margin runs on.
            let _: () = msg_send![&panel, setAllowedFileTypes: &*types];
            if save {
                let _: () = msg_send![&panel, setAllowsOtherFileTypes: Bool::new(true)];
            }
        }
        if let Some(directory) = request.directory.as_deref().filter(|d| d.is_dir()) {
            let path = ns_string(&directory.to_string_lossy());
            let url: Retained<NSURL> =
                msg_send![class!(NSURL), fileURLWithPath: &*path, isDirectory: Bool::new(true)];
            let _: () = msg_send![&panel, setDirectoryURL: &*url];
        }
        if save && let Some(name) = &request.file_name {
            let name = ns_string(name);
            let _: () = msg_send![&panel, setNameFieldStringValue: &*name];
        }

        let tx = Cell::new(Some(tx));
        let answered = panel.clone();
        let handler = RcBlock::new(move |response: isize| {
            let Some(tx) = tx.take() else {
                return;
            };
            let paths = (response == OK).then(|| chosen(&answered, save));
            let _ = tx.send(paths.filter(|p| !p.is_empty()));
        });
        let window: *mut AnyObject = match view {
            Some(view) => msg_send![view.cast::<AnyObject>().as_ptr(), window],
            None => std::ptr::null_mut(),
        };
        if window.is_null() {
            let _: () = msg_send![&panel, beginWithCompletionHandler: &*handler];
        } else {
            let _: () =
                msg_send![&panel, beginSheetModalForWindow: window, completionHandler: &*handler];
        }
    }
    Ok(())
}

/// The paths a closed panel chose: `URL` for a save panel, `URLs` for an open panel.
///
/// # Safety
/// `panel` is a live `NSSavePanel` (an `NSOpenPanel` unless `save`), on the main thread.
unsafe fn chosen(panel: &objc2::runtime::AnyObject, save: bool) -> Vec<PathBuf> {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSString, NSURL};

    let path_of = |url: &NSURL| -> Option<PathBuf> {
        // SAFETY: `url` is a live NSURL.
        let path: Option<Retained<NSString>> = unsafe { msg_send![url, path] };
        path.map(|p| PathBuf::from(p.to_string()))
    };
    // SAFETY: per this function's contract.
    unsafe {
        if save {
            let url: Option<Retained<NSURL>> = msg_send![panel, URL];
            url.and_then(|u| path_of(&u)).into_iter().collect()
        } else {
            let urls: Option<Retained<NSArray<NSURL>>> = msg_send![panel, URLs];
            urls.map(|urls| urls.iter().filter_map(|u| path_of(&u)).collect())
                .unwrap_or_default()
        }
    }
}
