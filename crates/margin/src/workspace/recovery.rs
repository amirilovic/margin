//! Recovery copies: what Margin keeps of unsaved changes so a force quit, a crash or a power loss
//! loses nothing.
//!
//! A tab with unsaved changes gets a copy of what it shows a second or two after each change.
//! A file tab's copy lives in its own folder under `<support>/recovery/tabs`: `copy` holds the
//! text or the editor's encoded bytes and `meta.json` says which file it belongs to and which
//! bytes of that file it was made against. An untitled text tab's copy is a dot file in its
//! draft's folder. Nothing here ever writes to the file itself.
//!
//! The main thread only takes a snapshot (a clone of the editor's rope, or a handle to the
//! extension's process). Encoding, hashing nothing but the saved text once per save, and writing
//! happen on the background executor, one write at a time per tab.
//!
//! When Margin starts, [`MarginWindow::restore_tabs`] puts the changes back in the tabs that had
//! them. A copy that cannot be read or opened stays on disk and is logged.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result};
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, PromptLevel,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{ButtonStyle, MarginWindow, Tab, TabEditor, TabId, button, file_name};
use crate::extensions::ExtensionView;
use crate::extensions::agent::DocLink;
use crate::file_identity::{self, FileIdentity};
use crate::session::Session;
use crate::theme::Tokens;

/// Where the copies of file tabs live, under the support folder.
pub(super) const RECOVERY_TABS: &str = "recovery/tabs";

const COPY: &str = "copy";
// core-names: allow the core's own data file names
const META: &str = "meta.json";
// core-names: end
const META_VERSION: u32 = 1;

/// A copy is written this long after the last change.
const DEBOUNCE: Duration = Duration::from_secs(1);

/// A text copy is written at most this long after the first change it does not hold yet. The
/// write itself takes a few milliseconds, so the copy is never more than 3 s behind.
const TEXT_MAX_WAIT: Duration = Duration::from_secs(2);

/// The same for an extension editor, whose encoding takes longer: never more than 5 s behind.
const EXTENSION_MAX_WAIT: Duration = Duration::from_secs(4);

/// How long the editor may take to encode the document for a copy.
const ENCODE_TIMEOUT: Duration = Duration::from_secs(10);

/// A copy no tab claimed is deleted after this long.
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Which kind of editor a copy came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Text,
    Extension,
}

/// The SHA-256 and length of the bytes a file had on disk when Margin last read or wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Saved {
    pub sha256: String,
    pub len: u64,
}

impl Saved {
    pub(super) fn of(bytes: &[u8]) -> Self {
        Self {
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
            len: bytes.len() as u64,
        }
    }
}

/// What `meta.json` holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Meta {
    pub version: u32,
    /// The file the copy belongs to.
    pub path: PathBuf,
    /// The file's identity, to find it again when it was renamed while Margin was closed.
    pub identity: Option<FileIdentity>,
    /// The bytes of the file the copy was made against.
    pub saved: Saved,
    pub kind: Kind,
    /// When the copy was written, in seconds since the Unix epoch.
    pub written: u64,
}

/// A copy found on disk when Margin starts.
pub(super) struct Entry {
    pub dir: PathBuf,
    pub meta: Meta,
    /// When `meta.json` was last written.
    pub modified: SystemTime,
}

/// Shared by the window and its background writes: which tabs' copies may still land. Once the
/// window decides to forget every copy, none may land after.
#[derive(Default)]
pub(super) struct GateState {
    closed: bool,
    /// The newest write of each tab that landed, so an older one never lands after it.
    landed: HashMap<u64, u64>,
    /// The entry folder each tab got on its first write, so two first writes share one.
    dirs: HashMap<u64, PathBuf>,
}

pub(super) type Gate = Arc<Mutex<GateState>>;

fn lock(gate: &Gate) -> std::sync::MutexGuard<'_, GateState> {
    gate.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// What a tab keeps for its recovery copy.
#[derive(Default)]
pub(super) struct TabRecovery {
    /// The tab's entry folder, once a copy was written or found.
    pub entry: Option<PathBuf>,
    debounce: Option<Task<()>>,
    deadline: Option<Task<()>>,
    /// A write is on the background executor.
    writing: bool,
    /// Something changed since the last snapshot.
    stale: bool,
    /// Something changed while a write ran, so another follows it.
    again: bool,
    /// The file's name changed while a write ran, so `meta.json` is written again.
    meta_stale: bool,
    /// The copy is not wanted any more: forget it when the write in flight lands.
    discard: bool,
    seq: u64,
    /// The saved text's digest and the [`TextEditor::saved_rev`] it was made for.
    text_digest: Option<(u64, Saved)>,
    /// The digest of an extension tab's `known_bytes`.
    pub known_digest: Option<Saved>,
    /// The digest the copy was made against, kept while the file on disk differs from it.
    pinned: Option<Saved>,
    /// The identity the copy had, for a file that is not on disk now.
    identity: Option<FileIdentity>,
    /// The tab shows changes recovered from a copy.
    pub recovered: bool,
    /// The person chose Keep, so the note is gone.
    pub note_hidden: bool,
    /// An extension tab's recovered bytes: the tab is dirty although the editor starts clean.
    pub ext_dirty: bool,
    /// An extension editor is opening the recovered bytes and has not said it did.
    opening: bool,
}

