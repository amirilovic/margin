//! The exporter module carrier against the test exporter, a component built from
//! `tests/fixtures/exporter` for `wasm32-wasip2`: the service with a [`TextProducer`], so every
//! failure, the HTML policy and `read` run as the menu, the chat and the command run them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/exporter.rs"]
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use margin::export::text::{TextProducer, Themes};
use margin::export::{ErrorKind, ExportError, Exported, export};
use margin::extensions::manifest::{FileEditor, load_extension};
use support::Setup;

fn isolate() {
    static CACHE: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let dir = CACHE.get_or_init(|| tempfile::tempdir().unwrap());
    margin::component::shared_with(|| Some(dir.path().join("cache")));
}

struct Case {
    dir: tempfile::TempDir,
    editor: FileEditor,
    document: PathBuf,
}

impl Case {
    fn new(setup: Setup) -> Self {
        isolate();
        let dir = tempfile::tempdir().unwrap();
        let extension = support::install(&setup);
        let editor = load_extension(&extension).unwrap().remove(0);
        let document = dir.path().join("note.xexp");
        std::fs::write(&document, "on disk").unwrap();
        Self {
            dir,
            editor,
            document,
        }
    }

    fn producer(&self, text: &str, document: Option<&Path>) -> TextProducer {
        let text = text.to_string();
        TextProducer::for_editor(
            &self.editor,
            document.map(Path::to_path_buf),
            "note.xexp".into(),
            Arc::new(move || text.clone()),
            Themes {
                light: "{\"mode\":\"light\"}".into(),
                dark: "{\"mode\":\"dark\"}".into(),
            },
        )
        .expect("an exporter")
    }

    fn export(
        &self,
        text: &str,
        format: &str,
        name: &str,
        timeout: Duration,
    ) -> Result<Exported, ExportError> {
        let producer = self.producer(text, Some(&self.document));
        export(
            &producer,
            format,
            &self.dir.path().join(name),
            false,
            timeout,
        )
    }

    /// The names in the folder besides the extension and the document.
    fn leftovers(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "extensions" && n != "note.xexp")
            .collect();
        names.sort();
        names
    }
}

const LONG: Duration = Duration::from_secs(60);

#[test]
fn the_module_gets_the_request_and_its_file_is_written() {
    let case = Case::new(Setup::default());
    let done = case.export("hello", "text", "out.out", LONG).unwrap();
    assert_eq!(done.warnings, ["a warning"]);
    let written = std::fs::read_to_string(case.dir.path().join("out.out")).unwrap();
    assert_eq!(
        written,
        "format=text\nname=note.xexp\nlight={\"mode\":\"light\"}\ndark={\"mode\":\"dark\"}\n---\nhello"
    );
    assert_eq!(done.bytes, written.len());
    assert_eq!(std::fs::read_to_string(&case.document).unwrap(), "on disk");
}

#[test]
fn a_trap_a_slow_module_and_an_error_sentence_leave_no_file_and_keep_the_target() {
    let case = Case::new(Setup::default());
    let target = case.dir.path().join("keep.out");
    std::fs::write(&target, "old bytes").unwrap();
    let producer = case.producer("boom", Some(&case.document));

    let trap = export(&producer, "trap", &target, true, LONG).unwrap_err();
    assert_eq!(trap.kind, ErrorKind::ExportFailed, "{trap}");
    assert!(!trap.message.is_empty());

    let started = Instant::now();
    let slow = export(&producer, "hang", &target, true, Duration::from_millis(300)).unwrap_err();
    assert_eq!(slow.kind, ErrorKind::Timeout, "{slow}");
    assert!(started.elapsed() < Duration::from_secs(20));

    let failed = export(&producer, "fail", &target, true, LONG).unwrap_err();
    assert_eq!(failed.kind, ErrorKind::ExportFailed);
    assert!(
        failed.message.contains("the guest refused \"boom\""),
        "{failed}"
    );

    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old bytes");
    assert_eq!(
        case.leftovers(),
        ["keep.out"],
        "no file and no temporary file"
    );

    // A new target stays absent too.
    let err = case.export("boom", "trap", "new.out", LONG).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ExportFailed);
    assert_eq!(case.leftovers(), ["keep.out"]);
}

#[test]
fn a_page_to_print_is_not_available_yet() {
    let case = Case::new(Setup::default());
    let err = case.export("x", "print", "out.pdf", LONG).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ExportFailed);
    assert_eq!(err.message, "printing a page to PDF is not available yet");
    assert!(case.leftovers().is_empty());
}

