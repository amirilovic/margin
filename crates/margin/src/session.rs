//! Where Margin keeps its state, and the open tabs saved between launches.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

/// The system's data folder for Margin (`~/Library/Application Support/Margin` on macOS,
/// `%APPDATA%\Margin` on Windows, `$XDG_DATA_HOME/margin` or `~/.local/share/margin` on Linux),
/// or `$MARGIN_HOME` when set (used by tests and screenshots to run an isolated instance).
pub fn support_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARGIN_HOME") {
        return PathBuf::from(dir);
    }
    margin_agent::platform::default_data_dir().unwrap_or_default()
}

/// Where Margin writes its log when it has no console to write it to: `margin.log` in `dir` on
/// Windows, nothing on macOS (the log goes to stderr).
pub fn log_path(dir: &Path) -> Option<PathBuf> {
    cfg!(windows).then(|| dir.join("margin.log"))
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Open files, in tab order. Untitled tabs are in `untitled`.
    pub tabs: Vec<PathBuf>,
    /// Index of the active tab among all tabs, files and untitled together. Session files from
    /// before untitled tabs had a place hold no untitled tabs, so it is an index into `tabs`.
    pub active: Option<usize>,
    /// Chat margin width in points.
    pub chat_width: Option<f32>,
    /// Files opened lately, most recent first, for the start screen and File › Open Recent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<RecentFile>,
    /// Files with a rendered mode last shown as source rather than rendered. Sessions written
    // core-names: allow migration data: session key written by older versions
    /// before the rendered mode was general call this `markdown_source`; the alias is migration
    /// data and the next save writes `source_view`.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        alias = "markdown_source"
    // core-names: end
    )]
    pub source_view: Vec<PathBuf>,
    /// Files whose page was last shown as Preview rather than Edit. A path is in at most one of
    /// this and `source_view`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview_view: Vec<PathBuf>,
    /// Where the untitled tabs sit among the tabs. Their text comes back from their drafts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untitled: Vec<UntitledSlot>,
}

/// The place of an untitled tab in the tab order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UntitledSlot {
    /// Index among all tabs.
    pub at: usize,
    /// The name of the draft's folder under `<support>/drafts`.
    pub draft: String,
}

/// A file opened lately, and when it was last opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RecentEntry")]
pub struct RecentFile {
    pub path: PathBuf,
    /// When the file was last opened, in seconds since the Unix epoch. Session files written
    /// before Margin kept times have only paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened: Option<u64>,
}

impl RecentFile {
    /// `path`, opened now.
    pub fn now(path: PathBuf) -> Self {
        let opened = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs());
        Self { path, opened }
    }
}

/// A recent file as saved: a bare path in older session files, or a path with its time.
#[derive(Deserialize)]
#[serde(untagged)]
enum RecentEntry {
    Path(PathBuf),
    Timed {
        path: PathBuf,
        #[serde(default)]
        opened: Option<u64>,
    },
}

impl From<RecentEntry> for RecentFile {
    fn from(entry: RecentEntry) -> Self {
        match entry {
            RecentEntry::Path(path) => Self { path, opened: None },
            RecentEntry::Timed { path, opened } => Self { path, opened },
        }
    }
}

impl Session {
    pub fn path(dir: &Path) -> PathBuf {
        // core-names: allow the core's own data file names
        dir.join("session.json")
        // core-names: end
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
            recent: vec![
                RecentFile {
                    path: PathBuf::from("/tmp/b.rs"),
                    opened: Some(1_766_400_000),
                },
                RecentFile {
                    path: PathBuf::from("/tmp/c.md"),
                    opened: None,
                },
            ],
            source_view: vec![PathBuf::from("/tmp/a.md")],
            preview_view: vec![PathBuf::from("/tmp/p.html")],
            untitled: vec![UntitledSlot {
                at: 1,
                draft: "abc".into(),
            }],
        };
        session.save(dir.path())?;
        assert_eq!(Session::load(dir.path()), session);
        std::fs::write(Session::path(dir.path()), b"not json")?;
        assert_eq!(Session::load(dir.path()), Session::default());
        Ok(())
    }

    #[test]
    fn reads_session_files_written_before_untitled_tabs_had_a_place() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            Session::path(dir.path()),
            br#"{"tabs":["/x/a.md","/x/b.rs"],"active":1,"chat_width":420.0}"#,
        )?;
        let session = Session::load(dir.path());
        assert_eq!(session.tabs.len(), 2);
        assert_eq!(session.active, Some(1));
        assert!(session.untitled.is_empty());
        Ok(())
    }

    #[test]
    fn reads_the_source_list_saved_as_markdown_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            Session::path(dir.path()),
            br#"{"tabs":["/x/a.md"],"active":0,"chat_width":null,"markdown_source":["/x/a.md"]}"#,
        )?;
        let session = Session::load(dir.path());
        assert_eq!(session.source_view, [PathBuf::from("/x/a.md")]);
        session.save(dir.path())?;
        let written = std::fs::read_to_string(Session::path(dir.path()))?;
        assert!(written.contains("source_view") && !written.contains("markdown_source"));
        Ok(())
    }

    #[test]
    fn a_session_without_preview_view_loads_and_does_not_write_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            Session::path(dir.path()),
            br#"{"tabs":["/x/a.html"],"active":0,"chat_width":null,"source_view":["/x/b.html"]}"#,
        )?;
        let session = Session::load(dir.path());
        assert!(session.preview_view.is_empty());
        session.save(dir.path())?;
        let written = std::fs::read_to_string(Session::path(dir.path()))?;
        assert!(!written.contains("preview_view"));
        Ok(())
    }

    #[test]
    fn reads_recent_files_saved_as_bare_paths() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            Session::path(dir.path()),
            br#"{"tabs":[],"active":null,"chat_width":null,"recent":["/x/a.md","/x/b.rs"]}"#,
        )?;
        let recent = Session::load(dir.path()).recent;
        assert_eq!(
            recent,
            [
                RecentFile {
                    path: PathBuf::from("/x/a.md"),
                    opened: None
                },
                RecentFile {
                    path: PathBuf::from("/x/b.rs"),
                    opened: None
                },
            ]
        );
        Ok(())
    }
}
