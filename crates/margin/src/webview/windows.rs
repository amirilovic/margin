//! The Windows back end: a WebView2 control built by wry as a child window of the GPUI window.
//!
//! WebView2 differs from WKWebView in four ways that shape this file:
//!
//! - Custom schemes are `http://<scheme>.<host>/...` ([`address`] converts), so a page's origin
//!   is `http://margin-ext.<host>` and the bridge checks that form.
//! - There are no content worlds. The page's own bridge is `chrome.webview.postMessage`, and the
//!   inspector runs in an isolated world made through the DevTools protocol, with its own
//!   binding, so the user's scripts see neither.
//! - A message to the page's handler comes from the main frame only. Margin checks the sender's
//!   URL as well.
//! - The control is a child window above GPUI's content, so it is moved and shown from the
//!   element that marks where it goes (see [`Inner::element`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context as _, Result, anyhow};
use futures::channel::mpsc::UnboundedSender;
use gpui::{
    Action, AnyElement, App, Bounds, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Pixels, Styled as _, Window, canvas, div,
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, ICoreWebView2, ICoreWebView2Controller,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    CapturePreviewCompletedHandler, ContentLoadingEventHandler,
    DevToolsProtocolEventReceivedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows_webview::Win32::Foundation::{LPARAM, WPARAM};
use windows_webview::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_SYSKEYDOWN};
use windows_webview::core::{HSTRING, PWSTR};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    NewWindowResponse, Rect, WebViewBuilder, WebViewBuilderExtWindows as _, WebViewExtWindows as _,
};

use super::{Navigation, Target, WebEvent, WebViewConfig};

/// The inspector's isolated world and the binding it posts through.
const WORLD: &str = "margin-inspector";
const BINDING: &str = "__marginInspectorPost";

/// A URL as the page and the view see it: `margin-ext://demo/1/main.js` is served as
/// `http://margin-ext.demo/1/main.js`. Any other URL stays as it is.
pub(super) fn address(url: &str) -> String {
    for scheme in [super::EXT_SCHEME, super::USER_SCHEME] {
        if let Some(rest) = url.strip_prefix(scheme).and_then(|r| r.strip_prefix("://")) {
            return format!("http://{scheme}.{rest}");
        }
    }
    url.to_string()
}

/// The scheme and host of a served URL, converted back: `http://margin-ext.demo/x` is
/// `("margin-ext", "demo")`. A URL that is not one of Margin's gives its own scheme and host.
fn origin_of(url: &str) -> (String, String) {
    let lower = url.to_ascii_lowercase();
    let (scheme, rest) = lower.split_once("://").unwrap_or(("", &lower));
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if scheme == "http" {
        for ours in [super::EXT_SCHEME, super::USER_SCHEME] {
            if let Some(host) = host.strip_prefix(ours).and_then(|h| h.strip_prefix('.')) {
                return (ours.to_string(), host.to_string());
            }
        }
    }
    (scheme.to_string(), host.to_string())
}

/// The content security policy of an extension's page on Windows: the same policy with its
/// scheme sources written as the hosts WebView2 serves them from.
pub(super) fn csp(policy: &str, host: &str) -> String {
    policy
        .replace(
            &format!("{}:", super::EXT_SCHEME),
            &format!("http://{}.{host}", super::EXT_SCHEME),
        )
        .replace(
            &format!("{}:", super::USER_SCHEME),
            &format!("http://{}.{host}", super::USER_SCHEME),
        )
}

/// A frame the DevTools protocol told us about.
#[derive(Default)]
struct Frames {
    /// Frame id to its URL and whether it is the main frame.
    urls: HashMap<String, (String, bool)>,
    /// Execution context id to its frame id, for the inspector's world.
    inspector_contexts: HashMap<i64, String>,
    /// The inspector context that posted last.
    last: Option<i64>,
}

/// Where the control sits in the window, in pixels: x, y, width, height.
type Placed = (i32, i32, u32, u32);

pub(super) struct Inner {
    /// Owns the control; dropping it removes the child window.
    wry: Rc<wry::WebView>,
    webview: ICoreWebView2,
    controller: ICoreWebView2Controller,
    focus: FocusHandle,
    frames: Rc<RefCell<Frames>>,
    /// Whether the element painted since the last check, and whether a check is waiting.
    painted: Rc<Cell<bool>>,
    checking: Rc<Cell<bool>>,
    /// The size and place last given to the control, to skip repeating it.
    placed: Rc<Cell<Option<Placed>>>,
    scripts: Rc<RefCell<Scripts>>,
}

