//! `figcraft-margin`: FigCraft's board editor as a Margin extension process.
//!
//! Margin starts it as `figcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every board tab; `margin-editor` runs the protocol and draws each document's
//! FigCraft app into the IOSurfaces Margin sends.
//!
//! `figcraft-margin --new-board <template> <out.figcraft>` writes a board made from one of
//! FigCraft's board templates (`retrospective`, `brainstorm`, ...), or an empty board for
//! `empty`, for test fixtures and the templates the "+" menu creates files from.
//! `figcraft-margin --new-design <template> <out.figcraft>` does the same for a design file, from
//! one of FigCraft's file templates (`template.list`) or `empty`.
//! `figcraft-margin --export-fig <board.figcraft> <out.fig>` writes FigCraft's `.fig` export of
//! a file, from which a test makes a synthetic FigJam `.jam` (the same archive with a `fig-jam.`
//! canvas header, as FigCraft's own tests do).
//! `figcraft-margin --inspect <file>` opens a file as FigCraft would and prints its nodes as
//! JSON lines (id, type, name, text, bounds), for checking what a save wrote.

mod editor;
mod export;
mod mcp;
mod services;

use std::process::ExitCode;

use figcraft_engine::Session;
use figcraft_engine::cmd::file::FileSnapshot;
use serde_json::json;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => {
            editor::scan_fonts_in_background();
            margin_editor::run(
                margin_editor::Options {
                    capabilities: vec![
                        margin_editor::CAP_FILES.into(),
                        margin_editor::CAP_FILES_DROP.into(),
                    ],
                },
                |ctx, files| Box::new(editor::FigcraftEditor::new(ctx, files)),
            )
        }
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect(file),
            None => Err(anyhow::anyhow!("usage: figcraft-margin --inspect <file>")),
        },
        Some("--export-fig") => match (args.get(1), args.get(2)) {
            (Some(board), Some(out)) => export_fig(board, out),
            _ => Err(anyhow::anyhow!(
                "usage: figcraft-margin --export-fig <board.figcraft> <out.fig>"
            )),
        },
        Some(kind @ ("--new-board" | "--new-design")) => match (args.get(1), args.get(2)) {
            (Some(template), Some(out)) => new_file(kind == "--new-board", template, out),
            _ => Err(anyhow::anyhow!(
                "usage: figcraft-margin {kind} <template|empty> <out.figcraft>"
            )),
        },
        _ => Err(anyhow::anyhow!(
            "figcraft-margin runs inside Margin (`{}`), or makes a test board with --new-board",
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

/// Writes a new board, or a design file, made from `template` (`empty` for none) to `out`.
fn new_file(board: bool, template: &str, out: &str) -> anyhow::Result<()> {
    figcraft_text::scan_system_fonts_on_demand();
    let name = std::path::Path::new(out)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| template.to_string());
    let mut session = Session::empty();
    let steps = match (board, template) {
        (true, "empty") => vec![("file.newBoard", json!({"name": name}))],
        (true, _) => vec![
            ("file.newBoard", json!({"name": name})),
            ("board.template", json!({"name": template, "x": 0, "y": 0})),
        ],
        (false, "empty") => vec![("file.new", json!({"name": name}))],
        (false, _) => vec![("file.newFromTemplate", json!({"template": template}))],
    };
    for (command, params) in steps {
        session
            .execute(command, &params)
            .map_err(|e| anyhow::anyhow!("{command} {params}: {e}"))?;
    }
    let ds = session.ds().map_err(|e| anyhow::anyhow!("{e}"))?;
    let bytes = FileSnapshot::of(ds)
        .encode()
        .map_err(|e| anyhow::anyhow!("encoding: {e}"))?;
    std::fs::write(out, &bytes)?;
    log::info!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}

/// Prints the nodes of `file` as JSON lines.
fn inspect(file: &str) -> anyhow::Result<()> {
    use base64::Engine as _;
    figcraft_text::scan_system_fonts_on_demand();
    let bytes = std::fs::read(file)?;
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = Session::empty();
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    session
        .execute("file.open", &json!({"name": name, "data": data}))
        .map_err(|e| anyhow::anyhow!("file.open: {e}"))?;
    let ds = session.ds().map_err(|e| anyhow::anyhow!("{e}"))?;
    for node in ds.doc.nodes() {
        let bounds = ds.doc.world_bounds(node.id).map(|b| {
            json!([
                b.x0.round(),
                b.y0.round(),
                (b.x1 - b.x0).round(),
                (b.y1 - b.y0).round()
            ])
        });
        let text = node.kind.text().map(|t| t.characters.clone());
        println!(
            "{}",
            json!({"id": node.id.to_string(), "type": node.kind.type_name(), "name": node.name, "text": text, "bounds": bounds})
        );
    }
    Ok(())
}

/// Writes FigCraft's `.fig` export of `board` to `out`.
fn export_fig(board: &str, out: &str) -> anyhow::Result<()> {
    use base64::Engine as _;
    figcraft_text::scan_system_fonts_on_demand();
    let bytes = std::fs::read(board)?;
    let mut session = Session::empty();
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    session
        .execute(
            "file.open",
            &json!({"name": "board.figcraft", "data": data}),
        )
        .map_err(|e| anyhow::anyhow!("file.open: {e}"))?;
    let exported = session
        .execute("file.export", &json!({"format": "fig"}))
        .map_err(|e| anyhow::anyhow!("file.export: {e}"))?;
    let data = exported
        .get("data")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("the export has no data: {exported}"))?;
    let fig = base64::engine::general_purpose::STANDARD.decode(data)?;
    std::fs::write(out, &fig)?;
    log::info!("wrote {out} ({} bytes)", fig.len());
    Ok(())
}
