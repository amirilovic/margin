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
use std::sync::{Arc, Mutex};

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
    /// A message the page posted with `window.ipc.postMessage`.
    Message(String),
    /// A new document replaced the old one in the view; its scripts are starting.
    Committed,
    /// The document finished loading (or failed to).
    Loaded,
}

/// A web view in one GPUI window.
pub struct WebView {
    #[cfg(target_os = "macos")]
    inner: macos::Inner,
    native: NativeView,
    /// The document's `file://` URL. Navigation to it (a reload, a fragment) is allowed;
    /// any other navigation the page starts is refused.
    document: Arc<Mutex<Option<String>>>,
    /// Loads Margin started that the view has not asked about yet. Only those may replace the
    /// document; the page's own navigations (a script, a form, a meta refresh) may not.
    expected: Arc<std::sync::atomic::AtomicUsize>,
}

impl WebView {
    /// Creates a web view in `window`. `init_script` runs at the start of every document the
    /// view loads; it is the only script Margin adds. It posts a message to Margin with
    /// `__marginPost(text)`, which arrives as [`WebEvent::Message`]. Fails where the platform cannot show a
    /// native view, as in GPUI's test platform.
    pub fn new(
        init_script: &str,
        events: UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
        let document: Arc<Mutex<Option<String>>> = Arc::default();
        let expected: Arc<std::sync::atomic::AtomicUsize> = Arc::default();
        let decide = {
            let document = document.clone();
            let expected = expected.clone();
            move |navigation: &Navigation| -> bool {
                use std::sync::atomic::Ordering;
                let current = document.lock().ok().and_then(|d| d.clone());
                let ours = navigation.target == Target::Main
                    && !navigation.clicked
                    && expected
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                let allow = ours || decide(navigation, current.as_deref());
                if !allow && navigation.target != Target::Frame {
                    log::info!("the page's navigation to {} was refused", navigation.url);
                }
                allow
            }
        };
        #[cfg(target_os = "macos")]
        {
            // The script gets the platform's way to post a message as `__marginPost`, so it
            // runs unchanged on every back end.
            let script = format!(
                "(function(__marginPost){{{init_script}\n}})({});",
                macos::POST_JS
            );
            let (inner, native) = macos::Inner::new(&script, Box::new(decide), events, window, cx)?;
            Ok(Self {
                inner,
                native,
                document,
                expected,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (init_script, decide, events, window, cx, document, expected);
            anyhow::bail!("this platform has no web view back end yet")
        }
    }

    /// The element that shows the page. Paint it where the page goes.
    pub fn element(&self) -> NativeView {
        self.native.clone()
    }

    /// Loads the file at `path` from disk, with read access to its folder, so relative
    /// stylesheets, scripts and images load.
    pub fn load_file(&self, path: &Path) {
        self.set_document(path);
        self.expect_load();
        #[cfg(target_os = "macos")]
        self.inner.load_file(path);
    }

    /// Shows `html` as the document at `path`, which is not written to disk: unsaved edits.
    /// Relative URLs resolve against `path`, with read access to its folder. Without a path
    /// (an untitled file) relative URLs do not load.
    pub fn load_html(&self, html: &str, path: Option<&Path>) {
        match path {
            Some(path) => self.set_document(path),
            None => {
                if let Ok(mut document) = self.document.lock() {
                    *document = None;
                }
            }
        }
        self.expect_load();
        #[cfg(target_os = "macos")]
        self.inner.load_html(html, path);
    }

    fn expect_load(&self) {
        self.expected
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn set_document(&self, path: &Path) {
        if let Ok(mut document) = self.document.lock() {
            *document = Some(file_url(path));
        }
    }

    /// Runs `js` in the page. Its result is dropped.
    pub fn eval(&self, js: &str) {
        #[cfg(target_os = "macos")]
        self.inner.eval(js);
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
/// before this). The page never leaves its document and never opens anything by navigating:
/// links are reported by the inspector, on a real click only. An iframe loads what it likes,
/// inside the page, and the page may scroll to a fragment of itself.
fn decide(navigation: &Navigation, document: Option<&str>) -> bool {
    match navigation.target {
        Target::Frame => true,
        Target::NewWindow => false,
        Target::Main => is_same_document(&navigation.url, document) && navigation.url.contains('#'),
    }
}

/// Whether going to `url` keeps the web view on the document: the document itself, or a
/// fragment of it, or the blank page a web view starts with.
fn is_same_document(url: &str, document: Option<&str>) -> bool {
    if url == "about:blank" {
        return true;
    }
    let Some(document) = document else {
        return false;
    };
    let strip = |u: &str| u.split('#').next().unwrap_or(u).to_string();
    match (path_from_url(&strip(url)), path_from_url(document)) {
        (Some(a), Some(b)) => a == b,
        _ => strip(url) == strip(document),
    }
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
    fn the_page_keeps_its_document() {
        let doc = file_url(Path::new("/site/index.html"));
        let nav = |url: &str, target, clicked| Navigation {
            url: url.into(),
            target,
            clicked,
        };
        let away = "https://example.com/";
        // A script, a form or a meta refresh: nowhere, not even the file itself from disk.
        assert!(!decide(&nav(away, Target::Main, false), Some(&doc)));
        assert!(!decide(&nav(&doc, Target::Main, false), Some(&doc)));
        assert!(!decide(
            &nav("file:///Applications/X.app", Target::Main, false),
            Some(&doc)
        ));
        // Clicks too: the inspector reports links; the view itself never follows one.
        assert!(!decide(&nav(away, Target::Main, true), Some(&doc)));
        assert!(!decide(&nav(away, Target::NewWindow, true), Some(&doc)));
        // A fragment of the page scrolls; an iframe loads inside the page.
        assert!(decide(
            &nav(&format!("{doc}#pricing"), Target::Main, true),
            Some(&doc)
        ));
        assert!(decide(&nav(away, Target::Frame, false), Some(&doc)));
    }

    #[test]
    fn only_the_document_itself_stays_in_the_view() {
        let doc = file_url(Path::new("/site/index.html"));
        assert!(is_same_document("about:blank", Some(&doc)));
        assert!(is_same_document("file:///site/index.html", Some(&doc)));
        assert!(is_same_document(
            "file:///site/index.html#pricing",
            Some(&doc)
        ));
        assert!(!is_same_document("file:///site/other.html", Some(&doc)));
        assert!(!is_same_document("https://example.com/", Some(&doc)));
        assert!(!is_same_document("file:///site/index.html", None));
    }
}
