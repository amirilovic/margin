use super::*;

pub struct Fake {
    pub files: Vec<(&'static str, Vec<u8>)>,
}

impl Host for Fake {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        self.files
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| format!("{path} does not exist"))
    }
    fn figure(&self, lang: &str, source: &str, dark: bool) -> Result<String, String> {
        if source.contains("broken") {
            return Err("the diagram has no start".into());
        }
        Ok(format!(
            "<svg viewBox=\"0 0 120 60\"><!-- {lang} {} {source} --></svg>",
            if dark { "dark" } else { "light" }
        ))
    }
    fn highlight(&self, lang: &str, code: &str) -> Option<Vec<Capture>> {
        if lang != "rust" {
            return None;
        }
        let at = code.find("fn")?;
        Some(vec![Capture {
            start: at,
            end: at + 2,
            name: "keyword".into(),
        }])
    }
}

const LIGHT: &str = r##"{"mode":"light","vars":{"bg-editor":"#ffffff","bg-panel":"#f6f6f6","border":"rgba(0,0,0,0.1)","text":"rgba(0,0,0,0.85)","text-2":"rgba(0,0,0,0.5)","text-3":"rgba(0,0,0,0.3)","accent":"#007aff","ui-font":"Inter","mono-font":"Menlo"},"sizes":{"prose":14,"code":14},"syntax":{"keyword":"#9b2393","string":"#c41a16"}}"##;
const DARK: &str = r##"{"mode":"dark","vars":{"bg-editor":"#1e1e1e","text":"rgba(255,255,255,0.88)","accent":"#0a84ff"},"sizes":{"prose":14,"code":14},"syntax":{"keyword":"#fc5fa3"}}"##;

pub fn run(text: &str, format: &str, files: Vec<(&'static str, Vec<u8>)>) -> (String, Vec<String>) {
    let host = Fake { files };
    let out = export(
        &host,
        &Request {
            format,
            text,
            name: "sample.md",
            light: LIGHT,
            dark: DARK,
        },
    )
    .unwrap();
    match out {
        Output::Page { markup, warnings } | Output::Print { markup, warnings } => {
            (markup, warnings)
        }
    }
}

fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&[0; 16]);
    bytes
}

fn html(text: &str) -> String {
    run(text, "html", vec![]).0
}

#[test]
fn a_repeat_number_never_reuses_an_id() {
    let out = html("# A\n\n# A\n\n# A-1\n");
    assert_eq!(out.matches("id=\"a-1\"").count(), 1, "{out}");
    assert!(out.contains("id=\"a-1-1\""), "{out}");
}

#[test]
fn headings_get_github_ids_and_repeats_count_up() {
    let out = html(
        "# Hello, World!\n\n## Hello, World!\n\n### Hello, World!\n\n#### Über uns & `code`\n",
    );
    assert!(out.contains("<h1 id=\"hello-world\""), "{out}");
    assert!(out.contains("<h2 id=\"hello-world-1\""));
    assert!(out.contains("<h3 id=\"hello-world-2\""));
    assert!(out.contains("<h4 id=\"über-uns--code\""), "{out}");
    assert_eq!(slug("A_b c-d."), "a_b-c-d");
}

#[test]
fn a_link_to_a_heading_names_its_id_and_another_site_keeps_its_address() {
    let out =
        html("# Intro\n\nSee [the intro](#intro) and [site](https://example.com/a?b=1&c=2).\n");
    assert!(out.contains("<a href=\"#intro\">the intro</a>"));
    assert!(out.contains("<a href=\"https://example.com/a?b=1&amp;c=2\">site</a>"));
}

#[test]
fn inline_styles_become_tags() {
    let out = html("**bold** *italic* ~~strike~~ `code` ***both***\n");
    for tag in [
        "<strong>bold</strong>",
        "<em>italic</em>",
        "<s>strike</s>",
        "<code>code</code>",
        "<strong><em>both</em></strong>",
    ] {
        assert!(out.contains(tag), "{tag} in {out}");
    }
}

