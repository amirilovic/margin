//! The system web view, as Tauri uses it: WKWebView on macOS, WebView2 on Windows and, on
//! Linux, WebKitGTK in a helper process (`crates/margin-webview`), which Margin shows frame by
//! frame because the core links no GTK. Margin never bundles a browser engine.
//!
//! [`WebView`] is the one type the rest of Margin sees. The web view is created with `wry`.
//! `macos.rs` shows it through GPUI's native view support ([`gpui::NativeView`]), which
//! composites it below GPUI's own layer: whatever GPUI paints after it, such as a popover or a
//! menu, covers the page. `windows.rs` places a WebView2 child window. `linux.rs` paints the
//! helper's frames as a GPUI image, so GPUI's popovers cover the page there too. Another platform
//! adds a back end next to them.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as system;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

#[cfg(target_os = "linux")]
pub use linux::{helper_path, unavailable_reason};

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use futures::channel::mpsc::UnboundedSender;
use gpui::{Action, AnyElement, App, FocusHandle, Window};

/// Where a navigation would load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// The page itself.
    Main,
    /// An iframe in the page.
    Frame,
    /// A new window, as `target="_blank"` asks for.
    #[cfg_attr(any(windows, target_os = "linux"), allow(dead_code))]
    NewWindow,
}

/// A navigation the web view asks Margin about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Navigation {
    pub url: String,
    pub target: Target,
    /// The person clicked a link. Scripts, redirects, form posts and meta refresh are not clicks.
    pub clicked: bool,
}

/// What the page tells Margin. Sent from the web view's callbacks on the main thread.
#[derive(Debug, Clone, PartialEq)]
pub enum WebEvent {
    /// A bridge message the extension's own page posted with `__marginPost`. Only the main
    /// frame, from the extension's scheme and host, gets here.
    Page(String),
    /// A message from the inspector in the user's frame, in a content world of its own.
    Inspector(String),
    /// A new document replaced the old one in the view; its scripts are starting.
    Committed,
    /// The document finished loading (or failed to).
    Loaded,
    /// WebKit's content process for this view ended. The page is gone until it is loaded again.
    Crashed,
    /// The view cannot show pages at all, for the reason given (Linux: WebKit's sandbox did not
    /// start). The tab shows the reason instead of the page.
    Unavailable(String),
}

/// Answers a request for a custom URL scheme. Runs on the main thread.
pub type SchemeHandler = Arc<
    dyn Fn(&http::Request<Vec<u8>>) -> http::Response<std::borrow::Cow<'static, [u8]>>
        + Send
        + Sync,
>;

#[cfg(target_os = "linux")]
pub use http;
#[cfg(not(target_os = "linux"))]
pub use wry::http;

/// The scheme that serves an extension's own bundle: `margin-ext://<id>/...`.
pub const EXT_SCHEME: &str = "margin-ext";

/// The scheme that serves the user's document and the files next to it to the sandboxed frame.
pub const USER_SCHEME: &str = "margin-user";

/// What a web extension's view is made of.
pub struct WebViewConfig {
    /// The host (the part after `margin-ext://`) the extension's page is served from. A bridge
    /// message counts only when it comes from the main frame of this origin.
    pub host: String,
    /// Runs at the start of the main frame's document, in the page's world. It posts a bridge
    /// message with `__marginPost(text)`. Frames never get it.
    pub page_script: String,
    /// Runs at the start of every frame's document, in a content world the page's scripts
    /// cannot see. It posts to Margin with `__marginPost(text)`, which arrives as
    /// [`WebEvent::Inspector`] only when the frame is a `margin-user` one.
    pub inspector_script: String,
    pub ext: SchemeHandler,
    pub user: SchemeHandler,
}

/// A web view in one GPUI window.
pub struct WebView {
    inner: system::Inner,
    /// The URL of the load Margin started and the view has not asked about yet. Only a main
    /// frame navigation to exactly that URL may replace the document, once. Every other one
    /// (a script, a form, a meta refresh, a click, even a click to the same address later) may not.
    pending: Pending,
}