#[test]
fn an_html_output_gets_the_policy_of_a_surface_export() {
    let case = Case::new(Setup::default());
    case.export("<b>hi</b>", "page", "out.html", LONG).unwrap();
    let html = std::fs::read_to_string(case.dir.path().join("out.html")).unwrap();
    let meta = margin::export::html::policy_meta(&[]).unwrap();
    assert!(
        html.starts_with(&format!("<!doctype html><html><head>{meta}")),
        "{html}"
    );
    assert!(html.contains("script-src 'none'"));
    assert!(html.contains("<b>hi</b>"));
}

fn read_report(case: &Case, text: &str, document: Option<&Path>) -> String {
    let producer = case.producer(text, document);
    let target = case
        .dir
        .path()
        .join(format!("report-{}.txt", rand_name(text)));
    export(&producer, "read", &target, false, LONG).unwrap();
    std::fs::read_to_string(target).unwrap()
}

fn rand_name(text: &str) -> usize {
    text.len() + text.bytes().map(usize::from).sum::<usize>()
}

#[test]
fn read_follows_the_rules_of_the_blocks_view_and_the_permission() {
    let case = Case::new(Setup::default());
    std::fs::write(case.dir.path().join("pic.bin"), b"PIC").unwrap();
    std::fs::create_dir_all(case.dir.path().join("sub")).unwrap();
    std::fs::write(case.dir.path().join("sub/inner.bin"), b"IN").unwrap();
    let absolute = case.dir.path().join("pic.bin");
    let text = format!(
        "pic.bin\n{}\nmissing.bin\nhttps://example.com/a.png\nfile://{}\n../outside.bin\n",
        absolute.display(),
        absolute.display(),
    );
    let report = read_report(&case, &text, Some(&case.document));
    let lines: Vec<&str> = report.lines().collect();
    assert_eq!(lines[0], "pic.bin => ok 3 PIC");
    assert_eq!(lines[1], format!("{} => ok 3 PIC", absolute.display()));
    assert_eq!(lines[2], "missing.bin => err missing.bin does not exist");
    assert!(
        lines[3].starts_with("https://example.com/a.png => err ")
            && lines[3].contains("web address"),
        "{}",
        lines[3]
    );
    assert_eq!(
        lines[4],
        format!("file://{0} => ok 3 PIC", absolute.display())
    );
    assert!(lines[5].contains("../outside.bin => err"), "{}", lines[5]);

    // `..` is allowed: the document's folder's parent holds nothing, but a path that climbs and
    // comes back finds the file.
    let name = case
        .dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let climbing = read_report(&case, &format!("../{name}/pic.bin\n"), Some(&case.document));
    assert_eq!(climbing, format!("../{name}/pic.bin => ok 3 PIC\n"));

    // An untitled document has no folder: a relative path is refused with a sentence that says so.
    let untitled = read_report(&case, "pic.bin\n", None);
    assert!(
        untitled.starts_with("pic.bin => err ") && untitled.contains("untitled"),
        "{untitled}"
    );
    let absolute_untitled = read_report(&case, &format!("{}\n", absolute.display()), None);
    assert!(
        absolute_untitled.contains("=> ok 3 PIC"),
        "{absolute_untitled}"
    );

    // Without the permission every read is refused.
    let denied = Case::new(Setup {
        read: false,
        ..Setup::default()
    });
    std::fs::write(denied.dir.path().join("pic.bin"), b"PIC").unwrap();
    let report = read_report(&denied, "pic.bin\n", Some(&denied.document));
    assert!(
        report.starts_with("pic.bin => err ") && report.contains("files.read-sibling"),
        "{report}"
    );
}

#[test]
fn the_figure_and_highlight_imports_answer_as_stubs() {
    let case = Case::new(Setup::default());
    case.export("x", "host", "host.txt", LONG).unwrap();
    let report = std::fs::read_to_string(case.dir.path().join("host.txt")).unwrap();
    assert_eq!(
        report,
        "figure=Err(\"figures are not available to exporters yet\")\nhighlight=false\n"
    );
}

#[test]
fn a_memory_limit_in_the_manifest_reaches_the_store() {
    let big = "x".repeat(8 * 1024 * 1024);
    let roomy = Case::new(Setup::default());
    roomy.export(&big, "text", "big.out", LONG).unwrap();
    let tight = Case::new(Setup {
        memory_mb: Some(1),
        ..Setup::default()
    });
    let err = tight.export(&big, "text", "big.out", LONG).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ExportFailed, "{err}");
    assert!(tight.leftovers().is_empty());
}
