//! The test exporter: builds `tests/fixtures/exporter` for `wasm32-wasip2` once per test run and
//! installs it as an extension in a folder. Shared by the library's tests and the integration
//! tests (`#[path]`), so it uses only the standard library, `tempfile`-free paths and
//! `serde_json`.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The formats of the test exporter, in manifest order. The id picks what the module does.
pub const FORMATS: [(&str, &str, &str, &str); 7] = [
    ("text", "Text", "out", "text/plain"),
    ("page", "Page", "html", "text/html"),
    ("read", "Read", "txt", "text/plain"),
    ("host", "Host", "txt", "text/plain"),
    ("print", "Print", "pdf", "application/pdf"),
    ("trap", "Trap", "out", "text/plain"),
    ("hang", "Hang", "out", "text/plain"),
];
/// Formats after the first seven, kept apart so a test that counts them stays simple.
pub const FAIL: (&str, &str, &str, &str) = ("fail", "Fail", "out", "text/plain");

/// The `printed` format, whose page is the document's text. Added when [`Setup::printed`] is set.
pub const PRINTED: (&str, &str, &str, &str) = ("printed", "Printed", "pdf", "application/pdf");

/// The file type the extension opens.
pub const EXTENSION: &str = "xexp";

/// The compiled test exporter, built on the first call.
pub fn module() -> &'static PathBuf {
    static MODULE: OnceLock<PathBuf> = OnceLock::new();
    MODULE.get_or_init(|| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/exporter");
        build(&manifest);
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/exporter-fixture/wasm32-wasip2/release/test_exporter.wasm")
    })
}

/// Builds the fixture crate in `manifest` for `wasm32-wasip2`.
fn build(manifest: &Path) {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/exporter-fixture");
    // Adds the target when rustup is there. Without rustup it must be installed already.
    let _ = std::process::Command::new("rustup")
        .args(["target", "add", "wasm32-wasip2"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args([
            "build",
            "--release",
            "--locked",
            "--target",
            "wasm32-wasip2",
        ])
        .arg("--manifest-path")
        .arg(manifest.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "building {} failed", manifest.display());
}

/// The compiled test figure module, built on the first call.
pub fn figure_module() -> &'static PathBuf {
    static MODULE: OnceLock<PathBuf> = OnceLock::new();
    MODULE.get_or_init(|| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/figure");
        build(&manifest);
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/exporter-fixture/wasm32-wasip2/release/test_figure.wasm")
    })
}

/// How a test sets the manifest up.
#[derive(Clone, Debug)]
pub struct Setup {
    /// Whether the manifest lists `files.read-sibling`.
    pub read: bool,
    /// `exporter.memoryMb`.
    pub memory_mb: Option<u32>,
    /// Add the `fail` format.
    pub fail: bool,
    /// Add a `component` block with the figure module `diagram`, which `host.figure` draws with.
    pub figure: bool,
    /// Add the `printed` format, after `fail`.
    pub printed: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            read: true,
            memory_mb: None,
            fail: true,
            figure: false,
            printed: false,
        }
    }
}

/// The manifest: a component extension that opens `.xexp` as text, with no editor module (like
/// a code editor) and the exporter. Its one language has no grammar.
pub fn manifest(setup: &Setup) -> serde_json::Value {
    let mut formats: Vec<_> = FORMATS.to_vec();
    if setup.fail {
        formats.push(FAIL);
    }
    if setup.printed {
        formats.push(PRINTED);
    }
    let exports: Vec<_> = formats
        .iter()
        .map(|(id, label, extension, media)| {
            serde_json::json!({"id": id, "label": label, "extension": extension, "mediaType": media})
        })
        .collect();
    let mut exporter = serde_json::json!({
        "module": "exporter.wasm",
        "world": "margin:ext/exporter@0.1.0",
    });
    if let Some(mb) = setup.memory_mb {
        exporter["memoryMb"] = mb.into();
    }
    let mut manifest = serde_json::json!({
        "id": "xexp",
        "name": "Test exporter",
        "version": "1.0.0",
        "type": "component",
        "marginApi": 2,
        "permissions": if setup.read { vec!["files.read-sibling"] } else { vec![] },
        "exporter": exporter,
        "contributes": {
            "languages": [{"id": "xexp", "selector": [format!("*.{EXTENSION}")]}],
            "fileEditors": [{
                "id": "editor",
                "label": "Test exporter",
                "selector": [format!("*.{EXTENSION}")],
                "text": true,
                "exports": exports,
            }],
        },
    });
    if setup.figure {
        manifest["component"] = serde_json::json!({
            "module": "exporter.wasm",
            "world": "margin:ext/text-editor@0.1.0",
            "modules": {"diagram": {"module": "figure.wasm", "world": "margin:ext/figure@0.1.0"}},
        });
    }
    manifest
}

/// The extension's folder for `setup`, made once and shared by every test of the process: the
/// core compiles a module once per path, and the compile is the slow part of a test. The folder
/// holds a copy of the compiled module and the manifest, never anything a test changes.
pub fn install(setup: &Setup) -> PathBuf {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static INSTALLED: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let manifest = serde_json::to_string_pretty(&manifest(setup)).unwrap();
    let module = module();
    let mut installed = INSTALLED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    installed
        .entry(manifest.clone())
        .or_insert_with(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/exporter-fixture/installed")
                .join(format!("{}-{}", std::process::id(), installed_count()));
            let extension = root.join("xexp");
            std::fs::create_dir_all(&extension).unwrap();
            std::fs::copy(module, extension.join("exporter.wasm")).unwrap();
            if setup.figure {
                std::fs::copy(figure_module(), extension.join("figure.wasm")).unwrap();
            }
            std::fs::write(extension.join("margin-extension.json"), manifest).unwrap();
            extension
        })
        .clone()
}

fn installed_count() -> usize {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}
