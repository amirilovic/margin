//! Reading the files a page uses and turning them into `data:` addresses and inline CSS, with
//! the warnings for what could not be done.

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::Host;
use crate::paths::{self, Target};

/// How deep `@import` may nest.
const IMPORT_DEPTH: usize = 8;

pub struct Inliner<'a> {
    host: &'a dyn Host,
    warnings: Vec<String>,
    seen: HashSet<String>,
}

impl<'a> Inliner<'a> {
    pub fn new(host: &'a dyn Host) -> Self {
        Inliner {
            host,
            warnings: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub fn into_warnings(self) -> Vec<String> {
        self.warnings
    }

    /// Adds `sentence` unless the same `key` was warned about before.
    pub fn warn_once(&mut self, key: String, sentence: String) {
        if self.seen.insert(key) {
            self.warnings.push(sentence);
        }
    }

    /// One warning for an address the page loads from the internet.
    pub fn warn_web(&mut self, address: &str) {
        self.warn_once(
            format!("web {address}"),
            format!(
                "The page loads {address}. The export leaves it as it is and does not load it."
            ),
        );
    }

    /// One warning for a local file that could not be read.
    pub fn warn_unread(&mut self, path: &str, why: &str) {
        self.warn_once(
            format!("file {path}"),
            format!(
                "The file {path} could not be included ({why}). The export leaves the reference to it as it is."
            ),
        );
    }

    /// The bytes of a local file.
    pub fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        match self.host.read(path) {
            Ok(bytes) => Some(bytes),
            Err(why) => {
                self.warn_unread(path, why.trim_end_matches('.'));
                None
            }
        }
    }

    /// The text of a local file, without a byte order mark.
    pub fn read_text(&mut self, path: &str) -> Option<String> {
        let bytes = self.read(path)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Some(
            text.strip_prefix('\u{feff}')
                .map(str::to_string)
                .unwrap_or(text),
        )
    }

    /// A `data:` address for a local file.
    pub fn data_uri(&mut self, path: &str) -> Option<String> {
        let bytes = self.read(path)?;
        Some(format!(
            "data:{};base64,{}",
            paths::media_type(path),
            STANDARD.encode(bytes)
        ))
    }

    /// A reference as the page wrote it, in a place that loads a file: the new value when the
    /// file went in, `None` when the reference stays as it is.
    pub fn reference(&mut self, base: &str, url: &str) -> Option<String> {
        match paths::classify(url) {
            Target::Skip | Target::Script => None,
            Target::Web(address) => {
                self.warn_web(&address);
                None
            }
            Target::Local(path) => {
                let mut data = self.data_uri(&paths::join(base, &path))?;
                // Keep a fragment such as `sprite.svg#icon`, which picks a part of the file.
                if let Some(at) = url.find('#') {
                    data.push_str(&url[at..]);
                }
                Some(data)
            }
        }
    }

    /// The `srcset` value with each file it names turned into a `data:` address, or `None` when
    /// nothing changed.
    pub fn srcset(&mut self, value: &str) -> Option<String> {
        let mut out = Vec::new();
        let mut changed = false;
        for (url, descriptor) in srcset_candidates(value) {
            let url = match self.reference("", &url) {
                Some(data) => {
                    changed = true;
                    data
                }
                None => url,
            };
            out.push(if descriptor.is_empty() {
                url
            } else {
                format!("{url} {descriptor}")
            });
        }
        changed.then(|| out.join(", "))
    }

    /// CSS with every `url(...)` and `@import` of a local file inlined. `base` is the folder of
    /// the file the CSS came from (`""` for the page's own folder), and `stack` the files being
    /// imported, to stop a cycle.
    pub fn css(&mut self, css: &str, base: &str, stack: &mut Vec<String>) -> String {
        let bytes = css.as_bytes();
        let mut out = String::with_capacity(css.len());
        let mut at = 0;
        let mut copied = 0;
        while at < bytes.len() {
            match bytes[at] {
                b'/' if bytes.get(at + 1) == Some(&b'*') => {
                    at = css[at + 2..]
                        .find("*/")
                        .map_or(bytes.len(), |end| at + 2 + end + 2);
                }
                quote @ (b'"' | b'\'') => at = skip_string(bytes, at, quote),
                b'@' if starts_with_word(css, at + 1, "import") => {
                    if let Some((end, replacement)) = self.import(css, at, base, stack) {
                        out.push_str(&css[copied..at]);
                        out.push_str(&replacement);
                        at = end;
                        copied = end;
                    } else {
                        // Leave the whole rule as it is, including the address inside it.
                        at = css[at..].find(';').map_or(bytes.len(), |end| at + end + 1);
                    }
                }
                b'@' if starts_with_word(css, at + 1, "charset") => {
                    // `@charset` has no meaning in text that is already decoded.
                    let end = css[at..].find(';').map_or(bytes.len(), |end| at + end + 1);
                    out.push_str(&css[copied..at]);
                    at = end;
                    copied = end;
                }
                b'u' | b'U' if is_url_token(css, at) => {
                    if let Some((end, target)) = parse_url(css, at + 4) {
                        if let Some(data) = self.reference(base, &target) {
                            out.push_str(&css[copied..at]);
                            out.push_str("url(");
                            out.push_str(&data);
                            out.push(')');
                            copied = end;
                        }
                        at = end;
                    } else {
                        at += 4;
                    }
                }
                _ => at += 1,
            }
        }
        out.push_str(&css[copied..]);
        out
    }

    /// An `@import` at `at`: where it ends, and what replaces it. `None` leaves it as it is.
    fn import(
        &mut self,
        css: &str,
        at: usize,
        base: &str,
        stack: &mut Vec<String>,
    ) -> Option<(usize, String)> {
        let bytes = css.as_bytes();
        let mut cursor = at + 7;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        let (after, target) = match bytes.get(cursor)? {
            quote @ (b'"' | b'\'') => {
                let end = skip_string(bytes, cursor, *quote);
                let inner = css.get(cursor + 1..end.checked_sub(1)?)?;
                (end, inner.replace('\\', ""))
            }
            _ if is_url_token(css, cursor) => {
                let (end, target) = parse_url(css, cursor + 4)?;
                (end, target)
            }
            _ => return None,
        };
        let end = css[after..].find(';').map(|end| after + end + 1)?;
        let conditions = css[after..end - 1].trim();
        let path = match paths::classify(&target) {
            Target::Web(address) => {
                self.warn_web(&address);
                return None;
            }
            Target::Skip | Target::Script => return None,
            Target::Local(path) => paths::join(base, &path),
        };
        let lower = conditions.to_ascii_lowercase();
        if lower.starts_with("layer") || lower.contains("supports(") {
            self.warn_once(
                format!("import {path}"),
                format!(
                    "The @import of {path} has a layer or a condition the export cannot keep, so it is left as it is."
                ),
            );
            return None;
        }
        if stack.contains(&path) || stack.len() >= IMPORT_DEPTH {
            self.warn_once(
                format!("import {path}"),
                format!(
                    "The @import of {path} nests too deeply or repeats itself, so it is left as it is."
                ),
            );
            return None;
        }
        let text = self.read_text(&path)?;
        stack.push(path.clone());
        let inner = self.css(&text, paths::folder(&path), stack);
        stack.pop();
        let inner = inner.replace("</style", "<\\/style");
        Some((
            end,
            if conditions.is_empty() {
                inner
            } else {
                format!("@media {conditions} {{\n{inner}\n}}")
            },
        ))
    }
}

/// `(url, descriptor)` of each candidate of a `srcset`.
fn srcset_candidates(value: &str) -> Vec<(String, String)> {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        while at < bytes.len() && (bytes[at].is_ascii_whitespace() || bytes[at] == b',') {
            at += 1;
        }
        if at >= bytes.len() {
            return out;
        }
        let start = at;
        while at < bytes.len() && !bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let mut url = &value[start..at];
        let mut descriptor = String::new();
        if url.ends_with(',') {
            url = url.trim_end_matches(',');
        } else {
            let from = at;
            let mut depth = 0;
            while at < bytes.len() {
                match bytes[at] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    b',' if depth <= 0 => break,
                    _ => {}
                }
                at += 1;
            }
            descriptor = value[from..at].trim().to_string();
        }
        out.push((url.to_string(), descriptor));
    }
}

