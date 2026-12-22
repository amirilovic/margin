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

/// What the page tells Margin. Sent from the web view's callbacks on the main thread.
#[derive(Debug, Clone, PartialEq)]
pub enum WebEvent {
    /// A message the page posted with `window.ipc.postMessage`.
    Message(String),
    /// The page tried to go to `url`, which is not the document itself. The web view stayed;
    /// Margin decides what to open.
    Navigate(String),
    /// The document finished loading.
    Loaded,
}

/// A web view in one GPUI window.
pub struct WebView {
    #[cfg(target_os = "macos")]
    inner: macos::Inner,
    native: NativeView,
    /// The document's `file://` URL. Navigation to it (a reload, a fragment) is allowed;
    /// anything else becomes [`WebEvent::Navigate`].
    document: Arc<Mutex<Option<String>>>,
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
        let allow = {
            let document = document.clone();
            let events = events.clone();
            move |url: &str| -> bool {
                let current = document.lock().ok().and_then(|d| d.clone());
                if is_same_document(url, current.as_deref()) {
                    return true;
                }
                let _ = events.unbounded_send(WebEvent::Navigate(url.to_string()));
                false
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
            let (inner, native) = macos::Inner::new(&script, Box::new(allow), events, window, cx)?;
            Ok(Self {
                inner,
                native,
                document,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (init_script, allow, events, window, cx, document);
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
        #[cfg(target_os = "macos")]
        self.inner.load_html(html, path);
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
