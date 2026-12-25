//! Where Margin keeps history, chats and the agent config on disk.

use std::path::{Path, PathBuf};

/// Environment variable that overrides the data folder, used by tests and the CLI.
pub const DATA_DIR_ENV: &str = "MARGIN_DATA_DIR";

/// Margin's data folder, by default `~/Library/Application Support/Margin` on macOS and `%APPDATA%\Margin` on Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    /// Use `root` as the data folder.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `$MARGIN_DATA_DIR` when set, otherwise the system's default folder, see [`crate::platform::default_data_dir`].
    pub fn from_env() -> anyhow::Result<Self> {
        if let Some(dir) = std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()) {
            return Ok(Self::new(dir));
        }
        Ok(Self::new(crate::platform::default_data_dir()?))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `history/`, one folder per file.
    pub fn history_dir(&self) -> PathBuf {
        self.root.join("history")
    }

    /// `chats/`, one JSON file per file.
    pub fn chats_dir(&self) -> PathBuf {
        self.root.join("chats")
    }

    /// The folder of sessions Margin starts for no file, such as the one Settings starts to learn
    /// an agent's models. The agent's working folder for those.
    pub fn agent_start_dir(&self) -> PathBuf {
        // core-names: allow the core's own data file names
        self.root.join("agent-start")
        // core-names: end
    }

    /// What each agent's last session offered, in one file.
    pub fn agent_lists(&self) -> PathBuf {
        // core-names: allow the core's own data file names
        self.root.join("agent-lists.json")
        // core-names: end
    }

    /// `agents.json`, extra agents added by the person.
    pub fn agents_config(&self) -> PathBuf {
        // core-names: allow the core's own data file names
        self.root.join("agents.json")
        // core-names: end
    }
}

/// A stable, file-system-safe key for a document path: the file name plus a
/// 64-bit FNV-1a hash of the full path, for example `notes.md-3f2a9c0d1e4b5a67`.
pub fn path_key(path: &Path) -> String {
    let hash = fnv64(path.as_os_str().as_encoded_bytes());
    let name: String = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    format!("{name}-{hash:016x}")
}

/// 64-bit FNV-1a hash. Not cryptographic; used for stable keys and for
/// telling whether bytes changed.
pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Write `bytes` to `path` through a temporary file in the same folder and a rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    // Each call has its own temporary file. Two writers of one file in this process (a chat
    // still saving as its window closes and the chat that reopens it) would otherwise share
    // one, and the second rename would fail with "No such file or directory".
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{name}.margin-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&tmp, bytes).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    if let Ok(meta) = std::fs::metadata(path) {
        // Keep the original file's permissions.
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn writers_of_one_file_in_one_process_do_not_share_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.json");
        let failures: Vec<String> = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..8)
                .map(|writer| {
                    let path = path.clone();
                    scope.spawn(move || {
                        (0..200)
                            .filter_map(|n| {
                                write_atomic(&path, format!("{writer} {n}").as_bytes())
                                    .err()
                                    .map(|e| e.to_string())
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            writers
                .into_iter()
                .flat_map(|w| w.join().unwrap())
                .collect()
        });
        assert!(failures.is_empty(), "{failures:?}");
        let left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            (0..8).any(|w| (0..200).any(|n| text == format!("{w} {n}"))),
            "{text}"
        );
    }

    #[test]
    fn path_key_is_stable_and_safe() {
        let a = path_key(Path::new("/tmp/a b/notes.md"));
        let b = path_key(Path::new("/tmp/a b/notes.md"));
        let c = path_key(Path::new("/tmp/other/notes.md"));
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("notes.md-"));
        assert!(!a.contains('/'));
    }
}
