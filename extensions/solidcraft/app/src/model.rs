//! Opening and saving one model file through SolidCraft's own commands. The editor and the
//! `--inspect` mode share this code, so a check of the saved file runs the path the editor takes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;
use solidcraft_engine::Session;
use solidcraft_engine::doc::Document;
use solidcraft_ui_egui::{Services, SolveApp};

/// The formats the trial opens and writes. SolidCraft also reads 3MF and OBJ; the trial does not
/// claim them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Stl,
    Step,
}

impl Kind {
    pub fn of(name: &str) -> Option<Kind> {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".stl") {
            Some(Kind::Stl)
        } else if lower.ends_with(".step") || lower.ends_with(".stp") {
            Some(Kind::Step)
        } else {
            None
        }
    }

    /// SolidCraft's export command for the format.
    fn export_command(self) -> &'static str {
        match self {
            Kind::Stl => "file.export_stl",
            Kind::Step => "file.export_step",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Kind::Stl => "stl",
            Kind::Step => "step",
        }
    }
}

/// A SolidCraft app with nothing of the host's wired in: no network, no file dialogs, no
/// keychain, no update check. Every `Services` field stays `None`.
pub fn new_app() -> SolveApp {
    SolveApp::new(Session::default(), Services::default())
}

/// A folder of this process's own under the system temporary folder, made if it is not there.
pub fn scratch_dir(tag: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir()
        .join(format!("margin-solidcraft-{}", std::process::id()))
        .join(tag);
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("couldn't make the folder {}: {e}", dir.display()))?;
    Ok(dir)
}

/// Opens `bytes` as the one design of `app`. SolidCraft picks its reader by the file's extension,
/// so the bytes go under the file's own name in `dir`. Nothing is read from or written to the
/// original path.
pub fn open(app: &mut SolveApp, dir: &Path, name: &str, bytes: &[u8]) -> Result<Kind, String> {
    let kind = Kind::of(name).ok_or_else(|| format!("{name} is not an STL or STEP file"))?;
    let file_name = Path::new(name).file_name().map_or_else(
        || format!("model.{}", kind.extension()),
        |n| n.to_string_lossy().into_owned(),
    );
    let path = dir.join("open").join(file_name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, bytes).map_err(|e| format!("couldn't stage {name}: {e}"))?;
    let mut options = serde_json::Map::new();
    if kind == Kind::Stl {
        // An STL file has no unit. Without this SolidCraft asks the person for one.
        options.insert("units".into(), json!("mm"));
    }
    let opened = app.open_path_with(&path.to_string_lossy(), &options);
    let _ = std::fs::remove_file(&path);
    opened.map(|()| kind)
}

/// The open design written in `kind` with SolidCraft's own export command, as bytes. The file is
/// made in `dir` and removed. The design file format (`.solidcraft`) is never written.
pub fn export(app: &mut SolveApp, dir: &Path, kind: Kind) -> Result<Vec<u8>, String> {
    let out = dir.join("export");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let path = out.join(format!("model.{}", kind.extension()));
    let _ = std::fs::remove_file(&path);
    let reply = app.run(
        kind.export_command(),
        json!({ "path": path.to_string_lossy() }),
    )?;
    let bytes =
        std::fs::read(&path).map_err(|e| format!("the export wrote no file: {e} ({reply})"));
    let _ = std::fs::remove_file(&path);
    bytes
}

/// The design as it is now, to compare with what a save wrote.
pub fn snapshot(app: &SolveApp) -> Arc<Document> {
    app.session.doc.clone()
}

/// Whether the design changed since `baseline`. A view change (rotate, zoom) and the import
/// itself are not changes: the document does not hold the camera.
pub fn changed_since(app: &SolveApp, baseline: &Arc<Document>) -> bool {
    !(Arc::ptr_eq(&app.session.doc, baseline) || *app.session.doc == **baseline)
}
