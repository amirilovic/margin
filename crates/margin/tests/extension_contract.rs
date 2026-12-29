//! The real extensions against the host. `MARGIN_EXTENSION_DIR` names one extension's folder,
//! for example `extensions/media`, and the tests that apply to its manifest run: its manifest
//! and the files it names, the grammars it builds, the guest it ships. `scripts/ci/extension.sh`
//! runs this target for each component or web extension after its `build.sh`, and
//! `scripts/ci/core.sh` runs it for every bundled default.
//!
//! The core's own tests never read `extensions/`. They use the small manifests in
//! `fixtures/extensions`, so a change inside an extension's folder cannot change the core job.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Bounds, Modifiers, MouseButton, MouseMoveEvent, TestAppContext, point, px,
};
use margin::component::media::{Reply, wit};
use margin::component::{GuestError, Update};
use margin::editors::MediaKind;
use margin::extensions::ExtensionHost;
use margin::extensions::manifest::{FileEditor, load_extension};
use margin::languages::WasmGrammar;
use margin::preview::MediaView;
use margin::preview::bar::{MediaBar, attach};
use margin::theme;

/// The extension under test, or `None` when the variable is not set. The target then has
/// nothing to check and says so.
fn folder() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("MARGIN_EXTENSION_DIR")?);
    Some(dir.canonicalize().unwrap_or(dir))
}

/// The compiled module cache of these tests, in a folder of their own: the library is not built
/// with `cfg(test)` for an integration test, so it would use the person's support folder.
fn isolate() {
    static CACHE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let dir = CACHE.get_or_init(|| tempfile::tempdir().unwrap());
    margin::component::shared_with(|| Some(dir.path().join("cache")));
}

fn extension() -> PathBuf {
    folder().expect("MARGIN_EXTENSION_DIR is set")
}

fn editors() -> Option<Vec<FileEditor>> {
    Some(load_extension(&folder()?).unwrap())
}

fn manifest_json() -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(folder()?.join("margin-extension.json")).unwrap();
    Some(serde_json::from_str(&text).unwrap())
}

fn is_media() -> bool {
    manifest_json().is_some_and(|m| m["id"] == "media")
}

#[test]
fn the_manifest_loads_and_every_file_it_names_is_there() {
    let Some(json) = manifest_json() else {
        eprintln!("MARGIN_EXTENSION_DIR is not set; nothing to check");
        return;
    };
    let folder = extension();
    assert!(!editors().unwrap().is_empty(), "the manifest has no editor");
    let mut named = Vec::new();
    if let Some(module) = json["component"]["module"].as_str() {
        named.push(module.to_string());
    }
    if let Some(modules) = json["component"]["modules"].as_object() {
        named.extend(
            modules
                .values()
                .filter_map(|m| m["module"].as_str().map(String::from)),
        );
    }
    if let Some(entry) = json["web"]["entry"].as_str() {
        named.push(entry.to_string());
    }
    for language in json["contributes"]["languages"]
        .as_array()
        .into_iter()
        .flatten()
    {
        for key in ["grammar", "highlights", "injections", "locals"] {
            if let Some(file) = language[key].as_str() {
                named.push(file.to_string());
            }
        }
    }
    for file in named {
        assert!(
            folder.join(&file).is_file(),
            "{} names {file}, which is missing (run the extension's build.sh)",
            json["id"]
        );
    }
}

/// The core's tests read a copy of each manifest in `fixtures/extensions`. The copy has the
/// same `fileTypes` and `create` entries as the real one, so a test of the badges, the chips
/// and the "+" menu is a test of what the extension ships.
#[test]
fn the_fixtures_declare_the_same_file_types_and_create_entries() {
    let Some(real) = manifest_json() else {
        eprintln!("MARGIN_EXTENSION_DIR is not set; nothing to check");
        return;
    };
    let id = real["id"].as_str().unwrap();
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/extensions")
        .join(id)
        .join("margin-extension.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{id} has no fixture at {}: {e}", path.display()));
    let fixture: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        real["contributes"]["fileTypes"], fixture["contributes"]["fileTypes"],
        "{id}: fileTypes differ from the fixture's"
    );
    let creates = |manifest: &serde_json::Value| -> Vec<serde_json::Value> {
        manifest["contributes"]["fileEditors"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|editor| {
                serde_json::json!({
                    "id": editor["id"],
                    "create": editor.get("create").cloned().unwrap_or(serde_json::json!([])),
                    "textStyle": editor.get("textStyle").cloned().unwrap_or(serde_json::json!("code")),
                })
            })
            .collect()
    };
    assert_eq!(
        creates(&real),
        creates(&fixture),
        "{id}: create entries or text styles differ from the fixture's"
    );
    // The entries say where they go and what they look like, so the menu and the chips need
    // nothing from the core.
    for file_type in real["contributes"]["fileTypes"]
        .as_array()
        .into_iter()
        .flatten()
    {
        // An entry that only gives the no-editor card its line, for types that stay under
        // "Other" with the neutral badge, needs no chip.
        if file_type["noEditorDetail"].is_string() && file_type["badge"].is_null() {
            continue;
        }
        assert!(
            file_type["category"]["label"].is_string(),
            "{id}: a fileTypes entry has no category"
        );
    }
}

/// Every type the Media extension's editor opens says what media it is and what its first bytes
/// look like, and every media type is one the editor opens. The core's elements decode each
/// kind the manifest can name.
#[test]
fn the_media_extension_claims_every_type_the_elements_decode() {
    if !is_media() {
        return;
    }
    let json = manifest_json().unwrap();
    let mut claimed: Vec<String> = json["contributes"]["fileEditors"][0]["selector"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g.as_str().unwrap().trim_start_matches("*.").to_string())
        .collect();
    let mut media: Vec<String> = Vec::new();
    for decl in json["contributes"]["fileTypes"].as_array().unwrap() {
        let selector = decl["selector"].as_array().unwrap();
        let Some(kind) = decl["media"].as_str() else {
            // A type no player decodes carries only the card's text, and no magic.
            assert!(
                decl["magic"].is_null(),
                "{selector:?} has magic but no media"
            );
            continue;
        };
        assert!(
            MediaKind::parse(kind).is_some(),
            "{selector:?}: {kind} is not a kind the elements decode"
        );
        let magic = decl["magic"].as_array().unwrap();
        assert!(
            !magic.is_empty(),
            "{selector:?} has a media kind and no magic"
        );
        for alternative in magic {
            assert!(!alternative.as_array().unwrap().is_empty());
        }
        media.extend(
            selector
                .iter()
                .map(|g| g.as_str().unwrap().trim_start_matches("*.").to_string()),
        );
    }
    claimed.sort();
    media.sort();
    assert_eq!(claimed, media);
}

/// The grammars the extension ships load, parse a sample without an error node, and its
/// queries compile against them.
#[test]
fn the_grammars_load_parse_and_take_their_queries() {
    let Some(editors) = editors() else { return };
    let mut loaded = 0;
    for editor in editors {
        for language in &editor.languages {
            let Some(grammar) = &language.grammar else {
                continue;
            };
            assert!(
                grammar.is_file(),
                "{} is not built; run the extension's build.sh",
                grammar.display()
            );
            let wasm = WasmGrammar::read(&language.id, grammar).unwrap();
            let (mut parser, ts) = wasm
                .parser()
                .unwrap_or_else(|e| panic!("{}: {e:#}", language.id));
            parser.set_language(&ts).unwrap();
            let source =
                sample(&language.id).unwrap_or_else(|| panic!("no sample for {}", language.id));
            let tree = parser.parse(source, None).unwrap();
            assert!(
                !tree.root_node().has_error(),
                "{} sample parses with an error: {}",
                language.id,
                tree.root_node().to_sexp()
            );
            for (what, path) in [
                ("highlights", &language.highlights),
                ("injections", &language.injections),
                ("locals", &language.locals),
            ] {
                if let Some(path) = path {
                    let text = std::fs::read_to_string(path).unwrap();
                    tree_sitter::Query::new(&ts, &text)
                        .unwrap_or_else(|e| panic!("{} {what} do not compile: {e}", language.id));
                }
            }
            loaded += 1;
        }
    }
    eprintln!("{loaded} grammars loaded");
}

/// A short, valid source for each language, parsed with the grammar as it ships.
fn sample(id: &str) -> Option<&'static str> {
    Some(match id {
        "rust" => "fn main() {\n    let x: u32 = 1;\n    println!(\"{x}\");\n}\n",
        "toml" => "[package]\nname = \"margin\"\nversion = \"0.1.0\"\n",
        "typescript" => "const x: number = 1;\ninterface A { b: string }\n",
        "tsx" => "const a = <div className=\"x\">{1 + 1}</div>;\n",
        "javascript" => "const f = (a) => a + 1;\nclass A { m() { return `x${1}`; } }\n",
        "python" => "def f(x):\n    return [i for i in range(x)]\n",
        "bash" => "if [ -f \"$1\" ]; then\n  echo \"$HOME\"\nfi\n",
        "markdown" => "# Title\n\nSome *text* and `code`.\n\n- one\n- two\n",
        "markdown_inline" => "Some *text* and `code` and [a link](https://example.com).",
        "html" => "<!doctype html>\n<html><body><p class=\"a\">Hi</p></body></html>\n",
        "css" => "body { margin: 0; color: #fff; }\n.a > b:hover { top: 1px; }\n",
        "yaml" => "name: margin\nitems:\n  - one\n  - \"two\"\nenabled: true\n",
        "sql" => "SELECT id, name FROM users WHERE id = 1;\n",
        "xml" => "<?xml version=\"1.0\"?>\n<a b=\"c\"><d>text</d></a>\n",
        "go" => "package main\n\nfunc main() {\n\tx := 1\n\t_ = x\n}\n",
        "swift" => "let x: Int = 1\nfunc f() -> Int { return x }\n",
        "dockerfile" => "FROM rust:1.83\nRUN cargo build\n",
        _ => return None,
    })
}

// The Markdown extension's exporter, through the core's export service.

fn is_markdown() -> bool {
    manifest_json().is_some_and(|m| m["id"] == "markdown")
}

/// The theme JSON an exporter gets, with the values of the core's own tokens.
fn export_theme(tokens: &theme::Tokens) -> String {
    let mut json = margin::webext::bridge::theme_vars(tokens);
    json["sizes"] = serde_json::json!({ "prose": 14, "code": 14 });
    json["syntax"] = serde_json::json!({ "keyword": "#9b2393", "string": "#c41a16", "number": "#1c00cf", "property": "#0b4f79" });
    json.to_string()
}

#[test]
fn markdown_lists_html_and_pdf_and_exports_a_fixture_through_its_own_module() {
    use std::sync::Arc;

    use margin::component::imports::Imports;
    use margin::export::text::{TextProducer, Themes};
    use margin::export::{ErrorKind, export};

    if !is_markdown() {
        eprintln!("not the Markdown extension; nothing to check");
        return;
    }
    isolate();
    let editor = editors().unwrap().remove(0);
    let formats: Vec<(&str, &str)> = editor
        .exports
        .iter()
        .map(|f| (f.id.as_str(), f.label.as_str()))
        .collect();
    assert_eq!(formats, [("html", "Web page"), ("pdf", "PDF")]);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pic.png"), png()).unwrap();
    let document = dir.path().join("note.md");
    let text = "# Title\n\nSee [the title](#title) and [a site](https://example.com).\n\n\
![a picture](pic.png)\n\n![cat](cat.png)\n\n![web](https://example.com/a.png)\n\n\
```json\n{\"a\": 1}\n```\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nnot a diagram\n```\n\n\
<script>alert(1)</script>\n";
    std::fs::write(&document, "on disk").unwrap();

    let runtime = margin::component::shared().expect("the component runtime");
    let figures = margin::editors::blocks::view::figure_modules(&editor, &runtime);
    let diagram_theme = |tokens: theme::Tokens| {
        let surface = margin::editors::blocks::view::code_surface(&tokens);
        margin::editors::blocks::diagram::DiagramTheme::from_tokens(&tokens, surface)
    };
    let imports = Arc::new(Imports::new(
        figures,
        (
            diagram_theme(theme::Tokens::light()),
            diagram_theme(theme::Tokens::dark()),
        ),
        None,
        vec![margin::languages::Names::new("json", &["jsonc"], &["json"])],
    ));
    let themes = Themes {
        light: export_theme(&theme::Tokens::light()),
        dark: export_theme(&theme::Tokens::dark()),
    };
    let body = text.to_string();
    let producer = TextProducer::for_editor(
        &editor,
        Some(document.clone()),
        "note.md".into(),
        Arc::new(move || body.clone()),
        themes,
        Some(imports),
    )
    .expect("an exporter");

    let target = dir.path().join("note.html");
    let done = export(
        &producer,
        "html",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(120),
    )
    .unwrap();
    let html = std::fs::read_to_string(&target).unwrap();
    assert_eq!(done.bytes, html.len());
    assert!(html.starts_with("<!DOCTYPE html>"), "{}", &html[..80]);
    assert!(html.contains("<h1 id=\"title\""));
    assert!(html.contains("<a href=\"#title\">the title</a>"));
    assert!(html.contains("<a href=\"https://example.com\">a site</a>"));
    assert!(html.contains("<img src=\"data:image/png;base64,"));
    assert!(html.contains("<span class=\"x-string\">") || html.contains("<span class=\"x-"));
    // The flowchart is two data images, one for each appearance, and the page loads nothing.
    assert!(
        html.contains("<picture><source media=\"(prefers-color-scheme: dark)\" srcset=\"data:image/svg+xml;base64,")
    );
    assert_eq!(html.matches("<picture>").count(), 1);
    for (at, _) in html.match_indices(" src=\"") {
        assert!(html[at + 6..].starts_with("data:"));
    }
    assert!(!html.contains("<script"));
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(html.contains("--bg-editor:"));
    assert!(html.contains("@media (prefers-color-scheme:dark)"));
    let warnings = &done.warnings;
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert_eq!(
        warnings[0],
        "The image cat.png was not found, so its alt text is shown."
    );
    assert_eq!(
        warnings[1],
        "The image at https://example.com/a.png is on the web, so it was left out and its alt text is shown."
    );
    assert!(
        warnings[2].starts_with("The mermaid diagram on line 20 could not be drawn ("),
        "{warnings:?}"
    );
    // The file on disk is the person's, and a second export without force is refused.
    assert_eq!(std::fs::read_to_string(&document).unwrap(), "on disk");
    let again = export(
        &producer,
        "html",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(120),
    )
    .unwrap_err();
    assert_eq!(again.kind, ErrorKind::FileExists, "{again}");
}

