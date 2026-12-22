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
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationType, WKScriptMessage, WKScriptMessageHandler,
    WKSnapshotConfiguration, WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    WKWebView,
};
use wry::{NewWindowResponse, WebViewBuilder, WebViewExtMacOS as _};

use super::{Navigation, Target, WebEvent};

/// The name of Margin's message handler: Margin's script posts with
/// `window.webkit.messageHandlers.margin.postMessage(text)`. wry's own `ipc` handler is not
/// used, because it drops messages from `file://` pages (it parses the page URL with `http`,
/// which refuses a URL without a host).
const HANDLER: &str = "margin";

/// Margin's script and its message handler live in a content world of their own. It shares the
/// page's DOM but not its JavaScript, so the page's scripts see neither the handler nor the
/// script's functions and cannot post to Margin.
const WORLD: &str = "margin";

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

struct NavigationIvars {
    decide: Box<dyn Fn(&Navigation) -> bool>,
    events: UnboundedSender<WebEvent>,
}

define_class!(
    /// Margin's navigation policy, in place of wry's: wry's handler is not told which frame a
    /// navigation is for or whether a click started it.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "MarginWebNavigationDelegate"]
    #[ivars = NavigationIvars]
    struct NavigationDelegate;

    unsafe impl NSObjectProtocol for NavigationDelegate {}

    unsafe impl WKNavigationDelegate for NavigationDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            handler: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            // SAFETY: WebKit calls this on the main thread with a live action.
            let navigation = unsafe {
                let url = action
                    .request()
                    .URL()
                    .and_then(|u| u.absoluteString())
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let target = match action.targetFrame() {
                    None => Target::NewWindow,
                    Some(frame) if frame.isMainFrame() => Target::Main,
                    Some(_) => Target::Frame,
                };
                Navigation {
                    url,
                    target,
                    clicked: action.navigationType() == WKNavigationType::LinkActivated,
                }
            };
            let allow = (self.ivars().decide)(&navigation);
            handler.call((if allow {
                WKNavigationActionPolicy::Allow
            } else {
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            let _ = self.ivars().events.unbounded_send(WebEvent::Committed);
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            let _ = self.ivars().events.unbounded_send(WebEvent::Loaded);
        }

        // A failed load ends the load too, so nothing waits for it. A load cancelled by the
        // next one (Margin reloads often while the agent edits) is not the end of that one.
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            if !is_cancelled(error) {
                let _ = self.ivars().events.unbounded_send(WebEvent::Loaded);
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            if !is_cancelled(error) {
                let _ = self.ivars().events.unbounded_send(WebEvent::Loaded);
            }
        }
    }
);

/// `NSURLErrorCancelled`: a load stopped because another one started, or a policy refused it.
fn is_cancelled(error: &NSError) -> bool {
    error.code() == -999 && error.domain().to_string() == "NSURLErrorDomain"
}

impl NavigationDelegate {
    fn new(
        decide: Box<dyn Fn(&Navigation) -> bool>,
        events: UnboundedSender<WebEvent>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(NavigationIvars { decide, events });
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
    world: Retained<WKContentWorld>,
    /// The web view holds its navigation delegate weakly; this keeps it alive.
    _navigation: Retained<NavigationDelegate>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: main thread (the web view is main-thread only); the name was added in `new`.
        unsafe {
            self.controller
                .removeScriptMessageHandlerForName_contentWorld(
                    &NSString::from_str(HANDLER),
                    &self.world,
                );
        }
    }
}

impl Inner {
    pub(super) fn new(
        init_script: &str,
        decide: Box<dyn Fn(&Navigation) -> bool>,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(Self, NativeView)> {
        let mtm = MainThreadMarker::new().context("the web view needs the main thread")?;
        let messages = events.clone();
        let built = WebViewBuilder::new()
            // The navigation delegate below already refused it; never a second web view.
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_accept_first_mouse(true)
            .with_focused(false)
            .with_hotkeys_zoom(false)
            .build_as_child(&*window)
            .map_err(|err| anyhow!("creating the web view: {err}"))?;
        let web: Retained<WKWebView> = Retained::into_super(built.webview());
        let navigation = NavigationDelegate::new(decide, events, mtm);
        // SAFETY: main thread; `navigation` lives as long as `Inner`, which owns the web view.
        unsafe { web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation))) };
        let controller = built.manager();
        let handler = MessageHandler::new(messages, mtm);
        // SAFETY: main thread; the controller retains the handler until `Drop` removes it, and
        // the script and the handler are in the same world.
        let world = unsafe {
            let world = WKContentWorld::worldWithName(&NSString::from_str(WORLD), mtm);
            let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                WKUserScript::alloc(mtm),
                &NSString::from_str(init_script),
                WKUserScriptInjectionTime::AtDocumentStart,
                true,
                &world,
            );
            controller.addUserScript(&script);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*handler),
                &world,
                &NSString::from_str(HANDLER),
            );
            world
        };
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
                world,
                _navigation: navigation,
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
        // In Margin's own world, where its script is; the page's scripts are not.
        // SAFETY: main thread; no completion handler.
        unsafe {
            self.web
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(js),
                    None,
                    &self.world,
                    None,
                );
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
