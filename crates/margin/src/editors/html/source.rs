//! Finds a page's elements in its HTML source, through tree-sitter-html's byte positions, and
//! works out the smallest source edit for a change made in the rendered page.
//!
//! The rendered page is never serialized back: every edit replaces only the bytes of the one
//! element it touches, so the rest of the file (BOM, line endings, indentation, comments) stays
//! byte-identical.

use std::ops::Range;

use tree_sitter::{Node, Parser, Tree};

/// One step of an element's path from the document root, as the inspector sends it: the tag
/// name in lowercase and the element's 1-based position among its siblings with that tag
/// (`:nth-of-type`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct PathStep(pub String, pub usize);

/// Elements the HTML parser adds to the DOM when the source leaves them out.
const IMPLIED: [&str; 4] = ["html", "head", "body", "tbody"];

/// An element found in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceElement {
    /// The whole element, from `<` of its start tag to `>` of its end tag (or of the start tag
    /// when it has no end tag).
    pub range: Range<usize>,
    /// Between the start tag and the end tag. Empty at the start tag's end for a void element.
    pub content: Range<usize>,
    /// Whether the content is only text and character references: no child element, comment
    /// or raw text. Only such an element can be edited in place.
    pub text_only: bool,
}

pub struct HtmlSource<'a> {
    text: &'a str,
    tree: Tree,
}

impl<'a> HtmlSource<'a> {
    pub fn parse(text: &'a str) -> Option<Self> {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_html::LANGUAGE.into())
            .ok()?;
        let tree = parser.parse(text, None)?;
        Some(Self { text, tree })
    }

    /// The element at `path`, or `None` when the source has no such element, for example one
    /// a script made.
    pub fn find(&self, path: &[PathStep]) -> Option<SourceElement> {
        let mut node = self.tree.root_node();
        let mut found = false;
        for PathStep(tag, nth) in path {
            match self.nth_child(node, tag, *nth) {
                Some(child) => {
                    node = child;
                    found = true;
                }
                None if IMPLIED.contains(&tag.as_str()) => {}
                None => return None,
            }
        }
        found.then(|| self.element(node))
    }

    /// The `nth` (1-based) child element of `parent` with tag `tag`.
    fn nth_child<'t>(&self, parent: Node<'t>, tag: &str, nth: usize) -> Option<Node<'t>> {
        let mut cursor = parent.walk();
        let mut seen = 0;
        for child in parent.named_children(&mut cursor) {
            if !is_element(child) {
                continue;
            }
            if self
                .tag_name(child)
                .is_some_and(|t| t.eq_ignore_ascii_case(tag))
            {
                seen += 1;
                if seen == nth {
                    return Some(child);
                }
            }
        }
        None
    }

    fn tag_name(&self, element: Node<'_>) -> Option<&'a str> {
        let mut cursor = element.walk();
        let tag = element
            .named_children(&mut cursor)
            .find(|c| matches!(c.kind(), "start_tag" | "self_closing_tag"))?;
        let mut cursor = tag.walk();
        let name = tag
            .named_children(&mut cursor)
            .find(|c| c.kind() == "tag_name")?;
        self.text.get(name.byte_range())
    }

    fn element(&self, node: Node<'_>) -> SourceElement {
        let mut cursor = node.walk();
        let mut start = None;
        let mut end = None;
        let mut text_only = true;
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "start_tag" | "self_closing_tag" => start = Some(child.end_byte()),
                "end_tag" => end = Some(child.start_byte()),
                "text" | "entity" => {}
                _ => text_only = false,
            }
        }
        let content_start = start.unwrap_or(node.start_byte());
        // An element closed implicitly (a `<p>` before the next `<p>`) ends with its last child.
        let content_end = end.unwrap_or(node.end_byte()).max(content_start);
        SourceElement {
            range: node.byte_range(),
            content: content_start..content_end,
            text_only,
        }
    }
}

