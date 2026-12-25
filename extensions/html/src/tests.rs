use std::collections::HashMap;

use crate::{Host, Output, Request, export};

struct Fake {
    files: HashMap<String, Vec<u8>>,
    /// A path that answers with this sentence.
    refused: Vec<(String, String)>,
}

impl Fake {
    fn new(files: &[(&str, &str)]) -> Self {
        Fake {
            files: files
                .iter()
                .map(|(p, c)| (p.to_string(), c.as_bytes().to_vec()))
                .collect(),
            refused: Vec::new(),
        }
    }
}

impl Host for Fake {
    fn read(&self, path: &str) -> Result<Vec<u8>, String> {
        if let Some((_, why)) = self.refused.iter().find(|(p, _)| p == path) {
            return Err(why.clone());
        }
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| format!("{path} was not found."))
    }
}

const FIXTURE: &str = r##"<!DOCTYPE html>
<html><head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'self'">
<link rel="stylesheet" href="css/site.css" media="screen">
<link rel="stylesheet" href="https://cdn.example.com/a.css">
<link rel="icon" href="img/logo.png">
<style>.x { background: url('img/bg.png?v=1#a') }</style>
</head>
<body onload="document.title = 'loaded'" class="a">
<img src="img/logo.png" srcset="img/logo.png 1x, img/logo.png 2x" alt="">
<img src="https://example.com/p.png">
<img src="img/gone.png">
<div style="background:url(img/bg.png)">x</div>
<button onclick="this.textContent='clicked'; return false">go</button>
<script src="js/app.js"></script>
<script src="js/late.js" defer integrity="x" crossorigin></script>
<script>document.body.dataset.inline = "1";</script>
<a href="about.html">about</a> <a href="#top">top</a> <a href="https://example.com/x">web</a>
</body></html>
"##;

fn fixture() -> Fake {
    Fake::new(&[
        (
            "css/site.css",
            "@charset \"utf-8\";\n@import \"more.css\";\n@font-face { font-family: X; src: url(../fonts/x.woff2) format('woff2'); }\nbody { background: url(../img/bg.png); }\n",
        ),
        ("css/more.css", "p { color: red; background: url(p.png); }"),
        ("css/p.png", "P"),
        ("fonts/x.woff2", "FONT"),
        ("img/bg.png", "BG"),
        ("img/logo.png", "LOGO"),
        ("js/app.js", "document.write('<b>app</b>');"),
        ("js/late.js", "window.late = 1;"),
    ])
}

fn file(host: &Fake, text: &str) -> (String, Vec<String>, Vec<String>) {
    match export(
        host,
        &Request {
            format: "html",
            text,
        },
    )
    .unwrap()
    {
        Output::File {
            bytes,
            warnings,
            script_hashes,
        } => (String::from_utf8(bytes).unwrap(), warnings, script_hashes),
        other => panic!("{other:?}"),
    }
}

fn print(host: &Fake, text: &str) -> (String, Vec<String>) {
    match export(
        host,
        &Request {
            format: "pdf",
            text,
        },
    )
    .unwrap()
    {
        Output::Print { markup, warnings } => (markup, warnings),
        other => panic!("{other:?}"),
    }
}

fn b64(text: &str) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(text)
}