#[test]
fn a_javascript_link_has_no_address() {
    let out = html("[x](javascript:alert(1))\n");
    assert!(!out.contains("javascript"), "{out}");
}

#[test]
fn a_table_keeps_its_alignment_and_marks_the_header() {
    let out = html("| a | b | c |\n|:--|--:|:-:|\n| 1 | 2 | 3 |\n");
    assert!(
        out.contains("role=\"columnheader\" style=\"width:60px\">a</div>"),
        "{out}"
    );
    assert!(out.contains("role=\"columnheader\" style=\"width:60px;text-align:right\">b</div>"));
    assert!(out.contains("role=\"cell\" style=\"width:60px;text-align:center\">3</div>"));
    assert_eq!(out.matches("class=\"tr\"").count(), 2);
}

#[test]
fn task_lists_show_boxes_and_the_done_ones_are_marked() {
    let out = html("- [x] done\n- [ ] open\n");
    assert!(out.contains(
        "class=\"item done\"><span class=\"tk on\" role=\"checkbox\" aria-checked=\"true\">"
    ));
    assert!(out.contains(
        "<span class=\"tk\" role=\"checkbox\" aria-checked=\"false\"></span><div class=\"t\">open"
    ));
}

#[test]
fn lists_quotes_and_rules() {
    let out = html("1. one\n   - nested\n2. two\n\n> quoted\n\n---\n");
    assert!(out.contains("<span class=\"m o\">1.</span>"));
    assert!(out.contains("<span class=\"m o\">2.</span>"));
    assert!(out.contains("style=\"padding-left:24px\"><div class=\"item\"><span class=\"m u\">"));
    assert!(out.contains("<div class=\"q\"><p class=\"t\">quoted</p></div>"));
    assert!(out.contains("<hr>"));
}

#[test]
fn a_quote_line_with_no_text_shows_nothing() {
    let out = html("> one\n>\n> two\n");
    assert!(!out.contains("class=\"raw\""), "{out}");
    assert_eq!(out.matches("class=\"q\"").count(), 2);
}

#[test]
fn code_is_highlighted_by_the_host_and_an_unknown_language_stays_plain() {
    let out = html("```rust\nfn main() {}\n```\n\n```nolang\nfn x\n```\n");
    assert!(
        out.contains("<span class=\"x-keyword\">fn</span> main() {}"),
        "{out}"
    );
    assert!(out.contains("<span class=\"lang\">rust</span>"));
    assert!(out.contains("<div class=\"code\">fn x<span class=\"lang\">nolang</span></div>"));
}

#[test]
fn nested_captures_take_the_innermost_name_and_unknown_names_take_their_parent() {
    struct Nested;
    impl Host for Nested {
        fn read(&self, _: &str) -> Result<Vec<u8>, String> {
            Err("no".into())
        }
        fn figure(&self, _: &str, _: &str, _: bool) -> Result<String, String> {
            Err("no".into())
        }
        fn highlight(&self, _: &str, _: &str) -> Option<Vec<Capture>> {
            let c = |start, end, name: &str| Capture {
                start,
                end,
                name: name.into(),
            };
            Some(vec![
                c(0, 6, "string"),
                c(1, 3, "keyword.control"),
                c(4, 5, "nothing"),
            ])
        }
    }
    let out = export(
        &Nested,
        &Request {
            format: "html",
            text: "```x\nabcdef\n```\n",
            name: "n.md",
            light: LIGHT,
            dark: DARK,
        },
    )
    .unwrap();
    let Output::Page { markup, .. } = out else {
        panic!("a page");
    };
    assert!(
        markup.contains(
            "<span class=\"x-string\">a</span><span class=\"x-keyword\">bc</span><span class=\"x-string\">def</span>"
        ),
        "{markup}"
    );
}