/// WebView2 registers a script for new documents in the background. A page that loads before it
/// is registered never gets the bridge, so it never says it is ready: a load waits for it.
#[derive(Default)]
struct Scripts {
    registered: bool,
    queued: Option<String>,
}

impl Inner {
    pub(super) fn new(
        config: WebViewConfig,
        decide: Box<dyn Fn(&Navigation) -> bool>,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        let ext = config.ext.clone();
        let user = config.user.clone();
        let wry = WebViewBuilder::new()
            .with_custom_protocol(super::EXT_SCHEME.to_string(), move |_, request| {
                ext(&request)
            })
            .with_custom_protocol(super::USER_SCHEME.to_string(), move |_, request| {
                user(&request)
            })
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
            .with_focused(false)
            .with_hotkeys_zoom(false)
            // The user's frame is a sandboxed frame of another origin, which does not need a
            // process of its own, and the inspector reaches it through the page's session.
            .with_additional_browser_args(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,IsolateOrigins,site-per-process",
            )
            .build_as_child(&*window)
            .map_err(|err| anyhow!("creating the web view: {err}"))?;
        let wry = Rc::new(wry);
        let scripts: Rc<RefCell<Scripts>> = Rc::default();
        let webview = wry.webview();
        let controller = wry.controller();
        let frames: Rc<RefCell<Frames>> = Rc::default();
        // SAFETY: Calls on a live WebView2 on the thread that created it. The handlers hold only
        // clones of the senders and their own state.
        unsafe {
            let mut token = Default::default();
            // Navigations of the main frame.
            webview
                .add_NavigationStarting(
                    &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut uri = PWSTR::null();
                        args.Uri(&mut uri)?;
                        let mut user_initiated = Default::default();
                        args.IsUserInitiated(&mut user_initiated)?;
                        let navigation = Navigation {
                            url: take_pwstr(uri),
                            target: Target::Main,
                            clicked: user_initiated.as_bool(),
                        };
                        // The URL is the served form; the decision is made on Margin's.
                        let navigation = Navigation {
                            url: unaddress(&navigation.url),
                            ..navigation
                        };
                        if !decide(&navigation) {
                            args.SetCancel(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching navigations")?;
            // A new window is never made, and the request is not passed on: `decide` refuses
            // `Target::NewWindow` anyway, so there is no `NewWindow` navigation on this system.
            webview
                .add_NewWindowRequested(
                    &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            args.SetHandled(true)?;
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching new windows")?;
            let committed = events.clone();
            webview
                .add_ContentLoading(
                    &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                        let _ = committed.unbounded_send(WebEvent::Committed);
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching loads")?;
            let loaded = events.clone();
            webview
                .add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        // A load stopped by the next one is not the end of that one.
                        let cancelled = args.is_some_and(|a| {
                            let mut status = Default::default();
                            a.WebErrorStatus(&mut status).is_ok()
                                && status.0
                                    == webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED.0
                        });
                        if !cancelled {
                            let _ = loaded.unbounded_send(WebEvent::Loaded);
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching loads")?;
            let crashed = events.clone();
            webview
                .add_ProcessFailed(
                    &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                        let _ = crashed.unbounded_send(WebEvent::Crashed);
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching the page process")?;
            // The page's bridge: only the main frame of the extension's own host counts.
            let host = config.host.to_ascii_lowercase();
            let page = events.clone();
            webview
                .add_WebMessageReceived(
                    &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut source = PWSTR::null();
                        args.Source(&mut source)?;
                        let (scheme, from) = origin_of(&take_pwstr(source));
                        if scheme != super::EXT_SCHEME || from != host {
                            log::warn!("a bridge message from {scheme}://{from} was dropped");
                            return Ok(());
                        }
                        let mut text = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut text).is_ok() {
                            let _ = page.unbounded_send(WebEvent::Page(take_pwstr(text)));
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching the page's messages")?;
            // Margin's own shortcuts reach GPUI before the page can take them: the key goes to
            // the GPUI window as if it had been pressed there.
            let parent = wry.hwnd();
            controller
                .add_AcceleratorKeyPressed(
                    &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut kind = Default::default();
                        args.KeyEventKind(&mut kind)?;
                        let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                            || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                        let mut vk = 0u32;
                        args.VirtualKey(&mut vk)?;
                        let mut lparam = 0i32;
                        args.KeyEventLParam(&mut lparam)?;
                        if down && margin_owns(vk) {
                            args.SetHandled(true)?;
                            let message = if kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                                WM_SYSKEYDOWN
                            } else {
                                WM_KEYDOWN
                            };
                            // SAFETY: Posts to the GPUI window that owns this control.
                            let _ = PostMessageW(
                                Some(parent_hwnd(&parent)),
                                message,
                                WPARAM(vk as usize),
                                LPARAM(lparam as isize),
                            );
                        }
                        Ok(())
                    })),
                    &mut token,
                )
                .context("watching keys")?;
            // The scripts. The page's runs in every frame and returns at once in all but the
            // main one.
            let page_script = format!(
                "(function(){{if(window.top!==window)return;\
                 var __marginPost=function(m){{window.chrome.webview.postMessage(String(m))}};\
                 {}\n}})();",
                config.page_script
            );
            let registered = scripts.clone();
            let loader = wry.clone();
            webview.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(page_script),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(
                    Box::new(move |_, _| {
                        let queued = {
                            let mut state = registered.borrow_mut();
                            state.registered = true;
                            state.queued.take()
                        };
                        if let Some(url) = queued
                            && let Err(err) = loader.load_url(&address(&url))
                        {
                            log::warn!("loading {url}: {err}");
                        }
                        Ok(())
                    }),
                ),
            )?;
        }
        install_inspector(&webview, &config, events, frames.clone())?;
        let focus = cx.focus_handle();
        Ok(Self {
            wry,
            webview,
            controller,
            focus,
            frames,
            painted: Rc::default(),
            checking: Rc::default(),
            placed: Rc::default(),
            scripts,
        })
    }

    /// The element that marks where the page goes. WebView2 is a child window, so the element
    /// paints nothing: when GPUI lays it out, the control is moved to its bounds and shown, and
    /// when the element stops being painted (another tab) the next frame hides the control.
    pub(super) fn element(&self) -> AnyElement {
        let wry = self.wry.clone();
        let painted = self.painted.clone();
        let checking = self.checking.clone();
        let placed = self.placed.clone();
        let surface = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
                let scale = window.scale_factor();
                let rect = (
                    (bounds.origin.x.as_f32() * scale).round() as i32,
                    (bounds.origin.y.as_f32() * scale).round() as i32,
                    (bounds.size.width.as_f32() * scale).round().max(1.0) as u32,
                    (bounds.size.height.as_f32() * scale).round().max(1.0) as u32,
                );
                if placed.get() != Some(rect) {
                    let _ = wry.set_bounds(Rect {
                        position: PhysicalPosition::new(rect.0, rect.1).into(),
                        size: PhysicalSize::new(rect.2, rect.3).into(),
                    });
                    placed.set(Some(rect));
                }
                painted.set(true);
                let _ = wry.set_visible(true);
                if !checking.replace(true) {
                    watch(window, wry.clone(), painted.clone(), checking.clone());
                }
            },
            |_, _, _, _| {},
        )
        .size_full()
        .into_any_element();
        // The focus handle sits in the element tree, so an action sent from it (Save, close
        // tab, a menu item) climbs to the window's handlers. Without a node for the handle,
        // the dispatch path is empty and the action goes nowhere.
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(surface)
            .into_any_element()
    }

    pub(super) fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }

