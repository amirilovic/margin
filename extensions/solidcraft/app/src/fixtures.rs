//! `--make-fixtures <dir>`: writes the trial's two small models as STL and STEP, made with
//! SolidCraft's own commands (a plate with a hole, a spacer ring).

use anyhow::{Context as _, Result};
use serde_json::json;

use crate::model::{self, Kind};

pub fn run(out: &str) -> Result<()> {
    let out = std::path::Path::new(out);
    std::fs::create_dir_all(out)?;
    let dir = model::scratch_dir("fixtures").map_err(anyhow::Error::msg)?;
    let designs: [(&str, &[(&str, serde_json::Value)]); 2] = [
        (
            "bracket",
            &[
                (
                    "solid.box",
                    json!({"length": 40, "width": 30, "height": 10, "body_name": "Plate"}),
                ),
                (
                    "solid.cylinder",
                    json!({"diameter": 8, "height": 10, "base": [20, 15, 0], "operation": "cut", "targets": ["Plate"]}),
                ),
            ],
        ),
        (
            "spacer",
            &[
                (
                    "solid.cylinder",
                    json!({"diameter": 24, "height": 12, "base": [0, 0, 0], "body_name": "Ring"}),
                ),
                (
                    "solid.cylinder",
                    json!({"diameter": 10, "height": 12, "base": [0, 0, 0], "operation": "cut", "targets": ["Ring"]}),
                ),
            ],
        ),
    ];
    for (name, steps) in designs {
        let mut app = model::new_app();
        for (command, params) in steps {
            app.run(command, params.clone())
                .map_err(|e| anyhow::anyhow!("{name}: {command}: {e}"))?;
        }
        for (kind, ext) in [(Kind::Stl, "stl"), (Kind::Step, "step")] {
            let bytes = model::export(&mut app, &dir, kind).map_err(anyhow::Error::msg)?;
            let path = out.join(format!("{name}.{ext}"));
            std::fs::write(&path, &bytes).with_context(|| path.display().to_string())?;
            log::info!("wrote {} ({} bytes)", path.display(), bytes.len());
        }
    }
    Ok(())
}
