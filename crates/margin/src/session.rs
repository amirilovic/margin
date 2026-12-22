//! Where Margin keeps its state, and the open tabs saved between launches.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// `~/Library/Application Support/Margin`, or `$MARGIN_HOME` when set (used
/// by tests and screenshots to run an isolated instance).
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARGIN_HOME") {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Library/Application Support/Margin")
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Open files, in tab order. Untitled tabs are not kept.
    pub tabs: Vec<PathBuf>,
    /// Index into `tabs` of the active tab.
    pub active: Option<usize>,
    /// Chat margin width in points.
    pub chat_width: Option<f32>,
    /// Files opened lately, most recent first, for File › Open Recent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<PathBuf>,
    /// Markdown files last shown as source rather than rendered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markdown_source: Vec<PathBuf>,
}

impl Session {
    pub fn path(dir: &Path) -> PathBuf {
        dir.join("session.json")
    }

    /// Reads the saved session. A missing or unreadable file gives an empty one.
    pub fn load(dir: &Path) -> Self {
        let path = Self::path(dir);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|err| {
                log::warn!("ignoring {}: {err}", path.display());
                Self::default()
            }),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = Self::path(dir);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_tolerates_garbage() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert_eq!(Session::load(dir.path()), Session::default());
        let session = Session {
            tabs: vec![PathBuf::from("/tmp/a.md"), PathBuf::from("/tmp/b.rs")],
            active: Some(1),
            chat_width: Some(420.),
            recent: vec![PathBuf::from("/tmp/b.rs")],
            markdown_source: vec![PathBuf::from("/tmp/a.md")],
        };
        session.save(dir.path())?;
        assert_eq!(Session::load(dir.path()), session);
        std::fs::write(Session::path(dir.path()), b"not json")?;
        assert_eq!(Session::load(dir.path()), Session::default());
        Ok(())
    }
}
