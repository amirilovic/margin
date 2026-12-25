//! The service with a producer that answers from memory: the formats, the errors, the HTML rule
//! and the writer.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

const T: Duration = Duration::from_secs(5);

fn format(id: &str, extension: &str, media_type: &str) -> ExportFormat {
    ExportFormat {
        id: id.into(),
        label: id.to_uppercase(),
        extension: extension.into(),
        media_type: media_type.into(),
    }
}

struct Fake {
    formats: Vec<ExportFormat>,
    document: Option<PathBuf>,
    answer: Result<Produced, ExportError>,
    asked: RefCell<Vec<String>>,
}

impl Fake {
    fn new(answer: Result<Produced, ExportError>) -> Self {
        Self {
            formats: vec![
                format("text", "txt", "text/plain"),
                format("page", "html", "text/html"),
            ],
            document: None,
            answer,
            asked: RefCell::new(Vec::new()),
        }
    }

    fn ok(bytes: &[u8]) -> Self {
        Self::new(Ok(Produced {
            bytes: bytes.to_vec(),
            warnings: Vec::new(),
            script_hashes: Vec::new(),
        }))
    }
}

impl Producer for Fake {
    fn formats(&self) -> Vec<ExportFormat> {
        self.formats.clone()
    }

    fn document_path(&self) -> Option<PathBuf> {
        self.document.clone()
    }

    fn produce(&self, format: &ExportFormat, _: Duration) -> Result<Produced, ExportError> {
        self.asked.borrow_mut().push(format.id.clone());
        self.answer.clone()
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn an_editor_without_formats_lists_none_and_fails_not_supported() {
    let mut fake = Fake::ok(b"x");
    fake.formats.clear();
    let dir = tempfile::tempdir().unwrap();
    assert!(fake.formats().is_empty());
    let error = export(&fake, "text", &dir.path().join("a.txt"), false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert_eq!(error.kind.code(), "not_supported");
    assert!(names(dir.path()).is_empty());
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn an_unknown_format_fails_not_supported_and_names_the_known_ones() {
    let fake = Fake::ok(b"x");
    let dir = tempfile::tempdir().unwrap();
    let error = export(&fake, "pdf", &dir.path().join("a.pdf"), false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert!(error.message.contains("text, page"), "{}", error.message);
}

#[test]
fn a_plain_export_writes_the_bytes_and_hands_on_the_warnings() {
    let fake = Fake::new(Ok(Produced {
        bytes: b"hello".to_vec(),
        warnings: vec!["The font Zapfino is missing.".into()],
        script_hashes: Vec::new(),
    }));
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    let done = export(&fake, "text", &target, false, T).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"hello");
    assert_eq!(done.path, target);
    assert_eq!(done.format, "text");
    assert_eq!(done.bytes, 5);
    assert_eq!(done.warnings, vec!["The font Zapfino is missing."]);
    assert_eq!(names(dir.path()), vec!["out.txt"]);
}

#[test]
fn an_html_export_gets_the_policy_with_the_editors_hashes() {
    let fake = Fake::new(Ok(Produced {
        bytes: b"<!doctype html><html><head><script>v()</script></head><body><script>evil()</script></body></html>".to_vec(),
        warnings: Vec::new(),
        script_hashes: vec!["sha256-VIEWER=".into()],
    }));
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.html");
    export(&fake, "page", &target, false, T).unwrap();
    let written = std::fs::read_to_string(&target).unwrap();
    let meta = page::policy_meta(&["sha256-VIEWER=".into()]).unwrap();
    let viewport = page::VIEWPORT_META;
    assert_eq!(
        written,
        format!(
            "<!doctype html><html><head>{meta}{viewport}<script>v()</script></head><body><script>evil()</script></body></html>"
        )
    );
    assert!(meta.contains("script-src 'sha256-VIEWER=';"));
}

#[test]
fn html_that_is_not_utf8_fails_and_writes_nothing() {
    let fake = Fake::ok(b"<head>\xff");
    let dir = tempfile::tempdir().unwrap();
    let error = export(&fake, "page", &dir.path().join("o.html"), false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::ExportFailed);
    assert!(names(dir.path()).is_empty());
}

#[test]
fn an_existing_target_is_kept_unless_overwrite_is_set() {
    let fake = Fake::ok(b"new");
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    std::fs::write(&target, b"old").unwrap();
    let before = std::fs::metadata(&target).unwrap().modified().unwrap();
    let error = export(&fake, "text", &target, false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::FileExists);
    assert_eq!(error.kind.code(), "file_exists");
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_eq!(
        std::fs::metadata(&target).unwrap().modified().unwrap(),
        before
    );
    // The editor was not asked, because the answer would have been thrown away.
    assert!(fake.asked.borrow().is_empty());
    assert_eq!(names(dir.path()), vec!["out.txt"]);
    export(&fake, "text", &target, true, T).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"new");
    assert_eq!(names(dir.path()), vec!["out.txt"]);
}

#[test]
fn a_file_that_appears_while_the_editor_works_is_not_replaced() {
    struct Racing(PathBuf);
    impl Producer for Racing {
        fn formats(&self) -> Vec<ExportFormat> {
            vec![format("text", "txt", "text/plain")]
        }
        fn document_path(&self) -> Option<PathBuf> {
            None
        }
        fn produce(&self, _: &ExportFormat, _: Duration) -> Result<Produced, ExportError> {
            std::fs::write(&self.0, b"someone else").unwrap();
            Ok(Produced {
                bytes: b"mine".to_vec(),
                ..Produced::default()
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    let error = export(&Racing(target.clone()), "text", &target, false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::FileExists);
    assert_eq!(std::fs::read(&target).unwrap(), b"someone else");
    assert_eq!(names(dir.path()), vec!["out.txt"]);
}

#[test]
fn failures_of_the_editor_leave_no_file_and_keep_an_existing_one() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    std::fs::write(&target, b"old").unwrap();
    let before = std::fs::metadata(&target).unwrap().modified().unwrap();
    for kind in [
        ErrorKind::ExportFailed,
        ErrorKind::Timeout,
        ErrorKind::NotRunning,
    ] {
        let fake = Fake::new(Err(ExportError::new(kind, "no")));
        let error = export(&fake, "text", &target, true, T).unwrap_err();
        assert_eq!(error.kind, kind);
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(
            std::fs::metadata(&target).unwrap().modified().unwrap(),
            before
        );
        assert_eq!(names(dir.path()), vec!["out.txt"]);
    }
    let fake = Fake::new(Err(ExportError::new(ErrorKind::ExportFailed, "no")));
    let fresh = dir.path().join("fresh.txt");
    export(&fake, "text", &fresh, false, T).unwrap_err();
    assert_eq!(names(dir.path()), vec!["out.txt"]);
}

#[test]
fn the_documents_own_file_is_never_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let document = dir.path().join("note.xtest");
    std::fs::write(&document, b"mine").unwrap();
    let mut fake = Fake::ok(b"exported");
    fake.document = Some(document.clone());
    fake.formats = vec![format("text", "xtest", "text/plain")];
    for overwrite in [false, true] {
        let error = export(&fake, "text", &document, overwrite, T).unwrap_err();
        assert_eq!(error.kind, ErrorKind::BadPath);
        assert_eq!(error.kind.code(), "bad_path");
    }
    // The same file through a different spelling.
    let spelled = dir.path().join("sub/../note.xtest");
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    assert_eq!(
        export(&fake, "text", &spelled, true, T).unwrap_err().kind,
        ErrorKind::BadPath
    );
    assert_eq!(std::fs::read(&document).unwrap(), b"mine");
    assert!(fake.asked.borrow().is_empty());
    assert_eq!(names(dir.path()), vec!["note.xtest", "sub"]);
}

#[test]
fn a_missing_folder_or_a_folder_as_target_is_a_bad_path() {
    let fake = Fake::ok(b"x");
    let dir = tempfile::tempdir().unwrap();
    let error = export(&fake, "text", &dir.path().join("nope/out.txt"), false, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadPath);
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    let error = export(&fake, "text", &dir.path().join("folder"), true, T).unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadPath);
}

#[cfg(unix)]
#[test]
fn a_new_file_is_readable_by_others_and_a_replaced_one_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let fake = Fake::ok(b"x");
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh.txt");
    export(&fake, "text", &fresh, false, T).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&fresh), 0o644);
    let old = dir.path().join("old.txt");
    std::fs::write(&old, b"o").unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o600)).unwrap();
    export(&fake, "text", &old, true, T).unwrap();
    assert_eq!(mode(&old), 0o600);
}

