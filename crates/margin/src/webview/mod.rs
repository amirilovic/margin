//! The system web view, as Tauri uses it: WKWebView on macOS, later WebView2 on Windows and
//! WebKitGTK on Linux. Margin never bundles a browser engine.
//!
//! [`WebView`] is the one type that holds platform code. The web view is created with `wry` and
//! shown through GPUI's native view support ([`gpui::NativeView`]), which composites it below
//! GPUI's own layer: whatever GPUI paints after it, such as a popover or a menu, covers the
//! page. Another platform adds a back end next to `macos.rs`.

#[cfg(target_os = "macos")]
mod macos;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, NativeView, Window};

/// Where a navigation would load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// The page itself.
    Main,
    /// An iframe in the page.
    Frame,
    /// A new window, as `target="_blank"` asks for.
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
}

/// Answers a request for a custom URL scheme. Runs on the main thread.
pub type SchemeHandler = Arc<
    dyn Fn(&http::Request<Vec<u8>>) -> http::Response<std::borrow::Cow<'static, [u8]>>
        + Send
        + Sync,
>;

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
    #[cfg(target_os = "macos")]
    inner: macos::Inner,
    native: NativeView,
    /// Loads Margin started that the view has not asked about yet. Only those may replace the
    /// document; the page's own navigations (a script, a form, a meta refresh) may not.
    expected: Arc<std::sync::atomic::AtomicUsize>,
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
        let expected: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let decide = {
            let expected = expected.clone();
            move |navigation: &Navigation| -> bool {
                use std::sync::atomic::Ordering;
                let ours = navigation.target == Target::Main
                    && !navigation.clicked
                    && expected
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                let allow = ours || decide(navigation);
                if !allow && navigation.target != Target::Frame {
                    log::info!("the page's navigation to {} was refused", navigation.url);
                }
                allow
            }
        };
        #[cfg(target_os = "macos")]
        {
            let (inner, native) = macos::Inner::new(config, Box::new(decide), events, window, cx)?;
            Ok(Self {
                inner,
                native,
                expected,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (config, decide, events, window, cx, expected);
            anyhow::bail!("this platform has no web view back end yet")
        }
    }

    /// The element that shows the page. Paint it where the page goes.
    pub fn element(&self) -> NativeView {
        self.native.clone()
    }

    /// Loads `url`, one of the schemes this view serves.
    pub fn load_url(&self, url: &str) {
        self.expected
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        #[cfg(target_os = "macos")]
        self.inner.load_url(url);
        #[cfg(not(target_os = "macos"))]
        let _ = url;
    }

    /// Runs `js` in the extension's page (the main frame, in the page's world). Its result is
    /// dropped.
    pub fn eval_page(&self, js: &str) {
        #[cfg(target_os = "macos")]
        self.inner.eval_page(js);
        #[cfg(not(target_os = "macos"))]
        let _ = js;
    }

    /// Runs `js` in the user's frame, in the inspector's world, once the inspector has said
    /// hello from it.
    pub fn eval_inspector(&self, js: &str) {
        #[cfg(target_os = "macos")]
        self.inner.eval_inspector(js);
        #[cfg(not(target_os = "macos"))]
        let _ = js;
    }

    /// Scales the page, as the window zoom scales Margin.
    pub fn set_zoom(&self, zoom: f64) {
        #[cfg(target_os = "macos")]
        self.inner.set_zoom(zoom);
        #[cfg(not(target_os = "macos"))]
        let _ = zoom;
    }

    /// A PNG of what the view shows now, at the view's size and the screen's resolution.
    pub fn snapshot(&self) -> futures::channel::oneshot::Receiver<Result<Vec<u8>>> {
        #[cfg(target_os = "macos")]
        {
            self.inner.snapshot()
        }
        #[cfg(not(target_os = "macos"))]
        {
            let (tx, rx) = futures::channel::oneshot::channel();
            let _ = tx.send(Err(anyhow::anyhow!("no web view on this platform")));
            rx
        }
    }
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