    /// Margin's shortcuts reach Margin before the page (see `margin_owns`), so there is nothing
    /// to reserve per action.
    pub(super) fn reserve_action<A: Action>(&self) {}

    pub(super) fn load_url(&self, url: &str) {
        {
            let mut scripts = self.scripts.borrow_mut();
            if !scripts.registered {
                scripts.queued = Some(url.to_string());
                return;
            }
        }
        if let Err(err) = self.wry.load_url(&address(url)) {
            log::warn!("loading {url}: {err}");
        }
    }

    pub(super) fn eval_page(&self, js: &str) {
        // SAFETY: A live WebView2 on its thread; the script is run in the page's world.
        unsafe {
            let _ = self.webview.ExecuteScript(
                &HSTRING::from(js),
                &webview2_com::ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
        }
    }

    pub(super) fn eval_inspector(&self, js: &str) {
        let Some(context) = self.frames.borrow().last else {
            return;
        };
        call(
            &self.webview,
            "Runtime.evaluate",
            serde_json::json!({ "expression": js, "contextId": context }),
        );
    }

    pub(super) fn set_zoom(&self, zoom: f64) {
        // SAFETY: A live controller.
        unsafe {
            let mut current = 0.0;
            if self.controller.ZoomFactor(&mut current).is_ok() && (current - zoom).abs() > 1e-9 {
                let _ = self.controller.SetZoomFactor(zoom);
            }
        }
    }

    pub(super) fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        let (tx, rx) = futures::channel::oneshot::channel::<Result<Vec<u8>>>();
        let tx = Rc::new(RefCell::new(Some(tx)));
        let finish = {
            let tx = tx.clone();
            move |result: Result<Vec<u8>>| {
                if let Some(tx) = tx.borrow_mut().take() {
                    let _ = tx.send(result);
                }
            }
        };
        // SAFETY: A live WebView2; the stream is read after the capture completes.
        unsafe {
            let Some(stream) = windows_webview::Win32::UI::Shell::SHCreateMemStream(None) else {
                finish(Err(anyhow!("no memory stream for the snapshot")));
                return rx;
            };
            let reader = stream.clone();
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |error| {
                finish(
                    error
                        .map_err(|e| anyhow!("snapshot failed: {e}"))
                        .and_then(|()| read_stream(&reader)),
                );
                Ok(())
            }));
            if let Err(e) = self.webview.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            ) {
                log::warn!("snapshot: {e}");
            }
        }
        rx
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The control and its child window go with `wry`; hide first so nothing flashes.
        let _ = self.wry.set_visible(false);
    }
}