#[test]
fn the_default_target_is_the_document_with_the_formats_extension() {
    let document = Path::new("/work/contract.pdf");
    assert_eq!(
        write::default_target(document, "txt", "txt"),
        Path::new("/work/contract.txt")
    );
    assert_eq!(
        write::default_target(document, "png-all", "zip"),
        Path::new("/work/contract.zip")
    );
    // The format has the document's own extension: the id keeps the file apart.
    assert_eq!(
        write::default_target(document, "flattened", "pdf"),
        Path::new("/work/contract-flattened.pdf")
    );
    // A bare name stays in the current folder, and a name with dots keeps them.
    assert_eq!(
        write::default_target(Path::new("a.b.pdf"), "flattened", "pdf"),
        Path::new("a.b-flattened.pdf")
    );
    assert_eq!(
        write::default_target(Path::new("a.b.pdf"), "txt", "txt"),
        Path::new("a.b.txt")
    );
}

#[test]
fn the_default_target_never_names_the_document_and_check_target_still_refuses_it() {
    let dir = tempfile::tempdir().unwrap();
    let document = dir.path().join("contract.pdf");
    std::fs::write(&document, b"original").unwrap();
    let target = write::default_target(&document, "flattened", "pdf");
    assert_eq!(target, dir.path().join("contract-flattened.pdf"));
    assert!(write::check_target(&target, Some(&document), false).is_ok());
    assert!(write::check_target(&document, Some(&document), true).is_err());
}
