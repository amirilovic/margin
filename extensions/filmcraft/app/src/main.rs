//! `filmcraft-margin`: FilmCraft video in a Margin tab (#109).
//!
//! Margin starts it as `filmcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every tab; `margin-editor` runs the protocol and draws each tab's FilmCraft app
//! into the surfaces Margin sends.

// Copied from FilmCraft's own app (`apps/filmcraft/src/audio.rs`), which is not a library.
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::all,
    dead_code,
    unused
)]
mod audio;
mod bench;
mod editor;
mod export;
mod files;
mod formats;
mod mcp;
mod services;

use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![margin_editor::CAP_FILES.into()],
            }
            .with_export_screen()
            .with_export_file(),
            |ctx, files| Box::new(editor::FilmcraftEditor::new(ctx, files)),
        ),
        _ => Err(anyhow::anyhow!(
            "filmcraft-margin runs inside Margin (`{}`)",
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
