//! What the two custom URL schemes serve.
//!
//! - `margin-ext://<host>/<version>/<file>` serves the files of one extension's folder, read
//!   only, with a content security policy that lets the page load only its own bundle and the
//!   user's frame. There is no `file://` URL anywhere, so the page cannot reach a file outside
//!   its bundle.
//! - `margin-user://<host>/<file>` serves the user's document, from the text Margin holds
//!   (unsaved edits included), and the files in the document's folder next to it. It serves
//!   nothing outside that folder.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::webview::http::{Request, Response, StatusCode, header};

/// The content security policy of the extension's page: its own bundle (which it may also read
/// with `fetch` and XMLHttpRequest, `connect-src margin-ext:`), the user's frame, and no network. Inline script is
/// not allowed, so a page injected with markup cannot run.
pub const EXT_CSP: &str = "default-src margin-ext:; script-src margin-ext:; \
     style-src margin-ext: 'unsafe-inline'; img-src margin-ext: data:; connect-src margin-ext:; \
     frame-src margin-user:; object-src 'none'; base-uri 'none'; form-action 'none'";

/// The user's document, as the user scheme serves it.
#[derive(Clone, Debug, Default)]
pub struct Document {
    // core-names: allow the MIME table of the web view file server
    /// The file's name, for example `index.html`: the one path served from the text.
    // core-names: end
    pub name: String,
    /// The file's folder. `None` for an untitled file, which has no neighbours.
    pub folder: Option<PathBuf>,
    /// The text Margin holds.
    pub text: String,
}

/// The document, shared between the view (which updates it) and the scheme handler.
pub type SharedDocument = Arc<Mutex<Document>>;

fn respond(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store");
    if status == StatusCode::OK {
        builder = builder.header(header::CONTENT_LENGTH, body.len());
    }
    builder
        .body(Cow::Owned(body))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..])))
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec())
}

/// The path of `request` with its query and fragment removed and percent escapes decoded, as
/// plain components. `None` for a path that tries to leave its folder.
pub fn request_path(uri: &str) -> Option<Vec<String>> {
    let rest = uri.split_once("://")?.1;
    let path = rest.split_once('/').map_or("", |(_, path)| path);
    let path = path.split(['?', '#']).next().unwrap_or("");
    let decoded = percent_decode(path)?;
    let mut parts = Vec::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.contains(['\\', '\0']) => return None,
            part => parts.push(part.to_string()),
        }
    }
    Some(parts)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let byte = u8::from_str_radix(text.get(i + 1..i + 3)?, 16).ok()?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `root` joined with `parts`, when the result is a file inside `root` after resolving
/// symbolic links. A link that leads outside the folder is refused.
fn file_inside(root: &Path, parts: &[String]) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in parts {
        if Path::new(part)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return None;
        }
        path.push(part);
    }
    let canonical = path.canonicalize().ok()?;
    let root = root.canonicalize().ok()?;
    (canonical.starts_with(&root) && canonical.is_file()).then_some(canonical)
}

/// The media type for a file name, for the types a web page loads.
pub fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        // core-names: allow the MIME table of the web view file server
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        // core-names: end
        Some("avif") => "image/avif",
        // core-names: allow the MIME table of the web view file server
        Some("ico") => "image/x-icon",
        // core-names: end
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("wasm") => "application/wasm",
        // core-names: allow the MIME table of the web view file server
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        // core-names: end
        _ => "application/octet-stream",
    }
}

