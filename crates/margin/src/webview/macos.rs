//! The macOS back end: wry builds and configures the WKWebView, GPUI's native view support
//! shows it, and the few calls wry does not have (loading a file with read access to its
//! folder, snapshots, page zoom) go to WebKit directly.

use std::cell::RefCell;
use std::path::Path;
use std::ptr::NonNull;

use anyhow::{Context as _, Result, anyhow};
use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSError, NSObjectProtocol, NSString, NSURL};
use objc2_web_kit::{
    WKScriptMessage, WKScriptMessageHandler, WKSnapshotConfiguration, WKUserContentController,
    WKWebView,
};
use wry::{NewWindowResponse, PageLoadEvent, WebViewBuilder, WebViewExtMacOS as _};

use super::WebEvent;

/// The name of Margin's message handler: the page posts with
/// `window.webkit.messageHandlers.margin.postMessage(text)`. wry's own `ipc` handler is not
/// used, because it drops messages from `file://` pages (it parses the page URL with `http`,
/// which refuses a URL without a host).
const HANDLER: &str = "margin";

/// The function the init script gets to post a message with.
pub(super) const POST_JS: &str =
    "function(m){window.webkit.messageHandlers.margin.postMessage(String(m))}";

struct HandlerIvars {
    events: UnboundedSender<WebEvent>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MarginWebMessageHandler"]
    #[ivars = HandlerIvars]
    struct MessageHandler;

    unsafe impl NSObjectProtocol for MessageHandler {}

    unsafe impl WKScriptMessageHandler for MessageHandler {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn did_receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: WebKit calls this on the main thread with a live message.
            let body = unsafe { message.body() };
            if let Ok(text) = body.downcast::<NSString>() {
                let _ = self
                    .ivars()
                    .events
                    .unbounded_send(WebEvent::Message(text.to_string()));
            }
        }
    }
);

impl MessageHandler {
    fn new(events: UnboundedSender<WebEvent>, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HandlerIvars { events });
        // SAFETY: NSObject's init on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

pub(super) struct Inner {
    /// Owns the web view and its handlers; dropping it removes the view.
    _wry: wry::WebView,
    web: Retained<WKWebView>,
    /// Holds Margin's message handler, which it retains until it is removed on drop.
    controller: Retained<WKUserContentController>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: main thread (the web view is main-thread only); the name was added in `new`.
        unsafe {
            self.controller
                .removeScriptMessageHandlerForName(&NSString::from_str(HANDLER));
        }
    }
}

impl Inner {
    pub(super) fn new(
        init_script: &str,
        allow: Box<dyn Fn(&str) -> bool>,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, NativeView)> {
        let mtm = MainThreadMarker::new().context("the web view needs the main thread")?;
        let allow: std::rc::Rc<dyn Fn(&str) -> bool> = allow.into();
        let messages = events.clone();
        let loads = events;
        let on_navigate = allow.clone();
        let on_new_window = allow;
        let built = WebViewBuilder::new()
            .with_initialization_script(init_script)
            .with_navigation_handler(move |url| on_navigate(&url))
            .with_new_window_req_handler(move |url, _| {
                // A `target="_blank"` link never opens a second web view: Margin decides.
                let _ = on_new_window(&url);
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, _| {
                if matches!(event, PageLoadEvent::Finished) {
                    let _ = loads.unbounded_send(WebEvent::Loaded);
                }
            })
            .with_accept_first_mouse(true)
            .with_focused(false)
            .with_hotkeys_zoom(false)
            .build_as_child(&*window)
            .map_err(|err| anyhow!("creating the web view: {err}"))?;
        let web: Retained<WKWebView> = Retained::into_super(built.webview());
        let controller = built.manager();
        let handler = MessageHandler::new(messages, mtm);
        // SAFETY: main thread; the controller retains the handler until `Drop` removes it.
        unsafe {
            controller.addScriptMessageHandler_name(
                ProtocolObject::from_ref(&*handler),
                &NSString::from_str(HANDLER),
            );
        }
        // GPUI's native view takes the web view out of the view wry put it in and composites it
        // beneath GPUI's content.
        let view = NonNull::from(&*web).cast();
        // SAFETY: `view` is a live NSView, kept alive by `web` for as long as the native view.
        let native = unsafe { NativeView::new(view, window, cx) }?;
        Ok((
            Self {
                _wry: built,
                web,
                controller,
            },
            native,
        ))
    }

    pub(super) fn load_file(&self, path: &Path) {
        let (url, folder) = urls(path);
        // SAFETY: both URLs are file URLs, and this runs on the main thread.
        unsafe {
            self.web.loadFileURL_allowingReadAccessToURL(&url, &folder);
        }
    }

    pub(super) fn load_html(&self, html: &str, path: Option<&Path>) {
        let url = path.map(|path| urls(path).0);
        // WebKit grants read access to a file base URL's folder for an HTML string.
        // SAFETY: main thread; the string and URL are live.
        unsafe {
            self.web
                .loadHTMLString_baseURL(&NSString::from_str(html), url.as_deref());
        }
    }

    pub(super) fn eval(&self, js: &str) {
        // SAFETY: main thread; no completion handler.
        unsafe {
            self.web
                .evaluateJavaScript_completionHandler(&NSString::from_str(js), None);
        }
    }

    pub(super) fn set_zoom(&self, zoom: f64) {
        // SAFETY: main thread.
        unsafe {
            if (self.web.pageZoom() - zoom).abs() > f64::EPSILON {
                self.web.setPageZoom(zoom);
            }
        }
    }

    pub(super) fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        let (tx, rx) = futures::channel::oneshot::channel::<Result<Vec<u8>>>();
        let tx = RefCell::new(Some(tx));
        let block = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
            // SAFETY: WebKit passes a live image or a live error, or null.
            let result = match unsafe { image.as_ref() } {
                Some(image) => png_of(image),
                None => {
                    let message = unsafe { error.as_ref() }
                        .map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "the web view drew nothing".into());
                    Err(anyhow!("snapshot failed: {message}"))
                }
            };
            if let Some(tx) = tx.borrow_mut().take() {
                let _ = tx.send(result);
            }
        });
        // Off the main thread the block is dropped unused, which ends the receiver.
        if let Some(mtm) = MainThreadMarker::new() {
            // SAFETY: main thread; WebKit copies the block.
            unsafe {
                let config = WKSnapshotConfiguration::new(mtm);
                self.web
                    .takeSnapshotWithConfiguration_completionHandler(Some(&config), &block);
            }
        }
        rx
    }
}

fn urls(path: &Path) -> (Retained<NSURL>, Retained<NSURL>) {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let folder = path.parent().unwrap_or(Path::new("/"));
    let folder =
        NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&folder.to_string_lossy()), true);
    (url, folder)
}

fn png_of(image: &NSImage) -> Result<Vec<u8>> {
    let tiff = image
        .TIFFRepresentation()
        .context("the snapshot has no bitmap")?;
    let rep = NSBitmapImageRep::imageRepWithData(&tiff).context("the snapshot has no bitmap")?;
    // SAFETY: an empty property dictionary is valid for PNG.
    let png = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .context("the snapshot could not be encoded as PNG")?;
    Ok(png.to_vec())
}