#[test]
fn every_local_reference_becomes_data_or_inline() {
    let (html, _, hashes) = file(&fixture(), FIXTURE);
    // Stylesheet, its import, the font and the backgrounds.
    assert!(html.contains("<style media=\"screen\">"), "{html}");
    assert!(!html.contains("@charset"));
    assert!(!html.contains("@import"));
    assert!(html.contains("p { color: red; background: url(data:image/png;base64,UA==); }"));
    assert!(html.contains(&format!("url(data:font/woff2;base64,{})", b64("FONT"))));
    assert!(html.contains(&format!("url(data:image/png;base64,{})", b64("BG"))));
    assert!(html.contains(&format!(
        "<style>.x {{ background: url(data:image/png;base64,{}#a) }}</style>",
        b64("BG")
    )));
    assert!(html.contains(&format!(
        "style=\"background:url(data:image/png;base64,{})\"",
        b64("BG")
    )));
    // Images, srcset and the icon.
    let logo = format!("data:image/png;base64,{}", b64("LOGO"));
    assert!(html.contains(&format!(
        "<img src=\"{logo}\" srcset=\"{logo} 1x, {logo} 2x\""
    )));
    assert!(html.contains(&format!("<link rel=\"icon\" href=\"{logo}\">")));
    // What is not local or missing stays as it was.
    assert!(html.contains("<link rel=\"stylesheet\" href=\"https://cdn.example.com/a.css\">"));
    assert!(html.contains("<img src=\"https://example.com/p.png\">"));
    assert!(html.contains("<img src=\"img/gone.png\">"));
    assert!(html.contains("<a href=\"about.html\">"));
    // The page's own policy goes.
    assert!(!html.contains("Content-Security-Policy"));
    // Scripts: inline, in order, and hashed.
    assert!(!html.contains("src=\"js/"));
    assert!(html.contains("<script>document.write('<b>app</b>');</script>"));
    assert!(html.contains("<script>document.body.dataset.inline = \"1\";</script>"));
    let end = html.find("</body>").unwrap();
    let handlers = html.find("<script>(function").unwrap();
    let late = html.find("<script>window.late = 1;</script>").unwrap();
    assert!(handlers < late && late < end, "{html}");
    assert!(!html.contains("defer"));
    assert!(!html.contains("integrity"));
    assert_eq!(hashes.len(), 4, "{hashes:?}");
    for text in [
        "document.write('<b>app</b>');",
        "window.late = 1;",
        "document.body.dataset.inline = \"1\";",
    ] {
        let want = {
            use base64::Engine as _;
            use sha2::{Digest, Sha256};
            format!(
                "sha256-{}",
                base64::engine::general_purpose::STANDARD.encode(Sha256::digest(text))
            )
        };
        assert!(hashes.contains(&want), "{text}: {hashes:?}");
    }
}

#[test]
fn handlers_move_into_one_script() {
    let (html, _, hashes) = file(&fixture(), FIXTURE);
    assert!(!html.contains("onclick="));
    assert!(!html.contains("onload="));
    assert!(
        html.contains("<body class=\"a\" data-margin-on=\"1\">"),
        "{html}"
    );
    assert!(
        html.contains("<button data-margin-on=\"2\">go</button>"),
        "{html}"
    );
    assert!(html.contains("[1, \"onload\", function (event)"));
    assert!(html.contains("this.textContent='clicked'; return false"));
    assert!(html.contains("with (document) { with (this.form || {}) { with (this) {"));
    // The generated script is the one after the page's own, and hashed with its exact text.
    let start = html.find("<script>(function () {").unwrap();
    let text = &html[start + 8..html[start..].find("</script>").unwrap() + start];
    use base64::Engine as _;
    use sha2::{Digest, Sha256};
    let want = format!(
        "sha256-{}",
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(text))
    );
    assert!(hashes.contains(&want));
}

#[test]
fn entities_in_handlers_and_paths_are_decoded() {
    let host = Fake::new(&[("a b&c.png", "I")]);
    let (html, _, _) = file(
        &host,
        "<body><img src=\"a%20b&amp;c.png\"><p onclick=\"if (a &amp;&amp; b) alert(&quot;x&quot;)\">t</p></body>",
    );
    assert!(
        html.contains("<img src=\"data:image/png;base64,SQ==\">"),
        "{html}"
    );
    assert!(html.contains("if (a && b) alert(\"x\")"), "{html}");
}

#[test]
fn script_text_is_escaped_and_line_ends_are_normalised() {
    let host = Fake::new(&[("a.js", "var a = '</script>'; // <!--\r\nvar b = 1;\rvar c;")]);
    let (html, _, hashes) = file(
        &host,
        "<body><script src=\"a.js\"></script><script>\r\nx();\r\n</script></body>",
    );
    let text = "var a = '<\\/script>'; // <\\!--\nvar b = 1;\nvar c;";
    assert!(html.contains(&format!("<script>{text}</script>")), "{html}");
    assert!(html.contains("<script>\nx();\n</script>"), "{html:?}");
    assert_eq!(hashes.len(), 2);
}