// The Code extension's exporter, through the core's export service.

fn is_code() -> bool {
    manifest_json().is_some_and(|m| m["id"] == "code")
}

#[test]
fn code_lists_html_and_pdf_and_exports_a_rust_file_through_its_own_module() {
    use std::sync::Arc;

    use margin::component::imports::Imports;
    use margin::export::export;
    use margin::export::text::{TextProducer, Themes};

    if !is_code() {
        eprintln!("not the Code extension; nothing to check");
        return;
    }
    isolate();
    let editor = editors().unwrap().remove(0);
    let formats: Vec<(&str, &str)> = editor
        .exports
        .iter()
        .map(|f| (f.id.as_str(), f.label.as_str()))
        .collect();
    assert_eq!(formats, [("html", "Web page"), ("pdf", "PDF")]);

    // The real grammars, so the core's highlighter marks the keywords.
    let mut names = Vec::new();
    for language in &editor.languages {
        if language.grammar.is_some() {
            margin::languages::register(language).unwrap();
        }
        let extensions: Vec<&str> = language.extensions.iter().map(String::as_str).collect();
        names.push(margin::languages::Names::new(
            &language.id,
            &[],
            &extensions,
        ));
    }
    let imports = Arc::new(Imports::new(
        Vec::new(),
        (
            margin::editors::blocks::diagram::DiagramTheme::from_tokens(
                &theme::Tokens::light(),
                margin::editors::blocks::view::code_surface(&theme::Tokens::light()),
            ),
            margin::editors::blocks::diagram::DiagramTheme::from_tokens(
                &theme::Tokens::dark(),
                margin::editors::blocks::view::code_surface(&theme::Tokens::dark()),
            ),
        ),
        None,
        names,
    ));
    let dir = tempfile::tempdir().unwrap();
    let export_as = |name: &str, on_disk: &str, text: &str, format: &str| {
        let document = dir.path().join(name);
        std::fs::write(&document, on_disk).unwrap();
        let body = text.to_string();
        let producer = TextProducer::for_editor(
            &editor,
            Some(document),
            name.into(),
            Arc::new(move || body.clone()),
            Themes {
                light: export_theme(&theme::Tokens::light()),
                dark: export_theme(&theme::Tokens::dark()),
            },
            Some(imports.clone()),
        )
        .expect("an exporter");
        let target = dir.path().join(format!("{name}.{format}"));
        let done = export(
            &producer,
            format,
            &Default::default(),
            &target,
            false,
            Duration::from_secs(120),
        )
        .unwrap();
        (std::fs::read(&target).unwrap(), done.warnings)
    };

    // A keyword of a Rust file has the keyword colour, and the unsaved text is what is exported.
    let (bytes, warnings) = export_as(
        "main.rs",
        "on disk",
        "fn main() { let n = 1; } // unsaved\n",
        "html",
    );
    let html = String::from_utf8(bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(
        html.contains("<span class=\"x-keyword\">fn</span>"),
        "{html}"
    );
    assert!(html.contains("--s-keyword:#9b2393"));
    assert!(html.contains("// unsaved"));
    assert!(!html.contains("on disk"));
    assert!(html.contains("@media (prefers-color-scheme:dark)"));

    // Cargo.lock is TOML, and no file reference leaves the page.
    let (bytes, _) = export_as(
        "Cargo.lock",
        "",
        "[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n",
        "html",
    );
    let lock = String::from_utf8(bytes).unwrap();
    assert!(lock.contains("<span class=\"x-string\">"), "{lock}");
    for page in [&html, &lock] {
        for pattern in [" src=", " href=", "url(", "@import", "<link"] {
            assert!(!page.contains(pattern), "{pattern} in {page}");
        }
    }

    // A file with markup in it shows the markup as text. The PDF is printed by the app, so the
    // exporter's own tests cover its stylesheet.
    let hostile = "const a = \"<script>alert(1)</script>\"; // </pre> &amp; <!--\n";
    let (bytes, _) = export_as("x.ts", "", hostile, "html");
    let page = String::from_utf8(bytes).unwrap();
    assert!(!page.contains("<script"), "{page}");
    assert!(!page.contains("<!--"));
    assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert_eq!(page.matches("</pre>").count(), 1);

    // A language Code does not contribute still gets numbered lines, no colours and no warning.
    let (bytes, warnings) = export_as("app.js", "", "const a = 1;\n", "html");
    let js = String::from_utf8(bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!js.contains("<span class=\"x-"), "{js}");
    assert!(js.contains("const a = 1;"));
    assert!(js.contains("counter(n)"));

    // A dotfile is shell.
    let (bytes, warnings) = export_as(".bashrc", "", "export A=\"b\"\n", "html");
    let rc = String::from_utf8(bytes).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(rc.contains("<span class=\"x-"), "{rc}");
}

/// The real grammars and names of the Code extension, the way the app registers them.
fn code_imports() -> (
    margin::extensions::manifest::FileEditor,
    std::sync::Arc<margin::component::imports::Imports>,
) {
    use margin::component::imports::Imports;

    isolate();
    let editor = editors().unwrap().remove(0);
    let mut names = Vec::new();
    for language in &editor.languages {
        if language.grammar.is_some() {
            margin::languages::register(language).unwrap();
        }
        let extensions: Vec<&str> = language.extensions.iter().map(String::as_str).collect();
        let aliases: Vec<&str> = language.aliases.iter().map(String::as_str).collect();
        names.push(margin::languages::Names::new(
            &language.id,
            &aliases,
            &extensions,
        ));
    }
    let imports = Imports::new(
        Vec::new(),
        (
            margin::editors::blocks::diagram::DiagramTheme::from_tokens(
                &theme::Tokens::light(),
                margin::editors::blocks::view::code_surface(&theme::Tokens::light()),
            ),
            margin::editors::blocks::diagram::DiagramTheme::from_tokens(
                &theme::Tokens::dark(),
                margin::editors::blocks::view::code_surface(&theme::Tokens::dark()),
            ),
        ),
        None,
        names,
    );
    (editor, std::sync::Arc::new(imports))
}

#[test]
fn code_exports_yaml_sql_xml_go_swift_and_dockerfiles_with_colours() {
    use margin::export::export;
    use margin::export::text::{TextProducer, Themes};
    use std::sync::Arc;

    if !is_code() {
        eprintln!("not the Code extension; nothing to check");
        return;
    }
    let (editor, imports) = code_imports();
    let dir = tempfile::tempdir().unwrap();
    // The shared test theme has four colours. The app's theme also colours tags.
    let themed = |tokens: &theme::Tokens| {
        let mut json: serde_json::Value = serde_json::from_str(&export_theme(tokens)).unwrap();
        json["syntax"]["tag"] = serde_json::json!("#7a3e9d");
        json.to_string()
    };
    // The file name goes through the manifest to the highlighter the editor uses.
    let cases: [(&str, &str, &[&str]); 8] = [
        (
            "a.yaml",
            "name: margin\nitems:\n  - \"two\"\n",
            &["x-property", "x-string"],
        ),
        ("a.yml", "name: margin\nenabled: true\n", &["x-property"]),
        (
            "q.sql",
            "SELECT id FROM users WHERE id = 1;\n",
            &["x-keyword"],
        ),
        ("a.xml", "<a b=\"c\"><d>text</d></a>\n", &["x-tag"]),
        (
            "main.go",
            "package main\n\nfunc main() {}\n",
            &["x-keyword"],
        ),
        ("a.swift", "let x: Int = 1\nfunc f() {}\n", &["x-keyword"]),
        (
            "Dockerfile",
            "FROM rust:1.83\nRUN cargo build\n",
            &["x-keyword"],
        ),
        ("api.dockerfile", "FROM rust:1.83\n", &["x-keyword"]),
    ];
    for (name, text, expected) in cases {
        let body = text.to_string();
        let producer = TextProducer::for_editor(
            &editor,
            Some(dir.path().join(name)),
            name.into(),
            Arc::new(move || body.clone()),
            Themes {
                light: themed(&theme::Tokens::light()),
                dark: themed(&theme::Tokens::dark()),
            },
            Some(imports.clone()),
        )
        .expect("an exporter");
        let target = dir.path().join(format!("{name}.html"));
        let done = export(
            &producer,
            "html",
            &Default::default(),
            &target,
            false,
            Duration::from_secs(120),
        )
        .unwrap();
        assert!(done.warnings.is_empty(), "{name}: {:?}", done.warnings);
        let html = std::fs::read_to_string(&target).unwrap();
        assert!(
            expected
                .iter()
                .any(|class| html.contains(&format!("<span class=\"{class}\">"))),
            "{name} has none of {expected:?}: {html}"
        );
    }
}

#[test]
fn code_blocks_in_the_new_languages_are_highlighted_in_markdown() {
    use margin::component::imports::Highlighters;

    if !is_code() {
        eprintln!("not the Code extension; nothing to check");
        return;
    }
    let (_, imports) = code_imports();
    let samples = [
        ("yaml", "name: margin\nenabled: true\n"),
        ("yml", "name: margin\nenabled: true\n"),
        ("sql", "SELECT id FROM users WHERE id = 1;\n"),
        ("xml", "<a b=\"c\"><d>text</d></a>\n"),
        ("go", "package main\n\nfunc main() {}\n"),
        ("golang", "package main\n\nfunc main() {}\n"),
        ("swift", "let x: Int = 1\nfunc f() {}\n"),
        ("dockerfile", "FROM rust:1.83\nRUN cargo build\n"),
        ("docker", "FROM rust:1.83\nRUN cargo build\n"),
    ];
    let mut pool = Highlighters::default();
    for (fence, code) in samples {
        let captures = imports.highlight(&mut pool, fence, code);
        assert!(
            captures.is_some_and(|c| !c.is_empty()),
            "```{fence} is not highlighted"
        );
    }
}

// The HTML extension's exporter, through the core's export service.

fn is_html() -> bool {
    manifest_json().is_some_and(|m| m["id"] == "html")
}

/// An HTML producer whose tab holds `text`, for a document at `document` (or untitled).
fn html_producer(document: Option<PathBuf>, text: &str) -> margin::export::text::TextProducer {
    use std::sync::Arc;

    use margin::export::text::{TextProducer, Themes};

    let editor = editors().unwrap().remove(0);
    let themes = Themes {
        light: export_theme(&theme::Tokens::light()),
        dark: export_theme(&theme::Tokens::dark()),
    };
    let body = text.to_string();
    TextProducer::for_editor(
        &editor,
        document,
        "page.html".into(),
        Arc::new(move || body.clone()),
        themes,
        None,
    )
    .expect("an exporter")
}

#[test]
fn html_lists_a_web_page_and_a_pdf() {
    if !is_html() {
        eprintln!("not the HTML extension; nothing to check");
        return;
    }
    isolate();
    let editor = editors().unwrap().remove(0);
    let formats: Vec<(&str, &str)> = editor
        .exports
        .iter()
        .map(|f| (f.id.as_str(), f.label.as_str()))
        .collect();
    assert_eq!(formats, [("html", "Web page"), ("pdf", "PDF")]);
}

#[test]
fn html_exports_the_tabs_text_with_its_files_inside_and_warns_about_the_web() {
    use margin::export::export;

    if !is_html() {
        eprintln!("not the HTML extension; nothing to check");
        return;
    }
    isolate();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("pic.png"), png()).unwrap();
    std::fs::write(
        dir.path().join("site.css"),
        "p { background: url(pic.png) }",
    )
    .unwrap();
    let document = dir.path().join("page.html");
    std::fs::write(&document, "<p>on disk</p>").unwrap();
    let text = "<html><head><link rel=\"stylesheet\" href=\"site.css\"><link rel=\"stylesheet\" href=\"https://example.com/a.css\"></head>\
<body><p>unsaved text</p><img src=\"pic.png\"><img src=\"gone.png\"><img src=\"https://example.com/b.png\"><img src=\"https://example.com/b.png\"></body></html>";
    let producer = html_producer(Some(document.clone()), text);

    let target = dir.path().join("out.html");
    let done = export(
        &producer,
        "html",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(60),
    )
    .unwrap();
    let html = std::fs::read_to_string(&target).unwrap();
    // S6: the tab's text, with the file on disk untouched.
    assert!(html.contains("<p>unsaved text</p>"), "{html}");
    assert!(!html.contains("on disk"));
    assert_eq!(
        std::fs::read_to_string(&document).unwrap(),
        "<p>on disk</p>"
    );
    // The files went in, and the web addresses stayed.
    assert!(html.contains("<img src=\"data:image/png;base64,"), "{html}");
    assert!(
        html.contains("p { background: url(data:image/png;base64,"),
        "{html}"
    );
    assert!(html.contains("href=\"https://example.com/a.css\""));
    // S2 and S5: one warning for each distinct address and for the missing file, in order.
    assert_eq!(done.warnings.len(), 3, "{:?}", done.warnings);
    assert_eq!(
        done.warnings[0],
        "The page loads https://example.com/a.css. The export leaves it as it is and does not load it."
    );
    assert!(
        done.warnings[1].starts_with("The file gone.png could not be included ("),
        "{:?}",
        done.warnings
    );
    assert!(html.contains("<img src=\"gone.png\">"));
    assert_eq!(
        done.warnings[2],
        "The page loads https://example.com/b.png. The export leaves it as it is and does not load it."
    );
}

