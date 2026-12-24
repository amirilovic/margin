// core-names: allow the export service's page rule, the page format of web editors
//! The HTML rule: an export whose media type is `text/html` gets a Content-Security-Policy
//! `<meta>` as the first element of its `<head>`, so a browser that opens the file fetches
//! nothing, runs no script from the document's content (inline handlers included) and runs only
//! the viewer scripts whose hashes the editor gave.

/// The media type the rule applies to.
pub const HTML_MEDIA_TYPE: &str = "text/html";

/// Whether a media type is HTML, ignoring case, spaces and parameters such as `; charset=utf-8`.
pub fn is_page_media_type(media_type: &str) -> bool {
    media_type
        .split(';')
        .next()
        .is_some_and(|essence| essence.trim().eq_ignore_ascii_case(HTML_MEDIA_TYPE))
}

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
/// doctype either). The bytes must be UTF-8. Everything after the insertion is the editor's.
pub fn apply_policy(bytes: &[u8], script_hashes: &[String]) -> Result<Vec<u8>, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "the HTML export is not valid UTF-8".to_string())?;
    let meta = policy_meta(script_hashes)?;
    let at = insertion_point(text);
    let mut out = Vec::with_capacity(bytes.len() + meta.len());
    out.extend_from_slice(&bytes[..at]);
    out.extend_from_slice(meta.as_bytes());
    out.extend_from_slice(&bytes[at..]);
    Ok(out)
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
                meta(&[])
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
                meta(&["sha256-abc="])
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
                meta(&[])
            )
        );
        let out = apply("<!doctype html><html lang=en><body></body></html>", &[]);
        assert!(
            out.starts_with(&format!("<!doctype html>{}<html", meta(&[]))),
            "{out}"
        );
    }

    #[test]
    fn without_a_head_or_a_doctype_the_policy_comes_first() {
        let out = apply("<p onclick=\"x()\">hi</p>", &[]);
        assert_eq!(out, format!("{}<p onclick=\"x()\">hi</p>", meta(&[])));
        assert_eq!(apply("", &[]), meta(&[]));
    }

    #[test]
    fn a_head_tag_after_other_content_is_not_the_head() {
        let out = apply("<!doctype html><p>a <head> b</p>", &[]);
        assert_eq!(
            out,
            format!("<!doctype html>{}<p>a <head> b</p>", meta(&[]))
        );
    }

    #[test]
    fn comments_and_a_byte_order_mark_come_before_the_head() {
        let out = apply("\u{feff}<!-- <head> --><!doctype html><head></head>", &[]);
        assert_eq!(
            out,
            format!(
                "\u{feff}<!-- <head> --><!doctype html><head>{}</head>",
                meta(&[])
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
