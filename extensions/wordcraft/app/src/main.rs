//! `wordcraft-margin`: WordCraft documents as a Margin extension process.
//!
//! Margin starts it as `wordcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every document tab; `margin-editor` runs the protocol and draws each document's
//! WordCraft app into the IOSurfaces Margin sends.
//!
//! `wordcraft-margin --inspect <file>` opens a file as WordCraft does and prints its body
//! paragraphs as JSON lines (index, style, outline level, text), for checking what a save wrote.
//! `wordcraft-margin --new <out.docx>` writes an empty document, the template behind the "+" menu.
//! `wordcraft-margin --sample <out>` writes WordCraft's sample document, in the format the name's
//! extension gives (`.docx`, `.odt`, `.rtf`), for test fixtures.

mod editor;
mod export;
mod files;
#[cfg(target_os = "linux")]
mod margin_clipboard;
mod mcp;

use std::process::ExitCode;

use serde_json::json;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![margin_editor::CAP_FILES.into()],
            },
            |ctx, files| Box::new(editor::WordcraftEditor::new(ctx, files)),
        ),
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect(file),
            None => Err(anyhow::anyhow!("usage: wordcraft-margin --inspect <file>")),
        },
        Some("--new") => match args.get(1) {
            Some(out) => new_document(out),
            None => Err(anyhow::anyhow!("usage: wordcraft-margin --new <out.docx>")),
        },
        Some("--sample") => match args.get(1) {
            Some(out) => write_document(out, wordcraft_engine::sample::sample_document()),
            None => Err(anyhow::anyhow!("usage: wordcraft-margin --sample <out>")),
        },
        _ => Err(anyhow::anyhow!(
            "wordcraft-margin runs inside Margin (`{}`), or checks a file with --inspect",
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

/// Prints the body paragraphs of `file` as JSON lines.
fn inspect(file: &str) -> anyhow::Result<()> {
    let bytes = std::fs::read(file)?;
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let doc =
        wordcraft_engine::io::open_bytes(&name, &bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    for (index, block) in doc.body.iter().enumerate() {
        let Some(para) = block.as_para() else {
            println!("{}", json!({"index": index, "type": "table"}));
            continue;
        };
        let resolved = doc.styles.resolve_para(&para.props);
        println!(
            "{}",
            json!({"index": index, "style": para.props.style, "outline": resolved.outline_level, "text": para.plain_text()})
        );
    }
    Ok(())
}

/// Writes an empty document to `out`, in the format its extension names.
fn new_document(out: &str) -> anyhow::Result<()> {
    let mut session = wordcraft_engine::Session::new(wordcraft_engine::doc::Document::new());
    let doc = session.normal_document();
    write_document(out, doc)
}

/// Writes `doc` to `out`, in the format its extension names.
fn write_document(out: &str, doc: wordcraft_engine::doc::Document) -> anyhow::Result<()> {
    let session = wordcraft_engine::Session::new(wordcraft_engine::doc::Document::new());
    let opts = wordcraft_engine::cmd::file::export_options(&session, &json!({}));
    let bytes = wordcraft_engine::io::save_bytes_with(out, &doc, None, &opts)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    std::fs::write(out, &bytes)?;
    log::info!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