impl TabRecovery {
    /// Whether a timer or a write is pending, for tests.
    #[cfg(test)]
    pub(super) fn busy(&self) -> bool {
        self.debounce.is_some() || self.deadline.is_some() || self.writing
    }
}

impl Tab {
    /// Records the bytes of an extension tab's file as Margin last read or wrote them.
    pub(super) fn set_known(&mut self, bytes: Option<Vec<u8>>) {
        self.recovery.known_digest = bytes.as_deref().map(Saved::of);
        self.known_bytes = bytes;
    }

    /// What kind of copy the tab can have, if any.
    fn recovery_kind(&self) -> Option<Kind> {
        match &self.editor {
            TabEditor::Text(_) if self.draft.is_some() || self.path.is_some() => Some(Kind::Text),
            TabEditor::Extension(_) if self.draft.is_none() && self.path.is_some() => {
                Some(Kind::Extension)
            }
            _ => None,
        }
    }

    /// Whether the recovered-changes note shows.
    pub(super) fn shows_recovered_note(&self, cx: &gpui::App) -> bool {
        self.recovery.recovered
            && !self.recovery.note_hidden
            && !self.disk_changed
            && !self.missing
            && self.has_changes(cx)
    }
}

// Files

/// Makes `path` a folder only Margin can read, creating it when it is not there.
fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Makes the folder of a new entry, with a random name only Margin can read.
fn create_entry_dir(support: &Path) -> Result<PathBuf> {
    let tabs = support.join(RECOVERY_TABS);
    if let Some(recovery) = tabs.parent() {
        private_dir(recovery).with_context(|| format!("creating {}", recovery.display()))?;
    }
    private_dir(&tabs).with_context(|| format!("creating {}", tabs.display()))?;
    let dir = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(24)
        .tempdir_in(&tabs)
        .with_context(|| format!("creating an entry in {}", tabs.display()))?
        .keep();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("protecting {}", dir.display()))?;
    }
    Ok(dir)
}

/// Writes `bytes` to `path` through a temporary file in the same folder, which only Margin can
/// read, and renames it into place, so the file holds either the old bytes or the new ones.
pub(super) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn remove_entry(dir: &Path) {
    if let Err(err) = std::fs::remove_dir_all(dir)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot delete the recovery copy {}: {err}", dir.display());
    }
}

/// The dot file that holds an untitled text tab's copy: `.Untitled.md.recovery` for
/// `Untitled.md`.
pub(super) fn dot_file(draft_file: &Path) -> PathBuf {
    let name = format!(".{}.recovery", file_name(draft_file));
    draft_file.with_file_name(name)
}

/// The recovery dot file in a draft's folder, and the draft file it stands for.
pub(super) fn find_dot(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let inner = name
            .strip_prefix('.')
            .and_then(|rest| rest.strip_suffix(".recovery"));
        if let Some(inner) = inner
            && !inner.is_empty()
            && entry.path().is_file()
        {
            return Some((entry.path(), dir.join(inner)));
        }
    }
    None
}

// Writing

enum Target {
    /// The copy of a file tab, in an entry folder that is made on the first write.
    Entry {
        support: PathBuf,
        dir: Option<PathBuf>,
        meta: Meta,
    },
    /// The copy of an untitled text tab.
    Dot(PathBuf),
}

/// What a finished write did.
#[derive(Debug)]
pub(super) enum Landed {
    Entry(PathBuf),
    Dot,
    /// An older write, or a window that forgot every copy.
    Skipped,
}

type Bytes = Box<dyn FnOnce() -> Result<Vec<u8>> + Send>;

/// One write of a tab's copy. It runs on the background executor, or on the main thread when
/// Margin is quitting.
pub(super) struct Job {
    tab: u64,
    seq: u64,
    gate: Gate,
    target: Target,
    /// Makes the copy's bytes. `None` writes only `meta.json`.
    bytes: Option<Bytes>,
}

