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

/// What the tab asks Margin for: file panels (`files/pick`) and the files dropped on the view.
/// The tab imports a dropped media file and sends any other (a project, say) back, so Margin
/// opens it as a tab.
fn options() -> margin_editor::Options {
    margin_editor::Options {
        capabilities: vec![
            margin_editor::CAP_FILES.into(),
            margin_editor::CAP_FILES_DROP.into(),
        ],
    }
    .with_export_screen()
    .with_export_file()
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(options(), |ctx, files| {
            Box::new(editor::FilmcraftEditor::new(ctx, files))
        }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_declares_that_it_takes_dropped_files() {
        let options = options();
        for capability in [margin_editor::CAP_FILES, margin_editor::CAP_FILES_DROP] {
            assert!(
                options.capabilities.iter().any(|c| c == capability),
                "{capability}"
            );
        }
    }
}