impl WebView {
    /// Creates a web view in `window`. Fails where the platform cannot show a native view, as
    /// in GPUI's test platform.
    pub fn new(
        config: WebViewConfig,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        let pending: Pending = Arc::default();
        let decide = {
            let pending = pending.clone();
            move |navigation: &Navigation| -> bool {
                let ours = takes_pending(&pending, navigation);
                let allow = ours || decide(navigation);
                if !allow && navigation.target != Target::Frame {
                    log::info!(
                        "the page's navigation to {} was refused (clicked: {}, pending: {:?})",
                        navigation.url,
                        navigation.clicked,
                        pending.lock().ok().and_then(|p| p.clone())
                    );
                }
                allow
            }
        };
        let inner = system::Inner::new(config, Box::new(decide), events, window, cx)?;
        Ok(Self { inner, pending })
    }

    /// Whether the view can still load pages. On Linux the helper process may have ended; the
    /// other systems' views live as long as the window.
    pub fn is_alive(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.inner.is_alive()
        }
        #[cfg(not(target_os = "linux"))]
        {
            true
        }
    }

    /// The element that shows the page. Paint it where the page goes.
    pub fn element(&self) -> AnyElement {
        self.inner.element()
    }

    /// The focus handle of the page, so a click or a tab stop gives it the keyboard.
    pub fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.inner.focus_handle(cx)
    }

    /// Margin's shortcut for `A` reaches Margin before the page can take it.
    pub fn reserve_action<A: Action>(&self) {
        self.inner.reserve_action::<A>();
    }

    /// Loads `url`, one of the schemes this view serves.
    pub fn load_url(&self, url: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(url.to_string());
        }
        self.inner.load_url(url);
    }

    /// Runs `js` in the extension's page (the main frame, in the page's world). Its result is
    /// dropped.
    pub fn eval_page(&self, js: &str) {
        self.inner.eval_page(js);
    }

    /// Runs `js` in the user's frame, in the inspector's world, once the inspector has said
    /// hello from it.
    pub fn eval_inspector(&self, js: &str) {
        self.inner.eval_inspector(js);
    }

    /// Scales the page, as the window zoom scales Margin.
    pub fn set_zoom(&self, zoom: f64) {
        self.inner.set_zoom(zoom);
    }

    /// A PNG of what the view shows now, at the view's size and the screen's resolution.
    pub fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        self.inner.snapshot()
    }
}

/// `url` as the page must name it: the same on macOS, `http://<scheme>.<host>/...` on Windows,
/// where WebView2 serves custom schemes from http hosts. Use it for any URL handed to the page.
pub fn address(url: &str) -> String {
    system::address(url)
}

/// The content security policy of the extension's page at `host`, with its scheme sources
/// written the way this system serves them.
pub fn csp(policy: &str, host: &str) -> String {
    system::csp(policy, host)
}

/// The `file://` URL of `path`, percent-encoded.
pub fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// The local path a `file://` URL names, without its query and fragment.
pub fn path_from_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let rest = rest.split(['#', '?']).next().unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = rest.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

/// Whether to let a navigation the page started happen (Margin's own loads are let through
/// before this). The extension's page never leaves its document. A frame may load only what
/// Margin serves it, the user's document and the files next to it, so a script in the user's page
/// cannot send the frame to the network or to `file://`. Links are reported by the inspector, on
/// a real click only.
fn decide(navigation: &Navigation) -> bool {
    match navigation.target {
        Target::Frame => is_user_url(&navigation.url),
        Target::NewWindow => false,
        Target::Main => false,
    }
}

/// The load Margin started and the view has not reported yet.
type Pending = Arc<std::sync::Mutex<Option<String>>>;

/// Whether `navigation` is the load Margin itself started: a main frame navigation to exactly the
/// pending URL. The pending load is used up by it. Whether the web view calls the navigation a
/// click does not matter, because nothing but that one URL passes.
fn takes_pending(pending: &Pending, navigation: &Navigation) -> bool {
    if navigation.target != Target::Main {
        return false;
    }
    let Ok(mut pending) = pending.lock() else {
        return false;
    };
    if pending
        .as_deref()
        .is_some_and(|url| same_url(url, &navigation.url))
    {
        *pending = None;
        return true;
    }
    false
}