impl Job {
    pub(super) fn run(self) -> Result<Landed> {
        let bytes = match self.bytes {
            Some(make) => Some(make()?),
            None => None,
        };
        let mut gate = lock(&self.gate);
        if gate.closed || gate.landed.get(&self.tab).is_some_and(|l| *l >= self.seq) {
            return Ok(Landed::Skipped);
        }
        let landed = match self.target {
            Target::Entry {
                support,
                dir,
                mut meta,
            } => {
                let dir = match dir.or_else(|| gate.dirs.get(&self.tab).cloned()) {
                    Some(dir) => dir,
                    None => {
                        let made = create_entry_dir(&support)?;
                        gate.dirs.insert(self.tab, made.clone());
                        made
                    }
                };
                let result = (|| {
                    if let Some(bytes) = &bytes {
                        write_private(&dir.join(COPY), bytes)?;
                    }
                    meta.written = now_secs();
                    write_private(&dir.join(META), &serde_json::to_vec_pretty(&meta)?)?;
                    anyhow::Ok(())
                })();
                if let Err(err) = result {
                    return Err(err.context(format!("writing {}", dir.display())));
                }
                Landed::Entry(dir)
            }
            Target::Dot(file) => {
                let bytes = bytes.unwrap_or_default();
                write_private(&file, &bytes)
                    .with_context(|| format!("writing {}", file.display()))?;
                Landed::Dot
            }
        };
        gate.landed.insert(self.tab, self.seq);
        Ok(landed)
    }
}

// Reading

