//! `gridcraft-margin`: GridCraft's spreadsheet editor as a Margin extension process.
//!
//! Margin starts it as `gridcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every spreadsheet tab; `margin-editor` runs the protocol and draws each
//! document's GridCraft app into the IOSurfaces Margin sends.
//!
//! `gridcraft-margin --new <out.xlsx|out.csv> [commands.json]` writes an empty workbook, the
//! extension's template, or one made by running the commands in `commands.json` (a JSON array of
//! `[command, params]` pairs) on it, for test fixtures.
//! `gridcraft-margin --inspect <file> [range]` opens a file as GridCraft would and prints each
//! sheet's name and the cells of `range` (the used range by default) as JSON lines, with values,
//! formulas and number formats, for checking what a save wrote.

mod editor;
mod export;
mod files;
mod mcp;
#[cfg(test)]
mod single_document_tests;

use std::process::ExitCode;

use gridcraft_engine::Session;
use serde_json::{Value, json};

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => {
            editor::scan_fonts_in_background();
            margin_editor::run(
                margin_editor::Options {
                    capabilities: vec![margin_editor::CAP_FILES.into()],
                },
                |ctx, files| Box::new(editor::GridcraftEditor::new(ctx, files)),
            )
        }
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect(file, args.get(2).map(String::as_str)),
            None => Err(anyhow::anyhow!(
                "usage: gridcraft-margin --inspect <file> [range]"
            )),
        },
        Some("--new") => match args.get(1) {
            Some(out) => new_workbook(out, args.get(2).map(String::as_str)),
            None => Err(anyhow::anyhow!(
                "usage: gridcraft-margin --new <out.xlsx> [commands.json]"
            )),
        },
        _ => Err(anyhow::anyhow!(
            "gridcraft-margin runs inside Margin (`{}`), or checks files with --inspect",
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

/// The bytes of the active workbook, encoded for the file name `name`.
fn encode(session: &mut Session, name: &str) -> anyhow::Result<Vec<u8>> {
    let format = if name.to_ascii_lowercase().ends_with(".csv") {
        "csv"
    } else {
        "xlsx"
    };
    let reply = session
        .run("file.saveBytes", json!({"format": format}))
        .map_err(|e| anyhow::anyhow!("file.saveBytes: {e}"))?;
    reply
        .get("base64")
        .and_then(Value::as_str)
        .and_then(gridcraft_engine::io::base64_decode)
        .ok_or_else(|| anyhow::anyhow!("file.saveBytes returned no bytes"))
}

/// Writes an empty workbook to `out`, after running the commands in the file `commands`.
fn new_workbook(out: &str, commands: Option<&str>) -> anyhow::Result<()> {
    let mut session = Session::new();
    session
        .run("file.new", json!({}))
        .map_err(|e| anyhow::anyhow!("file.new: {e}"))?;
    if let Some(commands) = commands {
        let steps: Vec<(String, Value)> =
            serde_json::from_str(&std::fs::read_to_string(commands)?)?;
        for (command, params) in steps {
            session
                .run(&command, params)
                .map_err(|e| anyhow::anyhow!("{command}: {e}"))?;
        }
    }
    let bytes = encode(&mut session, out)?;
    std::fs::write(out, &bytes)?;
    log::info!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}

/// Prints the sheets of `file` and the cells of `range` as JSON lines.
fn inspect(file: &str, range: Option<&str>) -> anyhow::Result<()> {
    let bytes = std::fs::read(file)?;
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = Session::new();
    session
        .run(
            "file.open",
            json!({"name": name, "base64": gridcraft_engine::io::base64_encode(&bytes)}),
        )
        .map_err(|e| anyhow::anyhow!("file.open: {e}"))?;
    let doc = session
        .active()
        .ok_or_else(|| anyhow::anyhow!("nothing opened"))?;
    let sheets: Vec<String> = doc.wb.sheets.iter().map(|s| s.name.clone()).collect();
    println!("{}", json!({"sheets": sheets}));
    let mut params = json!({"formulas": true});
    if let Some(range) = range {
        params["range"] = json!(range);
    }
    let read = session
        .run("sheet.read", params.clone())
        .map_err(|e| anyhow::anyhow!("sheet.read: {e}"))?;
    println!("{}", json!({"read": read}));
    params["formatted"] = json!(true);
    params["formulas"] = json!(false);
    let shown = session
        .run("sheet.read", params)
        .map_err(|e| anyhow::anyhow!("sheet.read: {e}"))?;
    println!("{}", json!({"shown": shown.get("values")}));
    Ok(())
}
