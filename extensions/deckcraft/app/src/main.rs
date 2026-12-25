//! `deckcraft-margin`: DeckCraft's presentation editor as a Margin extension process.
//!
//! Margin starts it as `deckcraft-margin --margin-editor` with the control channel on fd 3. One
//! process serves every presentation tab; `margin-editor` runs the protocol and draws each
//! presentation's DeckCraft app into the IOSurfaces Margin sends.
//!
//! `deckcraft-margin --new <out.pptx>` writes a new presentation with one title slide, as
//! DeckCraft's File > New makes it; `templates/presentation.pptx` is made this way. With
//! `--demo` after the path it writes a three-slide test deck with a title and bullets, a push
//! transition into slide 2 and a fade-in of slide 3's bullets.
//! `deckcraft-margin --inspect <file>` opens a file as DeckCraft would and prints its slides as
//! JSON lines (index, layout, and each shape's id, name and text), for checking what a save wrote.

mod editor;
mod export;
mod files;
mod mcp;

use std::process::ExitCode;

use deckcraft_engine::Session;
use deckcraft_engine::cmd::base64_encode;
use serde_json::{Value, json};

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp_millis()
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some(margin_editor::EDITOR_ARG) => margin_editor::run(
            margin_editor::Options {
                capabilities: vec![margin_editor::CAP_FILES.into()],
            },
            |ctx, files| Box::new(editor::DeckcraftEditor::new(ctx, files)),
        ),
        Some("--inspect") => match args.get(1) {
            Some(file) => inspect(file),
            None => Err(anyhow::anyhow!("usage: deckcraft-margin --inspect <file>")),
        },
        Some("--new") => match args.get(1) {
            Some(out) => new_presentation(out, args.get(2).is_some_and(|a| a == "--demo")),
            None => Err(anyhow::anyhow!(
                "usage: deckcraft-margin --new <out.pptx> [--demo]"
            )),
        },
        _ => Err(anyhow::anyhow!(
            "deckcraft-margin runs inside Margin (`{}`), or makes a test file with --new",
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

/// Writes a new presentation with one title slide to `out`, as `.pptx`. With `demo`, the title
/// slide has text and two slides with a title and bullets follow.
fn new_presentation(out: &str, demo: bool) -> anyhow::Result<()> {
    let mut session = Session::new();
    let mut run = |command: &str, params: Value| {
        session
            .execute(command, &params)
            .map_err(|e| anyhow::anyhow!("{command}: {e}"))
    };
    run("file.new", json!({}))?;
    if demo {
        run("text.set", json!({"id": 258, "text": "Quarterly review"}))?;
        run(
            "text.set",
            json!({"id": 259, "text": "Margin team, December"}),
        )?;
        run(
            "slide.new",
            json!({"layout": "titleAndContent", "title": "Agenda", "body": "Where we are\nWhat shipped\nWhat is next"}),
        )?;
        run("transition.set", json!({"kind": "push", "duration": 1000}))?;
        run(
            "slide.new",
            json!({"layout": "titleAndContent", "title": "What shipped", "body": "Boards in a tab\nOne chat per file\nUndo for agent turns"}),
        )?;
        let body = session
            .doc()
            .ok()
            .and_then(|d| d.doc.slides.last())
            .and_then(|slide| slide.shapes.last())
            .map(|shape| shape.id.0)
            .ok_or_else(|| anyhow::anyhow!("the last slide has no shapes"))?;
        session
            .execute(
                "animation.add",
                &json!({"effect": "fade", "class": "entrance", "ids": [body]}),
            )
            .map_err(|e| anyhow::anyhow!("animation.add: {e}"))?;
    }
    let doc = session.doc().map_err(|e| anyhow::anyhow!("{e}"))?;
    let bytes = deckcraft_engine::cmd::file::save_bytes(&doc.doc, "pptx")
        .map_err(|e| anyhow::anyhow!("encoding: {e}"))?;
    std::fs::write(out, &bytes)?;
    log::info!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}

/// Prints the slides of `file` as JSON lines.
fn inspect(file: &str) -> anyhow::Result<()> {
    let bytes = std::fs::read(file)?;
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut session = Session::new();
    session
        .execute(
            "file.openBytes",
            &json!({"name": name, "data": base64_encode(&bytes)}),
        )
        .map_err(|e| anyhow::anyhow!("file.openBytes: {e}"))?;
    let count = session
        .doc()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .doc
        .slides
        .len();
    for index in 0..count {
        let slide = session
            .execute("slide.inspect", &json!({"index": index}))
            .map_err(|e| anyhow::anyhow!("slide.inspect {index}: {e}"))?;
        let shapes: Vec<Value> = slide
            .get("shapes")
            .and_then(Value::as_array)
            .map(|shapes| {
                shapes
                    .iter()
                    .map(|s| json!({"id": s.get("id"), "name": s.get("name"), "text": s.get("text")}))
                    .collect()
            })
            .unwrap_or_default();
        println!(
            "{}",
            json!({"slide": index, "layout": slide.get("layout"), "shapes": shapes})
        );
    }
    Ok(())
}