/// Hides the control on the first frame after the element stopped painting. While it keeps
/// painting, the check repeats each frame.
fn watch(
    window: &mut Window,
    wry: Rc<wry::WebView>,
    painted: Rc<Cell<bool>>,
    checking: Rc<Cell<bool>>,
) {
    window.on_next_frame(move |window, _cx| {
        if painted.replace(false) {
            watch(window, wry, painted, checking);
        } else {
            let _ = wry.set_visible(false);
            checking.set(false);
        }
    });
}

/// The URL as Margin names it: `http://margin-ext.demo/x` is `margin-ext://demo/x`.
fn unaddress(url: &str) -> String {
    for scheme in [super::EXT_SCHEME, super::USER_SCHEME] {
        let prefix = format!("http://{scheme}.");
        if let Some(rest) = url.strip_prefix(&prefix) {
            return format!("{scheme}://{rest}");
        }
    }
    url.to_string()
}

/// Whether Margin takes the key before the page does: the shortcuts of the window (Ctrl with a
/// letter, digit, `=`, `-`, `,` or `.`, F10) except the page's own editing keys.
fn margin_owns(vk: u32) -> bool {
    use windows_webview::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_F10, VK_MENU,
    };
    // SAFETY: Reads the keyboard state.
    let (ctrl, alt) = unsafe {
        (
            GetAsyncKeyState(VK_CONTROL.0 as i32) < 0,
            GetAsyncKeyState(VK_MENU.0 as i32) < 0,
        )
    };
    if vk == VK_F10.0 as u32 {
        return true;
    }
    if !ctrl && !alt {
        return false;
    }
    // The page keeps copy, cut, paste, select all, undo, redo and find.
    !matches!(vk as u8, b'C' | b'X' | b'V' | b'A' | b'Z' | b'Y' | b'F')
}

fn parent_hwnd(
    hwnd: &windows_webview::Win32::Foundation::HWND,
) -> windows_webview::Win32::Foundation::HWND {
    use windows_webview::Win32::UI::WindowsAndMessaging::GetParent;
    // SAFETY: A window handle of this process.
    unsafe { GetParent(*hwnd).unwrap_or(*hwnd) }
}