#[test]
fn internet_addresses_warn_once_in_document_order() {
    let host = Fake::new(&[(
        "s.css",
        "a { background: url(https://c.example/i.png) } @import url(//d.example/x.css);",
    )]);
    let page = "<link rel=stylesheet href=\"https://a.example/a.css\"><img src=\"//b.example/p.png\">\
<link rel=stylesheet href=s.css><img src=\"https://a.example/a.css\"><a href=\"https://z.example/\">z</a>";
    let (html, warnings, _) = file(&host, page);
    let said: Vec<&str> = warnings.iter().map(String::as_str).collect();
    assert_eq!(
        said,
        [
            "The page loads https://a.example/a.css. The export leaves it as it is and does not load it.",
            "The page loads //b.example/p.png. The export leaves it as it is and does not load it.",
            "The page loads https://c.example/i.png. The export leaves it as it is and does not load it.",
            "The page loads //d.example/x.css. The export leaves it as it is and does not load it.",
        ]
    );
    assert!(html.contains(
        "<link rel=stylesheet href=\"https://a.example/a.css\"><img src=\"//b.example/p.png\">"
    ));
    assert!(html.contains("url(https://c.example/i.png)"));
    assert!(html.contains("@import url(//d.example/x.css);"));
}

#[test]
fn what_cannot_be_included_warns_and_stays() {
    let mut host = Fake::new(&[("ok.js", "1;"), ("big.png", "x")]);
    host.refused.push((
        "big.png".into(),
        "big.png is larger than the 50 MB limit.".into(),
    ));
    host.refused.push((
        "pic.png".into(),
        "This tab has no folder yet, so pic.png cannot be found.".into(),
    ));
    let page = "<body><img src=\"missing.png\"><img src=\"big.png\"><img src=\"pic.png\"><a href=\"javascript:alert(1)\">j</a>\
<script type=\"module\" src=\"ok.js\"></script><script type=\"module\">import { a } from './m.js'; const b = import('../n.js'); import 'pkg';</script>\
<iframe src=\"inner.html\"></iframe><base href=\"/x/\"><a href=\"about.html?x=1\">a</a><a href=\"about.html#y\">a</a></body>";
    let (html, warnings, hashes) = file(&host, page);
    let said: Vec<&str> = warnings.iter().map(String::as_str).collect();
    assert_eq!(
        said,
        [
            "The file missing.png could not be included (missing.png was not found). The export leaves the reference to it as it is.",
            "The file big.png could not be included (big.png is larger than the 50 MB limit). The export leaves the reference to it as it is.",
            "The file pic.png could not be included (This tab has no folder yet, so pic.png cannot be found). The export leaves the reference to it as it is.",
            "The link javascript:alert(1) runs code. The export does not keep it and leaves it as it is.",
            "A module script imports ./m.js. The export does not include it and leaves the import as it is.",
            "A module script imports ../n.js. The export does not include it and leaves the import as it is.",
            "The page embeds inner.html in an iframe. The export does not include it and leaves it as it is.",
            "The page has a <base> element. The export ignores it and reads files from the page's own folder.",
            "The link to about.html points to a file that is not in the export.",
        ]
    );
    for kept in [
        "<img src=\"missing.png\">",
        "<img src=\"big.png\">",
        "<img src=\"pic.png\">",
        "<a href=\"javascript:alert(1)\">",
        "<iframe src=\"inner.html\">",
        "import { a } from './m.js';",
    ] {
        assert!(html.contains(kept), "{kept}");
    }
    assert!(html.contains("<script type=\"module\">1;</script>"));
    assert_eq!(hashes.len(), 2);
}

