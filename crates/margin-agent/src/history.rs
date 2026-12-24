//! Per-file history of turns.
//!
//! Before each agent turn the file chat snapshots the document's bytes as a
//! mark. After a turn that changed the document it records an entry that
//! points at that mark. Undo of an entry restores its mark and is itself an
//! entry, with its own mark, so it can be undone too.
//!
//! On disk, under `history/<path key>/`: `index.json` with the entries and
//! `marks/<entry id>.bin` with the snapshots. At most [`MAX_ENTRIES`] entries
//! per file; the oldest go first, with their snapshots.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::data_dir::{DataDir, fnv64, path_key, write_atomic};

/// Entries kept per file.
pub const MAX_ENTRIES: usize = 50;

/// Who made a change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Author {
    /// An agent turn. `agent` is the registry id, for example `claude-code`.
    Agent { agent: String },
    /// The person.
    Person,
}

/// What an entry records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum EntryKind {
    /// A turn or an edit that changed the document.
    Change,
    /// An undo of entry `undoes`.
    Undo { undoes: String },
}

/// One step in a file's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: String,
    /// Milliseconds since the Unix epoch.
    pub time_ms: u64,
    pub by: Author,
    pub kind: EntryKind,
    /// One line, for the history popover.
    pub summary: String,
    /// Size of the document before and after, in bytes.
    pub bytes_before: usize,
    pub bytes_after: usize,
    /// FNV-1a hash of the document after this step, so undo can tell
    /// whether the file still is what this step left.
    #[serde(default)]
    pub after_hash: Option<String>,
}

impl HistoryEntry {
    pub fn is_agent(&self) -> bool {
        matches!(self.by, Author::Agent { .. })
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    path: PathBuf,
    entries: Vec<HistoryEntry>,
}

/// The history of one file.
#[derive(Debug)]
pub struct History {
    dir: PathBuf,
    index: Index,
}

impl History {
    /// Open the history of `path`, creating it if needed. `path` should be
    /// absolute so the same file always maps to the same history.
    pub fn open(data: &DataDir, path: &Path) -> anyhow::Result<Self> {
        let dir = data.history_dir().join(path_key(path));
        // core-names: allow the core's own data file names
        let index_path = dir.join("index.json");
        // core-names: end
        let index = match std::fs::read(&index_path) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index {
                path: path.to_path_buf(),
                entries: Vec::new(),
            },
            Err(e) => return Err(e.into()),
        };
        Ok(Self { dir, index })
    }

