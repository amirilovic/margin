// core-names: allow the export service's page rule, the page format of web editors
//! The HTML rule: an export whose media type is `text/html` gets a Content-Security-Policy
//! `<meta>` as the first element of its `<head>`, so a browser that opens the file fetches
//! nothing, runs no script from the document's content (inline handlers included) and runs only
//! the viewer scripts whose hashes the editor gave. A page without a viewport `<meta>` gets one
//! right after the policy, so a phone lays it out at the screen's width.

/// The media type the rule applies to.
pub const HTML_MEDIA_TYPE: &str = "text/html";

/// Whether a media type is HTML, ignoring case, spaces and parameters such as `; charset=utf-8`.
pub fn is_page_media_type(media_type: &str) -> bool {
    media_type
        .split(';')
        .next()
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(HTML_MEDIA_TYPE))
}

/// The viewport `<meta>` that the rule gives a page without one.
pub const VIEWPORT_META: &str =
    "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">";

/// The `<meta>` element, with `script_hashes` as the only script sources. A hash that is not a
/// plain `sha256-`, `sha384-` or `sha512-` source is refused, so an editor cannot widen the
/// policy.
pub fn policy_meta(script_hashes: &[String]) -> Result<String, String> {
    let mut sources = Vec::new();
    for hash in script_hashes {
        let valid = ["sha256-", "sha384-", "sha512-"]
            .iter()
            .find_map(|prefix| hash.strip_prefix(prefix))
            .is_some_and(|rest| {
                !rest.is_empty()
                    && rest.chars().all(|c| {
                        c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_')
                    })
            });
        if !valid {
            return Err(format!("the script hash {hash:?} is not a CSP hash source"));
        }
        sources.push(format!("'{hash}'"));
    }
    let script_src = if sources.is_empty() {
        "'none'".to_string()
    } else {
        sources.join(" ")
    };
    Ok(format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
         img-src data:; media-src data:; font-src data:; style-src 'unsafe-inline'; \
         script-src {script_src}; base-uri 'none'; form-action 'none'\">"
    ))
}

/// `bytes` with the policy inserted right after the `<head>` start tag, or right after the
/// doctype when no `<head>` tag comes before other content (and at the start when there is no
/// doctype either). A page that has no viewport `<meta>` of its own gets [`VIEWPORT_META`] right
/// after the policy, so a phone lays it out at the screen's width. The bytes must be UTF-8.
/// Everything after the insertion is the editor's.
pub fn apply_policy(bytes: &[u8], script_hashes: &[String]) -> Result<Vec<u8>, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "the HTML export is not valid UTF-8".to_string())?;
    let meta = policy_meta(script_hashes)?;
    let at = insertion_point(text);
    let mut out = Vec::with_capacity(bytes.len() + meta.len() + VIEWPORT_META.len());
    out.extend_from_slice(&bytes[..at]);
    out.extend_from_slice(meta.as_bytes());
    if !has_viewport(text) {
        out.extend_from_slice(VIEWPORT_META.as_bytes());
    }
    out.extend_from_slice(&bytes[at..]);
    Ok(out)
}

/// Whether the document has a `<meta>` start tag, outside comments, whose `name` attribute is
/// `viewport`, ignoring case and surrounding spaces.
fn has_viewport(text: &str) -> bool {
    let mut at = 0;
    while let Some(offset) = text[at..].find('<') {
        at += offset;
        let rest = &text[at..];
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => at += end + 3,
                None => return false,
            }
        } else if is_start_tag(rest, "meta") {
            let end = tag_end(rest).unwrap_or(rest.len());
            if meta_name(&rest["<meta".len()..end])
                .is_some_and(|name| name.trim().eq_ignore_ascii_case("viewport"))
            {
                return true;
            }
            at += end;
        } else {
            at += 1;
        }
    }
    false
}