#[test]
fn html_exports_a_page_with_one_viewport_meta() {
    use margin::export::export;

    if !is_html() {
        eprintln!("not the HTML extension; nothing to check");
        return;
    }
    isolate();
    let dir = tempfile::tempdir().unwrap();
    let viewport = "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">";
    let without = html_producer(
        None,
        "<html><head><title>t</title></head><body>hi</body></html>",
    );
    let target = dir.path().join("a.html");
    export(
        &without,
        "html",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(60),
    )
    .unwrap();
    let html = std::fs::read_to_string(&target).unwrap();
    assert_eq!(html.matches("name=\"viewport\"").count(), 1, "{html}");
    assert_eq!(html.matches(viewport).count(), 1, "{html}");

    let own = "<meta name=\"viewport\" content=\"width=600\">";
    let with = html_producer(
        None,
        &format!("<html><head>{own}</head><body>hi</body></html>"),
    );
    let target = dir.path().join("b.html");
    export(
        &with,
        "html",
        &Default::default(),
        &target,
        false,
        Duration::from_secs(60),
    )
    .unwrap();
    let html = std::fs::read_to_string(&target).unwrap();
    assert_eq!(html.matches("name=\"viewport\"").count(), 1, "{html}");
    assert!(html.contains(own), "{html}");
}

// The Media extension's guest, driven through the core's bar.

const SEEK: u32 = 2;
const MUTE: u32 = 3;

fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 40, 30);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[200u8; 40 * 30 * 4]).unwrap();
    writer.finish().unwrap();
    out
}

fn setup(cx: &mut TestAppContext) {
    // The worker is a thread, so the test waits on it in real time.
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        theme::apply(theme::Appearance::Light, cx);
        ExtensionHost::init_with(load_extension(&extension()).unwrap(), cx);
    });
}

/// Opens `bytes` as `name` with the real extension's controls.
fn open(
    cx: &mut TestAppContext,
    name: &str,
    bytes: &[u8],
    kind: MediaKind,
) -> (
    gpui::Entity<MediaView>,
    gpui::Entity<MediaBar>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(name);
    std::fs::write(&file, bytes).unwrap();
    let preview = cx.new(|cx| MediaView::new(file, kind, cx));
    cx.update(|cx| attach(&preview, cx));
    let bar = preview.read_with(cx, |p, _| p.bar().unwrap().clone());
    (preview, bar, dir)
}

