//! `pdfcraft-margin`: PdfCraft PDFs as a Margin extension process.
//!
//! Margin starts it as `pdfcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every PDF tab; `margin-editor` runs the protocol and draws each document's
//! PdfCraft app into the IOSurfaces Margin sends.
//!
//! `pdfcraft-margin --inspect <file>` opens a PDF as PdfCraft does and prints, as JSON, its page
//! count, each page's size, rotation and first line of text, its comments and its form fields'
//! values, for checking what a save wrote. A `--password <pw>` after the file opens an encrypted
//! one.
//!
//! `pdfcraft-margin --protect <in.pdf> <out.pdf> <password>` writes a copy that needs `password`
//! to open, for the password test fixture.
//!
//! `pdfcraft-margin --forbid-copying <in.pdf> <out.pdf>` writes a copy that opens without a
//! password but whose owner forbids copying, for the export refusal test.

mod editor;
mod export;
mod files;
mod mcp;

use std::process::ExitCode;

use pdfcraft_automation::{Automation, Content};
use serde_json::{Value, json};

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![
                    margin_editor::CAP_FILES.into(),
                    margin_editor::CAP_FILES_DROP.into(),
                ],
            },
            |ctx, files| Box::new(editor::PdfcraftEditor::new(ctx, files)),
        ),
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect(
                file,
                args.get(3)
                    .filter(|_| args.get(2).map(String::as_str) == Some("--password")),
            ),
            None => Err(anyhow::anyhow!(
                "usage: pdfcraft-margin --inspect <file> [--password <pw>]"
            )),
        },
        Some("--protect") => match (args.get(1), args.get(2), args.get(3)) {
            (Some(input), Some(out), Some(password)) => {
                protect(input, out, json!({"open_password": password}))
            }
            _ => Err(anyhow::anyhow!(
                "usage: pdfcraft-margin --protect <in.pdf> <out.pdf> <password>"
            )),
        },
        Some("--forbid-copying") => match (args.get(1), args.get(2)) {
            (Some(input), Some(out)) => protect(
                input,
                out,
                json!({"permissions_password": "owner", "copy": false}),
            ),
            _ => Err(anyhow::anyhow!(
                "usage: pdfcraft-margin --forbid-copying <in.pdf> <out.pdf>"
            )),
        },
        _ => Err(anyhow::anyhow!(
            "pdfcraft-margin runs inside Margin (`{}`), or checks a file with --inspect",
            margin_editor::EDITOR_ARG
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// Prints what PdfCraft reads in `file`: pages, comments and form field values.
fn inspect(file: &str, password: Option<&String>) -> anyhow::Result<()> {
    let mut tools = Automation::new();
    let mut open = json!({"path": file});
    if let Some(pw) = password {
        open["password"] = json!(pw);
    }
    let call = |tools: &mut Automation, name: &str, args: Value| -> anyhow::Result<Value> {
        let out = tools
            .call(name, &args)
            .map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        Ok(out
            .into_iter()
            .find_map(|c| match c {
                Content::Json(v) => Some(v),
                Content::Png { .. } => None,
            })
            .unwrap_or(Value::Null))
    };
    let opened = call(&mut tools, "doc_open", open)?;
    let doc = opened.get("doc").cloned().unwrap_or(json!(1));
    let info = call(&mut tools, "doc_info", json!({"doc": doc}))?;
    let pages = info
        .get("pages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut shown = Vec::new();
    for (i, page) in pages.iter().enumerate() {
        let text = call(
            &mut tools,
            "text_extract",
            json!({"doc": doc, "pages": [i + 1]}),
        )?;
        let first = text
            .pointer("/pages/0/text")
            .or_else(|| text.get("text"))
            .and_then(Value::as_str)
            .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
            .unwrap_or_default()
            .to_string();
        shown.push(json!({"page": i + 1, "size": [page.get("width"), page.get("height")], "rotate": page.get("rotate"), "first_line": first}));
    }
    let comments = call(&mut tools, "comment_list", json!({"doc": doc}))?;
    let fields = call(&mut tools, "form_fields", json!({"doc": doc})).unwrap_or(Value::Null);
    let summary = json!({
        "file": file,
        "pages": shown,
        "comments": comments.get("comments").cloned().unwrap_or(comments),
        "fields": fields.get("fields").cloned().unwrap_or(fields)
            .as_array().map(|f| f.iter().map(|f| json!({"name": f.get("name"), "value": f.get("value")})).collect::<Vec<_>>()),
    });
    println!("{}", serde_json::to_string_pretty(&summary)?);
    Ok(())
}

/// Writes `input` to `out` with the given `doc_protect` arguments applied.
fn protect(input: &str, out: &str, protection: Value) -> anyhow::Result<()> {
    let mut tools = Automation::new();
    let first = |r: Vec<Content>| {
        r.into_iter().find_map(|c| match c {
            Content::Json(v) => Some(v),
            Content::Png { .. } => None,
        })
    };
    let opened = first(
        tools
            .call("doc_open", &json!({"path": input}))
            .map_err(|e| anyhow::anyhow!("doc_open: {e}"))?,
    );
    let doc = opened
        .and_then(|o| o.get("doc").cloned())
        .unwrap_or(json!(1));
    let mut args = protection;
    if let Some(map) = args.as_object_mut() {
        map.insert("doc".to_string(), doc.clone());
    }
    tools
        .call("doc_protect", &args)
        .map_err(|e| anyhow::anyhow!("doc_protect: {e}"))?;
    tools
        .call("doc_save", &json!({"doc": doc, "path": out}))
        .map_err(|e| anyhow::anyhow!("doc_save: {e}"))?;
    log::info!("wrote {out}");
    Ok(())
}