#[test]
fn a_cycle_of_imports_stops() {
    let host = Fake::new(&[
        ("a.css", "@import 'b.css'; a{}"),
        ("b.css", "@import 'a.css'; b{}"),
    ]);
    let (html, warnings, _) = file(&host, "<link rel=stylesheet href=a.css>");
    assert!(html.contains("b{}") && html.contains("a{}"));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

#[test]
fn async_scripts_stay_in_place_and_deferred_ones_keep_their_order() {
    let host = Fake::new(&[("a.js", "A;"), ("b.js", "B;"), ("c.js", "C;")]);
    let (html, _, _) = file(
        &host,
        "<head><script src=a.js defer></script><script src=b.js async></script><script src=c.js defer></script></head><body><p>x</p></body>",
    );
    assert!(
        html.contains("<head><script async>B;</script></head>"),
        "{html}"
    );
    assert!(
        html.contains("<p>x</p><script>A;</script><script>C;</script></body>"),
        "{html}"
    );
}

#[test]
fn a_page_without_a_body_end_gets_the_scripts_at_the_end() {
    let host = Fake::new(&[("a.js", "A;")]);
    let (html, _, _) = file(
        &host,
        "<p onclick=\"go()\">x</p><script src=a.js defer></script>",
    );
    assert!(html.contains("<p data-margin-on=\"1\">x</p>"));
    let tail = html.rfind("<script>").unwrap();
    assert!(html[tail..].starts_with("<script>A;</script>"), "{html}");
    assert!(html.contains("[1, \"onclick\""));
}

#[test]
fn a_page_without_scripts_has_no_hashes() {
    let (html, warnings, hashes) = file(&Fake::new(&[]), "<p>hi</p>");
    assert_eq!(html, "<p>hi</p>");
    assert!(warnings.is_empty() && hashes.is_empty());
}

#[test]
fn print_has_no_scripts_and_says_so_once() {
    let (markup, warnings) = print(&fixture(), FIXTURE);
    assert!(!markup.contains("<script"));
    assert!(
        !markup.contains("onclick")
            && !markup.contains("onload")
            && !markup.contains("data-margin-on")
    );
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.contains("scripts of this page do not run"))
            .count(),
        1
    );
    assert!(markup.contains("data:image/png;base64,"));
    let style = "<style>*{-webkit-print-color-adjust:exact!important;print-color-adjust:exact!important}</style></head>";
    assert!(markup.contains(style), "{markup}");
}

#[test]
fn print_without_scripts_has_no_scripts_warning_and_keeps_noscript() {
    let (markup, warnings) = print(
        &Fake::new(&[]),
        "<head></head><body><noscript>n</noscript><p>x</p></body>",
    );
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(markup.contains("<noscript>n</noscript>"));
    let (markup, _) = print(&Fake::new(&[]), "<p>x</p>");
    assert!(markup.ends_with("</style>"), "{markup}");
}

#[test]
fn an_unknown_format_is_an_error() {
    let err = export(
        &Fake::new(&[]),
        &Request {
            format: "docx",
            text: "",
        },
    )
    .unwrap_err();
    assert_eq!(err, "HTML has no export format \"docx\".");
}

#[test]
fn paths_resolve_against_the_stylesheet_folder() {
    use crate::paths::{Target, classify, join};
    assert_eq!(join("css", "../img/a.png"), "img/a.png");
    assert_eq!(join("", "../a.png"), "../a.png");
    assert_eq!(join("a/b", "../../../x.png"), "../x.png");
    assert_eq!(join("css", "/abs/x.png"), "/abs/x.png");
    assert_eq!(
        classify("file:///tmp/a%20b.png?x#y"),
        Target::Local("/tmp/a b.png".into())
    );
    assert_eq!(classify("data:image/png;base64,AA=="), Target::Skip);
    assert_eq!(classify("mailto:a@b.c"), Target::Skip);
}

#[test]
fn multibyte_text_near_markers_does_not_panic() {
    use crate::paths::{classify, decode_entities};
    let _ = classify("file://ééééé");
    assert_eq!(decode_entities("&ééééééé;"), "&ééééééé;");
    let page = "<script>var a = '<ééééé';</script>";
    let fake = Fake::new(&[]);
    let _ = export(
        &fake,
        &Request {
            format: "html",
            text: page,
        },
    );
}

#[test]
fn a_declined_url_import_stays_whole() {
    let host = Fake::new(&[("a.css", "@import url(gone.css); p{}")]);
    let (html, warnings, _) = file(&host, "<link rel=stylesheet href=a.css>");
    assert!(html.contains("@import url(gone.css); p{}"), "{html}");
    assert!(!html.contains("data:text/css"), "{html}");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

#[test]
fn a_fragment_stays_on_the_inlined_address() {
    let host = Fake::new(&[("s.svg", "<svg/>")]);
    let (html, _, _) = file(&host, "<img src=\"s.svg#icon\">");
    assert!(html.contains("base64,PHN2Zy8+#icon\""), "{html}");
}

#[test]
fn a_style_attribute_keeps_its_entities_escaped() {
    let host = Fake::new(&[("b.png", "x")]);
    let (html, _, _) = file(
        &host,
        "<p style=\"content:'&amp;lt;';background:url(b.png)\">x</p>",
    );
    assert!(html.contains("content:'&amp;lt;'"), "{html}");
}