/// Runs the executor until `ready` holds. The worker is a thread, so this also waits.
fn wait_until(cx: &mut TestAppContext, what: &str, ready: impl Fn(&mut TestAppContext) -> bool) {
    for _ in 0..500 {
        // The element's timers (loading, the throttle) run on the test clock.
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn texts(bar: &MediaBar) -> Vec<String> {
    bar.controls()
        .iter()
        .filter_map(|c| match &c.widget {
            wit::Widget::Label(l) => Some(l.text.clone()),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_guest_lays_out_the_image_footer(cx: &mut TestAppContext) {
    if !is_media() {
        return;
    }
    setup(cx);
    let (_preview, bar, _dir) = open(cx, "a.png", &png(), MediaKind::Image);
    wait_until(cx, "the first layout", |cx| {
        bar.read_with(cx, |b, _| !b.controls().is_empty())
    });
    // The first layout may come from the state the element had before it decoded, so wait
    // for the one that knows the picture.
    wait_until(cx, "the picture's facts", |cx| {
        bar.read_with(cx, |b, _| {
            texts(b).iter().any(|t| t.starts_with("40 × 30 px"))
        })
    });
    let texts = bar.read_with(cx, |b, _| texts(b));
    assert!(texts.iter().any(|t| t.ends_with("· PNG")), "{texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("Fit")), "{texts:?}");
    assert_eq!(bar.read_with(cx, |b, _| b.bar_height()), 28.);
}

/// A slider the way the guest draws the seek bar of a video, on a bar of an image. The
/// audio player needs the main thread, which a test does not have, so the element is an
/// image. The guest answers a seek press whatever the kind, once the element is ready.
fn with_seek_bar(cx: &mut TestAppContext, bar: &gpui::Entity<MediaBar>) -> wit::Control {
    let control = wit::Control {
        id: SEEK,
        rect: wit::Rect {
            x: 94.,
            y: 10.,
            w: 200.,
            h: 16.,
        },
        widget: wit::Widget::Slider(wit::Slider {
            value: 0.,
            max: 100.,
        }),
        enabled: true,
    };
    bar.update(cx, |b, _| {
        b.place_for_tests(
            Bounds::new(point(px(0.), px(0.)), gpui::size(px(404.), px(36.))),
            vec![control.clone()],
        );
    });
    control
}

#[gpui::test]
fn a_drag_sends_one_press_for_each_frame_and_the_seek_arrives(cx: &mut TestAppContext) {
    if !is_media() {
        return;
    }
    setup(cx);
    let (_preview, bar, _dir) = open(cx, "a.png", &png(), MediaKind::Image);
    wait_until(cx, "the element to be ready for the guest", |cx| {
        bar.read_with(cx, |b, _| {
            texts(b).iter().any(|t| t.starts_with("40 × 30 px"))
        })
    });
    let control = with_seek_bar(cx, &bar);
    bar.update(cx, |b, cx| {
        b.begin_drag(&control, px(control.rect.x + control.rect.w / 2.), cx)
    });
    // Fifty pointer moves inside one frame.
    for i in 0..50 {
        bar.update(cx, |b, cx| {
            b.drag_move(
                &MouseMoveEvent {
                    position: point(
                        px(control.rect.x + control.rect.w * (i as f32 / 100.)),
                        px(0.),
                    ),
                    pressed_button: Some(MouseButton::Left),
                    modifiers: Modifiers::default(),
                },
                cx,
            )
        });
    }
    assert_eq!(
        bar.read_with(cx, |b, _| b.sent().1),
        0,
        "no press before the frame"
    );
    // The frame: one press, with the newest value. The thumb is already there.
    bar.update(cx, |b, _| b.flush_press());
    assert_eq!(bar.read_with(cx, |b, _| b.sent().1), 1);
    wait_until(cx, "the seek to come back", |cx| {
        bar.read_with(cx, |b, _| !b.applied().is_empty())
    });
    let applied = bar.read_with(cx, |b, _| b.applied().to_vec());
    // 49 of 100 points along a 200 point slider of 100 seconds.
    assert!(
        matches!(applied[..], [wit::Command::Seek(s)] if (s - 49.).abs() < 0.01),
        "{applied:?}"
    );
    // Nothing else was pending, so the next frame sends nothing.
    bar.update(cx, |b, _| b.flush_press());
    assert_eq!(bar.read_with(cx, |b, _| b.sent().1), 1);
}

#[gpui::test]
fn a_stale_layout_is_dropped_but_its_commands_still_apply(cx: &mut TestAppContext) {
    if !is_media() {
        return;
    }
    setup(cx);
    let (_preview, bar, _dir) = open(cx, "a.png", &png(), MediaKind::Image);
    wait_until(cx, "the first layout", |cx| {
        bar.read_with(cx, |b, _| !b.controls().is_empty())
    });
    let before = bar.read_with(cx, |b, _| b.controls().len());
    bar.update(cx, |b, cx| {
        // An answer for a version the core has moved past.
        b.skip_versions_for_tests(5);
        let stale = Reply {
            layout: wit::Layout {
                controls: Vec::new(),
                bar_height: 0.,
                max_hz: 4,
            },
            commands: vec![wit::Command::ToggleMute],
        };
        b.on_update(
            Update::Answer {
                version: 1,
                answer: stale,
            },
            cx,
        );
    });
    assert_eq!(
        bar.read_with(cx, |b, _| b.controls().len()),
        before,
        "layout kept"
    );
    assert!(
        matches!(
            bar.read_with(cx, |b, _| b.applied().to_vec())[..],
            [wit::Command::ToggleMute]
        ),
        "command applied"
    );
}

#[gpui::test]
fn a_stopped_guest_shows_restart_and_restart_brings_the_controls_back(cx: &mut TestAppContext) {
    if !is_media() {
        return;
    }
    setup(cx);
    let (_preview, bar, _dir) = open(cx, "a.png", &png(), MediaKind::Image);
    wait_until(cx, "the first layout", |cx| {
        bar.read_with(cx, |b, _| !b.controls().is_empty())
    });
    bar.update(cx, |b, cx| {
        b.on_update(Update::Stopped(GuestError::Trapped("test".into())), cx)
    });
    assert!(bar.read_with(cx, |b, _| b.stopped().is_some()));
    bar.update(cx, |b, cx| b.restart(cx));
    assert!(bar.read_with(cx, |b, _| b.stopped().is_none()));
    bar.update(cx, |b, _| b.clear_layout_for_tests());
    wait_until(cx, "the controls again", |cx| {
        bar.read_with(cx, |b, _| !b.controls().is_empty())
    });
    // A press after the restart reaches the new instance and comes back as a command.
    bar.update(cx, |b, cx| b.press(MUTE, 0., cx));
    bar.update(cx, |b, _| b.flush_press());
    wait_until(cx, "the mute command", |cx| {
        bar.read_with(cx, |b, _| !b.applied().is_empty())
    });
}

// The Markdown extension's guest, driven through the core's blocks view.

mod markdown {
    use super::*;
    use gpui::{Context, IntoElement, Render, VisualTestContext, Window, div};
    use gpui::{ParentElement as _, Styled as _};
    use gpui_component::input::{self, EditorState};
    use margin::editors::blocks::{BlocksEnv, BlocksView, doc::Kind};

    /// How long a test waits for the guest or a diagram. Long, because a slow CI machine
    /// runs many tests at once. The modules are compiled before the first test starts.
    const LIMIT: Duration = Duration::from_secs(120);

    fn is_markdown() -> bool {
        manifest_json().is_some_and(|m| m["id"] == "markdown")
    }

    /// The rendered view with the code editor beside it, out of sight, as the text editor
    /// holds them, so undo reaches the editor's history.
    struct Host {
        state: gpui::Entity<EditorState>,
        md: Option<gpui::Entity<BlocksView>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .relative()
                .children(self.md.clone())
                .child(
                    div()
                        .absolute()
                        .size_0()
                        .overflow_hidden()
                        .child(input::Editor::new(&self.state)),
                )
        }
    }

    fn env() -> BlocksEnv {
        isolate();
        let editors = editors().unwrap();
        let mut env =
            BlocksEnv::from_editor(&editors[0]).expect("a component editor with a module");
        // Compile each module once, before any test starts a guest, and leave the compiled copy
        // in the cache. Without this the first tests all miss the cache together and compile the
        // guest at the same time, and the compile of the 22 MB renderer starves the tests that
        // are already waiting. Every test then reads the cache, so what `LIMIT` times is the
        // guest and not the compiler. The first caller compiles on its own test thread and the others
        // wait here, outside any `LIMIT` loop.
        static WARM: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        WARM.get_or_init(|| {
            let editor = &editors[0];
            let spec = editor.component.as_ref().expect("a component editor");
            let modules = std::iter::once(&spec.module)
                .chain(spec.modules.iter().map(|(_, m)| &m.module))
                .map(|module| editor.folder.join(module));
            for module in modules {
                env.runtime
                    .load(&env.env.id, &env.env.version, &module)
                    .expect("the module compiles");
            }
        });
        // One renderer for the whole run: compiling the 22 MB module takes a while in a debug
        // build, and each test would do it again.
        type Figures = Vec<(String, std::sync::Arc<margin::component::figure::Figure>)>;
        static FIGURES: std::sync::OnceLock<Figures> = std::sync::OnceLock::new();
        env.figures = FIGURES.get_or_init(|| env.figures.clone()).clone();
        env
    }

    fn open<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<BlocksView>, &'a mut VisualTestContext) {
        let (_, md, cx) = open_host(text, cx);
        (md, cx)
    }

    fn open_host<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        gpui::Entity<Host>,
        gpui::Entity<BlocksView>,
        &'a mut VisualTestContext,
    ) {
        open_host_with(text, false, cx)
    }

    /// `prose` builds the editor state as the text tab builds it for Markdown.
    fn open_host_with<'a>(
        text: &str,
        prose: bool,
        cx: &'a mut TestAppContext,
    ) -> (
        gpui::Entity<Host>,
        gpui::Entity<BlocksView>,
        &'a mut VisualTestContext,
    ) {
        // The worker is a thread, so the test waits on it in real time.
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
            margin::editors::blocks::bind_keys(cx);
        });
        let (text, env) = (text.to_string(), env());
        let (host, cx) = cx.add_window_view(move |window, cx| {
            let state = cx.new(|cx| {
                let state = EditorState::new(window, cx);
                if !prose {
                    return state.default_value(text);
                }
                state
                    .tab_size(input::TabSize {
                        tab_size: 4,
                        hard_tabs: false,
                    })
                    .default_value(text)
                    .language("markdown")
                    .line_number(false)
                    .soft_wrap(true)
                    .indent_guides(false)
                    .folding(false)
            });
            let md = cx.new(|cx| {
                let mut md = BlocksView::new(state.clone(), None, window, cx);
                md.set_guest(env, window, cx);
                md
            });
            Host {
                state,
                md: Some(md),
            }
        });
        let md = host.read_with(cx, |h, _| h.md.clone().expect("the view"));
        settle(&md, cx);
        (host, md, cx)
    }

    /// Waits for the guest to read the text and answer every change.
    fn settle(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) {
        let start = Instant::now();
        while start.elapsed() < LIMIT {
            cx.run_until_parked();
            if md.read_with(cx, |md, _| md.is_idle()) {
                return;
            }
            if let Some(why) = md.read_with(cx, |md, _| md.stopped().map(String::from)) {
                panic!("the Markdown guest stopped: {why}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the Markdown guest did not answer");
    }

    fn source(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> String {
        md.read_with(cx, |md, _| md.doc().src.clone())
    }

    fn state_text(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> String {
        let text = source(md, cx);
        md.read_with(cx, |md, cx| {
            assert_eq!(md.editor_text(cx), text, "the view and the editor differ");
        });
        text
    }

    /// Types one character at a time and waits for the guest after each, as a person types:
    /// keys come tens of milliseconds apart and the guest answers in a few.
    fn type_text(md: &gpui::Entity<BlocksView>, text: &str, cx: &mut VisualTestContext) {
        for ch in text.chars() {
            md.update_in(cx, |md, window, cx| {
                md.type_for_capture(&ch.to_string(), window, cx)
            });
            settle(md, cx);
        }
    }

    fn select(md: &gpui::Entity<BlocksView>, at: usize, cx: &mut VisualTestContext) {
        md.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
    }

    fn undo(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) {
        dispatch(input::Undo, cx);
        settle(md, cx);
    }

    fn dispatch(action: impl gpui::Action, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
        cx.run_until_parked();
    }

    fn keys(md: &gpui::Entity<BlocksView>, keys: &str, cx: &mut VisualTestContext) {
        cx.simulate_keystrokes(keys);
        settle(md, cx);
    }

    fn kinds(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> Vec<Kind> {
        md.read_with(cx, |md, _| {
            md.doc().blocks.iter().map(|b| b.kind.clone()).collect()
        })
    }

    #[gpui::test]
    fn opening_and_saving_keeps_every_byte(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let messy = "---\ntitle: x\n---\r\n\r\n#   Odd   heading  \r\n\r\n* a\n   * b\n\n\n\n| a|b |\n|--|--|\n|1| 2|\n\n<div>raw</div>\n\n[ref]: http://x\n\ttabbed code\nend";
        let (md, cx) = open(messy, cx);
        assert_eq!(state_text(&md, cx), messy);
        assert!(md.read_with(cx, |md, _| md.doc().blocks.len() > 5));
        // Moving about changes nothing either.
        select(&md, 12, cx);
        keys(&md, "down down right left", cx);
        assert_eq!(state_text(&md, cx), messy);
    }

    #[gpui::test]
    fn a_block_sign_makes_a_heading_and_undo_takes_the_typing_back(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open("# Notes\n\nFirst.\n", cx);
        let end = source(&md, cx).len();
        select(&md, end, cx);
        type_text(&md, "### Plan", cx);
        assert_eq!(state_text(&md, cx), "# Notes\n\nFirst.\n\n### Plan");
        assert_eq!(kinds(&md, cx)[2], Kind::Heading(3));
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), "# Notes\n\nFirst.\n\n### ");
        undo(&md, cx);
        let text = state_text(&md, cx);
        assert!(!text.contains("###"), "{text:?}");
    }

    #[gpui::test]
    fn return_and_backspace_work_in_lists_and_quotes(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open("- one\n", cx);
        select(&md, 5, cx);
        keys(&md, "enter", cx);
        assert_eq!(state_text(&md, cx), "- one\n- \n");
        type_text(&md, "two", cx);
        assert_eq!(state_text(&md, cx), "- one\n- two\n");
        // Return on an empty item ends the list.
        keys(&md, "enter enter", cx);
        let text = state_text(&md, cx);
        assert!(text.starts_with("- one\n- two\n"), "{text:?}");
        assert!(!text.ends_with("- "), "{text:?}");
        // Backspace at the start of an item makes it a paragraph.
        let (md, cx) = open("- one\n", cx);
        select(&md, 2, cx);
        keys(&md, "backspace", cx);
        assert_eq!(state_text(&md, cx), "one\n");
        // Return at the end of a quote starts a paragraph below it, outside the quote.
        let (md, cx) = open("> said\n", cx);
        select(&md, 6, cx);
        keys(&md, "enter", cx);
        assert_eq!(state_text(&md, cx), "> said\n\n");
    }

    type Shape = Vec<(Kind, std::ops::Range<usize>)>;

    /// What "shown at once" means after one key and the guest settling: the list has one item
    /// per block, the caret is in a block (the wanted one, when given) and that block has been
    /// laid out. Returns the text and the blocks, to compare with a fresh open by `fresh`.
    fn shown_at_once(
        md: &gpui::Entity<BlocksView>,
        caret_in_block: Option<usize>,
        cx: &mut VisualTestContext,
    ) -> (String, Shape) {
        cx.run_until_parked();
        let text = source(md, cx);
        let shown: Shape = md.read_with(cx, |md, _| {
            md.doc()
                .blocks
                .iter()
                .map(|b| (b.kind.clone(), b.range.clone()))
                .collect()
        });
        let (caret, len) = md.read_with(cx, |md, _| (md.caret_block(), md.list_len()));
        assert_eq!(
            len,
            shown.len(),
            "the list has the wrong item count: {text:?}"
        );
        let caret = caret.unwrap_or_else(|| panic!("no caret in {text:?}"));
        if let Some(want) = caret_in_block {
            assert_eq!(caret, want, "the caret is in the wrong block: {text:?}");
        }
        let head = md.read_with(cx, |md, _| md.caret_offset());
        let range = &shown[caret].1;
        assert!(
            range.start <= head && head <= range.end,
            "the caret offset {head} is outside its block {range:?}: {text:?}"
        );
        assert!(
            md.read_with(cx, |md, _| md.block_bounds(caret)).is_some(),
            "the caret's block has no bounds: {text:?}"
        );
        assert!(
            md.read_with(cx, |md, _| md.painted_bounds(caret, 0))
                .is_some(),
            "the caret's block was never painted: {text:?}"
        );
        (text, shown)
    }

    /// The blocks a fresh open of `text` gives.
    fn fresh(text: &str, cx: &mut TestAppContext) -> Shape {
        let (md, cx) = open(text, cx);
        md.read_with(cx, |md, _| {
            md.doc()
                .blocks
                .iter()
                .map(|b| (b.kind.clone(), b.range.clone()))
                .collect()
        })
    }

    /// Opens `text`, puts the caret at `at`, presses Return and returns what was shown.
    fn after_return(
        text: &str,
        at: usize,
        caret_in_block: Option<usize>,
        cx: &mut TestAppContext,
    ) -> (String, Shape) {
        let (md, cx) = open(text, cx);
        select(&md, at, cx);
        keys(&md, "enter", cx);
        shown_at_once(&md, caret_in_block, cx)
    }

    fn assert_fresh(shown: (String, Shape), cx: &mut TestAppContext) {
        let (text, shown) = shown;
        assert_eq!(
            shown,
            fresh(&text, cx),
            "the blocks differ from a fresh open of {text:?}"
        );
    }

    #[gpui::test]
    fn return_shows_the_new_line_and_the_caret_at_once(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        // S1, S2 and S7.
        let mut seen = Vec::new();
        {
            let (md, vcx) = open("Hello", cx);
            select(&md, 5, vcx);
            keys(&md, "enter", vcx);
            assert_eq!(state_text(&md, vcx), "Hello\n");
            seen.push(shown_at_once(&md, Some(1), vcx));
            keys(&md, "enter", vcx);
            seen.push(shown_at_once(&md, Some(1), vcx));
            undo(&md, vcx);
            seen.push(shown_at_once(&md, Some(1), vcx));
            // Undo of the first Return: "Hello" with the caret at its end.
            undo(&md, vcx);
            assert_eq!(state_text(&md, vcx), "Hello");
            seen.push(shown_at_once(&md, Some(0), vcx));
            keys(&md, "enter", vcx);
            keys(&md, "backspace", vcx);
            assert_eq!(state_text(&md, vcx), "Hello");
            seen.push(shown_at_once(&md, Some(0), vcx));
        }
        for shown in seen {
            assert_fresh(shown, cx);
        }
    }

    #[gpui::test]
    fn return_in_an_empty_document_shows_a_line_and_the_caret(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let shown = {
            let (md, vcx) = open("", cx);
            select(&md, 0, vcx);
            keys(&md, "enter", vcx);
            assert_eq!(state_text(&md, vcx), "\n");
            shown_at_once(&md, None, vcx)
        };
        assert_fresh(shown, cx);
    }

    #[gpui::test]
    fn return_in_a_paragraph_a_heading_and_a_list_shows_the_line_at_once(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        // S4.
        // The bytes Return writes stay; the caret is where the "world" field starts, past the
        // space, not before it where no field is.
        let shown = {
            let (md, vcx) = open("Hello world", cx);
            select(&md, 5, vcx);
            keys(&md, "enter", vcx);
            let shown = shown_at_once(&md, Some(1), vcx);
            assert_eq!(shown.0, "Hello\n\n world");
            assert_eq!(md.read_with(vcx, |md, _| md.caret_offset()), 8);
            shown
        };
        assert_fresh(shown, cx);
        // S5.
        let shown = after_return("# Title", 7, Some(1), cx);
        assert_fresh(shown, cx);
        // S6.
        let shown = after_return("- one", 5, Some(1), cx);
        assert_fresh(shown, cx);
    }

    /// S9: a new, empty document, typed into and then Return, as a person does it.
    fn typed_then_return(prose: bool, ahead: bool, cx: &mut TestAppContext) {
        let shown = {
            let (_, md, vcx) = open_host_with("", prose, cx);
            select(&md, 0, vcx);
            if ahead {
                // Keys come faster than the guest answers.
                vcx.simulate_keystrokes("H e l l o enter");
                settle(&md, vcx);
            } else {
                type_text(&md, "Hello", vcx);
                keys(&md, "enter", vcx);
            }
            assert!(state_text(&md, vcx).starts_with("Hello\n"));
            shown_at_once(&md, Some(1), vcx)
        };
        assert_fresh(shown, cx);
    }

    #[gpui::test]
    fn r2_typing_ahead_then_return_shows_the_line(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        typed_then_return(false, true, cx);
    }

    #[gpui::test]
    fn r2_typing_then_return_shows_the_line(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        typed_then_return(false, false, cx);
    }

    #[gpui::test]
    fn r3_in_a_prose_editor_typing_ahead_then_return_shows_the_line(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        typed_then_return(true, true, cx);
    }

    #[gpui::test]
    fn r3_in_a_prose_editor_typing_then_return_shows_the_line(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        typed_then_return(true, false, cx);
    }

    /// Aleksandar's steps: a new, empty document, Return ten times, then type. Each Return
    /// shows an empty line and moves the caret down at once, and the text lands on line 11.
    fn ten_returns_then_text(ahead: bool, cx: &mut TestAppContext) {
        let mut seen = Vec::new();
        {
            let (_, md, vcx) = open_host_with("", true, cx);
            select(&md, 0, vcx);
            for n in 1..=10 {
                if ahead && n > 1 {
                    // Several keys before the guest answers: settle only every few.
                    vcx.simulate_keystrokes("enter");
                    if n % 4 != 0 {
                        continue;
                    }
                    settle(&md, vcx);
                } else {
                    keys(&md, "enter", vcx);
                }
                let (text, shape) = shown_at_once(&md, None, vcx);
                assert_eq!(text, "\n".repeat(n), "after {n} returns");
                assert_eq!(md.read_with(vcx, |md, _| md.caret_offset()), n);
                seen.push((text, shape));
            }
            settle(&md, vcx);
            let shown = shown_at_once(&md, None, vcx);
            assert_eq!(shown.0, "\n".repeat(10));
            seen.push(shown);
            // Typing now puts the text on line 11.
            keys(&md, "x", vcx);
            let shown = shown_at_once(&md, None, vcx);
            assert_eq!(shown.0, format!("{}x", "\n".repeat(10)));
            seen.push(shown);
            // Backspace takes the text away, then each empty line, one line up each.
            keys(&md, "backspace", vcx);
            for n in (0..10).rev() {
                let shown = shown_at_once(&md, None, vcx);
                assert_eq!(shown.0, "\n".repeat(n + 1));
                keys(&md, "backspace", vcx);
                assert_eq!(source(&md, vcx), "\n".repeat(n), "backspace {n}");
            }
        }
        for shown in seen {
            assert_fresh(shown, cx);
        }
    }

    #[gpui::test]
    fn ten_returns_in_an_empty_document_then_typing_one_by_one(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        ten_returns_then_text(false, cx);
    }

    #[gpui::test]
    fn ten_returns_in_an_empty_document_then_typing_ahead_of_the_guest(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        ten_returns_then_text(true, cx);
    }

    /// The top of the caret's block as last painted, and how many blocks are drawn.
    fn caret_top(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> (f32, usize, usize) {
        md.read_with(cx, |md, _| {
            let block = md.caret_block().expect("a caret");
            let top = md
                .painted_bounds(block, 0)
                .expect("the caret's block is painted")
                .origin
                .y
                .as_f32();
            (top, md.list_len(), md.doc().blocks.len())
        })
    }

    /// Text on the first line, ten Returns after it, then more text on the last line. After each
    /// Return the caret is one line lower at once, and while the second text is typed the line
    /// does not move and the number of drawn blocks does not change, after every key and every
    /// frame until the guest has answered.
    fn text_returns_text(first: &str, ahead: bool, cx: &mut TestAppContext) {
        let (_, md, vcx) = open_host_with("", true, cx);
        select(&md, 0, vcx);
        for ch in first.chars() {
            if ahead {
                vcx.simulate_keystrokes(&ch.to_string());
            } else {
                keys(&md, &ch.to_string(), vcx);
            }
        }
        settle(&md, vcx);
        let mut tops = vec![caret_top(&md, vcx).0];
        for n in 1..=10 {
            if ahead {
                vcx.simulate_keystrokes("enter");
            } else {
                keys(&md, "enter", vcx);
            }
            vcx.run_until_parked();
            let (top, list, blocks) = caret_top(&md, vcx);
            if !ahead {
                assert_eq!(list, blocks, "after {n} returns: list and blocks differ");
            }
            tops.push(top);
        }
        settle(&md, vcx);
        let (top, list, blocks) = caret_top(&md, vcx);
        assert_eq!(list, blocks);
        assert_eq!(
            md.read_with(vcx, |md, _| md.doc().src.matches('\n').count()),
            10
        );
        let steps: Vec<f32> = tops.windows(2).map(|w| w[1] - w[0]).collect();
        // Settled, every Return moved the caret down. With keys ahead of the guest the check
        // is on the end only, as the guest answers later.
        if !ahead {
            assert!(
                steps.iter().all(|s| *s > 0.),
                "the caret did not move down after every Return: {tops:?}"
            );
            // The first Return starts the empty line below the text, the second adds the gap
            // of the blank line, and each one after that adds an empty line of the same height.
            assert!(
                steps[2..].windows(2).all(|w| (w[0] - w[1]).abs() < 0.5),
                "the lines are not one empty line apart: {tops:?}"
            );
        }
        if !ahead {
            assert_eq!(
                tops[10], top,
                "the settled caret is not where Return left it"
            );
        }
        assert!(
            top > tops[0] + 9. * 27.,
            "the settled caret is too high: {top}"
        );
        // The second text: its line stays put, and so does the number of blocks.
        let (line, list, blocks) = (top, list, blocks);
        for ch in first.chars() {
            vcx.simulate_keystrokes(&ch.to_string());
            for _ in 0..40 {
                vcx.run_until_parked();
                let (top, l, b) = caret_top(&md, vcx);
                let n_lines = md.read_with(vcx, |md, _| md.doc().src.matches('\n').count());
                assert_eq!(n_lines, 10);
                assert_eq!(
                    (top, l, b),
                    (line, list, blocks),
                    "the line moved while typing {ch:?}: {:?}",
                    source(&md, vcx)
                );
                if md.read_with(vcx, |md, _| md.is_idle()) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        settle(&md, vcx);
        assert_eq!(caret_top(&md, vcx), (line, list, blocks));
    }

    #[gpui::test]
    fn text_then_ten_returns_then_text_one_key_at_a_time(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        text_returns_text("fdfd", false, cx);
    }

    #[gpui::test]
    fn text_then_ten_returns_then_text_ahead_of_the_guest(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        text_returns_text("fdfd", true, cx);
    }

    /// Ten Returns after text, then Backspace on the empty lines: each one takes the caret up,
    /// and undo brings the lines back with the caret below them.
    #[gpui::test]
    fn backspace_on_empty_lines_goes_up_and_undo_brings_them_back(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (_, md, vcx) = open_host_with("", true, cx);
        select(&md, 0, vcx);
        type_text(&md, "fdfd", vcx);
        for _ in 0..10 {
            keys(&md, "enter", vcx);
        }
        let mut tops = vec![caret_top(&md, vcx).0];
        // Backspace on the first empty line below the text goes up into the text, which is a
        // different step, so the loop stops before it.
        for n in (1..10).rev() {
            keys(&md, "backspace", vcx);
            assert_eq!(source(&md, vcx), format!("fdfd{}", "\n".repeat(n)));
            tops.push(caret_top(&md, vcx).0);
        }
        // Each Backspace takes the caret up and none moves it down.
        assert!(
            tops.windows(2).all(|w| w[1] < w[0]),
            "backspace did not take the caret up each time: {tops:?}"
        );
        let low = tops[0];
        undo(&md, vcx);
        assert!(source(&md, vcx).starts_with("fdfd"));
        let after = shown_at_once(&md, None, vcx);
        assert!(after.0.len() > 4, "undo did not bring a line back");
        assert!(
            caret_top(&md, vcx).0 > tops[9],
            "undo left the caret on the text"
        );
        assert!(caret_top(&md, vcx).0 <= low);
    }

    #[gpui::test]
    fn the_task_box_toggles_in_the_source(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open("- [ ] buy milk\n", cx);
        md.update_in(cx, |md, window, cx| md.toggle_task_for_tests(0, window, cx));
        settle(&md, cx);
        assert_eq!(state_text(&md, cx), "- [x] buy milk\n");
        select(&md, 0, cx);
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), "- [ ] buy milk\n");
    }

    #[gpui::test]
    fn paste_of_several_lines_at_the_end_of_a_block_makes_blocks(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open("Intro\n", cx);
        select(&md, 5, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("a\nb".into()));
        dispatch(input::Paste, cx);
        settle(&md, cx);
        assert_eq!(state_text(&md, cx), "Intro\n\na\nb\n");
        // Paste and Match Style gives the plain text.
        select(&md, 0, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("x".into()));
        dispatch(input::Paste, cx);
        settle(&md, cx);
        assert_eq!(state_text(&md, cx), "xIntro\n\na\nb\n");
    }

    const SRC: &str = "Intro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";

    fn table_ix(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> usize {
        md.read_with(cx, |md, _| {
            md.doc()
                .blocks
                .iter()
                .position(|b| matches!(b.kind, Kind::Table { .. }))
                .unwrap()
        })
    }

    fn caret_cell(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) -> (usize, usize) {
        md.read_with(cx, |md, _| {
            md.caret_cell().expect("the caret is in a table")
        })
    }

    #[gpui::test]
    fn the_bottom_bar_adds_a_row_and_undo_takes_it_back(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open(SRC, cx);
        let ix = table_ix(&md, cx);
        md.update_in(cx, |md, window, cx| md.add_table_row(ix, window, cx));
        settle(&md, cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&md, cx), (2, 0));
        // Typing goes into the new cell, with a space either side.
        type_text(&md, "x", cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}| x |  |\n"));
        // One undo step for the typing, one for the row.
        md.update_in(cx, |md, _, cx| md.end_typing(cx));
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n"));
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), SRC);
    }

    #[gpui::test]
    fn tab_in_the_last_cell_and_return_in_the_last_row_add_rows(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open(SRC, cx);
        select(&md, SRC.find("2 |").unwrap() + 1, cx);
        keys(&md, "tab", cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&md, cx), (2, 0));
        // Tab moves to the next cell; Return in the last row adds a row below, same column.
        keys(&md, "tab", cx);
        assert_eq!(caret_cell(&md, cx), (2, 1));
        keys(&md, "enter", cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n|  |  |\n"));
        assert_eq!(caret_cell(&md, cx), (3, 1));
        // Return above the last row moves down without an edit.
        select(&md, SRC.find("a |").unwrap() + 1, cx);
        keys(&md, "enter", cx);
        assert_eq!(caret_cell(&md, cx), (1, 0));
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n|  |  |\n"));
    }

    #[gpui::test]
    fn shortcuts_add_and_remove_rows_and_columns(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::view::AlignColumnCenter;
        let (md, cx) = open(SRC, cx);
        select(&md, SRC.find("1 |").unwrap(), cx);
        // ⌘↩: a row below, the caret in it in the same column.
        keys(&md, "cmd-enter", cx);
        assert_eq!(state_text(&md, cx), format!("{SRC}|  |  |\n"));
        assert_eq!(caret_cell(&md, cx), (2, 0));
        // ⇧⌘⌫ deletes it again; ⇧⌘↩ adds one above.
        keys(&md, "cmd-shift-backspace", cx);
        assert_eq!(state_text(&md, cx), SRC);
        assert_eq!(caret_cell(&md, cx), (1, 0));
        keys(&md, "cmd-shift-enter", cx);
        assert_eq!(
            state_text(&md, cx),
            "Intro\n\n| a | b |\n|---|---|\n|  |  |\n| 1 | 2 |\n"
        );
        assert_eq!(caret_cell(&md, cx), (1, 0));
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), SRC);
        // ⌥⌘→ and ⌥⌘←: columns right and left of the caret's, the caret in its row.
        select(&md, SRC.find("2 |").unwrap(), cx);
        keys(&md, "alt-cmd-right", cx);
        assert_eq!(
            state_text(&md, cx),
            "Intro\n\n| a | b |  |\n|---|---|---|\n| 1 | 2 |  |\n"
        );
        assert_eq!(caret_cell(&md, cx), (1, 2));
        keys(&md, "alt-cmd-left", cx);
        assert_eq!(
            state_text(&md, cx),
            "Intro\n\n| a | b |  |  |\n|---|---|---|---|\n| 1 | 2 |  |  |\n"
        );
        assert_eq!(caret_cell(&md, cx), (1, 2));
        // ⌥⇧⌘⌫ deletes the caret's column.
        keys(&md, "alt-cmd-shift-backspace", cx);
        assert_eq!(
            state_text(&md, cx),
            "Intro\n\n| a | b |  |\n|---|---|---|\n| 1 | 2 |  |\n"
        );
        dispatch(AlignColumnCenter, cx);
        settle(&md, cx);
        assert_eq!(
            state_text(&md, cx),
            "Intro\n\n| a | b |  |\n|---|---|:-:|\n| 1 | 2 |  |\n"
        );
        // Each change is one undo step.
        for _ in 0..4 {
            undo(&md, cx);
        }
        assert_eq!(state_text(&md, cx), SRC);
    }

    #[gpui::test]
    fn outside_a_table_the_keys_do_nothing(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open(SRC, cx);
        select(&md, 2, cx);
        keys(&md, "cmd-enter alt-cmd-right cmd-shift-backspace", cx);
        assert_eq!(state_text(&md, cx), SRC);
    }

    #[gpui::test]
    fn a_right_click_puts_the_caret_in_the_cell(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open(SRC, cx);
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let ix = table_ix(&md, cx);
        let bounds = md
            .read_with(cx, |md, _| md.painted_bounds(ix, 3))
            .expect("the cell was drawn");
        cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Default::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Default::default());
        cx.run_until_parked();
        assert_eq!(caret_cell(&md, cx), (1, 1));
    }

    fn drawn(
        md: &gpui::Entity<BlocksView>,
        ix: usize,
        field: usize,
        cx: &mut VisualTestContext,
    ) -> gpui::Bounds<gpui::Pixels> {
        md.read_with(cx, |md, _| md.painted_bounds(ix, field))
            .expect("the cell was drawn")
    }

    #[gpui::test]
    fn long_cell_text_wraps_inside_its_cell(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let long = "WebKitGTK 4.1 (2.44 or newer) for the renderer, with GStreamer plugins for the video and audio decoders";
        let src =
            format!("| Distribution | Notes |\n|---|---|\n| {long} | short |\n| next | row |\n");
        let (md, cx) = open(&src, cx);
        // The page is 1,024 wide now, so the pane is narrowed for the text to need a wrap.
        cx.simulate_resize(gpui::size(gpui::px(600.), gpui::px(600.)));
        for _ in 0..3 {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
        let ix = table_ix(&md, cx);
        let long_cell = drawn(&md, ix, 2, cx);
        let neighbour = drawn(&md, ix, 3, cx);
        let below = drawn(&md, ix, 4, cx);
        let line = drawn(&md, ix, 0, cx).size.height;
        assert!(
            long_cell.right() <= neighbour.left(),
            "the text runs into the next cell: {long_cell:?} {neighbour:?}"
        );
        assert!(
            long_cell.size.height > line,
            "the text did not wrap: {long_cell:?}"
        );
        assert!(
            below.top() >= long_cell.bottom(),
            "the next row starts inside the wrapped cell: {below:?} {long_cell:?}"
        );
    }

    fn redraw(cx: &mut VisualTestContext) {
        // The width of a resize reaches the table one frame later.
        for _ in 0..3 {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        }
    }

    #[gpui::test]
    fn a_short_table_has_one_line_per_cell_and_fits_the_page(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let src = "| Command | **Use** |\n|:--|--:|\n| `ls` | list |\n| `cd` | go |\n";
        let (md, cx) = open(src, cx);
        redraw(cx);
        let ix = table_ix(&md, cx);
        let room = md
            .read_with(cx, |md, _| md.table_room_for_tests(ix))
            .unwrap();
        let line = drawn(&md, ix, 0, cx).size.height;
        let left = drawn(&md, ix, 0, cx).left();
        for field in 0..6 {
            let b = drawn(&md, ix, field, cx);
            assert_eq!(b.size.height, line, "field {field} wrapped: {b:?}");
            assert!(
                (b.right() - left).as_f32() <= room,
                "field {field} is past the room: {b:?}"
            );
        }
        // Left and right alignment: the second column's text ends at its cell's edge.
        let a = drawn(&md, ix, 1, cx);
        let b = drawn(&md, ix, 3, cx);
        assert_eq!(a.right(), b.right());
    }

    #[gpui::test]
    fn a_table_wider_than_the_page_shrinks_to_it(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let path = "/usr/share/apparmor/extra-profiles/bwrap-userns-restrict-and-more";
        let src = format!(
            "| Name | Where | Notes |\n|---|---|---|\n| one | {path} | a few words that go on for a while |\n| two | b | c |\n"
        );
        let (md, cx) = open(&src, cx);
        cx.simulate_resize(gpui::size(gpui::px(420.), gpui::px(600.)));
        redraw(cx);
        let ix = table_ix(&md, cx);
        let room = md
            .read_with(cx, |md, _| md.table_room_for_tests(ix))
            .unwrap();
        assert!(room < 420., "{room}");
        let line = drawn(&md, ix, 0, cx).size.height;
        let left = drawn(&md, ix, 0, cx).left() - gpui::px(12.);
        let long = drawn(&md, ix, 4, cx);
        assert!(long.size.height > line, "the path did not wrap: {long:?}");
        for field in 0..9 {
            let b = drawn(&md, ix, field, cx);
            assert!(
                (b.right() - left).as_f32() <= room,
                "field {field} is past the table: {b:?}"
            );
        }
        assert!(drawn(&md, ix, 6, cx).top() >= long.bottom());
    }

    #[gpui::test]
    fn the_caret_goes_to_the_line_clicked_in_a_wrapped_cell(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon";
        let src = format!("| A | B |\n|---|---|\n| {long} | x |\n");
        let (md, cx) = open(&src, cx);
        cx.simulate_resize(gpui::size(gpui::px(420.), gpui::px(600.)));
        redraw(cx);
        let ix = table_ix(&md, cx);
        let cell = drawn(&md, ix, 2, cx);
        let line = drawn(&md, ix, 0, cx).size.height;
        assert!(cell.size.height > line);
        let at = |x, y| gpui::point(x, y);
        // The end of the first line, then the start of the second.
        let first = at(cell.right() - gpui::px(1.), cell.top() + line / 2.);
        cx.simulate_click(first, Default::default());
        let end_of_first = md.read_with(cx, |md, _| md.caret_offset());
        let second = at(cell.left() + gpui::px(40.), cell.top() + line + line / 2.);
        cx.simulate_click(second, Default::default());
        let on_second = md.read_with(cx, |md, _| md.caret_offset());
        assert!(on_second > end_of_first, "{on_second} {end_of_first}");
        // Down from the first line goes to the second line of the same cell.
        cx.simulate_click(
            at(cell.left() + gpui::px(1.), cell.top() + line / 2.),
            Default::default(),
        );
        let start = md.read_with(cx, |md, _| md.caret_offset());
        keys(&md, "down", cx);
        assert_eq!(caret_cell(&md, cx), (1, 0));
        assert!(md.read_with(cx, |md, _| md.caret_offset()) > start);
    }

    const LONG_PARAGRAPH: &str = "A long paragraph of plain words that keeps going so that it fills the whole line and wraps over several lines in a wide pane, which shows how wide the page's text column is and where it starts and ends in the pane. A long paragraph of plain words that keeps going so that it fills the whole line and wraps over several lines in a wide pane, which shows how wide the page's text column is and where it starts and ends in the pane.\n";

    fn paragraph_bounds(pane: f32, cx: &mut TestAppContext) -> gpui::Bounds<gpui::Pixels> {
        let src = format!("{LONG_PARAGRAPH}\n{LONG_PARAGRAPH}");
        let (md, cx) = open(&src, cx);
        cx.simulate_resize(gpui::size(gpui::px(pane), gpui::px(800.)));
        redraw(cx);
        drawn(&md, 0, 0, cx)
    }

    #[gpui::test]
    fn the_text_column_is_at_most_1024_wide_and_centred(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let b = paragraph_bounds(1400., cx);
        assert!(b.size.width.as_f32() <= 1024.5, "{b:?}");
        assert!(b.size.width.as_f32() > 700., "{b:?}");
        let left = b.left().as_f32();
        let right = 1400. - b.right().as_f32();
        assert!((left - right).abs() <= 1., "{b:?}");
    }

    #[gpui::test]
    fn in_a_narrower_pane_the_text_keeps_a_56_px_margin(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let b = paragraph_bounds(800., cx);
        assert!((b.left().as_f32() - 56.).abs() <= 1., "{b:?}");
        assert!((800. - b.right().as_f32() - 56.).abs() <= 1., "{b:?}");
    }

    #[gpui::test]
    fn a_very_narrow_pane_shrinks_the_margin_before_the_text(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let b = paragraph_bounds(360., cx);
        assert!(b.left().as_f32() < 56. && b.left().as_f32() >= 12., "{b:?}");
        assert!(b.size.width.as_f32() >= 319., "{b:?}");
    }

    #[gpui::test]
    fn a_wide_table_uses_the_whole_page_column(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let cell = "word ".repeat(30);
        let src = format!("| A | B | C |\n|---|---|---|\n| {cell} | {cell} | {cell} |\n");
        let (md, cx) = open(&src, cx);
        cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(800.)));
        redraw(cx);
        let ix = table_ix(&md, cx);
        let left = drawn(&md, ix, 0, cx).left();
        let right = drawn(&md, ix, 5, cx).right();
        let width = (right - left).as_f32();
        assert!(width > 700. && width <= 1024., "{width}");
    }

    /// A markdown file with one PNG of `w` × `h` pixels beside it, in a pane of 1,000 × 800.
    fn picture_view<'a>(
        w: u32,
        h: u32,
        dir: &tempfile::TempDir,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<BlocksView>, &'a mut VisualTestContext) {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&vec![120u8; (w * h * 4) as usize])
            .unwrap();
        writer.finish().unwrap();
        std::fs::write(dir.path().join("pic.png"), out).unwrap();
        let (md, cx) = open("Above.\n\n![a picture](pic.png)\n\nBelow.\n", cx);
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
        md.update_in(cx, |md, _, _| {
            md.set_base_dir(Some(dir.path().to_path_buf()))
        });
        for _ in 0..200 {
            cx.executor().advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            redraw(cx);
            if cx.debug_bounds("picture").is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        (md, cx)
    }

    fn click_picture(cx: &mut VisualTestContext) {
        let b = cx.debug_bounds("picture").expect("the picture is drawn");
        cx.simulate_click(b.center(), Default::default());
        cx.run_until_parked();
    }

    fn open_dialog(
        md: &gpui::Entity<BlocksView>,
        cx: &mut VisualTestContext,
    ) -> Option<gpui::Entity<margin::editors::blocks::diagram_dialog::DiagramDialog>> {
        md.read_with(cx, |md, _| md.diagram_dialog().cloned())
    }

    #[gpui::test]
    fn a_click_on_a_large_picture_opens_it_fitted_at_its_pixel_size(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = picture_view(2400, 1200, &dir, cx);
        // The page draws it smaller than its pixels.
        let shown = cx.debug_bounds("picture").expect("drawn");
        assert!(shown.size.width.as_f32() < 2400.);
        click_picture(cx);
        let dialog = open_dialog(&md, cx).expect("the dialog opened");
        let image = dialog.read_with(cx, |d, cx| d.image(cx));
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (2400, 1200));
        cx.update(|window, _| window.refresh());
        redraw(cx);
        let viewport = cx.update(|window, _| window.viewport_size());
        let canvas = (
            (viewport.width.as_f32() * 0.9).round() - 2.,
            (viewport.height.as_f32() * 0.9).round() - 44. - 2.,
        );
        let want = margin::editors::blocks::diagram_dialog::View::fit((2400., 1200.), canvas);
        let view = dialog.read_with(cx, |d, cx| d.view(cx)).expect("a view");
        assert_eq!(view, want);
    }

    #[gpui::test]
    fn the_picture_dialog_zooms_and_pans_like_a_diagram(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = picture_view(2400, 1200, &dir, cx);
        click_picture(cx);
        let dialog = open_dialog(&md, cx).expect("the dialog opened");
        redraw(cx);
        let view =
            |cx: &mut VisualTestContext| dialog.read_with(cx, |d, cx| d.view(cx)).expect("a view");
        let fit = view(cx);
        // Zooming at a point keeps the picture's point under it in place.
        let at = (300., 200.);
        let under = ((at.0 - fit.x) / fit.zoom, (at.1 - fit.y) / fit.zoom);
        dialog.update(cx, |d, cx| d.zoom_at(2., at, cx));
        let zoomed = view(cx);
        assert!(zoomed.zoom > fit.zoom);
        let after = (
            (at.0 - zoomed.x) / zoomed.zoom,
            (at.1 - zoomed.y) / zoomed.zoom,
        );
        assert!((after.0 - under.0).abs() < 0.5 && (after.1 - under.1).abs() < 0.5);
        dialog.update(cx, |d, cx| d.pan(-30., -20., cx));
        let panned = view(cx);
        assert_eq!(panned.zoom, zoomed.zoom);
        assert!(panned.x < zoomed.x && panned.y < zoomed.y);
        dialog.update(cx, |d, cx| d.set_zoom(1., cx));
        assert_eq!(dialog.read_with(cx, |d, cx| d.zoom(cx)), Some(1.));
    }

    #[gpui::test]
    fn escape_closes_the_picture_and_leaves_the_text_the_caret_and_the_scroll(
        cx: &mut TestAppContext,
    ) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = picture_view(800, 600, &dir, cx);
        let text = source(&md, cx);
        let scroll = md.read_with(cx, |md, _| md.scroll_top());
        click_picture(cx);
        assert!(open_dialog(&md, cx).is_some());
        // The press on the picture selects its block, as it did before the dialog. Opening
        // and closing the dialog moves nothing after that.
        let caret = md.read_with(cx, |md, _| md.caret_offset());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(open_dialog(&md, cx).is_none());
        assert_eq!(state_text(&md, cx), text);
        assert_eq!(md.read_with(cx, |md, _| md.caret_offset()), caret);
        assert_eq!(md.read_with(cx, |md, _| md.scroll_top()), scroll);
    }

    #[gpui::test]
    fn a_missing_picture_opens_no_dialog(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = open("Above.\n\n![gone](missing.png)\n", cx);
        md.update_in(cx, |md, _, _| {
            md.set_base_dir(Some(dir.path().to_path_buf()))
        });
        redraw(cx);
        let b = cx
            .debug_bounds("picture-alt")
            .expect("the alt box is drawn");
        cx.simulate_click(b.center(), Default::default());
        cx.run_until_parked();
        assert!(open_dialog(&md, cx).is_none());
    }

    #[gpui::test]
    fn a_small_picture_is_centred_and_zooms_in_with_the_key(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = picture_view(200, 150, &dir, cx);
        click_picture(cx);
        let dialog = open_dialog(&md, cx).expect("the dialog opened");
        redraw(cx);
        let open = dialog.read_with(cx, |d, cx| d.view(cx)).expect("a view");
        assert!(open.x > 0. && open.y > 0., "{open:?}");
        cx.simulate_keystrokes("cmd-=");
        cx.run_until_parked();
        let zoomed = dialog.read_with(cx, |d, cx| d.view(cx)).expect("a view");
        assert!(zoomed.zoom > open.zoom, "{zoomed:?} {open:?}");
    }

    #[gpui::test]
    fn a_drag_selection_across_a_picture_opens_no_dialog(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (md, cx) = picture_view(800, 600, &dir, cx);
        let b = cx.debug_bounds("picture").expect("drawn");
        let above = gpui::point(b.center().x, b.top() - gpui::px(30.));
        let below = gpui::point(b.center().x, b.bottom() + gpui::px(30.));
        cx.simulate_mouse_down(above, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(b.center(), gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(below, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(below, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        assert!(open_dialog(&md, cx).is_none());
        // A drag that starts on the picture and ends on it is not a click either.
        let from = gpui::point(b.left() + gpui::px(10.), b.center().y);
        let to = gpui::point(b.right() - gpui::px(10.), b.center().y);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        cx.run_until_parked();
        assert!(open_dialog(&md, cx).is_none());
        // A Shift-click is a selection.
        let shift = gpui::Modifiers::shift();
        cx.simulate_click(b.center(), shift);
        cx.run_until_parked();
        assert!(open_dialog(&md, cx).is_none());
    }

    fn readme_table() -> String {
        include_str!("../../../README.md")
            .lines()
            .filter(|l| l.starts_with('|'))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n"
    }

    #[gpui::test]
    fn the_readmes_short_commands_stay_on_one_line_in_a_wide_window(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open(&readme_table(), cx);
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(800.)));
        redraw(cx);
        let ix = table_ix(&md, cx);
        let line = drawn(&md, ix, 0, cx).size.height;
        // Row 1 is Ubuntu: its first cell, the webkit command, is the short one.
        for field in [3, 4, 6, 7, 9, 10, 12, 13] {
            let b = drawn(&md, ix, field, cx);
            assert!(b.size.height <= line * 1.5, "field {field} wrapped: {b:?}");
        }
        let room = md
            .read_with(cx, |md, _| md.table_room_for_tests(ix))
            .unwrap();
        let left = drawn(&md, ix, 0, cx).left() - gpui::px(12.);
        for field in 0..15 {
            let b = drawn(&md, ix, field, cx);
            assert!((b.right() - left).as_f32() <= room, "field {field}: {b:?}");
        }
    }

    #[gpui::test]
    fn the_slash_menu_makes_a_todo_and_an_image(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pics")).unwrap();
        let image = dir.path().join("pics/harbour.png");
        std::fs::write(&image, b"not really a png").unwrap();
        let (md, cx) = open("Intro.\n\n", cx);
        md.update_in(cx, |md, _, _| {
            md.set_base_dir(Some(dir.path().to_path_buf()))
        });
        let end = source(&md, cx).len();
        select(&md, end, cx);
        // `/to` and Return: a to-do item.
        type_text(&md, "/to\n", cx);
        assert_eq!(state_text(&md, cx), "Intro.\n\n- [ ] ");
        // `/image` and Return: the Open panel, then a relative path.
        let end = source(&md, cx).len();
        select(&md, end, cx);
        type_text(&md, "x\n\n/image\n", cx);
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![image.clone()]));
        settle(&md, cx);
        let text = state_text(&md, cx);
        assert!(text.ends_with("![](pics/harbour.png)"), "{text:?}");
    }

    #[gpui::test]
    fn a_new_version_of_the_guest_keeps_the_text_the_selection_and_the_undo(
        cx: &mut TestAppContext,
    ) {
        if !is_markdown() {
            return;
        }
        let (md, cx) = open("# Title\n\nSome text.\n", cx);
        select(&md, 12, cx);
        type_text(&md, "more ", cx);
        let before = state_text(&md, cx);
        let selection = md.read_with(cx, |md, _| md.caret_offset());
        // The extension was updated: a new instance reads the text as it is.
        let again = env();
        md.update_in(cx, |md, window, cx| md.set_guest(again, window, cx));
        settle(&md, cx);
        assert_eq!(state_text(&md, cx), before);
        assert_eq!(md.read_with(cx, |md, _| md.caret_offset()), selection);
        assert_eq!(kinds(&md, cx)[0], Kind::Heading(1));
        // Typing and undo go on where they were.
        type_text(&md, "x", cx);
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), before);
    }

    // Mermaid, in the extension's second module.

    const ER: &str = include_str!("../src/editors/blocks/fixtures/mermaid-er.mmd");

    fn theme_for(dark: bool) -> margin::editors::blocks::diagram::DiagramTheme {
        let tokens = if dark {
            margin::theme::Tokens::dark()
        } else {
            margin::theme::Tokens::light()
        };
        margin::editors::blocks::diagram::DiagramTheme::from_tokens(&tokens, tokens.bg_panel)
    }

    fn figure() -> std::sync::Arc<margin::component::figure::Figure> {
        env()
            .figure_for("mermaid")
            .expect("the extension has a mermaid module")
    }

    #[test]
    fn the_diagram_module_draws_the_er_fixture_in_margin_fonts() {
        if !is_markdown() {
            return;
        }
        let figure = figure();
        for dark in [false, true] {
            let svg =
                margin::editors::blocks::diagram::render_svg(&figure, ER, &theme_for(dark), None)
                    .unwrap_or_else(|e| panic!("the ER fixture failed: {e:?}"));
            for table in [
                "sources",
                "sync_history",
                "documents",
                "chunks",
                "embedding_jobs",
                "config",
            ] {
                assert!(svg.contains(&format!(">{table}<")), "missing {table}");
            }
            for label in [
                "has runs (cascade)",
                "provides (set null)",
                "split into (cascade)",
                "lists IDs in JSONB (no FK)",
                "unique with source_id",
            ] {
                assert!(svg.contains(label), "missing {label}");
            }
            assert!(svg.contains("System Font"), "labels use the prose font");
            assert!(svg.contains("Menlo"), "types use the mono font");
            assert!(!svg.contains("Georgia"), "no serif from the base theme");
        }
    }

    #[test]
    fn the_diagram_module_reports_errors_and_draws_every_supported_type() {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::{is_supported, render_svg};
        let figure = figure();
        let theme = theme_for(false);
        assert!(render_svg(&figure, "erDiagram\n  a ||--o{ : broken", &theme, None).is_err());
        for sample in [
            "flowchart LR\nA-->B",
            "graph TD\nA-->B",
            "sequenceDiagram\nA->>B: hi",
            "classDiagram\nA <|-- B",
            "stateDiagram-v2\n[*] --> A",
            "erDiagram\nA ||--o{ B : has",
            "gantt\ntitle Plan\nsection A\nTask :a1, 2024-01-01, 3d",
            "pie\n\"A\" : 1\n\"B\" : 2",
            "mindmap\n  root\n    child",
            "xychart-beta\nx-axis [a, b]\nbar [1, 2]",
            "block-beta\nA B",
            "C4Context\nPerson(a, \"A\")",
            "architecture-beta\nservice a(server)[A]",
        ] {
            assert_eq!(is_supported(sample), Some(true), "{sample}");
            if let Err(e) = render_svg(&figure, sample, &theme, None) {
                panic!("{sample:?} failed: {e:?}");
            }
        }
    }

    /// Waits for the diagram of block `ix`, which renders on a thread of its own.
    fn diagram(
        md: &gpui::Entity<BlocksView>,
        ix: usize,
        cx: &mut VisualTestContext,
    ) -> margin::editors::blocks::diagram::Outcome {
        let start = Instant::now();
        while start.elapsed() < LIMIT {
            cx.executor()
                .advance_clock(margin::editors::blocks::diagram::DEBOUNCE * 2);
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            if let Some(outcome) = cx.update(|_, cx| md.read(cx).diagram_result(ix, cx)) {
                return outcome;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the diagram did not render");
    }

    #[gpui::test]
    fn a_mermaid_block_draws_and_edits_its_code(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::Outcome;
        let original = format!("Intro.\n\n```mermaid\n{ER}```\n\nAfter.\n");
        let (md, cx) = open(&original, cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        // Code shows the source; changing `title` to `name` changes only that word.
        md.update_in(cx, |md, window, cx| md.toggle_diagram_code(1, window, cx));
        assert_eq!(md.read_with(cx, |md, _| md.open_diagram_block()), Some(1));
        let at = original.find("varchar title").unwrap() + "varchar ".len();
        md.update_in(cx, |md, window, cx| {
            md.select_source(at, at + "title".len(), window, cx)
        });
        type_text(&md, "name", cx);
        let edited = original.replacen("varchar title", "varchar name", 1);
        assert_eq!(state_text(&md, cx), edited);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        assert_eq!(md.read_with(cx, |md, _| md.open_diagram_block()), Some(1));
        // An error keeps the source open and reports the parser's message.
        let line = edited.find("erDiagram\n").unwrap() + "erDiagram\n".len();
        select(&md, line, cx);
        type_text(&md, "a ||--o{ : broken", cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Error(_)));
        // Esc hides the source and selects the whole block.
        dispatch(margin::editors::blocks::view::Escape, cx);
        settle(&md, cx);
        assert_eq!(md.read_with(cx, |md, _| md.open_diagram_block()), None);
        // Undo takes the error back: the exact bytes come back.
        for _ in 0..30 {
            if state_text(&md, cx) == edited {
                break;
            }
            undo(&md, cx);
        }
        assert_eq!(state_text(&md, cx), edited);
        undo(&md, cx);
        assert_eq!(state_text(&md, cx), original);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
    }

    /// Draws frames until block `ix`'s pixels are in the view's cache.
    fn wait_for_pixels(md: &gpui::Entity<BlocksView>, cx: &mut VisualTestContext) {
        let start = Instant::now();
        while start.elapsed() < LIMIT {
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            if !md.read_with(cx, |md, _| md.diagram_images()).is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the diagram's pixels were not drawn");
    }

    #[gpui::test]
    fn dropping_the_view_frees_every_diagram_image(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::Outcome;
        let (host, md, cx) = open_host(&format!("Intro.\n\n```mermaid\n{ER}```\n"), cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        wait_for_pixels(&md, cx);
        let images = md.read_with(cx, |md, _| md.diagram_images());
        assert!(!images.is_empty());
        assert!(images.iter().all(|i| i.upgrade().is_some()));
        // Take the view out of the window and draw a frame without it. GPUI keeps the elements
        // of the last frame it drew until the next one.
        host.update(cx, |host, cx| {
            host.md = None;
            cx.notify();
        });
        drop(md);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(
            images.iter().all(|i| i.strong_count() == 0),
            "an image outlived its view"
        );
    }

    #[gpui::test]
    fn a_diagram_block_is_as_tall_with_and_without_its_image(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::Outcome;
        let (md, cx) = open(&format!("Intro.\n\n```mermaid\n{ER}```\n\nAfter.\n"), cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        wait_for_pixels(&md, cx);
        let height = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            md.read_with(cx, |md, _| md.block_height(1))
                .expect("laid out")
        };
        let with = height(cx);
        assert!(with > 48., "{with}");
        // Drop the pixels and lay out again before the raster is drawn again.
        md.update(cx, |md, cx| md.clear_diagram_images(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let without = md
            .read_with(cx, |md, _| md.block_height(1))
            .expect("laid out");
        assert!(
            md.read_with(cx, |md, _| md.diagram_images()).is_empty(),
            "the image came back before the layout was read"
        );
        assert_eq!(with, without);
        // And once it is drawn again.
        wait_for_pixels(&md, cx);
        assert_eq!(with, height(cx));
    }

    #[gpui::test]
    fn closing_the_diagram_dialog_frees_its_pixels(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::Outcome;
        let (md, cx) = open(&format!("Intro.\n\n```mermaid\n{ER}```\n"), cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        wait_for_pixels(&md, cx);
        md.update_in(cx, |md, window, cx| md.expand_diagram(1, window, cx));
        let dialog = md
            .read_with(cx, |md, _| md.diagram_dialog().cloned())
            .expect("the dialog opened");
        let image = dialog.read_with(cx, |d, cx| std::sync::Arc::downgrade(&d.image(cx)));
        drop(dialog);
        // Evict the block's own raster, so only the dialog could still hold the image.
        md.update(cx, |md, cx| md.clear_diagram_images(cx));
        assert!(image.upgrade().is_some(), "the open dialog holds its image");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(md.read_with(cx, |md, _| md.diagram_dialog().is_none()));
        assert_eq!(image.strong_count(), 0, "the dialog's image outlived it");
    }

    #[gpui::test]
    fn editing_a_diagram_50_times_keeps_the_caches_bounded(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::{Outcome, RASTER_CAP};
        let (md, cx) = open(&format!("Intro.\n\n```mermaid\n{ER}```\n\nAfter.\n"), cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        md.update_in(cx, |md, window, cx| md.toggle_diagram_code(1, window, cx));
        let at = source(&md, cx).find("erDiagram").unwrap();
        let mut most = 0;
        for _ in 0..50 {
            md.update_in(cx, |md, window, cx| md.select_source(at, at, window, cx));
            // A blank line before the diagram makes a new source each time.
            type_text(&md, "\n", cx);
            assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
            wait_for_pixels(&md, cx);
            let (bytes, _) = md.read_with(cx, |md, _| md.diagram_cache_stats());
            let (_, svg_bytes) = md.read_with(cx, |md, _| md.diagram_svg_entries());
            // The pixels alone stay within their cap, give or take what the last frames pin.
            assert!(
                bytes - svg_bytes <= RASTER_CAP + 4 * 1024 * 1024,
                "{} raster bytes after an edit",
                bytes - svg_bytes
            );
            most = most.max(bytes);
        }
        // The SVG cache holds at most 64 entries of markup, the rasters at most their cap
        // plus what the last two frames drew.
        assert!(most < RASTER_CAP + 64 * 64 * 1024, "{most}");
        assert!(md.read_with(cx, |md, _| md.diagram_last_len()) <= 1);
        // The SVG cache holds at most its 64 entries (one more for the open source), however
        // many sources were drawn, and the rasters hold their share of what is left.
        let (_, entries) = md.read_with(cx, |md, _| md.diagram_cache_stats());
        assert!(entries <= 64 + 64, "{entries}");
        let (svg_entries, _) = md.read_with(cx, |md, _| md.diagram_svg_entries());
        assert!(svg_entries <= 64, "{svg_entries}");
    }

    #[gpui::test]
    fn a_diagram_expands_into_a_dialog_with_zoom(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        use margin::editors::blocks::diagram::Outcome;
        let (md, cx) = open(&format!("Intro.\n\n```mermaid\n{ER}```\n"), cx);
        assert!(matches!(diagram(&md, 1, cx), Outcome::Drawn(_)));
        md.update_in(cx, |md, window, cx| md.expand_diagram(1, window, cx));
        diagram(&md, 1, cx);
        let dialog = md
            .read_with(cx, |md, _| md.diagram_dialog().cloned())
            .expect("the dialog opened");
        let zoom = |cx: &mut VisualTestContext| dialog.read_with(cx, |d, cx| d.zoom(cx).unwrap());
        let fit = zoom(cx);
        assert!(fit > 0.1 && fit <= 8., "{fit}");
        // Escape closes it.
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(md.read_with(cx, |md, _| md.diagram_dialog().is_none()));
    }

    /// This process's resident memory in MB.
    fn rss() -> f64 {
        let out = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse::<f64>()
            .unwrap_or(0.)
            / 1024.
    }

    // The key path of S4. The spike's window harness needs a display, so this runs the same
    // steps without one: the core's handler for a key, a frame drawn at once, then the wait for
    // the guest's answer and the frame it lands in. Run it on a release build:
    //   MARGIN_EXTENSION_DIR=extensions/markdown MARGIN_S4_INPUT=large.md MARGIN_S4_OUT=out.json \
    //     cargo test --release -p margin --test extension_contract -- --ignored s4_key_path
    #[gpui::test]
    #[ignore]
    fn s4_key_path(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let Some(input) = std::env::var_os("MARGIN_S4_INPUT") else {
            return;
        };
        let text = std::fs::read_to_string(input).unwrap();
        // A window and its fonts are set up by the first open of any kind: time it apart.
        let started = std::time::Instant::now();
        let (_tiny, cx) = open("x\n", cx);
        let open_tiny_cold_ms = started.elapsed().as_secs_f64() * 1000.;
        eprintln!("RSS tiny {:.0}", rss());
        // The document as the first open sees it: the diagrams draw on threads of their own in
        // the app, but this test waits for every task, so the open is timed on the text with
        // the diagram fences turned into plain code.
        let plain = text.replace("```mermaid", "```text");
        let started = std::time::Instant::now();
        let (_first, cx) = open(&plain, cx);
        let open_ms = started.elapsed().as_secs_f64() * 1000.;
        let started = std::time::Instant::now();
        let (_with_diagrams, cx) = open(&text, cx);
        let open_with_diagrams_ms = started.elapsed().as_secs_f64() * 1000.;
        eprintln!("RSS 1mb open {:.0}", rss());
        // Again with the compiled module in the cache.
        let started = std::time::Instant::now();
        let (_second, cx) = open(&text, cx);
        let open_cached_ms = started.elapsed().as_secs_f64() * 1000.;
        let (md, cx) = open(&text, cx);
        // A paragraph near the middle, at the end of its line.
        let mid = text.len() / 2;
        let caret = text[mid..].find('\n').map_or(mid, |n| mid + n);
        select(&md, caret, cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        eprintln!("RSS before typing {:.0}", rss());
        let rss_before = rss();
        let script = "The quick brown fox jumps over the lazy dog and keeps typing. ";
        let keys: usize = std::env::var("MARGIN_S4_KEYS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(600);
        // The guest's answer alone: the key handler returns, then the wait for the worker's
        // answer with no frame drawn in between.
        let mut guest_answer = vec![];
        for ch in script.chars().cycle().take(200) {
            md.update_in(cx, |md, window, cx| {
                md.type_for_capture(&ch.to_string(), window, cx)
            });
            let handled = std::time::Instant::now();
            loop {
                cx.run_until_parked();
                if md.read_with(cx, |md, _| md.is_idle()) {
                    break;
                }
                std::thread::sleep(Duration::from_micros(100));
            }
            guest_answer.push(handled.elapsed().as_secs_f64() * 1000.);
            std::thread::sleep(Duration::from_millis(10));
        }
        let (mut handler, mut frame, mut answer, mut landed) = (vec![], vec![], vec![], vec![]);
        for ch in script.chars().cycle().take(keys) {
            let key_at = std::time::Instant::now();
            md.update_in(cx, |md, window, cx| {
                md.type_for_capture(&ch.to_string(), window, cx)
            });
            handler.push(key_at.elapsed().as_secs_f64() * 1000.);
            let drawn = std::time::Instant::now();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            frame.push(drawn.elapsed().as_secs_f64() * 1000.);
            // The wait is real time: the worker is a thread.
            loop {
                cx.run_until_parked();
                if md.read_with(cx, |md, _| md.is_idle()) {
                    break;
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            answer.push(key_at.elapsed().as_secs_f64() * 1000.);
            let drawn = std::time::Instant::now();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            landed.push(drawn.elapsed().as_secs_f64() * 1000.);
            // A person types slower than this. The pause lets the worker and the heap settle.
            std::thread::sleep(Duration::from_millis(15));
        }
        let typed = state_text(&md, cx);
        assert_eq!(typed.len(), text.len() + keys + 200, "no key was lost");
        let stat = |v: &[f64]| {
            let mut v = v.to_vec();
            v.sort_by(|a, b| a.total_cmp(b));
            let at = |q: f64| v[(((v.len() - 1) as f64) * q).round() as usize];
            serde_json::json!({
                "n": v.len(), "p50": at(0.5), "p95": at(0.95), "p99": at(0.99), "max": v[v.len() - 1],
            })
        };
        let key_to_frame: Vec<f64> = handler.iter().zip(&frame).map(|(h, f)| h + f).collect();
        let report = serde_json::json!({
            "scenario": "markdown key path, no display",
            "bytes": text.len(),
            "keys": keys,
            "rss_mb": { "before_typing": rss_before, "after_typing": rss() },
            "first_open_tiny_cold_compile_ms": open_tiny_cold_ms,
            "first_open_1mb_ms": open_ms,
            "open_1mb_waiting_for_its_diagrams_ms": open_with_diagrams_ms,
            "open_cached_ms": open_cached_ms,
            "handler_ms": stat(&handler),
            "frame_cpu_after_key_ms": stat(&frame),
            "handler_plus_frame_ms": stat(&key_to_frame),
            "guest_answer_after_the_handler_ms": stat(&guest_answer),
            "key_to_answer_ms": stat(&answer),
            "frame_cpu_when_answer_lands_ms": stat(&landed),
        });
        eprintln!("{report:#}");
        if let Some(out) = std::env::var_os("MARGIN_S4_OUT") {
            std::fs::write(out, serde_json::to_string_pretty(&report).unwrap()).unwrap();
        }
    }

    /// Where the first open of the module spends its time. Run on a release build:
    ///   MARGIN_EXTENSION_DIR=extensions/markdown cargo test --release -p margin \
    ///     --test extension_contract -- --ignored s4_first_open --nocapture
    #[test]
    #[ignore]
    fn s4_first_open() {
        if !is_markdown() {
            return;
        }
        let ms = |t: std::time::Instant| t.elapsed().as_secs_f64() * 1000.;
        let started = std::time::Instant::now();
        let runtime = margin::component::runtime::Runtime::new(None).unwrap();
        eprintln!("engine: {:.1} ms", ms(started));
        let module = extension().join("markdown.wasm");
        let bytes = std::fs::read(&module).unwrap();
        eprintln!("module: {} bytes", bytes.len());
        let started = std::time::Instant::now();
        let component = runtime.compile(&bytes).unwrap();
        eprintln!("compile: {:.1} ms", ms(started));
        let started = std::time::Instant::now();
        let serialized = component.serialize().unwrap();
        eprintln!(
            "serialize: {:.1} ms ({} bytes)",
            ms(started),
            serialized.len()
        );
        let mermaid = std::fs::read(extension().join("mermaid.wasm")).unwrap();
        let started = std::time::Instant::now();
        runtime.compile(&mermaid).unwrap();
        eprintln!(
            "mermaid compile: {:.1} ms ({} bytes)",
            ms(started),
            mermaid.len()
        );
        // The guest's own open of a document, twice, each in a store of its own.
        use margin::component::Guest;
        use margin::component::blocks::{BlocksGuest, Env};
        let env = Env {
            id: "markdown".into(),
            version: "1.0.0".into(),
            module,
        };
        let text = std::fs::read_to_string(std::env::var("MARGIN_S4_INPUT").unwrap()).unwrap();
        let rss = || -> f64 {
            let out = std::process::Command::new("ps")
                .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .parse::<f64>()
                .unwrap_or(0.)
                / 1024.
        };
        eprintln!("rss before: {:.0} MB", rss());
        let mut keep = Vec::new();
        for round in 0..3 {
            let mut store = runtime.store(Some(128));
            store.set_epoch_deadline(margin::component::runtime::ticks(Duration::from_secs(5)));
            let started = std::time::Instant::now();
            let opened = BlocksGuest::open(&runtime, &env, &mut store, &text);
            eprintln!("open {round}: {:.1} ms, ok={}", ms(started), opened.is_ok());
            eprintln!("rss after open {round}: {:.0} MB", rss());
            keep.push((store, opened));
        }
    }

    /// A Markdown file's source is the core's code view, and switching to it and back keeps the
    /// text, the dirty mark, the undo history and the caret.
    #[gpui::test]
    fn switching_to_the_code_view_and_back_keeps_the_text_the_undo_and_the_caret(
        cx: &mut TestAppContext,
    ) {
        use margin::editors::{TextEditor, TextKind, ViewMode};
        if !is_markdown() {
            return;
        }
        isolate();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
            margin::editors::blocks::bind_keys(cx);
        });
        let editor = std::sync::Arc::new(
            editors()
                .unwrap()
                .into_iter()
                .find(|e| e.id == "markdown.editor")
                .expect("the manifest has the Markdown editor"),
        );
        let text = "# Title\n\nSome text.\n".to_string();
        let (tab, cx) = cx.add_window_view(move |window, cx| {
            TextEditor::with_extensions(TextKind::Code(""), text, Some(editor), window, cx)
        });
        let md = tab
            .read_with(cx, |t, _| t.blocks_view().cloned())
            .expect("a blocks view");
        md.update_in(cx, |md, window, cx| md.set_guest(env(), window, cx));
        settle(&md, cx);
        select(&md, 12, cx);
        type_text(&md, "more ", cx);
        let before = state_text(&md, cx);
        let caret = md.read_with(cx, |md, _| md.caret_offset());
        assert!(tab.read_with(cx, |t, _| t.is_dirty()));
        for mode in [ViewMode::Source, ViewMode::Rendered] {
            tab.update_in(cx, |t, window, cx| t.set_view_mode(mode, window, cx));
            settle(&md, cx);
            assert_eq!(tab.read_with(cx, |t, cx| t.text(cx)), before);
            assert!(tab.read_with(cx, |t, _| t.is_dirty()));
        }
        assert_eq!(md.read_with(cx, |md, _| md.caret_offset()), caret);
        undo(&md, cx);
        assert_ne!(state_text(&md, cx), before);
    }
}

/// The Markdown extension's Mermaid editor: `.mmd` and `.mermaid` files open in the core's text
/// editor with the diagram its `mermaid` module draws.
mod mermaid_files {
    use std::sync::Arc;

    use gpui::TestAppContext;
    use margin::editors::{EditorKind, EditorRegistry, TextEditor, TextKind, ViewMode};

    use super::*;

    const ER: &str = include_str!("../src/editors/blocks/fixtures/mermaid-er.mmd");

    fn is_markdown() -> bool {
        manifest_json().is_some_and(|m| m["id"] == "markdown")
    }

    fn mermaid_editor() -> Arc<FileEditor> {
        let editors = editors().unwrap();
        let editor = editors
            .into_iter()
            .find(|e| e.id == "markdown.mermaid")
            .expect("the manifest has a Mermaid editor");
        Arc::new(editor)
    }

    #[test]
    fn the_registry_opens_mmd_and_mermaid_files_in_the_text_editor_with_a_view() {
        if !is_markdown() {
            return;
        }
        let all: Vec<(usize, Arc<FileEditor>)> = editors()
            .unwrap()
            .into_iter()
            .enumerate()
            .map(|(ix, e)| (ix, Arc::new(e)))
            .collect();
        let registry = EditorRegistry::empty().with_extensions(&all);
        for name in ["a.mmd", "a.mermaid", "A.MMD"] {
            let spec = registry.resolve(std::path::Path::new(name), Some(b"flowchart LR\n"));
            assert_eq!(spec.id, "markdown.mermaid", "{name}");
            assert!(matches!(spec.kind, EditorKind::Text(_)), "{name}");
            let view = spec.view.expect("a view");
            assert_eq!(all[view].1.figure.as_deref(), Some("mermaid"));
        }
        // Markdown files keep their blocks editor.
        let spec = registry.resolve(std::path::Path::new("a.md"), Some(b"# A\n"));
        assert_eq!(spec.id, "markdown.editor");
    }

    fn open_tab<'a>(
        text: &str,
        cx: &'a mut TestAppContext,
    ) -> (gpui::Entity<TextEditor>, &'a mut gpui::VisualTestContext) {
        isolate();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
        });
        let (text, editor) = (text.to_string(), mermaid_editor());
        let (tab, cx) = cx.add_window_view(move |window, cx| {
            TextEditor::with_extensions(TextKind::Code(""), text, Some(editor), window, cx)
        });
        (tab, cx)
    }

    fn wait(
        cx: &mut gpui::VisualTestContext,
        what: &str,
        ready: impl Fn(&mut gpui::VisualTestContext) -> bool,
    ) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(120) {
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            if ready(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out: {what}");
    }

    #[gpui::test]
    fn the_real_module_draws_the_er_fixture_in_the_tab(cx: &mut TestAppContext) {
        if !is_markdown() {
            return;
        }
        let (tab, cx) = open_tab(ER, cx);
        let figure = tab
            .read_with(cx, |t, _| t.figure_view().cloned())
            .expect("a figure view");
        assert_eq!(
            tab.read_with(cx, |t, _| t.view_mode()),
            Some(ViewMode::Rendered)
        );
        assert_eq!(
            tab.read_with(cx, |t, _| t.rendered_label().map(str::to_string)),
            Some("Mermaid".into())
        );
        wait(cx, "the drawing", |cx| {
            figure.read_with(cx, |f, cx| f.is_drawn(cx))
        });
        assert!(!tab.read_with(cx, |t, _| t.is_dirty()));
    }

    #[gpui::test]
    fn a_source_that_is_not_a_diagram_shows_the_module_message_and_stays_clean(
        cx: &mut TestAppContext,
    ) {
        if !is_markdown() {
            return;
        }
        let (tab, cx) = open_tab("not a diagram", cx);
        let figure = tab
            .read_with(cx, |t, _| t.figure_view().cloned())
            .expect("a figure view");
        wait(cx, "the message", |cx| {
            figure.read_with(cx, |f, _| f.message().is_some())
        });
        let message = figure
            .read_with(cx, |f, _| f.message().map(str::to_string))
            .unwrap();
        assert!(message.contains("diagram"), "{message}");
        assert!(!tab.read_with(cx, |t, _| t.is_dirty()));
        assert_eq!(tab.read_with(cx, |t, cx| t.text(cx)), "not a diagram");
    }
}
