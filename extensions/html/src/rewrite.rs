//! The one pass over the page that turns local files into inline content, keeps the scripts
//! under hashes and moves inline handlers into a script of their own.

use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use lol_html::html_content::{ContentType, Element, TextChunk};
use lol_html::{HandlerResult, Settings, element, end, end_tag, rewrite_str, text};
use sha2::{Digest, Sha256};

use crate::Host;
use crate::inline::Inliner;
use crate::paths::{self, Target, decode_entities, escape_attribute};

/// What the pass made.
pub struct Rewritten {
    pub html: String,
    pub warnings: Vec<String>,
    /// `sha256-<base64>` of every inline script of the result.
    pub hashes: Vec<String>,
}

/// What goes in at the end of the page, kept apart from the rest because the handler of an end
/// tag cannot borrow.
#[derive(Default)]
struct Tail {
    print: bool,
    /// Handlers as (element number, attribute name, code).
    handlers: Vec<(usize, String, String)>,
    /// Deferred scripts moved to the end, as markup.
    moved: Vec<String>,
    hashes: Vec<String>,
    body_done: bool,
    head_done: bool,
}

impl Tail {
    /// The scripts for the end of `<body>`, once.
    fn body_html(&mut self) -> String {
        if self.body_done || self.print {
            return String::new();
        }
        self.body_done = true;
        let mut out = String::new();
        if !self.handlers.is_empty() {
            let mut code = String::from("(function () {\nvar handlers = [\n");
            for (n, name, body) in &self.handlers {
                code.push_str(&format!(
                    "[{n}, \"{name}\", function (event) {{ with (document) {{ with (this.form || {{}}) {{ with (this) {{\n{body}\n}} }} }} }}],\n"
                ));
            }
            code.push_str(
                "];\nfor (var i = 0; i < handlers.length; i++) {\n  var el = document.querySelector('[data-margin-on=\"' + handlers[i][0] + '\"]');\n  if (el) { el[handlers[i][1]] = handlers[i][2]; }\n}\n})();",
            );
            let code = script_text(&code);
            self.hashes.push(hash(&code));
            out.push_str(&format!("<script>{code}</script>"));
        }
        for tag in &self.moved {
            out.push_str(tag);
        }
        out
    }

    /// The style for the end of `<head>` of a printed page, once.
    fn head_html(&mut self) -> String {
        if self.head_done || !self.print {
            return String::new();
        }
        self.head_done = true;
        "<style>*{-webkit-print-color-adjust:exact!important;print-color-adjust:exact!important}</style>"
            .to_string()
    }
}

enum Script {
    /// Not ours: a data block, a script that was handled, or any script of a printed page.
    Skip,
    /// An inline script whose text is being collected.
    Collect { module: bool },
}

struct Page<'a> {
    inline: Inliner<'a>,
    print: bool,
    script: Script,
    buffer: String,
    in_style: bool,
    next_on: usize,
    has_scripts: bool,
}

/// Rewrites `html`. With `print` the scripts and handlers go instead of being kept.
pub fn rewrite(host: &dyn Host, html: &str, print: bool) -> Result<Rewritten, String> {
    let page = RefCell::new(Page {
        inline: Inliner::new(host),
        print,
        script: Script::Skip,
        buffer: String::new(),
        in_style: false,
        next_on: 0,
        has_scripts: false,
    });
    let tail = Rc::new(RefCell::new(Tail {
        print,
        ..Tail::default()
    }));
    let element_tail = Rc::clone(&tail);
    let script_tail = Rc::clone(&tail);
    let end_tail = Rc::clone(&tail);
    let settings = Settings::new()
        .append_element_content_handler(element!("*", |el| {
            on_element(&mut page.borrow_mut(), &element_tail, el)
        }))
        .append_element_content_handler(text!("script", |chunk| {
            on_script_text(&mut page.borrow_mut(), &script_tail, chunk)
        }))
        .append_element_content_handler(text!("style", |chunk| {
            on_style_text(&mut page.borrow_mut(), chunk)
        }))
        .append_document_content_handler(end!(|end| {
            let mut tail = end_tail.borrow_mut();
            let head = tail.head_html();
            let body = tail.body_html();
            end.append(&format!("{head}{body}"), ContentType::Html);
            Ok(())
        }));
    let html =
        rewrite_str(html, settings).map_err(|e| format!("The page could not be read: {e}."))?;
    let mut page = page.into_inner();
    let warnings = {
        let had_scripts = page.has_scripts;
        let mut warnings = std::mem::replace(&mut page.inline, Inliner::new(host)).into_warnings();
        if print && had_scripts {
            warnings.push("The scripts of this page do not run in the PDF.".to_string());
        }
        warnings
    };
    let hashes = std::mem::take(&mut tail.borrow_mut().hashes);
    Ok(Rewritten {
        html,
        warnings,
        hashes,
    })
}

