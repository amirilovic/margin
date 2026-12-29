//! The chat's `export_document` tool on a PDF open in the real PdfCraft extension: each file has
//! the bytes and warnings the export service gives for the same format, and a PDF whose owner
//! forbids copying is refused. The tests are skipped, with a printed line, when `pdfcraft-margin`
//! is not built (`cargo build -p pdfcraft-margin` in `extensions/pdfcraft`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::TestAppContext;
use serde_json::json;

use super::{Fixture, find_bin, init, open_window, wait_for};
use crate::extensions::ExtensionHost;
use crate::extensions::manifest::{FileEditor, load_extension};

/// The built PdfCraft binary: in the root target folder, or in its own workspace's.
fn pdfcraft_binary() -> Option<PathBuf> {
    find_bin("pdfcraft-margin").or_else(|| {
        let own = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../extensions/pdfcraft/target/debug/pdfcraft-margin");
        own.is_file().then_some(own)
    })
}

/// A one-page PDF with a line of text, written by hand: sample content only.
fn sample_pdf() -> Vec<u8> {
    let body = "BT /F1 24 Tf 20 150 Td (Sample page) Tj ET";
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [4 0 R] /Count 1 /MediaBox [0 0 200 300] >>".to_string(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R /Resources << /Font << /F1 3 0 R >> >> >>"
            .to_string(),
        format!("<< /Length {} >>\nstream\n{body}\nendstream", body.len()),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// PdfCraft's manifest, its tool list and `binary` copied under a temporary extensions folder.
fn install(folder: &Path, binary: &Path) -> FileEditor {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../extensions/pdfcraft");
    let extension = folder.join("extensions/pdfcraft");
    std::fs::create_dir_all(extension.join("bin")).unwrap();
    for name in ["margin-extension.json", "tools.json"] {
        std::fs::copy(source.join(name), extension.join(name)).unwrap();
    }
    std::fs::copy(binary, extension.join("bin/pdfcraft-margin")).unwrap();
    load_extension(&extension).unwrap().remove(0)
}

const IDS: [&str; 8] = [
    "png",
    "png-300",
    "png-selected",
    "png-selected-300",
    "png-all",
    "png-all-300",
    "txt",
    "flattened",
];

#[test]
fn the_manifest_lists_the_eight_formats_in_order() {
    let f = Fixture::new();
    // The manifest asks for a binary, which the test never starts.
    let stand_in = f.dir.path().join("stand-in");
    std::fs::write(&stand_in, b"").unwrap();
    let editor = install(f.dir.path(), &stand_in);
    let formats: Vec<(&str, &str, &str, &str)> = editor
        .exports
        .iter()
        .map(|e| {
            (
                e.id.as_str(),
                e.label.as_str(),
                e.extension.as_str(),
                e.media_type.as_str(),
            )
        })
        .collect();
    assert_eq!(
        formats,
        [
            (
                "png",
                "PNG of the current page, 150 dpi",
                "png",
                "image/png"
            ),
            (
                "png-300",
                "PNG of the current page, 300 dpi",
                "png",
                "image/png"
            ),
            (
                "png-selected",
                "PNG of the selected pages, 150 dpi (ZIP)",
                "zip",
                "application/zip"
            ),
            (
                "png-selected-300",
                "PNG of the selected pages, 300 dpi (ZIP)",
                "zip",
                "application/zip"
            ),
            (
                "png-all",
                "PNG of all pages, 150 dpi (ZIP)",
                "zip",
                "application/zip"
            ),
            (
                "png-all-300",
                "PNG of all pages, 300 dpi (ZIP)",
                "zip",
                "application/zip"
            ),
            ("txt", "Plain text", "txt", "text/plain"),
            ("flattened", "Flattened PDF", "pdf", "application/pdf"),
        ]
    );
    let ids: Vec<&str> = editor.exports.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, IDS);
}

/// The window with `file` open in PdfCraft, and the chat's export tool and the service's
/// producer for it.
struct Open {
    tools: std::sync::Arc<dyn margin_agent::tools::EditorTools>,
    producer: crate::export::surface::SurfaceProducer,
}