#[test]
fn a_local_image_is_inside_the_file_as_a_data_address() {
    let (out, warnings) = run("![alt](pics/a.png)\n", "html", vec![("pics/a.png", png())]);
    assert!(
        out.contains("<img src=\"data:image/png;base64,iVBORw0KGgo"),
        "{out}"
    );
    assert!(out.contains("<div class=\"cap\">pics/a.png</div>"));
    assert!(warnings.is_empty(), "{warnings:?}");
    let svg = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec();
    let (out, _) = run("![v](v.svg)\n", "html", vec![("v.svg", svg)]);
    assert!(out.contains("data:image/svg+xml;base64,"));
}

#[test]
fn an_inline_image_is_inside_the_text() {
    let (out, warnings) = run(
        "before ![dot](d.png) after\n",
        "html",
        vec![("d.png", png())],
    );
    assert!(
        out.contains("before <img class=\"ii\" src=\"data:image/png;base64,"),
        "{out}"
    );
    assert!(out.contains("alt=\"dot\"> after"));
    assert!(warnings.is_empty());
}

#[test]
fn a_percent_encoded_path_is_read_as_the_file_it_names() {
    let (out, warnings) = run("![a](my%20pic.png)\n", "html", vec![("my pic.png", png())]);
    assert!(out.contains("data:image/png;base64,"), "{out}");
    assert!(warnings.is_empty());
}

#[test]
fn a_missing_image_a_web_image_and_a_wrong_file_show_alt_text_and_warn_in_sentences() {
    let (out, warnings) = run(
        "![cat photo](cat.png)\n\n![remote](https://example.com/a.png)\n\n![text](notes.txt)\n\ninline ![gone](x.png) here\n",
        "html",
        vec![("notes.txt", b"hello".to_vec())],
    );
    assert_eq!(
        warnings,
        [
            "The image cat.png was not found, so its alt text is shown.",
            "The image at https://example.com/a.png is on the web, so it was left out and its alt text is shown.",
            "The image notes.txt is not a PNG, JPEG, GIF, WebP, BMP, AVIF or SVG file, so its alt text is shown.",
            "The image x.png was not found, so its alt text is shown.",
        ]
    );
    assert!(out.contains("<div class=\"ph\">cat photo</div>"));
    assert!(out.contains("<div class=\"ph\">remote</div>"));
    assert!(
        out.contains("inline <span class=\"qt\">gone</span> here"),
        "{out}"
    );
    assert!(!out.contains("src=\"cat.png\""));
}

#[test]
fn a_read_that_fails_for_another_reason_says_why() {
    struct Closed;
    impl Host for Closed {
        fn read(&self, path: &str) -> Result<Vec<u8>, String> {
            Err(format!(
                "{path} is relative to the document's folder, and the document is untitled"
            ))
        }
        fn figure(&self, _: &str, _: &str, _: bool) -> Result<String, String> {
            Err("no".into())
        }
        fn highlight(&self, _: &str, _: &str) -> Option<Vec<Capture>> {
            None
        }
    }
    let out = export(
        &Closed,
        &Request {
            format: "html",
            text: "![a](a.png)\n",
            name: "Untitled",
            light: LIGHT,
            dark: DARK,
        },
    )
    .unwrap();
    let Output::Page { warnings, .. } = out else {
        panic!("a page");
    };
    assert_eq!(
        warnings,
        [
            "The image a.png could not be read (a.png is relative to the document's folder, and the document is untitled), so its alt text is shown."
        ]
    );
}

