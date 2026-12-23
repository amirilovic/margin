//! The macOS back end: wry builds and configures the WKWebView, GPUI's native view support
//! shows it, and the few calls wry does not have (loading a file with read access to its
//! folder, snapshots, page zoom) go to WebKit directly.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use anyhow::{Context as _, Result, anyhow};
use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{DeclaredClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
use objc2_foundation::{NSDictionary, NSError, NSObjectProtocol, NSString};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationType, WKScriptMessage, WKScriptMessageHandler,
    WKSnapshotConfiguration, WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    WKWebView,
};
use wry::{NewWindowResponse, WebViewBuilder, WebViewExtMacOS as _};

use super::{Navigation, Target, WebEvent, WebViewConfig};

/// The name of Margin's message handler: scripts post with
/// `window.webkit.messageHandlers.margin.postMessage(text)`. wry's own `ipc` handler is not
/// used, because it drops messages from custom-scheme pages and does not say which frame a
/// message came from. The handler exists in two content worlds, and each checks the frame:
///
/// - In the page's world a message counts only from the main frame, from the extension's
///   scheme and host. The user's frame is in the same world and can see the handler, and its
///   posts are dropped.
/// - In the inspector's world a message counts only from a frame that is not the main frame
///   and was loaded from the user scheme.
const HANDLER: &str = "margin";

/// The inspector's content world. It shares the frame's DOM but not its JavaScript, so the
/// user's scripts see neither the handler nor the inspector's functions.
const WORLD: &str = "margin-inspector";

/// The function the scripts get to post a message with.
const POST_JS: &str = "function(m){window.webkit.messageHandlers.margin.postMessage(String(m))}";

/// Which frames a message handler accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accept {
    /// The main frame, served by the extension's scheme and this host.
    PageFrom,
    /// A subframe served by the user scheme.
    UserFrame,
}

/// What a frame is, as far as the bridge cares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Origin {
    pub main_frame: bool,
    pub scheme: String,
    pub host: String,
}

/// Whether a message from `origin` may reach Margin through a handler of kind `accept`.
fn accepts(accept: Accept, host: &str, origin: &Origin) -> bool {
    match accept {
        Accept::PageFrom => {
            origin.main_frame && origin.scheme == super::EXT_SCHEME && origin.host == host
        }
        Accept::UserFrame => !origin.main_frame && origin.scheme == super::USER_SCHEME,
    }
}

struct HandlerIvars {
    events: UnboundedSender<WebEvent>,
    accept: Accept,
    host: String,
    /// Where the inspector's frame is kept, so Margin can run script in it.
    frame: Rc<RefCell<Option<Retained<WKFrameInfo>>>>,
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
            let (body, frame) = unsafe { (message.body(), message.frameInfo()) };
            let origin = origin_of(&frame);
            let ivars = self.ivars();
            if !accepts(ivars.accept, &ivars.host, &origin) {
                log::warn!(
                    "a bridge message from {}://{} (main frame: {}) was dropped",
                    origin.scheme,
                    origin.host,
                    origin.main_frame
                );
                return;
            }
            if let Ok(text) = body.downcast::<NSString>() {
                let event = match ivars.accept {
                    Accept::PageFrom => WebEvent::Page(text.to_string()),
                    Accept::UserFrame => {
                        *ivars.frame.borrow_mut() = Some(frame);
                        WebEvent::Inspector(text.to_string())
                    }
                };
                let _ = ivars.events.unbounded_send(event);
            }
        }
    }
);

/// The frame's scheme and host from the URL it was loaded from.
fn origin_of(frame: &WKFrameInfo) -> Origin {
    // SAFETY: called on the main thread with a live frame.
    unsafe {
        let url = frame.request().URL();
        Origin {
            main_frame: frame.isMainFrame(),
            scheme: url
                .as_ref()
                .and_then(|u| u.scheme())
                .map(|s| s.to_string().to_ascii_lowercase())
                .unwrap_or_default(),
            host: url
                .as_ref()
                .and_then(|u| u.host())
                .map(|h| h.to_string().to_ascii_lowercase())
                .unwrap_or_default(),
        }
    }
}

