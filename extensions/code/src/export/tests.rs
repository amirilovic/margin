use super::*;

/// A host that returns fixed captures for the language it is asked about.
struct Fake {
    lang: &'static str,
    captures: Vec<Capture>,
}

impl Host for Fake {
    fn highlight(&self, lang: &str, _code: &str) -> Option<Vec<Capture>> {
        (lang == self.lang).then(|| self.captures.clone())
    }
}

const LIGHT: &str = r##"{"mode":"light","vars":{"bg-editor":"#ffffff","text":"rgba(0,0,0,0.85)","text-2":"rgba(0,0,0,0.5)","mono-font":"Menlo"},"sizes":{"code":14},"syntax":{"keyword":"#9b2393","string":"#c41a16","number":"#1c00cf","comment":"#5d6c79","comment.doc":"#5d6c79","punctuation":"#111111"}}"##;
const DARK: &str = r##"{"mode":"dark","vars":{"bg-editor":"#1e1e1e","text":"rgba(255,255,255,0.88)","text-2":"rgba(255,255,255,0.55)"},"sizes":{"code":14},"syntax":{"keyword":"#fc5fa3","string":"#fc6a5d","number":"#d0bf69","comment":"#7f8c98"}}"##;

fn cap(code: &str, piece: &str, name: &str) -> Capture {
    let start = code.find(piece).unwrap();
    Capture {
        start,
        end: start + piece.len(),
        name: name.into(),
    }
}

fn run(host: &Fake, name: &str, text: &str, format: &str) -> String {
    match export(
        host,
        &Request {
            format,
            text,
            name,
            light: LIGHT,
            dark: DARK,
        },
    )
    .unwrap()
    {
        Output::Page { markup } | Output::Print { markup } => markup,
    }
}

fn none() -> Fake {
    Fake {
        lang: "",
        captures: vec![],
    }
}