fn read_stream(stream: &windows_webview::Win32::System::Com::IStream) -> Result<Vec<u8>> {
    use windows_webview::Win32::System::Com::{STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
    // SAFETY: A live stream.
    unsafe {
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0u8; stat.cbSize as usize];
        let mut read = 0u32;
        stream
            .Read(
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
                Some(&mut read),
            )
            .ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

/// Calls a DevTools protocol method and ignores the answer.
fn call(webview: &ICoreWebView2, method: &str, params: serde_json::Value) {
    // SAFETY: A live WebView2 on its thread.
    unsafe {
        let _ = webview.CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(params.to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
        );
    }
}

/// Runs a DevTools protocol event handler on `webview`'s events named `event`.
fn on_event(
    webview: &ICoreWebView2,
    event: &str,
    mut handler: impl FnMut(serde_json::Value) + 'static,
) -> Result<()> {
    // SAFETY: A live WebView2 on its thread; the receiver keeps the handler.
    unsafe {
        let receiver = webview.GetDevToolsProtocolEventReceiver(&HSTRING::from(event))?;
        let mut token = Default::default();
        receiver.add_DevToolsProtocolEventReceived(
            &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut json = PWSTR::null();
                    args.ParameterObjectAsJson(&mut json)?;
                    if let Ok(value) = serde_json::from_str(&take_pwstr(json)) {
                        handler(value);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

/// The inspector's world. Every new document in every frame gets the inspector script in an
/// isolated world named [`WORLD`], which shares the DOM and not the JavaScript, so the user's
/// scripts see neither the binding nor the inspector's functions. A binding call counts only
/// when its context belongs to a subframe that was loaded from the user scheme.
fn install_inspector(
    webview: &ICoreWebView2,
    config: &WebViewConfig,
    events: UnboundedSender<WebEvent>,
    frames: Rc<RefCell<Frames>>,
) -> Result<()> {
    let script = format!(
        "(function(){{if(window.top===window)return;\
         var __marginPost=function(m){{window.{BINDING}(String(m))}};\
         {}\n}})();",
        config.inspector_script
    );
    {
        let frames = frames.clone();
        on_event(webview, "Page.frameNavigated", move |value| {
            let frame = &value["frame"];
            if let Some(id) = frame["id"].as_str() {
                let url = frame["url"].as_str().unwrap_or("").to_string();
                let main = frame.get("parentId").is_none();
                frames.borrow_mut().urls.insert(id.to_string(), (url, main));
            }
        })?;
    }
    {
        let frames = frames.clone();
        on_event(webview, "Runtime.executionContextCreated", move |value| {
            let context = &value["context"];
            if context["name"].as_str() == Some(WORLD)
                && let (Some(id), Some(frame)) = (
                    context["id"].as_i64(),
                    context["auxData"]["frameId"].as_str(),
                )
            {
                frames
                    .borrow_mut()
                    .inspector_contexts
                    .insert(id, frame.to_string());
            }
        })?;
    }
    {
        let frames = frames.clone();
        on_event(webview, "Runtime.bindingCalled", move |value| {
            if value["name"].as_str() != Some(BINDING) {
                return;
            }
            let (Some(context), Some(payload)) = (
                value["executionContextId"].as_i64(),
                value["payload"].as_str(),
            ) else {
                return;
            };
            let mut frames = frames.borrow_mut();
            let from_user_frame = frames
                .inspector_contexts
                .get(&context)
                .and_then(|frame| frames.urls.get(frame))
                .is_some_and(|(url, main)| !main && origin_of(url).0 == super::USER_SCHEME);
            if !from_user_frame {
                log::warn!("an inspector message from another frame was dropped");
                return;
            }
            frames.last = Some(context);
            let _ = events.unbounded_send(WebEvent::Inspector(payload.to_string()));
        })?;
    }
    call(webview, "Page.enable", serde_json::json!({}));
    call(webview, "Runtime.enable", serde_json::json!({}));
    call(
        webview,
        "Runtime.addBinding",
        serde_json::json!({ "name": BINDING, "executionContextName": WORLD }),
    );
    call(
        webview,
        "Page.addScriptToEvaluateOnNewDocument",
        serde_json::json!({ "source": script, "worldName": WORLD, "runImmediately": false }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes_are_served_from_http_hosts() {
        assert_eq!(
            address("margin-ext://html/1.0.0/index.html"),
            "http://margin-ext.html/1.0.0/index.html"
        );
        assert_eq!(
            address("margin-user://html/a%20b.html?load=2"),
            "http://margin-user.html/a%20b.html?load=2"
        );
        assert_eq!(address("https://example.com/"), "https://example.com/");
        assert_eq!(
            unaddress("http://margin-ext.html/1.0.0/index.html"),
            "margin-ext://html/1.0.0/index.html"
        );
    }

    #[test]
    fn an_origin_is_read_back_as_the_margin_scheme() {
        assert_eq!(
            origin_of("http://margin-ext.html/1.0.0/index.html"),
            ("margin-ext".into(), "html".into())
        );
        assert_eq!(
            origin_of("http://margin-user.Html/x?load=1"),
            ("margin-user".into(), "html".into())
        );
        // A page on a real site, or a file, is neither.
        assert_eq!(
            origin_of("https://example.com/"),
            ("https".into(), "example.com".into())
        );
        assert_eq!(
            origin_of("http://margin-ext/"),
            ("http".into(), "margin-ext".into())
        );
    }

    #[test]
    fn the_policy_names_the_served_hosts() {
        let policy = csp(
            "default-src margin-ext:; connect-src margin-ext:; frame-src margin-user:; object-src 'none'",
            "html",
        );
        assert_eq!(
            policy,
            "default-src http://margin-ext.html; connect-src http://margin-ext.html; frame-src http://margin-user.html; object-src 'none'"
        );
    }
}
