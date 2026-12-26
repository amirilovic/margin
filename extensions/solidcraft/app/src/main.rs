//! `solidcraft-margin`: SolidCraft's 3D view as a Margin extension process (a trial).
//!
//! Margin starts it as `solidcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every model tab; `margin-editor` runs the protocol and draws each document's
//! SolidCraft app into the IOSurfaces Margin sends.
//!
//! `solidcraft-margin --inspect <file>` opens a file through the editor's own code, writes it
//! back the way a save does, and prints what the two have in common, for checking a save.

mod editor;
mod fixtures;
mod inspect;
mod model;
mod state;

use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Before any thread: SolidCraft reads these folders from the environment.
    state::keep_state_in_a_temporary_folder();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![],
                device_request: Some(editor::device_request),
            },
            |ctx, _files| Box::new(editor::SolidcraftEditor::new(ctx)),
        ),
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect::run(file),
            None => Err(anyhow::anyhow!("usage: solidcraft-margin --inspect <file>")),
        },
        Some("--make-fixtures") => match args.get(1) {
            Some(dir) => fixtures::run(dir),
            None => Err(anyhow::anyhow!(
                "usage: solidcraft-margin --make-fixtures <dir>"
            )),
        },
        _ => Err(anyhow::anyhow!(
            "solidcraft-margin runs inside Margin (`{}`), or checks files with --inspect",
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