/// The text of the code element: the tags removed and the entities decoded.
fn code_text(markup: &str) -> String {
    let start = markup.find("<code>").unwrap() + "<code>".len();
    let end = markup.find("</code>").unwrap();
    let mut out = String::new();
    let mut in_tag = false;
    for c in markup[start..end].chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

const RUST: &str = "// note\n/// doc\nfn main() {\n    let s = \"hi\";\n    let n = 42;\n}\n";

fn rust_host() -> Fake {
    Fake {
        lang: "rust",
        captures: vec![
            cap(RUST, "// note", "comment"),
            cap(RUST, "/// doc", "comment.doc"),
            cap(RUST, "fn", "keyword"),
            cap(RUST, "\"hi\"", "string"),
            cap(RUST, "42", "number"),
            cap(RUST, "(", "punctuation.bracket"),
        ],
    }
}

#[test]
fn s1_ranges_take_the_colour_of_their_capture_in_both_themes() {
    let out = run(&rust_host(), "main.rs", RUST, "html");
    assert!(out.contains("<span class=\"x-keyword\">fn</span>"), "{out}");
    assert!(out.contains("<span class=\"x-string\">&quot;hi&quot;</span>"));
    assert!(out.contains("<span class=\"x-number\">42</span>"));
    let light = out.split("@media").next().unwrap();
    assert!(light.contains("--s-keyword:#9b2393"), "{light}");
    assert!(light.contains("--s-string:#c41a16"));
    let dark = out
        .split("@media (prefers-color-scheme:dark)")
        .nth(1)
        .unwrap();
    assert!(dark.contains("--s-keyword:#fc5fa3"), "{dark}");
    assert!(dark.contains("--s-string:#fc6a5d"));
    assert!(out.contains(".x-keyword{color:var(--s-keyword)}"));
}

#[test]
fn s1_a_dotted_capture_falls_back_to_its_prefix_and_comments_are_italic() {
    let out = run(&rust_host(), "main.rs", RUST, "html");
    // punctuation.bracket has no entry of its own, so the light theme gives it `punctuation`.
    assert!(out.contains("--s-punctuation-bracket:#111111"), "{out}");
    // The dark theme has no punctuation entry, so the class has no colour there.
    let dark = out
        .split("@media (prefers-color-scheme:dark)")
        .nth(1)
        .unwrap();
    let dark = dark.split("}}").next().unwrap();
    assert!(!dark.contains("--s-punctuation-bracket"), "{dark}");
    assert!(out.contains(".x-comment{font-style:italic}"));
    assert!(out.contains(".x-comment-doc{font-style:italic}"));
    assert!(!out.contains(".x-keyword{font-style:italic}"));
}

#[test]
fn s1_the_page_uses_the_editor_gutter_font_and_colours() {
    let out = run(&rust_host(), "main.rs", RUST, "html");
    assert!(out.contains("background:var(--bg-editor)"));
    assert!(out.contains("color:var(--text)"));
    assert!(out.contains("--bg-editor:#ffffff;--text:rgba(0,0,0,0.85);--text-2:rgba(0,0,0,0.5)"));
    assert!(out.contains("--bg-editor:#1e1e1e"));
    assert!(out.contains("font-family:\"Menlo\", ui-monospace"));
    assert!(out.contains("font-size:14px;line-height:21px"));
    assert!(out.contains("content:counter(n)"));
    assert!(out.contains("width:3ch;margin-right:24px;text-align:right"));
    assert!(out.contains("color:var(--text-2)"));
    // 7 lines (the file ends in a line feed, which the editor numbers too).
    assert_eq!(out.matches("<span class=\"l\">").count(), 7);
}

#[test]
fn s1_a_long_file_widens_the_number_column() {
    let text = "x\n".repeat(1500);
    let out = run(&none(), "a.js", &text, "html");
    assert!(out.contains("width:4ch"), "{out}");
}

#[test]
fn s2_the_code_text_is_the_source_byte_for_byte() {
    let source =
        "\tindented with a tab\n    four spaces\n\n  \nnon-ascii: héllo, 日本語, 🦀\nlast line\n";
    let out = run(&none(), "a.py", source, "html");
    assert_eq!(code_text(&out), source);
    // No digit of a line number is text: the numbers come from counters.
    let out = run(&none(), "a.txt.sh", "a\nb\nc", "html");
    let body = &out[out.find("<code>").unwrap()..];
    assert!(
        !body.contains('1') && !body.contains('2') && !body.contains('3'),
        "{body}"
    );
    assert!(!body.contains("data-"));
}

#[test]
fn s2_a_source_without_a_trailing_line_feed_and_one_with_it_are_kept_apart() {
    assert_eq!(code_text(&run(&none(), "a.sh", "a\nb", "html")), "a\nb");
    assert_eq!(code_text(&run(&none(), "a.sh", "a\nb\n", "html")), "a\nb\n");
    assert_eq!(code_text(&run(&none(), "a.sh", "", "html")), "");
}

#[test]
fn s2_highlighted_code_keeps_the_source_text_too() {
    let out = run(&rust_host(), "main.rs", RUST, "html");
    assert_eq!(code_text(&out), RUST);
}

#[test]
fn s2_lines_are_inline_so_a_copy_adds_no_blank_lines() {
    let out = run(&none(), "a.sh", "a\nb\n", "html");
    assert!(!out.contains("display:block;padding-left"));
    assert!(out.contains(
        "<span class=\"l\">a\n</span><span class=\"l\">b\n</span><span class=\"l\"><br></span>"
    ));
}

#[test]
fn a_carriage_return_is_not_text_and_lines_are_numbered_as_before() {
    let out = run(&none(), "a.sh", "one\r\ntwo\r\n", "html");
    assert!(!out.contains('\r'));
    assert_eq!(out.matches("<span class=\"l\">").count(), 3);
    assert_eq!(code_text(&out), "one\ntwo\n");
}

#[test]
fn s3_print_wraps_and_the_web_page_scrolls() {
    let long = format!("{} {}\n{}\n", "word ".repeat(60), "x", "y".repeat(200));
    let pdf = run(&none(), "a.py", &long, "pdf");
    assert!(pdf.contains("white-space:pre-wrap"));
    assert!(pdf.contains("overflow-wrap:anywhere"));
    // Continuation lines start at the code column and carry no number.
    assert!(pdf.contains("padding-left:calc(3ch + 24px)"));
    assert!(pdf.contains(".l::before{position:absolute;left:0;top:0}"));
    assert!(pdf.contains("min-height:21px"));
    assert!(pdf.contains(".l::before{content:counter(n)"));
    assert!(pdf.contains("print-color-adjust:exact"));
    assert!(pdf.contains(&"y".repeat(200)));
    let html = run(&none(), "a.py", &long, "html");
    assert!(!html.contains("pre-wrap"));
    assert!(!html.contains("overflow-wrap"));
    assert!(html.contains("white-space:pre;overflow-x:auto"));
}

#[test]
fn s3_the_printed_page_is_light_only() {
    let pdf = run(&rust_host(), "main.rs", RUST, "pdf");
    assert!(!pdf.contains("prefers-color-scheme"));
    assert!(pdf.contains("<meta name=\"color-scheme\" content=\"light\">"));
}

const HOSTILE: &str = "<script>alert(1)</script>\n</pre>\n&amp; <!--\n";

#[test]
fn s4_markup_in_the_file_shows_as_written() {
    let host = Fake {
        lang: "typescript",
        captures: vec![cap(HOSTILE, "alert", "function")],
    };
    for format in ["html", "pdf"] {
        let out = run(&host, "x.ts", HOSTILE, format);
        assert!(!out.contains("<script"), "{out}");
        assert!(!out.contains("<!--"));
        assert_eq!(out.matches("</pre>").count(), 1);
        assert!(out.contains("&lt;script&gt;"));
        assert!(out.contains("&amp;amp;"));
        if format == "html" {
            assert_eq!(code_text(&out), HOSTILE);
        }
    }
}

#[test]
fn s4_a_file_name_cannot_break_out_of_the_title() {
    let out = run(&none(), "</title><script>.ts", "x", "html");
    assert!(!out.contains("<script"));
}

#[test]
fn s5_the_name_picks_the_language_from_the_manifest() {
    let id = |n: &str| language_of(n);
    assert_eq!(id("main.rs").as_deref(), Some("rust"));
    assert_eq!(id("lib.PY").as_deref(), Some("python"));
    assert_eq!(id("Cargo.lock").as_deref(), Some("toml"));
    assert_eq!(id("Cargo.toml").as_deref(), Some("toml"));
    assert_eq!(id(".bashrc").as_deref(), Some("bash"));
    assert_eq!(id("run.sh").as_deref(), Some("bash"));
    assert_eq!(id("a.tsx").as_deref(), Some("tsx"));
    assert_eq!(id("a.ts").as_deref(), Some("typescript"));
    assert_eq!(id("data.json").as_deref(), Some("json"));
    // No language of this extension: the file's own extension, or nothing.
    assert_eq!(id("app.js").as_deref(), Some("js"));
    assert_eq!(id("Makefile"), None);
    assert_eq!(id(""), None);
}

#[test]
fn s5_the_newer_languages_are_found_by_name_and_logs_are_not_code() {
    for (name, want) in [
        ("a.yaml", "yaml"),
        ("a.yml", "yaml"),
        ("q.sql", "sql"),
        ("a.xml", "xml"),
        ("main.go", "go"),
        ("a.swift", "swift"),
        ("Dockerfile", "dockerfile"),
        ("api.dockerfile", "dockerfile"),
    ] {
        assert_eq!(language_of(name).as_deref(), Some(want), "{name}");
    }
    // No language and no editor selector takes a log file, so it falls back to its extension.
    assert_eq!(language_of("app.log").as_deref(), Some("log"));
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
    let selectors = manifest["contributes"]["fileEditors"][0]["selector"]
        .as_array()
        .unwrap();
    assert!(selectors.iter().all(|s| s.as_str() != Some("*.log")));
}

#[test]
fn s5_a_language_nobody_highlights_still_gives_numbered_lines() {
    for (name, text) in [
        ("app.js", "let a = 1;\nlet b = 2;\n"),
        ("Makefile", "all:\n"),
    ] {
        let out = run(&none(), name, text, "html");
        assert!(!out.contains("<span class=\"x-"), "{out}");
        assert!(out.contains("counter(n)"));
        assert_eq!(code_text(&out), text);
    }
}

#[test]
fn an_empty_file_has_one_numbered_line() {
    for format in ["html", "pdf"] {
        let out = run(&none(), "empty.rs", "", format);
        assert_eq!(out.matches("<span class=\"l\">").count(), 1);
    }
}

#[test]
fn the_page_asks_for_nothing_from_the_network() {
    for format in ["html", "pdf"] {
        let out = run(&rust_host(), "main.rs", RUST, format);
        for attribute in [
            " src=", " href=", "url(", "@import", "<link", "<script", "<img",
        ] {
            assert!(!out.contains(attribute), "{attribute} in {out}");
        }
        assert!(out.contains("name=\"viewport\""));
    }
}

#[test]
fn an_unknown_format_is_an_error() {
    let err = export(
        &none(),
        &Request {
            format: "docx",
            text: "",
            name: "a.rs",
            light: LIGHT,
            dark: DARK,
        },
    );
    assert!(err.is_err());
}

#[test]
fn a_capture_that_splits_a_character_is_ignored() {
    let text = "é\n";
    let host = Fake {
        lang: "rust",
        captures: vec![Capture {
            start: 1,
            end: 2,
            name: "keyword".into(),
        }],
    };
    let out = run(&host, "a.rs", text, "html");
    assert_eq!(code_text(&out), text);
}

#[test]
fn a_capture_over_several_lines_colours_each_line() {
    let text = "/* a\nb */\n";
    let host = Fake {
        lang: "rust",
        captures: vec![cap(text, "/* a\nb */", "comment")],
    };
    let out = run(&host, "a.rs", text, "html");
    assert!(
        out.contains("<span class=\"l\"><span class=\"x-comment\">/* a</span>\n</span>"),
        "{out}"
    );
    assert!(out.contains("<span class=\"x-comment\">b */</span>"));
    assert_eq!(code_text(&out), text);
}
