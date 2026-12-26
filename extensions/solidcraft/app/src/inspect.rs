//! `--inspect <file>`: opens a file through the editor's own code, writes it back the way a save
//! does, opens what was written, and prints what each of the three holds. The same functions
//! back the save tests.

use anyhow::{Context as _, Result};
use serde_json::json;
use solidcraft_ui_egui::SolveApp;

use crate::model::{self, Kind};

/// What a design holds, as SolidCraft measures it.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub bodies: u64,
    pub faces: u64,
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub volume_mm3: f64,
}

pub fn summarize(app: &mut SolveApp) -> Result<Summary, String> {
    let measure = app.run("inspect.measure", json!({}))?;
    let number =
        |v: &serde_json::Value| v.as_f64().ok_or_else(|| format!("no number in {measure}"));
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for body in measure["bodies"].as_array().into_iter().flatten() {
        for axis in 0..3 {
            min[axis] = min[axis].min(number(&body["bbox"]["min"][axis])?);
            max[axis] = max[axis].max(number(&body["bbox"]["max"][axis])?);
        }
    }
    Ok(Summary {
        bodies: measure["body_count"].as_u64().unwrap_or(0),
        faces: measure["total"]["faces"].as_u64().unwrap_or(0),
        min,
        max,
        volume_mm3: number(&measure["total"]["volume_mm3"])?,
    })
}

/// Opens `bytes` as `name` in a fresh app, as the editor does.
pub fn open_fresh(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
) -> Result<(SolveApp, Kind), String> {
    let mut app = model::new_app();
    let kind = model::open(&mut app, dir, name, bytes)?;
    Ok((app, kind))
}

/// The triangle count and bounding box of a binary STL file, read from the bytes.
pub fn stl_triangles(bytes: &[u8]) -> Option<(u32, [f32; 3], [f32; 3])> {
    let count = u32::from_le_bytes(bytes.get(80..84)?.try_into().ok()?);
    if bytes.len() != 84 + 50 * count as usize {
        return None;
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for triangle in bytes[84..].as_chunks::<50>().0 {
        for vertex in 0..3 {
            for axis in 0..3 {
                let at = 12 + vertex * 12 + axis * 4;
                let v = f32::from_le_bytes(triangle[at..at + 4].try_into().ok()?);
                min[axis] = min[axis].min(v);
                max[axis] = max[axis].max(v);
            }
        }
    }
    Some((count, min, max))
}

pub fn run(file: &str) -> Result<()> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {file}"))?;
    let name = std::path::Path::new(file)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let dir = model::scratch_dir("inspect").map_err(anyhow::Error::msg)?;
    let (mut app, kind) = open_fresh(&dir, &name, &bytes).map_err(anyhow::Error::msg)?;
    println!(
        "opened: {:?}",
        summarize(&mut app).map_err(anyhow::Error::msg)?
    );
    if kind == Kind::Stl {
        println!("file:   {:?}", stl_triangles(&bytes));
    }
    let saved = model::export(&mut app, &dir, kind).map_err(anyhow::Error::msg)?;
    if kind == Kind::Stl {
        println!("saved:  {:?}", stl_triangles(&saved));
    }
    let (mut again, _) = open_fresh(&dir, &name, &saved).map_err(anyhow::Error::msg)?;
    println!(
        "reopened: {:?}",
        summarize(&mut again).map_err(anyhow::Error::msg)?
    );
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fixtures")
            .join(name);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn save_and_reopen(name: &str) -> (Vec<u8>, Vec<u8>, Summary, Summary) {
        let original = fixture(name);
        let dir = model::scratch_dir(&format!("test-{name}")).unwrap();
        let (mut app, kind) = open_fresh(&dir, name, &original).unwrap();
        let before = summarize(&mut app).unwrap();
        let saved = model::export(&mut app, &dir, kind).unwrap();
        let (mut again, _) = open_fresh(&dir, name, &saved).unwrap();
        let after = summarize(&mut again).unwrap();
        (original, saved, before, after)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0)
    }

    #[test]
    fn a_saved_stl_keeps_its_triangles_and_box() {
        for name in ["bracket.stl", "spacer.stl"] {
            let (original, saved, before, after) = save_and_reopen(name);
            let (n0, min0, max0) = stl_triangles(&original).unwrap();
            let (n1, min1, max1) = stl_triangles(&saved).unwrap();
            assert_eq!(n0, n1, "{name}: triangle count");
            assert_eq!(
                (min0, max0),
                (min1, max1),
                "{name}: bounding box of the file"
            );
            assert_eq!(before.bodies, after.bodies, "{name}");
            for axis in 0..3 {
                assert!(
                    close(before.min[axis], after.min[axis]),
                    "{name}: {before:?} {after:?}"
                );
                assert!(
                    close(before.max[axis], after.max[axis]),
                    "{name}: {before:?} {after:?}"
                );
            }
            assert!(
                close(before.volume_mm3, after.volume_mm3),
                "{name}: {before:?} {after:?}"
            );
        }
    }

    #[test]
    fn a_saved_step_keeps_its_bodies_faces_box_and_volume() {
        for name in ["bracket.step", "spacer.step"] {
            let (_, saved, before, after) = save_and_reopen(name);
            assert!(saved.starts_with(b"ISO-10303-21"), "{name} is STEP again");
            assert_eq!(
                (before.bodies, before.faces),
                (after.bodies, after.faces),
                "{name}"
            );
            for axis in 0..3 {
                assert!(
                    close(before.min[axis], after.min[axis]),
                    "{name}: {before:?} {after:?}"
                );
                assert!(
                    close(before.max[axis], after.max[axis]),
                    "{name}: {before:?} {after:?}"
                );
            }
            assert!(
                close(before.volume_mm3, after.volume_mm3),
                "{name}: {before:?} {after:?}"
            );
        }
    }

    #[test]
    fn an_opened_model_is_not_changed_until_it_is_edited() {
        let name = "bracket.step";
        let dir = model::scratch_dir("test-dirty").unwrap();
        let (mut app, _) = open_fresh(&dir, name, &fixture(name)).unwrap();
        let baseline = model::snapshot(&app);
        assert!(
            !model::changed_since(&app, &baseline),
            "the import is not a change"
        );
        app.run("solid.box", json!({"length": 5, "width": 5, "height": 5}))
            .unwrap();
        assert!(
            model::changed_since(&app, &baseline),
            "a new body is a change"
        );
    }
}
