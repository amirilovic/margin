//! Extension manifests (`margin-extension.json`, `designs/PROTOCOL.md`) from the development
//! extensions folder. There is no install step or catalog yet: Margin reads every folder in
//! `MARGIN_EXTENSIONS_DIR` that has a manifest.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::Deserialize;
use serde_json::Value;

/// The environment variable that names the development extensions folder.
pub const EXTENSIONS_DIR_ENV: &str = "MARGIN_EXTENSIONS_DIR";

/// The manifest's name inside an extension's folder.
pub const MANIFEST: &str = "margin-extension.json";

/// The executable key for this Mac.
const PLATFORM: &str = "macos-arm64";

/// One file editor an extension contributes, ready to start.
#[derive(Clone, Debug)]
pub struct FileEditor {
    /// `<extension id>.<editor id>`, for logs and the session file.
    pub id: String,
    pub extension: String,
    /// What the person sees, for example "Boards".
    pub label: String,
    /// File extensions this editor opens, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// Exact file names it opens.
    pub file_names: Vec<String>,
    /// File extensions it can write, lowercase. Empty means every type it opens. A file of
    /// another type is saved as `<name>.<first of these>` next to it.
    pub writes: Vec<String>,
    pub executable: PathBuf,
    /// The tools from `tools.json`, as MCP tool objects.
    pub tools: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    id: String,
    #[serde(default)]
    margin_api: Option<u32>,
    #[serde(default)]
    contributes: Contributes,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Contributes {
    #[serde(default)]
    file_editors: Vec<ManifestEditor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestEditor {
    id: String,
    label: String,
    selector: Vec<String>,
    #[serde(default)]
    tools: Option<String>,
    /// Margin's addition: the selectors of the formats the editor can write.
    #[serde(default)]
    writes: Vec<String>,
    #[serde(default)]
    executable: std::collections::HashMap<String, String>,
}

impl FileEditor {
    /// Where a save of `path` goes when the editor can't write its format: `<name>.<ext>` next
    /// to it, with the first extension the editor writes. `None` when it writes `path` itself.
    pub fn save_path(&self, path: &Path) -> Option<PathBuf> {
        let first = self.writes.first()?;
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        (!self.writes.contains(&ext)).then(|| free_sibling(&path.with_extension(first)))
    }
}

/// `path` when nothing is there yet, otherwise the first free `<name> 2.<ext>`, `<name> 3.<ext>`
/// and so on, so a save never replaces a file the person did not open.
pub fn free_sibling(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (2..)
        .map(|n| path.with_file_name(format!("{stem} {n}{ext}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

/// Every file editor in the folder `MARGIN_EXTENSIONS_DIR` names, or none when it is unset.
pub fn from_env() -> Vec<FileEditor> {
    let Some(dir) = std::env::var_os(EXTENSIONS_DIR_ENV) else {
        return Vec::new();
    };
    load_dir(Path::new(&dir))
}

/// Every file editor of the extensions in `dir`. A broken extension is logged and skipped.
pub fn load_dir(dir: &Path) -> Vec<FileEditor> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        log::warn!("no extensions folder at {}", dir.display());
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST).is_file())
        .collect();
    folders.sort();
    let mut editors = Vec::new();
    for folder in folders {
        match load_extension(&folder) {
            Ok(found) => {
                for editor in &found {
                    log::info!(
                        "extension editor {} for {:?} at {}",
                        editor.id,
                        editor.extensions,
                        editor.executable.display()
                    );
                }
                editors.extend(found);
            }
            Err(err) => log::warn!("skipping the extension in {}: {err:#}", folder.display()),
        }
    }
    editors
}

/// The file editors of the extension in `folder`.
pub fn load_extension(folder: &Path) -> Result<Vec<FileEditor>> {
    let path = folder.join(MANIFEST);
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let manifest: Manifest =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if manifest.margin_api != Some(1) {
        bail!("marginApi is {:?}; Margin speaks 1", manifest.margin_api);
    }
    let mut editors = Vec::new();
    for editor in manifest.contributes.file_editors {
        let executable = editor
            .executable
            .get(PLATFORM)
            .with_context(|| format!("{} has no {PLATFORM} executable", editor.id))?;
        let executable = folder.join(executable);
        if !executable.is_file() {
            bail!("{} is missing", executable.display());
        }
        let tools = match &editor.tools {
            Some(file) => read_tools(&folder.join(file))?,
            None => Vec::new(),
        };
        let mut extensions = Vec::new();
        let mut file_names = Vec::new();
        for selector in &editor.selector {
            match selector.strip_prefix("*.") {
                Some(ext) if !ext.contains(['*', '/']) => extensions.push(ext.to_ascii_lowercase()),
                Some(_) => log::warn!("selector {selector} is not supported"),
                None => file_names.push(selector.clone()),
            }
        }
        let writes = editor
            .writes
            .iter()
            .filter_map(|w| w.strip_prefix("*."))
            .map(str::to_ascii_lowercase)
            .collect();
        editors.push(FileEditor {
            id: format!("{}.{}", manifest.id, editor.id),
            extension: manifest.id.clone(),
            label: editor.label,
            extensions,
            file_names,
            writes,
            executable,
            tools,
        });
    }
    Ok(editors)
}

fn read_tools(path: &Path) -> Result<Vec<Value>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let value: Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    value
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .with_context(|| format!("{} has no tools list", path.display()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn loads_an_extension_with_its_selectors_and_tools() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("figcraft");
        std::fs::create_dir_all(ext.join("bin")).unwrap();
        std::fs::write(ext.join("bin/figcraft-margin"), b"").unwrap();
        std::fs::write(
            ext.join("tools.json"),
            r#"{"tools":[{"name":"get_node","annotations":{"readOnlyHint":true}}]}"#,
        )
        .unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"figcraft","name":"FigCraft","version":"0.21.0","marginApi":1,
            "contributes":{"fileEditors":[{"id":"board","label":"Boards",
            "selector":["*.figcraft","*.JAM","Board"],"writes":["*.figcraft"],"binary":true,"tools":"tools.json",
            "executable":{"macos-arm64":"bin/figcraft-margin"}}]}}"#,
        )
        .unwrap();
        // A folder without a manifest is not an extension.
        std::fs::create_dir_all(dir.path().join("notes")).unwrap();
        let editors = load_dir(dir.path());
        assert_eq!(editors.len(), 1);
        let editor = &editors[0];
        assert_eq!(editor.id, "figcraft.board");
        assert_eq!(editor.extensions, vec!["figcraft", "jam"]);
        assert_eq!(editor.file_names, vec!["Board"]);
        assert_eq!(editor.tools.len(), 1);
        assert!(editor.executable.ends_with("bin/figcraft-margin"));
        assert_eq!(
            editor.save_path(Path::new("/b/retro.jam")),
            Some(PathBuf::from("/b/retro.figcraft"))
        );
        assert_eq!(editor.save_path(Path::new("/b/retro.figcraft")), None);
        // An existing file is never the target.
        std::fs::write(dir.path().join("retro.figcraft"), b"mine").unwrap();
        assert_eq!(
            editor.save_path(&dir.path().join("retro.jam")),
            Some(dir.path().join("retro 2.figcraft"))
        );
    }

    #[test]
    fn a_missing_executable_skips_the_extension() {
        let dir = tempfile::tempdir().unwrap();
        let ext = dir.path().join("x");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(
            ext.join(MANIFEST),
            r#"{"id":"x","marginApi":1,"contributes":{"fileEditors":[{"id":"e","label":"E",
            "selector":["*.x"],"executable":{"macos-arm64":"bin/x"}}]}}"#,
        )
        .unwrap();
        assert!(load_dir(dir.path()).is_empty());
    }
}