/// Serves `<root>/<file>` for `margin-ext://<host>/<version>/<file>`. A request for another
/// host or version is refused, and so is anything outside `root`.
pub fn ext_response(
    root: &Path,
    host: &str,
    version: &str,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri().to_string();
    let request_host = uri
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or("")
        .to_ascii_lowercase();
    let Some(parts) = request_path(&uri) else {
        return not_found();
    };
    if request_host != host.to_ascii_lowercase()
        || parts.first().map(String::as_str) != Some(version)
    {
        return not_found();
    }
    let Some(path) = file_inside(root, &parts[1..]) else {
        return not_found();
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut response = respond(StatusCode::OK, mime_for(&path), bytes);
            if let Ok(csp) = crate::webview::csp(EXT_CSP, host).parse() {
                response
                    .headers_mut()
                    .insert(header::CONTENT_SECURITY_POLICY, csp);
            }
            response
        }
        Err(_) => not_found(),
    }
}

/// Whether the user's frame for `document` is served: the page a snapshot would show. The error
/// text is for the agent.
pub fn check_frame(document: &SharedDocument, host: &str) -> Result<(), String> {
    let name = document
        .lock()
        .map(|d| d.name.clone())
        .map_err(|_| "the page of this document could not be loaded".to_string())?;
    let url = user_url(host, &name, 0);
    let served = Request::get(url.as_str())
        .body(Vec::new())
        .map(|request| user_response(document, &request).status() == StatusCode::OK)
        .unwrap_or(false);
    if served {
        Ok(())
    } else {
        Err(format!(
            "the page of this document could not be loaded: {url} was not found"
        ))
    }
}

/// Serves `margin-user://<host>/<file>`: the document from its text, other files from its
/// folder. The response lets any origin read it, because the sandboxed frame has an opaque one.
pub fn user_response(
    document: &SharedDocument,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri().to_string();
    let Some(parts) = request_path(&uri) else {
        return not_found();
    };
    let doc = match document.lock() {
        Ok(doc) => doc.clone(),
        Err(_) => return not_found(),
    };
    let mut response = if parts.len() == 1 && parts[0] == doc.name {
        respond(
            StatusCode::OK,
            // core-names: allow the MIME table of the web view file server
            "text/html; charset=utf-8",
            // core-names: end
            doc.text.into_bytes(),
        )
    } else {
        let Some(folder) = doc.folder else {
            return not_found();
        };
        let Some(path) = file_inside(&folder, &parts) else {
            return not_found();
        };
        match std::fs::read(&path) {
            Ok(bytes) => respond(StatusCode::OK, mime_for(&path), bytes),
            Err(_) => return not_found(),
        }
    };
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        header::HeaderValue::from_static("*"),
    );
    response
}