impl HtmlSource<'_> {
    /// Whether the page shows anything: its body (written out or implied) has an element or
    /// text. A new page's skeleton has none, so it opens in Source.
    pub fn has_body_content(&self) -> bool {
        self.shows_content(self.tree.root_node())
    }

    fn shows_content(&self, node: Node<'_>) -> bool {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            match child.kind() {
                "text" | "entity" => {
                    if self
                        .text
                        .get(child.byte_range())
                        .is_some_and(|t| !t.trim().is_empty())
                    {
                        return true;
                    }
                }
                "element" => match self.tag_name(child).map(str::to_ascii_lowercase).as_deref() {
                    Some("html" | "body") => {
                        if self.shows_content(child) {
                            return true;
                        }
                    }
                    Some("head" | "title" | "meta" | "link" | "base") => {}
                    _ => return true,
                },
                _ => {}
            }
        }
        false
    }
}

fn is_element(node: Node<'_>) -> bool {
    matches!(node.kind(), "element" | "script_element" | "style_element")
}

/// The source edit that turns an element's text `old` into `new`, as the page showed and the
/// person typed them, or `None` when nothing changed. Only the characters that differ are
/// replaced, so the element's own line breaks and character references elsewhere stay.
///
/// Fails when the source text does not read as `old`, for example after a script changed it.
pub fn text_edit(
    source: &str,
    element: &SourceElement,
    old: &str,
    new: &str,
) -> Result<Option<(Range<usize>, String)>, &'static str> {
    if !element.text_only {
        return Err("only an element that holds just text can be edited in place");
    }
    let content = source
        .get(element.content.clone())
        .ok_or("the element is outside the document")?;
    let visible = visible_chars(content);
    let shown: Vec<char> = visible.iter().map(|(c, _)| *c).collect();
    let old = collapse(old);
    if shown != old {
        return Err("the page shows other text than the source has, perhaps from a script");
    }
    let new = collapse(new);
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    if prefix == old.len() && prefix == new.len() {
        return Ok(None);
    }
    // Source offset where visible character `i` starts; `len` maps to the end of the last.
    let base = element.content.start;
    let start_of = |i: usize| -> usize {
        match visible.get(i) {
            Some((_, range)) => base + range.start,
            None => visible
                .last()
                .map_or(base + leading_space(content), |(_, r)| base + r.end),
        }
    };
    let start = start_of(prefix);
    let end = start_of(old.len() - suffix);
    let middle: String = new[prefix..new.len() - suffix].iter().collect();
    Ok(Some((start..end.max(start), escape(&middle))))
}

/// The bytes to remove to delete `element`. When the element is alone on its lines, the whole
/// lines go, including its indentation and line break.
pub fn delete_range(source: &str, element: &SourceElement) -> Range<usize> {
    let Range { start, end } = element.range.clone();
    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let before = &source[line_start..start];
    let rest = &source[end..];
    let line_end = rest.find('\n').map_or(source.len(), |i| end + i + 1);
    let after = &source[end..line_end];
    if before.trim().is_empty() && after.trim().is_empty() {
        line_start..line_end
    } else {
        start..end
    }
}

/// The text of HTML content as a browser shows it: character references decoded and runs of
/// white space collapsed to one space, trimmed at both ends. Each character comes with the
/// source bytes it stands for; a collapsed space covers its whole run.
fn visible_chars(content: &str) -> Vec<(char, Range<usize>)> {
    let mut out: Vec<(char, Range<usize>)> = Vec::new();
    let mut i = 0;
    let bytes = content.as_bytes();
    while i < content.len() {
        let rest = &content[i..];
        let Some(c) = rest.chars().next() else { break };
        if is_space(c) {
            let run = rest.len() - rest.trim_start_matches(is_space).len();
            match out.last_mut() {
                Some((' ', range)) if range.end == i => range.end = i + run,
                _ => out.push((' ', i..i + run)),
            }
            i += run;
            continue;
        }
        if bytes[i] == b'&'
            && let Some((decoded, len)) = decode_entity(rest)
        {
            out.push((decoded, i..i + len));
            i += len;
            continue;
        }
        out.push((c, i..i + c.len_utf8()));
        i += c.len_utf8();
    }
    if out.first().is_some_and(|(c, _)| *c == ' ') {
        out.remove(0);
    }
    if out.last().is_some_and(|(c, _)| *c == ' ') {
        out.pop();
    }
    out
}