impl MessageHandler {
    fn new(
        events: UnboundedSender<WebEvent>,
        accept: Accept,
        host: String,
        frame: Rc<RefCell<Option<Retained<WKFrameInfo>>>>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HandlerIvars {
            events,
            accept,
            host,
            frame,
        });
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

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_process_terminated(&self, _web_view: &WKWebView) {
            let _ = self.ivars().events.unbounded_send(WebEvent::Crashed);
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

/// A URL as the page sees it: WKWebView serves Margin's schemes as they are.
pub(super) fn address(url: &str) -> String {
    url.to_string()
}

/// The content security policy for the extension's page at `host`: WKWebView takes scheme
/// sources as they are.
pub(super) fn csp(policy: &str, _host: &str) -> String {
    policy.to_string()
}

pub(super) struct Inner {
    /// Owns the web view and its handlers; dropping it removes the view.
    wry: wry::WebView,
    web: Retained<WKWebView>,
    /// Holds Margin's message handlers, which it retains until they are removed on drop.
    controller: Retained<WKUserContentController>,
    world: Retained<WKContentWorld>,
    page_world: Retained<WKContentWorld>,
    /// The user's frame the inspector last posted from.
    user_frame: Rc<RefCell<Option<Retained<WKFrameInfo>>>>,
    /// The web view holds its navigation delegate weakly; this keeps it alive.
    _navigation: Retained<NavigationDelegate>,
    native: NativeView,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: main thread (the web view is main-thread only); the names were added in `new`.
        unsafe {
            self.controller
                .removeScriptMessageHandlerForName_contentWorld(
                    &NSString::from_str(HANDLER),
                    &self.world,
                );
            self.controller
                .removeScriptMessageHandlerForName_contentWorld(
                    &NSString::from_str(HANDLER),
                    &self.page_world,
                );
        }
    }
}

impl Inner {
    pub(super) fn new(
        config: WebViewConfig,
        decide: Box<dyn Fn(&Navigation) -> bool>,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("the web view needs the main thread")?;
        let ext = config.ext.clone();
        let user = config.user.clone();
        let built = WebViewBuilder::new()
            .with_custom_protocol(super::EXT_SCHEME.to_string(), move |_, request| {
                ext(&request)
            })
            .with_custom_protocol(super::USER_SCHEME.to_string(), move |_, request| {
                user(&request)
            })
            // The navigation delegate below already refused it; never a second web view.
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_accept_first_mouse(true)
            .with_focused(false)
            .with_hotkeys_zoom(false)
            .build_as_child(&*window)
            .map_err(|err| anyhow!("creating the web view: {err}"))?;
        let web: Retained<WKWebView> = Retained::into_super(built.webview());
        let navigation = NavigationDelegate::new(decide, events.clone(), mtm);
        // SAFETY: main thread; `navigation` lives as long as `Inner`, which owns the web view.
        unsafe { web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation))) };
        let controller = built.manager();
        let user_frame: Rc<RefCell<Option<Retained<WKFrameInfo>>>> = Rc::default();
        let page_handler = MessageHandler::new(
            events.clone(),
            Accept::PageFrom,
            config.host.clone(),
            Rc::default(),
            mtm,
        );
        let inspector_handler = MessageHandler::new(
            events,
            Accept::UserFrame,
            config.host.clone(),
            user_frame.clone(),
            mtm,
        );
        // SAFETY: main thread; the controller retains the handlers until `Drop` removes them,
        // and each script and its handler are in the same world.
        let (world, page_world) = unsafe {
            let world = WKContentWorld::worldWithName(&NSString::from_str(WORLD), mtm);
            let page_world = WKContentWorld::pageWorld(mtm);
            let page_script = format!(
                "(function(__marginPost){{{}\n}})({POST_JS});",
                config.page_script
            );
            let inspector_script = format!(
                "(function(__marginPost){{{}\n}})({POST_JS});",
                config.inspector_script
            );
            let add = |source: &str, main_only: bool, world: &WKContentWorld| {
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &NSString::from_str(source),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        main_only,
                        world,
                    );
                controller.addUserScript(&script);
            };
            add(&page_script, true, &page_world);
            add(&inspector_script, false, &world);
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*page_handler),
                &page_world,
                &NSString::from_str(HANDLER),
            );
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(&*inspector_handler),
                &world,
                &NSString::from_str(HANDLER),
            );
            (world, page_world)
        };
        // GPUI's native view takes the web view out of the view wry put it in and composites it
        // beneath GPUI's content.
        let view = NonNull::from(&*web).cast();
        // SAFETY: `view` is a live NSView, kept alive by `web` for as long as the native view.
        let native = unsafe { NativeView::new(view, window, cx) }?;
        Ok(Self {
            wry: built,
            web,
            controller,
            world,
            page_world,
            user_frame,
            _navigation: navigation,
            native,
        })
    }

    /// The page as an element GPUI paints below its own layer.
    pub(super) fn element(&self) -> gpui::AnyElement {
        gpui::IntoElement::into_any_element(self.native.clone())
    }

    pub(super) fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(&self.native, cx)
    }

    pub(super) fn reserve_action<A: gpui::Action>(&self) {
        self.native.reserve_action::<A>();
    }

    pub(super) fn load_url(&self, url: &str) {
        if let Err(err) = self.wry.load_url(url) {
            log::warn!("loading {url}: {err}");
        }
    }

    pub(super) fn eval_page(&self, js: &str) {
        // SAFETY: main thread; the main frame (no frame given), no completion handler.
        unsafe {
            self.web
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(js),
                    None,
                    &self.page_world,
                    None,
                );
        }
    }

    pub(super) fn eval_inspector(&self, js: &str) {
        let frame = self.user_frame.borrow();
        let Some(frame) = frame.as_ref() else { return };
        // SAFETY: main thread; the frame came from a message of the inspector's world.
        unsafe {
            self.web
                .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(js),
                    Some(frame),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(main_frame: bool, scheme: &str, host: &str) -> Origin {
        Origin {
            main_frame,
            scheme: scheme.into(),
            host: host.into(),
        }
    }

    #[test]
    fn the_page_bridge_takes_only_the_main_frame_of_the_extension() {
        let ok = origin(true, "margin-ext", "html");
        assert!(accepts(Accept::PageFrom, "html", &ok));
        // The user's frame sees the same handler in the page's world, and is refused.
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(false, "margin-user", "d")
        ));
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(false, "margin-ext", "html")
        ));
        // Another extension's page, a web page and a file are not this extension.
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(true, "margin-ext", "other")
        ));
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(true, "https", "html")
        ));
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(true, "file", "")
        ));
        assert!(!accepts(
            Accept::PageFrom,
            "html",
            &origin(true, "margin-user", "html")
        ));
    }

    #[test]
    fn the_inspector_bridge_takes_only_the_users_frame() {
        assert!(accepts(
            Accept::UserFrame,
            "html",
            &origin(false, "margin-user", "d")
        ));
        assert!(!accepts(
            Accept::UserFrame,
            "html",
            &origin(true, "margin-user", "d")
        ));
        assert!(!accepts(
            Accept::UserFrame,
            "html",
            &origin(false, "margin-ext", "html")
        ));
        assert!(!accepts(
            Accept::UserFrame,
            "html",
            &origin(false, "https", "x")
        ));
    }
}