#[derive(PartialEq)]
enum Kind {
    Classic,
    Module,
    Data,
}

fn script_kind(ty: &str) -> Kind {
    let ty = ty.trim().to_ascii_lowercase();
    if ty.is_empty() || ty.contains("javascript") || ty.contains("ecmascript") {
        Kind::Classic
    } else if ty == "module" {
        Kind::Module
    } else {
        Kind::Data
    }
}

/// Script text as the browser reads it: line ends are `\n`. With `</script` and `<!--` made
/// safe to put between the tags.
fn script_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    escape_script(&text)
}

fn escape_script(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        if tail
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("</script"))
        {
            out.push_str("<\\/script");
            rest = &tail[8..];
        } else if let Some(after) = tail.strip_prefix("<!--") {
            out.push_str("<\\!--");
            rest = after;
        } else {
            out.push('<');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn hash(text: &str) -> String {
    format!(
        "sha256-{}",
        STANDARD.encode(Sha256::digest(text.as_bytes()))
    )
}

/// The relative or absolute local files a module names.
fn local_imports(code: &str) -> Vec<String> {
    let bytes = code.as_bytes();
    let mut found: Vec<(usize, String)> = Vec::new();
    for word in ["import", "from"] {
        for (at, _) in code.match_indices(word) {
            let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
            if at > 0 && ident(bytes[at - 1]) {
                continue;
            }
            let mut cursor = at + word.len();
            if bytes.get(cursor).is_some_and(|b| ident(*b)) {
                continue;
            }
            while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'(') {
                cursor += 1;
                while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
                    cursor += 1;
                }
            }
            let Some(&quote @ (b'"' | b'\'' | b'`')) = bytes.get(cursor) else {
                continue;
            };
            let start = cursor + 1;
            let Some(len) = code[start..].find(quote as char) else {
                continue;
            };
            let spec = &code[start..start + len];
            let local = spec.starts_with("./")
                || spec.starts_with("../")
                || (spec.starts_with('/') && !spec.starts_with("//"));
            if local && !found.iter().any(|(_, s)| s == spec) {
                found.push((at, spec.to_string()));
            }
        }
    }
    found.sort();
    found.into_iter().map(|(_, spec)| spec).collect()
}

impl Page<'_> {
    fn warn_imports(&mut self, code: &str) {
        for spec in local_imports(code) {
            self.inline.warn_once(
                format!("import {spec}"),
                format!("A module script imports {spec}. The export does not include it and leaves the import as it is."),
            );
        }
    }

    /// Replaces the value of a URL attribute with the file it names.
    fn url_attribute(&mut self, el: &mut Element<'_, '_>, name: &str) -> HandlerResult {
        if let Some(value) = el.get_attribute(name)
            && let Some(data) = self.inline.reference("", &decode_entities(&value))
        {
            el.set_attribute(name, &data)?;
        }
        Ok(())
    }

    fn srcset_attribute(&mut self, el: &mut Element<'_, '_>) -> HandlerResult {
        if let Some(value) = el.get_attribute("srcset")
            && let Some(data) = self.inline.srcset(&decode_entities(&value))
        {
            el.set_attribute("srcset", &escape_attribute(&data))?;
        }
        Ok(())
    }

    /// A place that loads a page or file that the export does not include.
    fn embedded(&mut self, el: &mut Element<'_, '_>, name: &str, what: &str) {
        let Some(value) = el.get_attribute(name) else {
            return;
        };
        match paths::classify(&decode_entities(&value)) {
            Target::Web(address) => self.inline.warn_web(&address),
            Target::Local(path) => self.inline.warn_once(
                format!("embed {path}"),
                format!("The page embeds {path} in {what}. The export does not include it and leaves it as it is."),
            ),
            Target::Skip | Target::Script => {}
        }
    }

    fn link_target(&mut self, el: &mut Element<'_, '_>, name: &str) {
        let Some(value) = el.get_attribute(name) else {
            return;
        };
        let value = decode_entities(&value);
        match paths::classify(&value) {
            Target::Script => {
                let shown: String = value.trim().chars().take(60).collect();
                self.inline.warn_once(
                    format!("js {value}"),
                    format!("The link {shown} runs code. The export does not keep it and leaves it as it is."),
                );
            }
            Target::Local(path) => self.inline.warn_once(
                format!("link {path}"),
                format!("The link to {path} points to a file that is not in the export."),
            ),
            Target::Skip | Target::Web(_) => {}
        }
    }
}