/// The URL the sandboxed frame loads the document from. `load` changes on every reload, so the
/// frame fetches the text again.
pub fn user_url(host: &str, name: &str, load: u64) -> String {
    let mut path = String::new();
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                path.push(byte as char)
            }
            _ => path.push_str(&format!("%{byte:02X}")),
        }
    }
    format!(
        "{}://{host}/{path}?load={load}",
        crate::webview::USER_SCHEME
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn get(uri: &str) -> Request<Vec<u8>> {
        Request::builder().uri(uri).body(Vec::new()).unwrap()
    }

    fn body(response: &Response<Cow<'static, [u8]>>) -> String {
        String::from_utf8_lossy(response.body()).into_owned()
    }

    #[test]
    fn paths_are_decoded_and_never_leave_their_folder() {
        assert_eq!(
            request_path("margin-user://d/a%20b/c.css?x=1#y").unwrap(),
            ["a b", "c.css"]
        );
        assert_eq!(
            request_path("margin-user://d/").unwrap(),
            Vec::<String>::new()
        );
        assert!(request_path("margin-user://d/../x").is_none());
        assert!(request_path("margin-user://d/a/%2e%2e/x").is_none());
        assert!(request_path("margin-user://d/a%2F..%2Fx").is_none());
        assert!(request_path("margin-user://d/a%5Cb").is_none());
        assert!(request_path("margin-user://d/%00").is_none());
        assert!(request_path("margin-user://d/%zz").is_none());
    }

    #[test]
    fn the_extension_scheme_serves_its_bundle_with_the_policy_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("html");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("index.html"), "<p>hi</p>").unwrap();
        std::fs::write(root.join("sub/page.js"), "1").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("secret.txt"), root.join("link.txt")).unwrap();
        let serve = |uri: &str| ext_response(&root, "html", "1.0.0", &get(uri));
        let ok = serve("margin-ext://html/1.0.0/index.html");
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(body(&ok), "<p>hi</p>");
        assert_eq!(
            ok.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        let csp = ok.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp == crate::webview::csp(EXT_CSP, "html"));
        // The page may read its own bundle with fetch and XMLHttpRequest, and nothing else:
        // not the user's scheme, not the network.
        let connect = EXT_CSP
            .split(';')
            .map(str::trim)
            .find(|part| part.starts_with("connect-src"))
            .unwrap();
        assert_eq!(connect, "connect-src margin-ext:");
        assert!(!connect.contains("margin-user:"));
        assert!(!connect.contains("http"));
        assert_eq!(
            serve("margin-ext://html/1.0.0/sub/page.js").headers()[header::CONTENT_TYPE],
            "text/javascript; charset=utf-8"
        );
        // Another host, another version, a missing file, a traversal and a link out: none.
        for uri in [
            "margin-ext://other/1.0.0/index.html",
            "margin-ext://html/9.9.9/index.html",
            "margin-ext://html/1.0.0/missing.html",
            "margin-ext://html/1.0.0/../secret.txt",
            "margin-ext://html/1.0.0/link.txt",
            "margin-ext://html/1.0.0/sub",
        ] {
            assert_eq!(serve(uri).status(), StatusCode::NOT_FOUND, "{uri}");
        }
    }

    #[test]
    fn the_frame_check_passes_for_a_named_document_and_says_why_for_an_unnamed_one() {
        let named: SharedDocument = Arc::new(Mutex::new(Document {
            name: "untitled.html".into(),
            folder: None,
            text: "<p>hi</p>".into(),
        }));
        assert_eq!(check_frame(&named, "html"), Ok(()));
        let unnamed: SharedDocument = Arc::new(Mutex::new(Document {
            name: String::new(),
            folder: None,
            text: "<p>hi</p>".into(),
        }));
        let err = check_frame(&unnamed, "html").unwrap_err();
        assert!(
            err.starts_with("the page of this document could not be loaded"),
            "{err}"
        );
    }

    #[test]
    fn the_user_scheme_serves_the_text_and_the_neighbours_and_nothing_outside() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("site");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("index.html"), "on disk").unwrap();
        std::fs::write(folder.join("style.css"), "p{}").unwrap();
        std::fs::write(dir.path().join("outside.txt"), "outside").unwrap();
        let document: SharedDocument = Arc::new(Mutex::new(Document {
            name: "index.html".into(),
            folder: Some(folder.clone()),
            text: "unsaved text".into(),
        }));
        let serve = |uri: &str| user_response(&document, &get(uri));
        // The document comes from the text, not the disk.
        assert_eq!(
            body(&serve("margin-user://d/index.html?load=3")),
            "unsaved text"
        );
        let css = serve("margin-user://d/style.css");
        assert_eq!(body(&css), "p{}");
        assert_eq!(
            css.headers()[header::CONTENT_TYPE],
            "text/css; charset=utf-8"
        );
        assert_eq!(css.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
        assert_eq!(
            serve("margin-user://d/../outside.txt").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            serve("margin-user://d/%2e%2e/outside.txt").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            serve("margin-user://d/missing.png").status(),
            StatusCode::NOT_FOUND
        );
        // An untitled document has no neighbours.
        document.lock().unwrap().folder = None;
        assert_eq!(
            serve("margin-user://d/style.css").status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(body(&serve("margin-user://d/index.html")), "unsaved text");
    }

    #[test]
    fn the_frame_url_escapes_the_name_and_changes_with_each_load() {
        assert_eq!(
            user_url("d", "my page.html", 2),
            "margin-user://d/my%20page.html?load=2"
        );
    }
}