fn leading_space(content: &str) -> usize {
    content.len() - content.trim_start_matches(is_space).len()
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn collapse(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    for c in text.chars() {
        // A no-break space shows as a space but is not collapsed; `&nbsp;` decodes to it too.
        if is_space(c) {
            if out.last() != Some(&' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    if out.first() == Some(&' ') {
        out.remove(0);
    }
    if out.last() == Some(&' ') {
        out.pop();
    }
    out
}

/// A character reference at the start of `text`, and its length in bytes.
fn decode_entity(text: &str) -> Option<(char, usize)> {
    let end = text[..text.len().min(12)].find(';')?;
    let name = &text[1..end];
    let c = if let Some(num) = name.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        char::from_u32(code)?
    } else {
        match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            "copy" => '©',
            "mdash" => '—',
            "ndash" => '–',
            "hellip" => '…',
            "rsquo" => '\u{2019}',
            "lsquo" => '\u{2018}',
            "rdquo" => '\u{201d}',
            "ldquo" => '\u{201c}',
            "pound" => '£',
            "euro" => '€',
            _ => return None,
        }
    };
    Some((c, end + 1))
}

/// Text as HTML content: `&`, `<` and `>` escaped, a no-break space as `&nbsp;`.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn path(steps: &[(&str, usize)]) -> Vec<PathStep> {
        steps
            .iter()
            .map(|(t, n)| PathStep(t.to_string(), *n))
            .collect()
    }

    const PAGE: &str = "\u{feff}<!doctype html>\r\n<html lang=\"en\">\r\n<head><title>T</title></head>\r\n<body>\r\n  <!-- hero -->\r\n  <section class=\"pricing\">\r\n    <h2>Choose a plan</h2>\r\n    <p class=\"lede\">Every plan ships whole beans.\r\n      Pause or cancel &amp; more.</p>\r\n    <p>Second <b>bold</b></p>\r\n  </section>\r\n</body>\r\n</html>\r\n";

    fn apply(text: &str, range: Range<usize>, with: &str) -> String {
        format!("{}{}{}", &text[..range.start], with, &text[range.end..])
    }

    #[test]
    fn finds_elements_by_path() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let h2 = src
            .find(&path(&[
                ("html", 1),
                ("body", 1),
                ("section", 1),
                ("h2", 1),
            ]))
            .unwrap();
        assert_eq!(&PAGE[h2.range.clone()], "<h2>Choose a plan</h2>");
        assert_eq!(&PAGE[h2.content.clone()], "Choose a plan");
        assert!(h2.text_only);
        let p2 = src
            .find(&path(&[("html", 1), ("body", 1), ("section", 1), ("p", 2)]))
            .unwrap();
        assert!(!p2.text_only);
        assert!(
            src.find(&path(&[("html", 1), ("body", 1), ("nav", 1)]))
                .is_none()
        );
    }

    #[test]
    fn skips_elements_the_parser_implies() {
        let page = "<title>T</title>\n<h1>Hi</h1>\n<table><tr><td>Cell</td></tr></table>\n";
        let src = HtmlSource::parse(page).unwrap();
        let h1 = src
            .find(&path(&[("html", 1), ("body", 1), ("h1", 1)]))
            .unwrap();
        assert_eq!(&page[h1.range], "<h1>Hi</h1>");
        let td = src
            .find(&path(&[
                ("html", 1),
                ("body", 1),
                ("table", 1),
                ("tbody", 1),
                ("tr", 1),
                ("td", 1),
            ]))
            .unwrap();
        assert_eq!(&page[td.content], "Cell");
        let title = src
            .find(&path(&[("html", 1), ("head", 1), ("title", 1)]))
            .unwrap();
        assert_eq!(&page[title.content], "T");
    }

    #[test]
    fn a_word_change_touches_only_that_word() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let p = src
            .find(&path(&[("html", 1), ("body", 1), ("section", 1), ("p", 1)]))
            .unwrap();
        let old = "Every plan ships whole beans. Pause or cancel & more.";
        let new = "Every plan ships whole beans. Pause, skip or cancel & more.";
        let (range, with) = text_edit(PAGE, &p, old, new).unwrap().unwrap();
        assert_eq!(with, ", skip");
        let edited = apply(PAGE, range, &with);
        assert_eq!(
            edited,
            PAGE.replace("Pause or cancel", "Pause, skip or cancel")
        );
        // Everything else, BOM and CRLF included, is the same.
        assert!(edited.starts_with('\u{feff}'));
        assert_eq!(edited.matches("\r\n").count(), PAGE.matches("\r\n").count());
    }

    #[test]
    fn edits_keep_entities_and_escape_new_text() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let p = src
            .find(&path(&[("html", 1), ("body", 1), ("section", 1), ("p", 1)]))
            .unwrap();
        let old = "Every plan ships whole beans. Pause or cancel & more.";
        let new = "Every plan ships whole beans. Pause or cancel & more <soon>.";
        let (range, with) = text_edit(PAGE, &p, old, new).unwrap().unwrap();
        let edited = apply(PAGE, range, &with);
        assert!(
            edited.contains("cancel &amp; more &lt;soon&gt;.</p>"),
            "{edited}"
        );
    }

    #[test]
    fn unchanged_text_is_no_edit_and_script_text_is_refused() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let h2 = src
            .find(&path(&[
                ("html", 1),
                ("body", 1),
                ("section", 1),
                ("h2", 1),
            ]))
            .unwrap();
        assert_eq!(
            text_edit(PAGE, &h2, "Choose a plan", "Choose a plan"),
            Ok(None)
        );
        assert!(text_edit(PAGE, &h2, "Made by a script", "x").is_err());
        let p2 = src
            .find(&path(&[("html", 1), ("body", 1), ("section", 1), ("p", 2)]))
            .unwrap();
        assert!(text_edit(PAGE, &p2, "Second bold", "Second").is_err());
    }

    #[test]
    fn replacing_all_text_and_appending() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let h2 = src
            .find(&path(&[
                ("html", 1),
                ("body", 1),
                ("section", 1),
                ("h2", 1),
            ]))
            .unwrap();
        let (range, with) = text_edit(PAGE, &h2, "Choose a plan", "Pick one")
            .unwrap()
            .unwrap();
        assert!(apply(PAGE, range, &with).contains("<h2>Pick one</h2>"));
        let (range, with) = text_edit(PAGE, &h2, "Choose a plan", "Choose a plan now")
            .unwrap()
            .unwrap();
        assert!(apply(PAGE, range, &with).contains("<h2>Choose a plan now</h2>"));
        let (range, with) = text_edit(PAGE, &h2, "Choose a plan", "").unwrap().unwrap();
        assert!(apply(PAGE, range, &with).contains("<h2></h2>"));
    }

    #[test]
    fn a_skeleton_has_no_body_content() {
        let has = |t: &str| HtmlSource::parse(t).unwrap().has_body_content();
        assert!(!has(
            "<!doctype html>\n<html lang=\"en\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>Untitled</title>\n</head>\n<body>\n\n</body>\n</html>\n"
        ));
        assert!(!has(""));
        assert!(has(PAGE));
        assert!(has("<h1>Hi</h1>"));
        assert!(has("Just text"));
        assert!(has("<html><body><p>x</p></body></html>"));
    }

    #[test]
    fn deleting_a_lone_element_takes_its_line() {
        let src = HtmlSource::parse(PAGE).unwrap();
        let h2 = src
            .find(&path(&[
                ("html", 1),
                ("body", 1),
                ("section", 1),
                ("h2", 1),
            ]))
            .unwrap();
        let range = delete_range(PAGE, &h2);
        let edited = apply(PAGE, range, "");
        assert!(edited.contains("<section class=\"pricing\">\r\n    <p class=\"lede\">"));
        let page = "<p>One <b>two</b> three</p>";
        let src = HtmlSource::parse(page).unwrap();
        let b = src
            .find(&path(&[("html", 1), ("body", 1), ("p", 1), ("b", 1)]))
            .unwrap();
        assert_eq!(apply(page, delete_range(page, &b), ""), "<p>One  three</p>");
    }
}