#[gpui::test]
fn the_chat_tool_exports_a_pdf_with_the_same_bytes_and_warnings_as_the_service(
    cx: &mut TestAppContext,
) {
    let Some(binary) = pdfcraft_binary() else {
        eprintln!("skipped: pdfcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    let file = f.dir.path().join("contract.pdf");
    std::fs::write(&file, sample_pdf()).unwrap();
    let open = open_pdf(cx, &f, &editor, &file);
    for (format, extension) in [("png", "png"), ("txt", "txt"), ("flattened", "pdf")] {
        let chat_out = f.dir.path().join(format!("chat-{format}.{extension}"));
        let reply = open
            .tools
            .call(
                "export_document",
                json!({"format": format, "path": chat_out.file_name().unwrap().to_str().unwrap()}),
            )
            .unwrap();
        let service_out = f.dir.path().join(format!("service-{format}.{extension}"));
        let done = crate::export::export(
            &open.producer,
            format,
            &Default::default(),
            &service_out,
            false,
            Duration::from_secs(120),
        )
        .unwrap();
        let chat_bytes = std::fs::read(&chat_out).unwrap();
        assert!(!chat_bytes.is_empty(), "{format}");
        assert_eq!(chat_bytes, std::fs::read(&service_out).unwrap(), "{format}");
        assert_eq!(reply["warnings"], json!(done.warnings), "{format}");
    }
    // The document was not changed or saved.
    assert_eq!(std::fs::read(&file).unwrap(), sample_pdf());
}

#[gpui::test]
fn a_pdf_that_forbids_copying_is_refused_by_the_chat_tool_and_leaves_no_file(
    cx: &mut TestAppContext,
) {
    let Some(binary) = pdfcraft_binary() else {
        eprintln!("skipped: pdfcraft-margin is not built");
        return;
    };
    let f = Fixture::new();
    init(cx, &f.home);
    let editor = install(f.dir.path(), &binary);
    let plain = f.dir.path().join("plain.pdf");
    std::fs::write(&plain, sample_pdf()).unwrap();
    let file = f.dir.path().join("locked.pdf");
    let made = std::process::Command::new(&binary)
        .arg("--forbid-copying")
        .arg(&plain)
        .arg(&file)
        .status()
        .unwrap();
    assert!(made.success());
    let open = open_pdf(cx, &f, &editor, &file);
    for format in IDS {
        let out = f.dir.path().join(format!("locked-{format}.out"));
        let error = open
            .tools
            .call(
                "export_document",
                json!({"format": format, "path": out.file_name().unwrap().to_str().unwrap()}),
            )
            .unwrap_err();
        let said = error.to_string();
        assert!(said.contains("export_failed"), "{format}: {said}");
        assert!(
            said.contains(
                "The PDF's owner does not allow copying its content, so it cannot be exported."
            ),
            "{format}: {said}"
        );
        assert!(!out.exists(), "{format} left a file");
    }
}

fn open_pdf(cx: &mut TestAppContext, f: &Fixture, editor: &FileEditor, file: &Path) -> Open {
    cx.update(|cx| ExtensionHost::init_with(vec![editor.clone()], cx));
    let (view, cx) = open_window(cx, &f.home, vec![file.to_path_buf()]);
    let ext = view
        .read_with(cx, |this, _| this.extension_view_at(0))
        .unwrap();
    let link = ext.read_with(cx, |view, _| view.link());
    wait_for(cx, "the editor to start", |_| {
        link.get()
            .is_some_and(|(process, _)| process.has_capability("export"))
    });
    let untitled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tools = crate::export::agent::wrap(
        std::sync::Arc::new(crate::preview::agent::NoTools),
        editor,
        &link,
        file,
        &untitled,
    );
    let producer = crate::export::surface::SurfaceProducer::new(
        editor.exports.clone(),
        link.clone(),
        Some(file.to_path_buf()),
    );
    Open { tools, producer }
}
