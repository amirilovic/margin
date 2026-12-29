//! `vectorcraft-margin`: VectorCraft documents as a Margin extension process.
//!
//! Margin starts it as `vectorcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every document tab; `margin-editor` runs the protocol and draws each document's
//! VectorCraft app into the surfaces Margin sends.

mod editor;
mod export;
mod files;
#[cfg(target_os = "linux")]
mod margin_clipboard;
mod mcp;

use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![margin_editor::CAP_FILES.into()],
            }
            .with_export_screen(),
            |ctx, files| Box::new(editor::VectorcraftEditor::new(ctx, files)),
        ),
        _ => Err(anyhow::anyhow!(
            "vectorcraft-margin runs inside Margin (`{}`)",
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