/// Reads the entries under `<support>/recovery/tabs`. An entry whose `meta.json` cannot be read
/// stays on disk and is logged.
pub(super) fn load_entries(support: &Path) -> Vec<Entry> {
    let Ok(read) = std::fs::read_dir(support.join(RECOVERY_TABS)) else {
        return Vec::new();
    };
    let mut entries: Vec<(SystemTime, Entry)> = Vec::new();
    for item in read.flatten() {
        let dir = item.path();
        if !dir.is_dir() {
            continue;
        }
        let meta = std::fs::read(dir.join(META))
            .map_err(anyhow::Error::from)
            .and_then(|bytes| serde_json::from_slice::<Meta>(&bytes).map_err(Into::into));
        match meta {
            Ok(meta) if meta.version == META_VERSION => {
                let time = std::fs::metadata(dir.join(META))
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                entries.push((
                    time,
                    Entry {
                        dir,
                        meta,
                        modified: time,
                    },
                ));
            }
            Ok(meta) => log::warn!(
                "keeping {}: its version {} is not one Margin reads",
                dir.display(),
                meta.version
            ),
            Err(err) => log::warn!(
                "keeping {}: cannot read its meta.json: {err:#}",
                dir.display()
            ),
        }
    }
    // The newest copy of a file wins when two entries name it.
    entries.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// Deletes the entries nobody claimed that are older than 30 days.
fn prune(support: &Path, claimed: &[PathBuf]) {
    let Ok(read) = std::fs::read_dir(support.join(RECOVERY_TABS)) else {
        return;
    };
    let now = SystemTime::now();
    for item in read.flatten() {
        let dir = item.path();
        if !dir.is_dir() || claimed.contains(&dir) {
            continue;
        }
        let time = std::fs::metadata(dir.join(META))
            .or_else(|_| std::fs::metadata(&dir))
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if now.duration_since(time).unwrap_or_default() > MAX_AGE {
            log::info!("deleting the old recovery copy {}", dir.display());
            remove_entry(&dir);
        }
    }
}

impl MarginWindow {
    // Writing copies

    /// Something may have changed in tab `id`: writes a copy of it soon, unless nothing in it is
    /// unsaved.
    pub(super) fn schedule_recovery(&mut self, id: TabId, cx: &mut Context<Self>) {
        if self.restoring {
            return;
        }
        let Some(ix) = self.index_of(id) else { return };
        let tab = &self.tabs[ix];
        let Some(kind) = tab.recovery_kind() else {
            return;
        };
        if !tab.has_changes(cx) {
            return;
        }
        let max_wait = match kind {
            Kind::Text => TEXT_MAX_WAIT,
            Kind::Extension => EXTENSION_MAX_WAIT,
        };
        let rec = &mut self.tabs[ix].recovery;
        rec.stale = true;
        if rec.writing {
            rec.again = true;
            return;
        }
        rec.debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.fire_recovery(id, cx)).ok();
        }));
        if rec.deadline.is_none() {
            rec.deadline = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(max_wait).await;
                this.update(cx, |this, cx| this.fire_recovery(id, cx)).ok();
            }));
        }
    }

    fn fire_recovery(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        let rec = &mut self.tabs[ix].recovery;
        rec.debounce = None;
        rec.deadline = None;
        if !self.tabs[ix].has_changes(cx) {
            return;
        }
        // The turn's own save holds the edits, and the turn's end writes a copy if any are left.
        if self.tabs[ix].chat.read(cx).is_running() {
            return;
        }
        // An answer to a save is still on its way: try again a moment later.
        if !self.tabs[ix].pending_saves.is_empty() {
            self.schedule_recovery(id, cx);
            return;
        }
        if self.tabs[ix].recovery.writing {
            self.tabs[ix].recovery.again = true;
            return;
        }
        self.write_recovery(ix, cx);
    }

    /// The digest of the bytes the file had on disk when the tab last read or wrote them.
    fn saved_digest(&mut self, ix: usize, cx: &mut Context<Self>) -> Saved {
        if let Some(pinned) = &self.tabs[ix].recovery.pinned {
            return pinned.clone();
        }
        let tab = &mut self.tabs[ix];
        match &tab.editor {
            TabEditor::Text(editor) => {
                let editor = editor.read(cx);
                let rev = editor.saved_rev();
                match &tab.recovery.text_digest {
                    Some((r, saved)) if *r == rev => saved.clone(),
                    _ => {
                        let saved = Saved::of(editor.saved_text().as_bytes());
                        tab.recovery.text_digest = Some((rev, saved.clone()));
                        saved
                    }
                }
            }
            _ => tab
                .recovery
                .known_digest
                .clone()
                .unwrap_or_else(|| Saved::of(&[])),
        }
    }

    /// Builds the write of tab `ix`'s copy from what it shows now. `copy` is false for a write of
    /// `meta.json` alone.
    fn recovery_job(&mut self, ix: usize, copy: bool, cx: &mut Context<Self>) -> Option<Job> {
        let kind = self.tabs[ix].recovery_kind()?;
        let saved = self.saved_digest(ix, cx);
        let tab = &mut self.tabs[ix];
        tab.recovery.seq += 1;
        let (tab_id, seq) = (tab.id.0, tab.recovery.seq);
        let bytes: Option<Bytes> = match (&tab.editor, copy) {
            (_, false) => None,
            (TabEditor::Text(editor), true) => {
                // A clone of the rope is cheap; turning it into a string waits for the
                // background executor.
                let rope = editor.read(cx).state().read(cx).text().clone();
                Some(Box::new(move || Ok(rope.to_string().into_bytes())))
            }
            (TabEditor::Extension(view), true) => {
                let link = view.read(cx).link();
                Some(Box::new(move || encode(&link)))
            }
            _ => return None,
        };
        let gate = self.recovery_gate.clone();
        let tab = &self.tabs[ix];
        let target = match (&tab.draft, &tab.path) {
            (Some(draft), _) => Target::Dot(dot_file(&draft.file)),
            (None, Some(path)) => Target::Entry {
                support: self.support_dir.clone(),
                dir: tab.recovery.entry.clone(),
                meta: Meta {
                    version: META_VERSION,
                    path: path.clone(),
                    identity: tab
                        .disk_stamp
                        .and_then(|s| s.identity)
                        .or(tab.recovery.identity),
                    saved,
                    kind,
                    written: 0,
                },
            },
            (None, None) => return None,
        };
        Some(Job {
            tab: tab_id,
            seq,
            gate,
            target,
            bytes,
        })
    }

    /// Takes the snapshot of tab `ix` and writes its copy on the background executor.
    fn write_recovery(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(job) = self.recovery_job(ix, true, cx) else {
            return;
        };
        let rec = &mut self.tabs[ix].recovery;
        rec.stale = false;
        rec.again = false;
        rec.writing = true;
        self.spawn_recovery_write(self.tabs[ix].id, job, cx);
    }

    fn spawn_recovery_write(&mut self, id: TabId, job: Job, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { job.run() })
                .await;
            this.update(cx, |this, cx| this.recovery_written(id, result, cx))
                .ok();
        })
        .detach();
    }

    fn recovery_written(&mut self, id: TabId, result: Result<Landed>, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else {
            // The tab closed or saved while the copy was being written.
            if let Ok(Landed::Entry(dir)) = result {
                remove_entry(&dir);
            }
            return;
        };
        self.tabs[ix].recovery.writing = false;
        if self.tabs[ix].recovery.discard {
            self.tabs[ix].recovery.discard = false;
            if let Ok(Landed::Entry(dir)) = &result {
                remove_entry(dir);
            }
            self.tabs[ix].recovery.entry = None;
            // Changes made since the copy was forgotten need a copy again.
            if self.tabs[ix].has_changes(cx) {
                self.schedule_recovery(id, cx);
            }
            return;
        }
        match result {
            Ok(Landed::Entry(dir)) => self.tabs[ix].recovery.entry = Some(dir),
            Ok(Landed::Dot | Landed::Skipped) => {}
            Err(err) => log::warn!(
                "cannot write the recovery copy of {}: {err:#}",
                self.tabs[ix].name()
            ),
        }
        if !self.tabs[ix].has_changes(cx) {
            return;
        }
        if self.tabs[ix].recovery.again {
            self.tabs[ix].recovery.again = false;
            self.schedule_recovery(id, cx);
        } else if std::mem::take(&mut self.tabs[ix].recovery.meta_stale) {
            self.write_recovery_meta(ix, cx);
        }
    }

    /// Writes `meta.json` of tab `ix` again, for a file that got another name.
    fn write_recovery_meta(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.tabs[ix].recovery.entry.is_none() {
            return;
        }
        if self.tabs[ix].recovery.writing {
            self.tabs[ix].recovery.meta_stale = true;
            return;
        }
        let Some(job) = self.recovery_job(ix, false, cx) else {
            return;
        };
        self.tabs[ix].recovery.writing = true;
        self.spawn_recovery_write(self.tabs[ix].id, job, cx);
    }

    /// The file of tab `id` has another name now: its copy says so.
    pub(super) fn recovery_path_changed(&mut self, id: TabId, cx: &mut Context<Self>) {
        if self.restoring {
            return;
        }
        if let Some(ix) = self.index_of(id) {
            self.write_recovery_meta(ix, cx);
        }
    }

    /// The tab has nothing unsaved any more (or was told to forget what it recovered): its
    /// copy goes.
    pub(super) fn clear_recovery(&mut self, id: TabId) {
        let Some(ix) = self.index_of(id) else { return };
        let tab = &mut self.tabs[ix];
        let rec = &mut tab.recovery;
        rec.debounce = None;
        rec.deadline = None;
        rec.stale = false;
        rec.again = false;
        rec.meta_stale = false;
        rec.recovered = false;
        rec.note_hidden = false;
        rec.ext_dirty = false;
        rec.opening = false;
        rec.pinned = None;
        if rec.writing {
            rec.discard = true;
        } else if let Some(dir) = rec.entry.take() {
            remove_entry(&dir);
        }
        if let Some(draft) = &tab.draft {
            let _ = std::fs::remove_file(dot_file(&draft.file));
        }
    }

    /// Something that could have made tab `id` clean happened (an undo, a save, the agent's
    /// save): clears its copy if nothing is unsaved now.
    pub(super) fn recovery_after_clean(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        let tab = &self.tabs[ix];
        // An editor that stopped has lost its dirty flag, not its changes: the copy stays.
        if let TabEditor::Extension(view) = &tab.editor
            && !matches!(
                view.read(cx).status(),
                crate::extensions::view::Status::Running
            )
        {
            return;
        }
        if !tab.has_changes(cx) {
            self.clear_recovery(id);
        }
    }

    /// Margin is closing without asking: brings the text copies up to date, on this thread.
    /// An extension tab's last copy, at most 5 s old, stands: asking its editor to encode could
    /// not finish before the window closes.
    pub(super) fn flush_recovery(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.tabs.len() {
            let tab = &self.tabs[ix];
            if tab.recovery_kind() != Some(Kind::Text) || !tab.has_changes(cx) {
                continue;
            }
            let rec = &tab.recovery;
            // A file tab with no copy yet has none to bring up to date; one more write makes it.
            let stale = rec.stale || rec.writing || (tab.draft.is_none() && rec.entry.is_none());
            if !stale {
                continue;
            }
            let Some(job) = self.recovery_job(ix, true, cx) else {
                continue;
            };
            match job.run() {
                Ok(Landed::Entry(dir)) => self.tabs[ix].recovery.entry = Some(dir),
                Ok(_) => {}
                Err(err) => log::error!("cannot keep unsaved {}: {err:#}", self.tabs[ix].name()),
            }
        }
    }

    /// Margin quits after the person chose what to save: every copy goes, and none is written
    /// after this.
    pub(super) fn discard_recovery(&mut self) {
        lock(&self.recovery_gate).closed = true;
        let tabs = self.support_dir.join(RECOVERY_TABS);
        if let Ok(read) = std::fs::read_dir(&tabs) {
            for item in read.flatten() {
                let path = item.path();
                // An entry whose meta cannot be read stays, as the module doc says.
                let readable = std::fs::read(path.join(META))
                    .ok()
                    .is_some_and(|bytes| serde_json::from_slice::<Meta>(&bytes).is_ok());
                if path.is_dir() && readable {
                    remove_entry(&path);
                }
            }
        }
        for tab in &mut self.tabs {
            tab.recovery.entry = None;
            if let Some(draft) = &tab.draft {
                let _ = std::fs::remove_file(dot_file(&draft.file));
            }
        }
    }

    // Restoring

    /// Opens the tabs of the last session and puts back the changes Margin kept for them. Then
    /// the untitled tabs come back, in their places. Returns the index of the tab that was
    /// active, if it opened.
    pub(super) fn restore_tabs(
        &mut self,
        session: &Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let mut entries = load_entries(&self.support_dir);

        // The tabs in order, files and untitled together.
        let mut slots: Vec<Slot> = Vec::new();
        let mut untitled: Vec<&crate::session::UntitledSlot> = session.untitled.iter().collect();
        untitled.sort_by_key(|u| u.at);
        let mut files = session.tabs.iter();
        for at in 0..session.tabs.len() + untitled.len() {
            match untitled.iter().find(|u| u.at == at) {
                Some(u) => slots.push(Slot::Draft(u.draft.clone())),
                None => match files.next() {
                    Some(path) => slots.push(Slot::File(path.clone())),
                    None => break,
                },
            }
        }
        // Files that were left over because two drafts claimed one place.
        slots.extend(files.map(|p| Slot::File(p.clone())));
        let active_slot = session.active.and_then(|ix| slots.get(ix)).cloned();

        let mut active_file = None;
        for slot in &slots {
            let Slot::File(path) = slot else { continue };
            let opened = self.restore_file(path, &mut entries, window, cx);
            if opened && matches!(&active_slot, Some(Slot::File(a)) if a == path) {
                active_file = self.tabs.iter().position(|t| {
                    t.path
                        .as_deref()
                        .is_some_and(|p| file_identity::same_file(p, path))
                });
            }
        }
        // Changes kept for files the session does not list: it was written late.
        while let Some(entry) = entries.pop() {
            // No tab asked for it for 30 days: it is not offered, and the prune below deletes it.
            if SystemTime::now()
                .duration_since(entry.modified)
                .unwrap_or_default()
                > MAX_AGE
            {
                continue;
            }
            let path = entry.meta.path.clone();
            self.restore_file_with(&path, Some(entry), window, cx);
        }
        // Untitled tabs left over from a crash come back.
        self.reopen_drafts(window, cx);
        for u in &untitled {
            let Some(ix) = self
                .tabs
                .iter()
                .position(|t| t.draft_dir().is_some_and(|d| file_name(d) == u.draft))
            else {
                continue;
            };
            let tab = self.tabs.remove(ix);
            let to = u.at.min(self.tabs.len());
            self.tabs.insert(to, tab);
        }
        let claimed: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|t| t.recovery.entry.clone())
            .collect();
        prune(&self.support_dir, &claimed);
        match active_slot {
            Some(Slot::Draft(name)) => self
                .tabs
                .iter()
                .position(|t| t.draft_dir().is_some_and(|d| file_name(d) == name)),
            Some(Slot::File(_)) => active_file,
            None => None,
        }
    }

    /// Opens the session's tab for `path`. Returns whether a tab for it is open.
    fn restore_file(
        &mut self,
        path: &Path,
        entries: &mut Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = entries
            .iter()
            .position(|e| e.meta.path == path || file_identity::same_file(&e.meta.path, path))
            .or_else(|| {
                let identity = file_identity::identity_of_path(path)?;
                entries
                    .iter()
                    .position(|e| e.meta.identity == Some(identity))
            });
        let entry = found.map(|ix| entries.remove(ix));
        if entry.is_none() && !path.exists() {
            return false;
        }
        self.restore_file_with(path, entry, window, cx)
    }

    /// Opens `path`, or where its file went, with the changes in `entry`.
    fn restore_file_with(
        &mut self,
        path: &Path,
        entry: Option<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(entry) = entry else {
            return match self.open_path(path, window, cx) {
                Ok(()) => true,
                Err(err) => {
                    log::warn!("not restoring {}: {err:#}", path.display());
                    false
                }
            };
        };
        let target = if path.exists() {
            path.to_path_buf()
        } else {
            self.locate_moved(&entry, path)
                .unwrap_or_else(|| path.to_path_buf())
        };
        if self.tabs.iter().any(|t| {
            t.path
                .as_deref()
                .is_some_and(|p| file_identity::same_file(p, &target))
        }) {
            log::warn!(
                "keeping {}: {} is open already",
                entry.dir.display(),
                target.display()
            );
            return self.open_path(&target, window, cx).is_ok();
        }
        let copy = match std::fs::read(entry.dir.join(COPY)) {
            Ok(copy) => copy,
            Err(err) => {
                log::warn!(
                    "keeping {}: cannot read its copy: {err}",
                    entry.dir.display()
                );
                return self.open_path(&target, window, cx).is_ok();
            }
        };
        let text = match entry.meta.kind {
            Kind::Text => match String::from_utf8(copy.clone()) {
                Ok(text) => Some(text),
                Err(_) => {
                    log::warn!(
                        "keeping {}: its copy is not UTF-8 text",
                        entry.dir.display()
                    );
                    return self.open_path(&target, window, cx).is_ok();
                }
            },
            Kind::Extension => {
                self.restore_bytes = Some(copy.clone());
                None
            }
        };
        let opened = self.open_path(&target, window, cx);
        self.restore_bytes = None;
        if let Err(err) = opened {
            log::warn!("not restoring {}: {err:#}", target.display());
            return false;
        }
        let Some(ix) = self.tab_for_path(&target) else {
            return false;
        };
        let missing = !target.exists();
        // A file the editor opens by path (a video) is never read: only its project is recovered.
        let by_path = match &self.tabs[ix].editor {
            TabEditor::Extension(view) => view.read(cx).editor().opens_by_path(&target),
            _ => false,
        };
        let disk = if by_path {
            None
        } else {
            std::fs::read(&target).ok()
        };
        let disk_changed = disk
            .as_deref()
            .is_some_and(|d| Saved::of(d) != entry.meta.saved)
            && !missing;
        let applied = match (&self.tabs[ix].editor.clone(), text) {
            (TabEditor::Text(editor), Some(text)) => {
                if editor.read(cx).saved_text() == text && !missing {
                    // The copy holds what is on disk: nothing was lost.
                    remove_entry(&entry.dir);
                    return true;
                }
                editor.update(cx, |editor, cx| editor.restore_text(text, window, cx));
                true
            }
            (TabEditor::Extension(view), None) => {
                let known = self.tabs[ix].known_bytes.clone();
                if known.as_deref() == Some(copy.as_slice()) && !missing {
                    remove_entry(&entry.dir);
                    return true;
                }
                self.tabs[ix].recovery.ext_dirty = true;
                self.tabs[ix].recovery.opening = true;
                self.recovery_check_opened(ix, view.clone(), cx);
                true
            }
            _ => false,
        };
        if !applied {
            log::warn!(
                "keeping {}: {} opens in another editor now",
                entry.dir.display(),
                target.display()
            );
            return true;
        }
        let tab = &mut self.tabs[ix];
        tab.missing = missing;
        tab.disk_changed = disk_changed;
        tab.recovery.entry = Some(entry.dir);
        tab.recovery.recovered = true;
        tab.recovery.identity = entry.meta.identity;
        if disk_changed {
            tab.recovery.pinned = Some(entry.meta.saved);
        }
        log::info!("recovered the changes to {}", target.display());
        true
    }

    /// Where the file of `entry`, which is gone from `path`, went. The same checks as for a file
    /// that was moved while Margin ran.
    fn locate_moved(&self, entry: &Entry, path: &Path) -> Option<PathBuf> {
        let identity = entry.meta.identity?;
        let found = file_identity::locate(identity, path)?;
        let same = file_identity::identity_of_path(&found) == Some(identity);
        let elsewhere = self.tabs.iter().any(|t| {
            t.path
                .as_deref()
                .is_some_and(|p| file_identity::same_file(p, &found))
        });
        if !same || file_identity::in_trash(&found) || elsewhere {
            return None;
        }
        // Keep the name of the folder the tab showed, not the one the system answers with.
        Some(match (path.parent(), found.file_name()) {
            (Some(folder), Some(name))
                if found
                    .parent()
                    .is_some_and(|p| file_identity::same_file(p, folder)) =>
            {
                folder.join(name)
            }
            _ => found,
        })
    }

    /// An extension editor that was given recovered bytes may fail to open them. Looks at its
    /// state now, for a start that failed at once, and watches for the editor's answer.
    fn recovery_check_opened(
        &mut self,
        ix: usize,
        view: Entity<ExtensionView>,
        cx: &mut Context<Self>,
    ) {
        use crate::extensions::view::Status;
        let status = view.read(cx).status().clone();
        match status {
            Status::Failed(reason) | Status::Stopped(reason) => {
                let id = self.tabs[ix].id;
                // Not inside the update that is restoring the tab.
                cx.spawn(async move |this, cx| {
                    this.update(cx, |this, cx| this.recovery_open_failed(id, reason, cx))
                        .ok();
                })
                .detach();
            }
            Status::Running => self.tabs[ix].recovery.opening = false,
            Status::Starting | Status::Idle => {}
        }
    }

    /// The editor's status changed. While it opens recovered bytes, a failure moves the copy
    /// aside and offers Restart, which opens the file on disk.
    pub(super) fn recovery_status_changed(&mut self, id: TabId, cx: &mut Context<Self>) {
        use crate::extensions::view::Status;
        let Some(ix) = self.index_of(id) else { return };
        if !self.tabs[ix].recovery.opening {
            return;
        }
        let TabEditor::Extension(view) = &self.tabs[ix].editor else {
            return;
        };
        match view.read(cx).status().clone() {
            Status::Running => self.tabs[ix].recovery.opening = false,
            Status::Failed(reason) | Status::Stopped(reason) => {
                self.recovery_open_failed(id, reason, cx)
            }
            Status::Starting | Status::Idle => {}
        }
    }

    fn recovery_open_failed(&mut self, id: TabId, reason: String, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        if !self.tabs[ix].recovery.opening {
            return;
        }
        let name = self.tabs[ix].name();
        let kept = self.tabs[ix]
            .recovery
            .entry
            .clone()
            .and_then(|dir| self.move_copy_aside(&dir, &name));
        {
            let rec = &mut self.tabs[ix].recovery;
            rec.opening = false;
            rec.ext_dirty = false;
            rec.recovered = false;
            rec.entry = None;
            rec.pinned = None;
        }
        log::warn!("the editor could not open the recovered {name}: {reason}");
        let notice = match &kept {
            Some(path) => format!(
                "Margin could not open the changes it kept for {name}: {reason}. The copy is at {}. Restart opens the file as it is on disk.",
                path.display()
            ),
            None => format!(
                "Margin could not open the changes it kept for {name}: {reason}. Restart opens the file as it is on disk."
            ),
        };
        self.tabs[ix]
            .chat
            .update(cx, |chat, cx| chat.push_notice(notice, cx));
        // An editor that failed shows no Restart of its own; this one stops so it does.
        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
            let view = view.clone();
            view.update(cx, |view, cx| view.stop_with(reason, cx));
        }
        cx.notify();
    }

    /// Moves an entry's copy to `<support>/recovery/<stamp>-<name>` and deletes the entry.
    fn move_copy_aside(&self, dir: &Path, name: &str) -> Option<PathBuf> {
        let folder = self.support_dir.join("recovery");
        let mut target = folder.join(format!("{}-{name}", now_secs()));
        let mut n = 1;
        while target.exists() {
            target = folder.join(format!("{}-{n}-{name}", now_secs()));
            n += 1;
        }
        let result = std::fs::create_dir_all(&folder)
            .and_then(|()| std::fs::rename(dir.join(COPY), &target));
        match result {
            Ok(()) => {
                remove_entry(dir);
                Some(target)
            }
            Err(err) => {
                log::error!("cannot move {} aside: {err}", dir.display());
                None
            }
        }
    }

    // The recovered note

    /// Whether the tab at `ix` shows the note about recovered changes. For captures and tests.
    pub fn tab_recovered_note(&self, ix: usize, cx: &gpui::App) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|tab| tab.shows_recovered_note(cx))
    }

    /// The note under the title bar of a tab that shows recovered changes.
    pub(super) fn render_recovered_note(
        &self,
        tab: &Tab,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        if !tab.shows_recovered_note(cx) {
            return None;
        }
        let id = tab.id;
        let untitled = tab.draft.is_some();
        Some(
            div()
                .id("recovered-note")
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(20.))
                .bg(t.bg_panel)
                .border_b_1()
                .border_color(t.border)
                .text_size(px(12.5))
                .text_color(t.text)
                .child(format!("{} has recovered changes.", tab.name()))
                .child(
                    div()
                        .text_color(t.text_2)
                        .child("Margin closed before you saved them."),
                )
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .gap(px(8.))
                        .when(!untitled, |this| {
                            this.child(
                                button(
                                    "recovered-revert",
                                    "Revert to saved",
                                    ButtonStyle::Secondary,
                                    t,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.confirm_revert_recovered(id, window, cx)
                                    },
                                )),
                            )
                        })
                        .child(
                            button("recovered-keep", "Keep", ButtonStyle::Ghost, t).on_click(
                                cx.listener(move |this, _, _, cx| this.keep_recovered(id, cx)),
                            ),
                        ),
                ),
        )
    }

    /// Asks before Revert to saved throws the recovered changes away.
    pub(super) fn confirm_revert_recovered(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answer = crate::alert::prompt(
            window,
            PromptLevel::Warning,
            "Revert to the saved file?",
            Some("The recovered changes will be lost."),
            &["Revert", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update_in(cx, |this, window, cx| this.reload_from_disk(id, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Keep: the note goes, and the tab stays dirty.
    pub(super) fn keep_recovered(&mut self, id: TabId, cx: &mut Context<Self>) {
        if let Some(ix) = self.index_of(id) {
            self.tabs[ix].recovery.note_hidden = true;
        }
        cx.notify();
    }

    /// The person kept their text over a change on disk: the copy is made against the disk's
    /// bytes from now on.
    pub(super) fn recovery_accepted_disk(&mut self, id: TabId) {
        if let Some(ix) = self.index_of(id) {
            let rec = &mut self.tabs[ix].recovery;
            rec.pinned = None;
            rec.note_hidden = true;
        }
    }
}

/// An extension tab's document as the editor encodes it, without saving it.
pub(super) fn encode(link: &DocLink) -> Result<Vec<u8>> {
    let (process, doc) = link
        .get()
        .filter(|(process, _)| process.is_alive())
        .context("the editor is not running")?;
    process.encode(&doc, ENCODE_TIMEOUT)
}

/// A place in the tab order.
#[derive(Clone, Debug, PartialEq)]
enum Slot {
    File(PathBuf),
    Draft(String),
}
