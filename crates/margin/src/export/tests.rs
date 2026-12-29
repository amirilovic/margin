//! The service with a producer that answers from memory: the formats, the errors, the HTML rule
//! and the writer.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::json;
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
        options: Vec::new(),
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
            written: false,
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

    fn produce(
        &self,
        format: &ExportFormat,
        _: &serde_json::Map<String, serde_json::Value>,
        _: Duration,
    ) -> Result<Produced, ExportError> {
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
    let error = export(
        &fake,
        "text",
        &Default::default(),
        &dir.path().join("a.txt"),
        false,
        T,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert_eq!(error.kind.code(), "not_supported");
    assert!(names(dir.path()).is_empty());
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn an_unknown_format_fails_not_supported_and_names_the_known_ones() {
    let fake = Fake::ok(b"x");
    let dir = tempfile::tempdir().unwrap();
    let error = export(
        &fake,
        "pdf",
        &Default::default(),
        &dir.path().join("a.pdf"),
        false,
        T,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert!(error.message.contains("text, page"), "{}", error.message);
}

#[test]
fn a_plain_export_writes_the_bytes_and_hands_on_the_warnings() {
    let fake = Fake::new(Ok(Produced {
        bytes: b"hello".to_vec(),
        warnings: vec!["The font Zapfino is missing.".into()],
        script_hashes: Vec::new(),
        written: false,
    }));
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    let done = export(&fake, "text", &Default::default(), &target, false, T).unwrap();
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
        written: false,
    }));
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.html");
    export(&fake, "page", &Default::default(), &target, false, T).unwrap();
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
    let error = export(
        &fake,
        "page",
        &Default::default(),
        &dir.path().join("o.html"),
        false,
        T,
    )
    .unwrap_err();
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
    let error = export(&fake, "text", &Default::default(), &target, false, T).unwrap_err();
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
    export(&fake, "text", &Default::default(), &target, true, T).unwrap();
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
        fn produce(
            &self,
            _: &ExportFormat,
            _: &serde_json::Map<String, serde_json::Value>,
            _: Duration,
        ) -> Result<Produced, ExportError> {
            std::fs::write(&self.0, b"someone else").unwrap();
            Ok(Produced {
                bytes: b"mine".to_vec(),
                ..Produced::default()
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("out.txt");
    let error = export(
        &Racing(target.clone()),
        "text",
        &Default::default(),
        &target,
        false,
        T,
    )
    .unwrap_err();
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
        let error = export(&fake, "text", &Default::default(), &target, true, T).unwrap_err();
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
    export(&fake, "text", &Default::default(), &fresh, false, T).unwrap_err();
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
        let error =
            export(&fake, "text", &Default::default(), &document, overwrite, T).unwrap_err();
        assert_eq!(error.kind, ErrorKind::BadPath);
        assert_eq!(error.kind.code(), "bad_path");
    }
    // The same file through a different spelling.
    let spelled = dir.path().join("sub/../note.xtest");
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    assert_eq!(
        export(&fake, "text", &Default::default(), &spelled, true, T)
            .unwrap_err()
            .kind,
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
    let error = export(
        &fake,
        "text",
        &Default::default(),
        &dir.path().join("nope/out.txt"),
        false,
        T,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadPath);
    std::fs::create_dir(dir.path().join("folder")).unwrap();
    let error = export(
        &fake,
        "text",
        &Default::default(),
        &dir.path().join("folder"),
        true,
        T,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::BadPath);
}

#[cfg(unix)]
#[test]
fn a_new_file_is_readable_by_others_and_a_replaced_one_keeps_its_mode() {
    use std::os::unix::fs::PermissionsExt as _;
    let fake = Fake::ok(b"x");
    let dir = tempfile::tempdir().unwrap();
    let fresh = dir.path().join("fresh.txt");
    export(&fake, "text", &Default::default(), &fresh, false, T).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&fresh), 0o644);
    let old = dir.path().join("old.txt");
    std::fs::write(&old, b"o").unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o600)).unwrap();
    export(&fake, "text", &Default::default(), &old, true, T).unwrap();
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

fn option(id: &str, kind: ExportOptionKind, default: serde_json::Value) -> ExportOption {
    ExportOption {
        id: id.into(),
        label: id.to_uppercase(),
        description: None,
        kind,
        default,
    }
}

fn with_options() -> ExportFormat {
    let mut f = format("text", "txt", "text/plain");
    f.options = vec![
        option("upper", ExportOptionKind::Boolean, json!(false)),
        option(
            "width",
            ExportOptionKind::Integer {
                min: Some(1),
                max: Some(200),
            },
            json!(80),
        ),
        option(
            "scale",
            ExportOptionKind::Number {
                min: Some(0.5),
                max: Some(4.0),
            },
            json!(1.0),
        ),
        option(
            "mode",
            ExportOptionKind::Choice {
                choices: vec!["fast".into(), "small".into()],
            },
            json!("fast"),
        ),
    ];
    f
}

fn given(value: serde_json::Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap()
}

#[test]
fn options_left_out_take_their_defaults() {
    let resolved = resolve_options(&with_options(), &Map::new()).unwrap();
    assert_eq!(
        Value::Object(resolved),
        json!({"upper": false, "width": 80, "scale": 1.0, "mode": "fast"})
    );
}

#[test]
fn a_string_that_parses_as_the_type_is_accepted() {
    let resolved = resolve_options(
        &with_options(),
        &given(json!({"upper": "true", "width": "12", "scale": "2.5", "mode": "small"})),
    )
    .unwrap();
    assert_eq!(
        Value::Object(resolved),
        json!({"upper": true, "width": 12, "scale": 2.5, "mode": "small"})
    );
}

#[test]
fn an_unknown_id_a_wrong_type_or_a_value_out_of_range_is_not_supported() {
    for bad in [
        json!({"nope": true}),
        json!({"upper": "yes"}),
        json!({"upper": 1}),
        json!({"width": 1.5}),
        json!({"width": "wide"}),
        json!({"width": 0}),
        json!({"width": 201}),
        json!({"scale": 0.1}),
        json!({"scale": "x"}),
        json!({"mode": "huge"}),
        json!({"mode": 3}),
    ] {
        let error = resolve_options(&with_options(), &given(bad.clone())).unwrap_err();
        assert_eq!(error.kind, ErrorKind::NotSupported, "{bad}");
        assert!(
            error.message.contains("upper") && error.message.contains("width"),
            "the message names the format's options: {}",
            error.message
        );
    }
}

#[test]
fn a_format_without_options_refuses_any_and_names_that() {
    let plain = format("text", "txt", "text/plain");
    assert!(resolve_options(&plain, &Map::new()).unwrap().is_empty());
    let error = resolve_options(&plain, &given(json!({"upper": true}))).unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert!(
        error.message.contains("takes no options"),
        "{}",
        error.message
    );
}

#[test]
fn a_refused_option_writes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut fake = Fake::ok(b"hi");
    fake.formats = vec![with_options()];
    let target = dir.path().join("a.txt");
    let error = export(
        &fake,
        "text",
        &given(json!({"width": 999})),
        &target,
        false,
        T,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::NotSupported);
    assert!(fake.asked.borrow().is_empty());
    assert!(!target.exists());
}