/// The value of the `name` attribute in the attributes of a start tag, quoted or not.
fn meta_name(attributes: &str) -> Option<&str> {
    let mut rest = attributes.trim_end_matches('>');
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let name_end = rest
            .find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/'))
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(name_end);
        let after = after.trim_start();
        let Some(after) = after.strip_prefix('=') else {
            rest = after;
            continue;
        };
        let after = after.trim_start();
        let (value, remaining) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                Some(end) => (&after[1..1 + end], &after[2 + end..]),
                None => (&after[1..], ""),
            },
            _ => {
                let end = after
                    .find(|c: char| c.is_ascii_whitespace())
                    .unwrap_or(after.len());
                (&after[..end], &after[end..])
            }
        };
        if name.eq_ignore_ascii_case("name") {
            return Some(value);
        }
        rest = remaining;
    }
}

/// The byte offset where the policy goes.
fn insertion_point(text: &str) -> usize {
    let bom = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut at = bom;
    // Where the policy goes when no head tag turns up: after the doctype.
    let mut after_doctype = bom;
    loop {
        let rest = &text[at..];
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        if trimmed.starts_with("<!--") {
            match trimmed.find("-->") {
                Some(end) => at += end + 3,
                None => return after_doctype,
            }
        } else if starts_with_ignore_case(trimmed, "<!doctype") {
            match tag_end(trimmed) {
                Some(end) => {
                    at += end;
                    after_doctype = at;
                }
                None => return after_doctype,
            }
        } else if is_start_tag(trimmed, "html") {
            match tag_end(trimmed) {
                Some(end) => at += end,
                None => return after_doctype,
            }
        } else if is_start_tag(trimmed, "head") {
            return match tag_end(trimmed) {
                Some(end) => at + end,
                None => after_doctype,
            };
        } else {
            return after_doctype;
        }
    }
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// Whether `text` starts with the start tag `<name` followed by whitespace, `>` or `/`.
fn is_start_tag(text: &str, name: &str) -> bool {
    let Some(rest) = text.strip_prefix('<') else {
        return false;
    };
    starts_with_ignore_case(rest, name)
        && rest[name.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_whitespace() || c == '>' || c == '/')
}

/// The length of the tag at the start of `text`, through its closing `>`. A `>` inside a quoted
/// attribute value does not end it.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(index + 1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn html_media_type_ignores_case_spaces_and_parameters() {
        assert!(is_page_media_type("text/html"));
        assert!(is_page_media_type(" Text/HTML ; charset=utf-8"));
        assert!(!is_page_media_type("text/plain"));
        assert!(!is_page_media_type("application/xhtml+xml"));
    }

    fn apply(html: &str, hashes: &[&str]) -> String {
        let hashes: Vec<String> = hashes.iter().map(ToString::to_string).collect();
        String::from_utf8(apply_policy(html.as_bytes(), &hashes).unwrap()).unwrap()
    }

    fn meta(hashes: &[&str]) -> String {
        let hashes: Vec<String> = hashes.iter().map(ToString::to_string).collect();
        policy_meta(&hashes).unwrap()
    }

    fn both(hashes: &[&str]) -> String {
        format!("{}{VIEWPORT_META}", meta(hashes))
    }

    #[test]
    fn the_viewport_goes_right_after_the_policy() {
        let out = apply("<head><style></style></head>", &[]);
        assert_eq!(out, format!("<head>{}<style></style></head>", both(&[])));
    }

    #[test]
    fn a_page_with_its_own_viewport_keeps_only_that_one() {
        for own in [
            "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">",
            "<META NAME=Viewport content=\"width=600\">",
            "<meta content='width=600' name = ' viewport '>",
            "<meta charset=utf-8 name=viewport>",
        ] {
            let html = format!("<head>{own}<title>t</title></head>");
            let out = apply(&html, &[]);
            assert_eq!(
                out,
                format!("<head>{}{own}<title>t</title></head>", meta(&[]))
            );
        }
        let in_body = apply("<head></head><body><meta name=viewport content=x>", &[]);
        assert_eq!(in_body.to_lowercase().matches("name=viewport").count(), 1);
        assert!(!in_body.contains(VIEWPORT_META));
    }

    #[test]
    fn a_viewport_in_a_comment_or_another_meta_does_not_count() {
        let out = apply(
            "<head><!-- <meta name=\"viewport\" content=\"x\"> --><meta name=\"description\" content=\"viewport\"><meta name=\"viewports\"><metadata name=viewport><meta data-name=viewport></head>",
            &[],
        );
        assert!(
            out.starts_with(&format!("<head>{}<!--", both(&[]))),
            "{out}"
        );
        assert_eq!(out.matches(VIEWPORT_META).count(), 1);
    }

    #[test]
    fn the_viewport_follows_the_policy_without_a_head_or_a_doctype() {
        let out = apply("<!DOCTYPE html>\n<body></body>", &[]);
        assert_eq!(out, format!("<!DOCTYPE html>{}\n<body></body>", both(&[])));
        assert_eq!(apply("<p>hi</p>", &[]), format!("{}<p>hi</p>", both(&[])));
        assert_eq!(apply("", &[]), both(&[]));
    }

    #[test]
    fn the_policy_goes_right_after_the_head_tag() {
        let out = apply(
            "<!doctype html><html><head><title>t</title></head><body></body></html>",
            &[],
        );
        assert_eq!(
            out,
            format!(
                "<!doctype html><html><head>{}<title>t</title></head><body></body></html>",
                both(&[])
            )
        );
    }

    #[test]
    fn attributes_on_head_and_quoted_angle_brackets_are_skipped() {
        let out = apply(
            "<HEAD lang=\"a>b\" data-x='>'><style></style></HEAD>",
            &["sha256-abc="],
        );
        assert_eq!(
            out,
            format!(
                "<HEAD lang=\"a>b\" data-x='>'>{}<style></style></HEAD>",
                both(&["sha256-abc="])
            )
        );
    }

    #[test]
    fn without_a_head_the_policy_follows_the_doctype() {
        let out = apply("<!DOCTYPE html>\n<body><script>x()</script></body>", &[]);
        assert_eq!(
            out,
            format!(
                "<!DOCTYPE html>{}\n<body><script>x()</script></body>",
                both(&[])
            )
        );
        let out = apply("<!doctype html><html lang=en><body></body></html>", &[]);
        assert!(
            out.starts_with(&format!("<!doctype html>{}<html", both(&[]))),
            "{out}"
        );
    }

    #[test]
    fn without_a_head_or_a_doctype_the_policy_comes_first() {
        let out = apply("<p onclick=\"x()\">hi</p>", &[]);
        assert_eq!(out, format!("{}<p onclick=\"x()\">hi</p>", both(&[])));
        assert_eq!(apply("", &[]), both(&[]));
    }

    #[test]
    fn a_head_tag_after_other_content_is_not_the_head() {
        let out = apply("<!doctype html><p>a <head> b</p>", &[]);
        assert_eq!(
            out,
            format!("<!doctype html>{}<p>a <head> b</p>", both(&[]))
        );
    }

    #[test]
    fn comments_and_a_byte_order_mark_come_before_the_head() {
        let out = apply("\u{feff}<!-- <head> --><!doctype html><head></head>", &[]);
        assert_eq!(
            out,
            format!(
                "\u{feff}<!-- <head> --><!doctype html><head>{}</head>",
                both(&[])
            )
        );
    }

    #[test]
    fn the_hashes_are_the_only_script_sources() {
        let none = meta(&[]);
        assert!(none.contains("script-src 'none';"));
        let two = meta(&["sha256-AAA=", "sha384-b+/c"]);
        assert!(
            two.contains("script-src 'sha256-AAA=' 'sha384-b+/c';"),
            "{two}"
        );
        assert!(two.contains("default-src 'none'"));
        assert!(two.contains("img-src data:"));
        assert!(two.contains("form-action 'none'"));
        // Only the style source allows inline.
        assert_eq!(two.matches("'unsafe-inline'").count(), 1);
    }

    #[test]
    fn a_bad_hash_or_bytes_that_are_not_utf8_fail() {
        let bad = vec!["sha256-a' 'unsafe-eval".to_string()];
        assert!(apply_policy(b"<head>", &bad).is_err());
        assert!(apply_policy(b"<head>", &["nothash".to_string()]).is_err());
        assert!(apply_policy(b"<head>\xff\xfe", &[]).is_err());
    }
}
// core-names: end