/// Whether two URLs name the same address: the scheme and host compare without case, an empty
/// path is `/`, and the rest must match exactly.
fn same_url(a: &str, b: &str) -> bool {
    fn parts(url: &str) -> Option<(String, String)> {
        let (scheme, rest) = url.split_once("://")?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (host, tail) = rest.split_at(end);
        let tail = if tail.is_empty() || tail.starts_with(['?', '#']) {
            format!("/{tail}")
        } else {
            tail.to_string()
        };
        Some((
            format!(
                "{}://{}",
                scheme.to_ascii_lowercase(),
                host.to_ascii_lowercase()
            ),
            tail,
        ))
    }
    match (parts(a), parts(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// Whether `url` is one the user's frame may load: a `margin-user` URL, or the blank page a
/// frame starts with.
fn is_user_url(url: &str) -> bool {
    url == "about:blank"
        || url == "about:srcdoc"
        || url
            .strip_prefix(USER_SCHEME)
            .is_some_and(|rest| rest.starts_with("://"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_round_trip() {
        let path = Path::new("/Users/a/My site/index ä.html");
        let url = file_url(path);
        assert_eq!(url, "file:///Users/a/My%20site/index%20%C3%A4.html");
        assert_eq!(path_from_url(&url).as_deref(), Some(path));
        assert_eq!(
            path_from_url("file:///a/b.html#top").as_deref(),
            Some(Path::new("/a/b.html"))
        );
    }

    #[test]
    fn only_the_load_margin_started_replaces_the_document() {
        let nav = |url: &str, clicked| Navigation {
            url: url.into(),
            target: Target::Main,
            clicked,
        };
        let own = "margin-ext://html/1/index.html";
        let pending = |url: Option<&str>| -> Pending {
            Arc::new(std::sync::Mutex::new(url.map(str::to_string)))
        };
        // The host's own load passes, whatever the web view calls it, and only once.
        for clicked in [false, true] {
            let p = pending(Some(own));
            assert!(takes_pending(&p, &nav(own, clicked)));
            assert!(!takes_pending(&p, &nav(own, clicked)));
        }
        // A click to another address is refused and leaves the pending load in place.
        let p = pending(Some(own));
        assert!(!takes_pending(
            &p,
            &nav("margin-ext://other/1/index.html", true)
        ));
        assert!(!takes_pending(&p, &nav("https://example.com/", true)));
        assert!(!takes_pending(&p, &nav("file:///etc/passwd", false)));
        assert!(takes_pending(&p, &nav(own, false)));
        // With nothing pending, a click to the same address is refused.
        let p = pending(None);
        assert!(!takes_pending(&p, &nav(own, true)));
        assert!(!takes_pending(&p, &nav(own, false)));
        // A frame or a new window never takes the pending load.
        let p = pending(Some(own));
        let frame = Navigation {
            target: Target::Frame,
            ..nav(own, false)
        };
        assert!(!takes_pending(&p, &frame));
        let window = Navigation {
            target: Target::NewWindow,
            ..nav(own, true)
        };
        assert!(!takes_pending(&p, &window));
        // The web view may write the same address with another case or an empty path.
        let p = pending(Some("http://margin-ext.html/1/index.html"));
        assert!(takes_pending(
            &p,
            &nav("HTTP://Margin-Ext.html/1/index.html", false)
        ));
        assert!(same_url("margin-ext://html", "margin-ext://html/"));
        assert!(!same_url("margin-ext://html/a", "margin-ext://html/A"));
        assert!(!same_url("margin-ext://html/a", "margin-ext://html/a?x=1"));
    }

    #[test]
    fn the_page_keeps_its_document_and_the_frame_loads_only_what_margin_serves() {
        let nav = |url: &str, target, clicked| Navigation {
            url: url.into(),
            target,
            clicked,
        };
        let away = "https://example.com/";
        // A script, a form or a meta refresh in the main frame: nowhere.
        assert!(!decide(&nav(away, Target::Main, false)));
        assert!(!decide(&nav("file:///etc/passwd", Target::Main, false)));
        assert!(!decide(&nav(
            "margin-ext://html/1/index.html",
            Target::Main,
            false
        )));
        // Clicks too: the inspector reports links; the view itself never follows one.
        assert!(!decide(&nav(away, Target::Main, true)));
        assert!(!decide(&nav(away, Target::NewWindow, true)));
        // The frame loads the user's document and its files, and nothing else.
        assert!(decide(&nav(
            "margin-user://d/index.html",
            Target::Frame,
            false
        )));
        assert!(decide(&nav(
            "margin-user://d/a/b.png?x=1",
            Target::Frame,
            false
        )));
        assert!(decide(&nav("about:blank", Target::Frame, false)));
        assert!(!decide(&nav(away, Target::Frame, false)));
        assert!(!decide(&nav("file:///etc/passwd", Target::Frame, false)));
        assert!(!decide(&nav(
            "margin-ext://html/1/index.html",
            Target::Frame,
            false
        )));
        assert!(!decide(&nav("margin-user-evil://d/", Target::Frame, false)));
    }
}