fn on_element(
    page: &mut Page<'_>,
    tail: &Rc<RefCell<Tail>>,
    el: &mut Element<'_, '_>,
) -> HandlerResult {
    // Inline handlers.
    let handler_names: Vec<String> = el
        .attributes()
        .iter()
        .map(|a| a.name())
        .filter(|n| n.len() > 2 && n.starts_with("on"))
        .collect();
    if !handler_names.is_empty() {
        page.has_scripts = true;
        if page.print {
            for name in &handler_names {
                el.remove_attribute(name);
            }
        } else {
            page.next_on += 1;
            let n = page.next_on;
            let mut tail = tail.borrow_mut();
            for name in &handler_names {
                let code = decode_entities(&el.get_attribute(name).unwrap_or_default());
                let code = script_text(&code);
                tail.handlers.push((n, name.clone(), code));
                el.remove_attribute(name);
            }
            el.set_attribute("data-margin-on", &n.to_string())?;
        }
    }
    // CSS in a style attribute.
    if let Some(style) = el.get_attribute("style") {
        let style = decode_entities(&style);
        let done = page.inline.css(&style, "", &mut Vec::new());
        if done != style {
            el.set_attribute("style", &escape_attribute(&done))?;
        }
    }
    let tag = el.tag_name();
    match tag.as_str() {
        "img" => {
            page.url_attribute(el, "src")?;
            page.srcset_attribute(el)?;
        }
        "source" => {
            page.url_attribute(el, "src")?;
            page.srcset_attribute(el)?;
        }
        "video" => {
            page.url_attribute(el, "src")?;
            page.url_attribute(el, "poster")?;
        }
        "audio" | "track" => page.url_attribute(el, "src")?,
        "input" => {
            let image = el
                .get_attribute("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("image"));
            if image {
                page.url_attribute(el, "src")?;
            }
        }
        "image" => {
            page.url_attribute(el, "href")?;
            page.url_attribute(el, "xlink:href")?;
        }
        "iframe" => page.embedded(el, "src", "an iframe"),
        "embed" => page.embedded(el, "src", "an embed"),
        "object" => page.embedded(el, "data", "an object"),
        "a" | "area" => page.link_target(el, "href"),
        "form" => page.link_target(el, "action"),
        "base" => page.inline.warn_once(
            "base".to_string(),
            "The page has a <base> element. The export ignores it and reads files from the page's own folder.".to_string(),
        ),
        "meta" => {
            let policy = el
                .get_attribute("http-equiv")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("content-security-policy"));
            if policy {
                el.remove();
            }
        }
        "link" => link(page, el)?,
        "style" => {
            page.in_style = true;
            page.buffer.clear();
        }
        "script" => script(page, tail, el)?,
        "head" if page.print => end_tag_for(el, tail, true),
        "body" if !page.print => end_tag_for(el, tail, false),
        _ => {}
    }
    Ok(())
}

fn end_tag_for(el: &mut Element<'_, '_>, tail: &Rc<RefCell<Tail>>, head: bool) {
    let tail = Rc::clone(tail);
    // An element with no end tag has nothing to add to.
    let _ = el.on_end_tag(end_tag!(move |end| {
        let mut tail = tail.borrow_mut();
        let html = if head {
            tail.head_html()
        } else {
            tail.body_html()
        };
        end.before(&html, ContentType::Html);
        Ok(())
    }));
}

