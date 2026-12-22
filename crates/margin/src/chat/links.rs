//! Links in the agent's messages.
//!
//! A click on a link to a file opens it in a tab, a link to a folder opens
//! the folder in Finder, and any other URL goes to the system. Code spans
//! that name an existing file, such as `src/main.rs:12`, become links too,
//! since agents usually write paths that way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a clicked link points at.
#[derive(Debug, PartialEq)]
pub enum LinkTarget {
    File(PathBuf),
    Folder(PathBuf),
    /// A path that does not exist.
    Missing(PathBuf),
    Url(String),
}

/// Resolves `href` against `base`, the folder of the chat's file, which is
/// also the agent's working directory.
pub fn link_target(href: &str, base: Option<&Path>) -> LinkTarget {
    let href = href.trim();
    if let Some(rest) = href.strip_prefix("file://") {
        // `file:///abs` or `file://localhost/abs`.
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        return path_target(&decode(strip_fragment(rest)), base);
    }
    if has_scheme(href) {
        return LinkTarget::Url(href.to_string());
    }
    path_target(&decode(strip_fragment(href)), base)
}

fn path_target(raw: &str, base: Option<&Path>) -> LinkTarget {
    let mut candidates = vec![raw.to_string()];
    // `file.rs:12` and `file.rs:12:4` name a line in the file.
    let mut rest = raw;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
                candidates.push(head.to_string());
                rest = head;
            }
            _ => break,
        }
    }
    let resolve = |s: &str| -> Option<PathBuf> {
        let path = expand_home(s);
        if path.is_absolute() {
            Some(path)
        } else {
            base.map(|base| base.join(path))
        }
    };
    for candidate in &candidates {
        let Some(path) = resolve(candidate) else {
            continue;
        };
        if path.is_dir() {
            return LinkTarget::Folder(path);
        }
        if path.is_file() {
            return LinkTarget::File(path);
        }
    }
    LinkTarget::Missing(resolve(raw).unwrap_or_else(|| PathBuf::from(raw)))
}

fn expand_home(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(s)
}

/// `scheme:` per RFC 3986, but not a one-letter one, which would be a Windows drive.
fn has_scheme(href: &str) -> bool {
    let Some((scheme, _)) = href.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        // `notes.md:12` is a file and a line, not a scheme.
        && !scheme.contains('.')
}

/// Drops a `#L12` style fragment.
fn strip_fragment(s: &str) -> &str {
    s.split_once('#').map_or(s, |(head, _)| head)
}

/// Percent-decodes `s`, leaving invalid escapes as they are.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '%' => out.push_str("%25"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '#' => out.push_str("%23"),
            _ => out.push(c),
        }
    }
    out
}

/// Whether a code span's text could be a path, before touching the disk.
fn looks_like_path(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 400
        && !s.contains(char::is_whitespace)
        && !s.contains("://")
        && (s.contains('/') || s.contains('.'))
}

/// Turns code spans that name an existing file or folder into links.
/// `exists` caches each span's lookup, since this runs on every redraw.
pub fn link_code_spans(
    text: &str,
    base: Option<&Path>,
    exists: &mut HashMap<String, bool>,
) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 64);
    let mut changed = false;
    let mut fence: Option<&str> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if trimmed.starts_with("```") {
            fence = Some("```");
            out.push_str(line);
            continue;
        }
        if trimmed.starts_with("~~~") {
            fence = Some("~~~");
            out.push_str(line);
            continue;
        }
        changed |= link_line(line, base, exists, &mut out);
    }
    changed.then_some(out)
}

fn link_line(
    line: &str,
    base: Option<&Path>,
    exists: &mut HashMap<String, bool>,
    out: &mut String,
) -> bool {
    let mut changed = false;
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        // Only single-backtick spans; leave longer runs alone.
        if after.starts_with('`') {
            let run = rest[start..].len() - rest[start..].trim_start_matches('`').len();
            out.push_str(&rest[..start + run]);
            rest = &rest[start + run..];
            continue;
        }
        let Some(len) = after.find('`') else {
            break;
        };
        let span = &after[..len];
        let end = start + 1 + len + 1;
        let in_link = rest[..start].ends_with('[') && rest[end..].starts_with("](");
        out.push_str(&rest[..start]);
        let target = (!in_link && looks_like_path(span))
            .then(|| {
                let hit = *exists
                    .entry(span.to_string())
                    .or_insert_with(|| !matches!(link_target(span, base), LinkTarget::Missing(_)));
                hit.then(|| match link_target(span, base) {
                    LinkTarget::File(p) | LinkTarget::Folder(p) => Some(p),
                    _ => None,
                })
                .flatten()
            })
            .flatten();
        match target {
            Some(path) => {
                out.push_str(&format!("[`{span}`]({})", encode(&path.to_string_lossy())));
                changed = true;
            }
            None => out.push_str(&rest[start..end]),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    changed
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/sub dir")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("src/sub dir/a b.md"), "# hi").unwrap();
        dir
    }

    #[test]
    fn urls_go_to_the_system() {
        assert_eq!(
            link_target("https://example.com/a#b", None),
            LinkTarget::Url("https://example.com/a#b".into())
        );
        assert_eq!(
            link_target("mailto:someone@example.com", None),
            LinkTarget::Url("mailto:someone@example.com".into())
        );
    }

    #[test]
    fn paths_resolve_against_the_file_folder() {
        let dir = tree();
        let base = dir.path();
        let main = base.join("src/main.rs");
        assert_eq!(
            link_target("src/main.rs", Some(base)),
            LinkTarget::File(main.clone())
        );
        assert_eq!(
            link_target("src/main.rs:12", Some(base)),
            LinkTarget::File(main.clone())
        );
        assert_eq!(
            link_target("src/main.rs:12:4", Some(base)),
            LinkTarget::File(main.clone())
        );
        assert_eq!(
            link_target("src/main.rs#L12", Some(base)),
            LinkTarget::File(main.clone())
        );
        let abs = format!("file://{}", encode(&main.to_string_lossy()));
        assert_eq!(link_target(&abs, None), LinkTarget::File(main));
        assert_eq!(
            link_target("src/sub%20dir/a%20b.md", Some(base)),
            LinkTarget::File(base.join("src/sub dir/a b.md"))
        );
        assert_eq!(
            link_target("src/sub dir", Some(base)),
            LinkTarget::Folder(base.join("src/sub dir"))
        );
        assert!(matches!(
            link_target("nope.rs", Some(base)),
            LinkTarget::Missing(_)
        ));
    }

    #[test]
    fn code_spans_naming_files_become_links() {
        let dir = tree();
        let base = dir.path();
        let mut cache = HashMap::new();
        let text = "See `src/main.rs:3` and `src/` but not `missing.rs` or `x + y`.\n\
                    ```\n`src/main.rs`\n```\n\
                    Already [`src/main.rs`](src/main.rs).\n";
        let out = link_code_spans(text, Some(base), &mut cache).unwrap();
        let main = base.join("src/main.rs");
        assert!(out.contains(&format!("[`src/main.rs:3`]({})", main.display())));
        assert!(out.contains(&format!("[`src/`]({})", base.join("src/").display())));
        assert!(out.contains("`missing.rs`"));
        assert!(!out.contains("[`missing.rs`]"));
        assert!(out.contains("```\n`src/main.rs`\n```"));
        assert!(out.contains("Already [`src/main.rs`](src/main.rs)."));
        assert!(link_code_spans("no code here", Some(base), &mut cache).is_none());
    }
}