/// The end of a quoted string that starts at `at`.
fn skip_string(bytes: &[u8], at: usize, quote: u8) -> usize {
    let mut cursor = at + 1;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => cursor += 2,
            byte if byte == quote => return cursor + 1,
            _ => cursor += 1,
        }
    }
    bytes.len()
}

fn starts_with_word(css: &str, at: usize, word: &str) -> bool {
    css.get(at..at + word.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(word))
}

/// Whether `url(` starts at `at`, as a token and not the end of a longer name.
fn is_url_token(css: &str, at: usize) -> bool {
    let bytes = css.as_bytes();
    css.get(at..at + 4)
        .is_some_and(|head| head.eq_ignore_ascii_case("url("))
        && (at == 0
            || !(bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'-' | b'_')))
}

/// The address inside `url(` and where the token ends. `at` is just past the `(`.
fn parse_url(css: &str, at: usize) -> Option<(usize, String)> {
    let bytes = css.as_bytes();
    let mut cursor = at;
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    let (value, mut end) = match bytes.get(cursor)? {
        quote @ (b'"' | b'\'') => {
            let end = skip_string(bytes, cursor, *quote);
            (
                css.get(cursor + 1..end.checked_sub(1)?)?.replace('\\', ""),
                end,
            )
        }
        _ => {
            let start = cursor;
            while cursor < bytes.len()
                && bytes[cursor] != b')'
                && !bytes[cursor].is_ascii_whitespace()
            {
                cursor += 1;
            }
            (css[start..cursor].to_string(), cursor)
        }
    };
    while bytes.get(end).is_some_and(u8::is_ascii_whitespace) {
        end += 1;
    }
    (bytes.get(end) == Some(&b')')).then_some((end + 1, value))
}