fn link(page: &mut Page<'_>, el: &mut Element<'_, '_>) -> HandlerResult {
    let rel = el
        .get_attribute("rel")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let tokens: Vec<&str> = rel.split_ascii_whitespace().collect();
    if tokens.contains(&"stylesheet") && !tokens.contains(&"alternate") {
        let Some(href) = el.get_attribute("href") else {
            return Ok(());
        };
        match paths::classify(&decode_entities(&href)) {
            Target::Web(address) => page.inline.warn_web(&address),
            Target::Local(path) => {
                let path = paths::join("", &path);
                if let Some(text) = page.inline.read_text(&path) {
                    let css = page
                        .inline
                        .css(&text, paths::folder(&path), &mut vec![path.clone()]);
                    let css = css.replace("</style", "<\\/style");
                    let mut open = String::from("<style");
                    for name in ["media", "id", "title"] {
                        if let Some(value) = el.get_attribute(name) {
                            open.push_str(&format!(
                                " {name}=\"{}\"",
                                escape_attribute(&decode_entities(&value))
                            ));
                        }
                    }
                    el.replace(&format!("{open}>{css}</style>"), ContentType::Html);
                }
            }
            Target::Skip | Target::Script => {}
        }
    } else if tokens.contains(&"icon") {
        page.url_attribute(el, "href")?;
    }
    Ok(())
}

fn script(
    page: &mut Page<'_>,
    tail: &Rc<RefCell<Tail>>,
    el: &mut Element<'_, '_>,
) -> HandlerResult {
    page.script = Script::Skip;
    let kind = script_kind(&decode_entities(
        &el.get_attribute("type").unwrap_or_default(),
    ));
    if kind == Kind::Data {
        if page.print {
            el.remove();
        }
        return Ok(());
    }
    if page.print {
        page.has_scripts = true;
        el.remove();
        return Ok(());
    }
    let module = kind == Kind::Module;
    let Some(src) = el.get_attribute("src") else {
        page.script = Script::Collect { module };
        page.buffer.clear();
        return Ok(());
    };
    match paths::classify(&decode_entities(&src)) {
        Target::Web(address) => page.inline.warn_web(&address),
        Target::Local(path) => {
            let path = paths::join("", &path);
            let Some(text) = page.inline.read_text(&path) else {
                return Ok(());
            };
            let plain = text.replace("\r\n", "\n").replace('\r', "\n");
            if module {
                page.warn_imports(&plain);
            }
            let text = escape_script(&plain);
            let deferred = !module && el.has_attribute("defer") && !el.has_attribute("async");
            for name in ["src", "integrity", "crossorigin", "defer"] {
                el.remove_attribute(name);
            }
            let digest = hash(&text);
            if deferred {
                let mut tag = String::from("<script");
                for attribute in el.attributes() {
                    tag.push_str(&format!(
                        " {}=\"{}\"",
                        attribute.name(),
                        escape_attribute(&decode_entities(&attribute.value()))
                    ));
                }
                tag.push_str(&format!(">{text}</script>"));
                let mut tail = tail.borrow_mut();
                tail.moved.push(tag);
                tail.hashes.push(digest);
                el.remove();
            } else {
                tail.borrow_mut().hashes.push(digest);
                el.set_inner_content(&text, ContentType::Html);
            }
        }
        Target::Skip | Target::Script => {}
    }
    Ok(())
}

fn on_script_text(
    page: &mut Page<'_>,
    tail: &Rc<RefCell<Tail>>,
    chunk: &mut TextChunk<'_>,
) -> HandlerResult {
    let Script::Collect { module } = page.script else {
        return Ok(());
    };
    page.buffer.push_str(chunk.as_str());
    if !chunk.last_in_text_node() {
        chunk.remove();
        return Ok(());
    }
    let plain = std::mem::take(&mut page.buffer)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if module {
        page.warn_imports(&plain);
    }
    tail.borrow_mut().hashes.push(hash(&plain));
    chunk.replace(&plain, ContentType::Html);
    page.script = Script::Skip;
    Ok(())
}

fn on_style_text(page: &mut Page<'_>, chunk: &mut TextChunk<'_>) -> HandlerResult {
    if !page.in_style {
        return Ok(());
    }
    page.buffer.push_str(chunk.as_str());
    if !chunk.last_in_text_node() {
        chunk.remove();
        return Ok(());
    }
    let css = std::mem::take(&mut page.buffer);
    let done = page.inline.css(&css, "", &mut Vec::new());
    chunk.replace(&done, ContentType::Html);
    page.in_style = false;
    Ok(())
}