#[test]
fn a_diagram_is_a_picture_with_a_light_and_a_dark_image() {
    let (out, warnings) = run("```mermaid\nflowchart LR\n  A --> B\n```\n", "html", vec![]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let light =
        base64(b"<svg viewBox=\"0 0 120 60\"><!-- mermaid light flowchart LR\n  A --> B --></svg>");
    let dark =
        base64(b"<svg viewBox=\"0 0 120 60\"><!-- mermaid dark flowchart LR\n  A --> B --></svg>");
    assert!(
        out.contains(&format!(
            "<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"data:image/svg+xml;base64,{dark}\"><img src=\"data:image/svg+xml;base64,{light}\" alt=\"Diagram\" width=\"120\" height=\"60\"></picture>"
        )),
        "{out}"
    );
}

#[test]
fn the_pdf_draws_a_diagram_in_light_only() {
    let (out, _) = run("```mermaid\nA --> B\n```\n", "pdf", vec![]);
    assert!(
        out.contains("<picture><img src=\"data:image/svg+xml;base64,"),
        "{out}"
    );
    assert!(!out.contains("<source"));
}

#[test]
fn a_broken_diagram_shows_its_source_and_warns() {
    let (out, warnings) = run("text\n\n```mermaid\nbroken\n```\n", "html", vec![]);
    assert_eq!(
        warnings,
        [
            "The mermaid diagram on line 3 could not be drawn (the diagram has no start), so its source is shown as code."
        ]
    );
    assert!(
        out.contains("<div class=\"code\">broken<span class=\"lang\">mermaid</span></div>"),
        "{out}"
    );
}

#[test]
fn the_same_diagram_twice_is_drawn_once_for_each_appearance() {
    use std::cell::Cell;
    struct Counting(Cell<u32>);
    impl Host for Counting {
        fn read(&self, _: &str) -> Result<Vec<u8>, String> {
            Err("no".into())
        }
        fn figure(&self, _: &str, _: &str, _: bool) -> Result<String, String> {
            self.0.set(self.0.get() + 1);
            Ok("<svg/>".into())
        }
        fn highlight(&self, _: &str, _: &str) -> Option<Vec<Capture>> {
            None
        }
    }
    let host = Counting(Cell::new(0));
    let text = "```mermaid\nA --> B\n```\n\n```mermaid\nA --> B\n```\n";
    export(
        &host,
        &Request {
            format: "html",
            text,
            name: "n.md",
            light: LIGHT,
            dark: DARK,
        },
    )
    .unwrap();
    assert_eq!(host.0.get(), 2);
}

#[test]
fn raw_html_stays_text_and_no_script_element_is_made() {
    let out = html("<script>alert('x')</script>\n\n<div onclick=\"x()\">hi</div>\n");
    assert!(!out.contains("<script"), "{out}");
    assert!(!out.contains("<div onclick"));
    assert!(out.contains("&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt;"));
}

#[test]
fn the_web_page_loads_nothing() {
    let (out, _) = run(
        "# T\n\n![a](a.png)\n\n```mermaid\nA --> B\n```\n\n[x](https://example.com)\n",
        "html",
        vec![("a.png", png())],
    );
    for src in out.match_indices(" src=\"").map(|(i, _)| &out[i + 6..]) {
        assert!(src.starts_with("data:"), "{}", &src[..src.len().min(40)]);
    }
    for srcset in out.match_indices("srcset=\"").map(|(i, _)| &out[i + 8..]) {
        assert!(srcset.starts_with("data:"));
    }
    for banned in [
        "<link", "@import", "url(", "<script", "<iframe", "<form", "<base",
    ] {
        assert!(!out.contains(banned), "{banned}");
    }
}

#[test]
fn the_web_page_follows_the_system_setting_and_the_pdf_is_light() {
    let (page, _) = run("# T\n", "html", vec![]);
    assert!(page.starts_with("<!DOCTYPE html>"));
    assert!(page.contains("--bg-editor:#ffffff;"));
    assert!(
        page.contains("@media (prefers-color-scheme:dark){:root{--accent:#0a84ff;"),
        "{page}"
    );
    assert!(page.contains("--bg-editor:#1e1e1e;"));
    assert!(page.contains("--s-keyword:#9b2393;"));
    assert!(page.contains("--s-keyword:#fc5fa3;"));
    assert!(page.contains("color-scheme:light dark"));
    let (pdf, _) = run("# T\n", "pdf", vec![]);
    assert!(!pdf.contains("prefers-color-scheme"));
    assert!(!pdf.contains("#1e1e1e"));
    assert!(pdf.contains("color-scheme:light}"));
    assert!(pdf.contains("img,picture,svg,.tr,.fig,.tk,.img{break-inside:avoid}"));
    assert!(pdf.contains(".tr{display:flex;break-inside:avoid}"));
    assert!(pdf.contains("h1,h2,h3,h4,h5,h6{break-after:avoid}"));
    assert!(pdf.contains("print-color-adjust:exact"));
}

#[test]
fn the_formats_are_html_and_pdf_and_the_kind_of_output_follows() {
    let host = Fake { files: vec![] };
    let request = |format| Request {
        format,
        text: "# T\n",
        name: "doc.md",
        light: LIGHT,
        dark: DARK,
    };
    assert!(matches!(
        export(&host, &request("html")),
        Ok(Output::Page { .. })
    ));
    assert!(matches!(
        export(&host, &request("pdf")),
        Ok(Output::Print { .. })
    ));
    assert!(export(&host, &request("docx")).is_err());
}

#[test]
fn the_title_is_the_name_without_its_extension_and_a_bad_theme_is_an_error() {
    assert!(html("x").contains("<title>sample</title>"));
    assert_eq!(title("Untitled"), "Untitled");
    assert_eq!(title(""), "Document");
    let host = Fake { files: vec![] };
    let err = export(
        &host,
        &Request {
            format: "html",
            text: "x",
            name: "a.md",
            light: "nope",
            dark: DARK,
        },
    )
    .unwrap_err();
    assert!(err.contains("light theme is not JSON"), "{err}");
}

#[test]
fn a_theme_value_that_could_end_the_style_sheet_is_replaced() {
    let host = Fake { files: vec![] };
    let light = r#"{"vars":{"text":"red;}</style><script>x</script>"}}"#;
    let out = export(
        &host,
        &Request {
            format: "html",
            text: "x",
            name: "a.md",
            light,
            dark: DARK,
        },
    )
    .unwrap();
    let Output::Page { markup, .. } = out else {
        panic!("a page");
    };
    assert!(!markup.contains("<script"));
}

#[test]
fn the_helpers_encode_and_sniff() {
    assert_eq!(base64(b"Man"), "TWFu");
    assert_eq!(base64(b"Ma"), "TWE=");
    assert_eq!(base64(b"M"), "TQ==");
    assert_eq!(media_type(b"GIF89a"), Some("image/gif"));
    assert_eq!(media_type(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
    assert_eq!(media_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
    assert_eq!(media_type(b"just text"), None);
    assert_eq!(
        svg_size("<svg width=\"100%\" viewBox=\"0 0 300 150.5\">"),
        Some((300., 150.5))
    );
    assert_eq!(
        svg_size("<svg width=\"20px\" height='10'>"),
        Some((20., 10.))
    );
    assert_eq!(
        image_destination("![a](<my pic.png> \"t\")").as_deref(),
        Some("my pic.png")
    );
    assert_eq!(
        image_destination("![a](x.png \"t\")").as_deref(),
        Some("x.png")
    );
    assert_eq!(percent_decode("a%20b%zz"), "a b%zz");
}

#[test]
fn an_empty_document_and_untitled_text_export() {
    let (out, warnings) = run("", "html", vec![]);
    assert!(out.contains("<main class=\"page\"></main>"));
    assert!(warnings.is_empty());
}

#[test]
fn the_link_colour_is_the_accent_text_of_the_blocks_view() {
    assert_eq!(rgb_of("rgba(0, 122, 255, 1.000)"), Some((0, 122, 255)));
    assert_eq!(rgb_of("#0a84ff"), Some((10, 132, 255)));
    assert_eq!(rgb_of("red"), None);
    let light = r#"{"vars":{"accent":"rgba(0, 122, 255, 1.000)"}}"#;
    let theme = Theme::parse(light, false).unwrap();
    assert_eq!(theme.accent_text(), "#0068da");
    let other = Theme::parse(r##"{"vars":{"accent":"#ff0000"}}"##, false).unwrap();
    assert_eq!(other.accent_text(), "#ff0000");
}