    /// Entries, oldest first.
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.index.entries
    }

    /// Record an entry. `before` is the document's bytes before the change
    /// (the mark), `after` its bytes now.
    pub fn record(
        &mut self,
        by: Author,
        kind: EntryKind,
        summary: impl Into<String>,
        before: &[u8],
        after: &[u8],
    ) -> anyhow::Result<HistoryEntry> {
        // Another History for the same file (the CLI, another window) may
        // have written since this one was opened.
        self.reload()?;
        let time_ms = now_ms();
        let id = format!("{time_ms:012x}-{}", crate::platform::random_hex(3)?);
        write_atomic(&self.mark_path(&id), before)?;
        let entry = HistoryEntry {
            id,
            time_ms,
            by,
            kind,
            summary: one_line(&summary.into()),
            bytes_before: before.len(),
            bytes_after: after.len(),
            after_hash: Some(hash_hex(after)),
        };
        self.index.entries.push(entry.clone());
        while self.index.entries.len() > MAX_ENTRIES {
            let old = self.index.entries.remove(0);
            let _ = std::fs::remove_file(self.mark_path(&old.id));
        }
        self.save()?;
        Ok(entry)
    }

    /// The document bytes before entry `id`.
    pub fn mark(&self, id: &str) -> anyhow::Result<Vec<u8>> {
        if !self.index.entries.iter().any(|e| e.id == id) {
            anyhow::bail!("no history entry `{id}`");
        }
        Ok(std::fs::read(self.mark_path(id))?)
    }

    /// The document bytes right after entry `id`. History keeps only the bytes before each step,
    /// so this is the snapshot of a later step that started from what `id` left. `None` when no
    /// later step kept them, for example for the newest step, which is the file itself.
    pub fn version_after(&self, id: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let pos = self
            .index
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or_else(|| anyhow::anyhow!("no history entry `{id}`"))?;
        let Some(hash) = &self.index.entries[pos].after_hash else {
            return Ok(None);
        };
        for later in &self.index.entries[pos + 1..] {
            if let Ok(bytes) = self.mark(&later.id)
                && hash_hex(&bytes) == *hash
            {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }

    /// The newest change entry that has not been undone, the default target
    /// for undo.
    pub fn last_undoable(&self) -> Option<&HistoryEntry> {
        self.index.entries.iter().rev().find(|e| {
            e.kind == EntryKind::Change
                && !self.index.entries.iter().any(|u| {
                    u.kind
                        == (EntryKind::Undo {
                            undoes: e.id.clone(),
                        })
                })
        })
    }

    /// Undo entry `id`: return the bytes to restore (its mark) and record the
    /// undo as a new entry whose own mark is `current`.
    ///
    /// Fails when `current` is not what entry `id` left, because restoring
    /// the mark would then also throw away later changes.
    pub fn undo(
        &mut self,
        id: &str,
        current: &[u8],
        by: Author,
    ) -> anyhow::Result<(Vec<u8>, HistoryEntry)> {
        self.reload()?;
        let target = self
            .index
            .entries
            .iter()
            .find(|e| e.id == id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("no history entry `{id}`"))?;
        self.check_undo(&target, current)?;
        let restored = self.mark(id)?;
        let entry = self.record(
            by,
            EntryKind::Undo {
                undoes: target.id.clone(),
            },
            format!("Undid: {}", target.summary),
            current,
            &restored,
        )?;
        Ok((restored, entry))
    }

    /// Fail when `current` is not what `target` left.
    pub fn check_undo(&self, target: &HistoryEntry, current: &[u8]) -> anyhow::Result<()> {
        if let Some(hash) = &target.after_hash
            && *hash != hash_hex(current)
        {
            anyhow::bail!(
                "the file changed after \"{}\", so undoing it would also discard the later changes",
                target.summary
            );
        }
        Ok(())
    }

    /// Where the history skips a version of the file: a step whose "before" is not what the step
    /// ahead of it left, or a file on disk (`disk`) that is not what the last step left. Each
    /// break means something wrote the file without recording a step. Steps without a hash or
    /// whose snapshot was pruned are not checked.
    pub fn breaks(&self, disk: Option<&[u8]>) -> Vec<String> {
        let mut breaks = Vec::new();
        for pair in self.index.entries.windows(2) {
            let [ahead, next] = pair else { continue };
            let (Some(left), Ok(before)) = (&ahead.after_hash, self.mark(&next.id)) else {
                continue;
            };
            if *left != hash_hex(&before) {
                breaks.push(format!(
                    "\"{}\" starts from {} bytes that \"{}\" did not leave ({} bytes)",
                    next.summary, next.bytes_before, ahead.summary, ahead.bytes_after
                ));
            }
        }
        if let (Some(last), Some(disk)) = (self.index.entries.last(), disk)
            && last
                .after_hash
                .as_ref()
                .is_some_and(|h| *h != hash_hex(disk))
        {
            breaks.push(format!(
                "the file on disk ({} bytes) is not what \"{}\" left ({} bytes)",
                disk.len(),
                last.summary,
                last.bytes_after
            ));
        }
        breaks
    }

    /// The entry with `id`.
    pub fn entry(&self, id: &str) -> Option<&HistoryEntry> {
        self.index.entries.iter().find(|e| e.id == id)
    }

    fn reload(&mut self) -> anyhow::Result<()> {
        // core-names: allow the core's own data file names
        match std::fs::read(self.dir.join("index.json")) {
            // core-names: end
            Ok(bytes) => self.index = serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok(())
    }

    fn mark_path(&self, id: &str) -> PathBuf {
        self.dir.join("marks").join(format!("{id}.bin"))
    }

    fn save(&self) -> anyhow::Result<()> {
        write_atomic(
            // core-names: allow the core's own data file names
            &self.dir.join("index.json"),
            // core-names: end
            &serde_json::to_vec_pretty(&self.index)?,
        )?;
        Ok(())
    }
}

/// Moves the history of `from` to `to`, for a file that moved, so undo and the history popover
/// follow it. A history already kept for `to` is replaced. Both paths are made canonical first.
pub fn move_history(data: &DataDir, from: &Path, to: &Path) -> anyhow::Result<()> {
    move_history_keys(
        data,
        &crate::policy::canonical(from),
        &crate::policy::canonical(to),
    )
}

/// [`move_history`] for keys that are already canonical. It never canonicalises, so a rename
/// that only changes case keeps both keys apart.
pub(crate) fn move_history_keys(data: &DataDir, from: &Path, to: &Path) -> anyhow::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    let old = data.history_dir().join(path_key(&from));
    if !old.exists() || from == to {
        return Ok(());
    }
    let new = data.history_dir().join(path_key(&to));
    if new.exists() {
        std::fs::remove_dir_all(&new)?;
    }
    std::fs::rename(&old, &new)?;
    let mut history = History::open(data, &to)?;
    history.index.path = to;
    history.save()
}

/// Forgets the history of `path`, for a file that was thrown away.
pub fn remove_history(data: &DataDir, path: &Path) -> anyhow::Result<()> {
    let dir = data
        .history_dir()
        .join(path_key(&crate::policy::canonical(path)));
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The hash history stores for a version of a file, as in [`HistoryEntry::after_hash`].
pub fn hash_hex(bytes: &[u8]) -> String {
    format!("{:016x}", fnv64(bytes))
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// First line, trimmed, at most 120 characters.
pub(crate) fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn agent() -> Author {
        Author::Agent {
            agent: "fake".into(),
        }
    }

    #[test]
    fn record_undo_and_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let path = Path::new("/x/notes.md");
        let mut h = History::open(&data, path).unwrap();
        let e = h
            .record(
                agent(),
                EntryKind::Change,
                "add heading\nmore",
                b"v1",
                b"v2",
            )
            .unwrap();
        assert_eq!(e.summary, "add heading");
        assert_eq!(h.last_undoable().unwrap().id, e.id);
        let (restored, undo) = h.undo(&e.id, b"v2", Author::Person).unwrap();
        assert_eq!(restored, b"v1");
        assert_eq!(
            undo.kind,
            EntryKind::Undo {
                undoes: e.id.clone()
            }
        );
        assert!(h.last_undoable().is_none());

        let h = History::open(&data, path).unwrap();
        assert_eq!(h.entries().len(), 2);
        assert_eq!(h.mark(&undo.id).unwrap(), b"v2");
    }

    #[test]
    fn version_after_finds_an_undone_step() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut h = History::open(&data, Path::new("/x/poem.md")).unwrap();
        let poem = h
            .record(agent(), EntryKind::Change, "write a poem", b"", b"a poem")
            .unwrap();
        // The newest step is the file itself, so no snapshot holds it yet.
        assert_eq!(h.version_after(&poem.id).unwrap(), None);
        let (restored, undo) = h.undo(&poem.id, b"a poem", Author::Person).unwrap();
        assert_eq!(restored, b"");
        assert_eq!(h.version_after(&poem.id).unwrap().unwrap(), b"a poem");
        assert_eq!(h.version_after(&undo.id).unwrap(), None);
        assert_eq!(undo.after_hash, Some(hash_hex(b"")));
    }

    #[test]
    fn undo_refuses_when_later_changes_would_be_lost() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut h = History::open(&data, Path::new("/x/a.md")).unwrap();
        let a = h
            .record(agent(), EntryKind::Change, "A", b"0", b"1")
            .unwrap();
        let b = h
            .record(agent(), EntryKind::Change, "B", b"1", b"2")
            .unwrap();
        // A is not the latest step: undoing it would drop B.
        assert!(h.undo(&a.id, b"2", Author::Person).is_err());
        // The person typed after B: undoing B would drop that.
        assert!(h.undo(&b.id, b"2 typed", Author::Person).is_err());
        let (restored, _) = h.undo(&b.id, b"2", Author::Person).unwrap();
        assert_eq!(restored, b"1");
        assert_eq!(h.last_undoable().unwrap().id, a.id);
        h.undo(&a.id, b"1", Author::Person).unwrap();
    }

    #[test]
    fn two_instances_do_not_overwrite_each_other() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let path = Path::new("/x/a.md");
        let mut one = History::open(&data, path).unwrap();
        let mut two = History::open(&data, path).unwrap();
        one.record(agent(), EntryKind::Change, "one", b"0", b"1")
            .unwrap();
        two.record(agent(), EntryKind::Change, "two", b"1", b"2")
            .unwrap();
        assert_eq!(History::open(&data, path).unwrap().entries().len(), 2);
    }

    #[test]
    fn caps_at_fifty_and_drops_marks() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        let mut h = History::open(&data, Path::new("/x/a.md")).unwrap();
        let first = h
            .record(agent(), EntryKind::Change, "0", b"0", b"1")
            .unwrap();
        for i in 1..60 {
            h.record(agent(), EntryKind::Change, i.to_string(), b"a", b"b")
                .unwrap();
        }
        assert_eq!(h.entries().len(), MAX_ENTRIES);
        assert!(h.mark(&first.id).is_err());
        let marks = std::fs::read_dir(h.dir.join("marks")).unwrap().count();
        assert_eq!(marks, MAX_ENTRIES);
    }

    #[test]
    fn moves_and_removes_with_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path());
        // Paths in a real folder, whose canonical form is its own (on Windows `/x` is not).
        let base = crate::policy::canonical(tmp.path());
        let (from, to) = (base.join("draft/Untitled.md"), base.join("y/notes.md"));
        let (from, to) = (from.as_path(), to.as_path());
        let mut h = History::open(&data, from).unwrap();
        let entry = h
            .record(agent(), EntryKind::Change, "one", b"0", b"1")
            .unwrap();
        move_history(&data, from, to).unwrap();
        assert!(History::open(&data, from).unwrap().entries().is_empty());
        let moved = History::open(&data, to).unwrap();
        assert_eq!(moved.entries(), std::slice::from_ref(&entry));
        assert_eq!(moved.mark(&entry.id).unwrap(), b"0");
        assert_eq!(moved.index.path, to);
        remove_history(&data, to).unwrap();
        assert!(History::open(&data, to).unwrap().entries().is_empty());
        remove_history(&data, to).unwrap();
    }
}
