//! Untitled tabs. A type chosen in the ⌘N menu opens at once as `Untitled.<ext>`, and the Save
//! panel shows only on the first save.
//!
//! Every untitled tab has a draft: a folder of its own under `<support>/drafts`, named only by
//! random characters. Its `Untitled.<ext>` is the file the tab's chat works on, so the agent's
//! working directory is the draft folder. A text tab keeps its text in
//! memory; the file exists only once an agent turn saved there. An editor that reads from disk
//! (an extension) opens the file itself, and Margin saves its bytes there a moment after each
//! change, so a crash loses little.
//!
//! The first save moves the draft to the chosen place, with the chat and the history, and
//! deletes the folder. Closing without saving deletes it too. Drafts left over from a crash come
//! back as untitled tabs on the next start; those older than 30 days are deleted.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures::channel::oneshot;
use gpui::{App, Context, PromptLevel, Task, Window};

use super::{
    MarginWindow, NewFileType, TabEditor, TabId, absolute, file_name, read_head, recovery,
    write_atomically,
};
use crate::agents::AgentHub;
use crate::chat::SaveRequest;
use crate::editors::EditorKind;

/// The folder under Margin's support folder that holds one folder per draft.
const DRAFTS: &str = "drafts";

/// Drafts no tab refers to are deleted after this long.
const DRAFT_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// How long after a change an extension editor's draft is brought up to date on disk.
const AUTOSAVE_AFTER: Duration = Duration::from_secs(1);

/// The draft of an untitled tab.
pub(super) struct Draft {
    /// `<support>/drafts/<random>`, deleted with the draft.
    pub(super) dir: PathBuf,
    /// `<dir>/Untitled.<ext>`: what the chat works on, and what an extension editor opens.
    pub(super) file: PathBuf,
    /// Where the Save panel opens: the folder of the tab that was active when this one opened,
    /// or `~/Documents`.
    pub(super) save_dir: PathBuf,
    /// Something changed since the tab opened, so closing it asks first.
    pub(super) changed: bool,
    /// The pending write of an extension editor's bytes to the draft.
    autosave: Option<Task<()>>,
}

/// `chosen` with the type's extension: a name typed without it gets it ("plan" or "plan.v2"
/// becomes "plan.docx" or "plan.v2.docx"). The second value is whether it was added, since the
/// Save panel asked about replacing only the name as typed.
pub fn with_type_extension(chosen: &Path, extension: &str) -> (PathBuf, bool) {
    let has = chosen
        .extension()
        .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case(extension));
    if has || extension.is_empty() {
        return (chosen.to_path_buf(), false);
    }
    let mut name = chosen.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{extension}"));
    (chosen.with_file_name(name), true)
}

/// Where the agent's `save_draft` call puts a draft of type `extension`: the path as an absolute
/// path with the type's extension. Refuses a relative path, and a path with another extension,
/// because the bytes would not match the name. `home` expands a leading `~/`.
pub fn agent_target(
    requested: &str,
    extension: &str,
    home: Option<&Path>,
) -> std::result::Result<PathBuf, String> {
    let requested = requested.trim();
    let expanded = match (requested.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(requested),
    };
    if !expanded.is_absolute() {
        return Err(format!(
            "`{requested}` is not an absolute path. Give the full path, for example \
             /Users/me/Documents/notes.md."
        ));
    }
    let path = absolute(&expanded).map_err(|err| format!("`{requested}` is not a path: {err}"))?;
    if path.file_name().is_none() {
        return Err(format!(
            "`{requested}` is a folder. Give a path that ends in a file name."
        ));
    }
    if !extension.is_empty()
        && let Some(given) = path.extension()
        && !given.to_string_lossy().eq_ignore_ascii_case(extension)
    {
        return Err(format!(
            "This draft is a .{extension} file, so the path has to end in .{extension} (or have \
             no extension), not .{}.",
            given.to_string_lossy()
        ));
    }
    Ok(with_type_extension(&path, extension).0)
}

/// `Untitled.<ext>`, or `Untitled <n>.<ext>` with the smallest `n` that `taken` does not have.
fn untitled_name(extension: &str, taken: &[String]) -> String {
    let dot = if extension.is_empty() { "" } else { "." };
    (1..)
        .map(|n| match n {
            1 => format!("Untitled{dot}{extension}"),
            n => format!("Untitled {n}{dot}{extension}"),
        })
        .find(|name| !taken.contains(name))
        .unwrap_or_default()
}

/// Makes a new draft folder with a random name that only Margin can read.
fn new_draft_dir(support: &Path) -> Result<PathBuf> {
    let root = support.join(DRAFTS);
    std::fs::create_dir_all(&root).with_context(|| format!("creating {}", root.display()))?;
    let dir = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(24)
        .tempdir_in(&root)
        .with_context(|| format!("creating a draft in {}", root.display()))?;
    let dir = dir.keep();
    margin_agent::platform::restrict_to_owner(&dir)
        .with_context(|| format!("protecting {}", dir.display()))?;
    Ok(dir)
}

/// Moves `from` to `to`, copying and deleting when a rename can't (another volume).
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_and_delete(from, to)
}

fn copy_and_delete(from: &Path, to: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(from)?;
    write_atomically(to, &bytes)?;
    std::fs::remove_file(from)
}

/// The file in a draft folder: its one file whose name does not start with a dot.
fn draft_file(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_file() && !file_name(p).starts_with('.'))
}

/// Forgets the chat, the history and the pasted images of `file`, a draft thrown away.
fn forget_chat(file: &Path, cx: &App) {
    let Some(hub) = AgentHub::global(cx) else {
        return;
    };
    let data = hub.data();
    let canonical = margin_agent::policy::canonical(file);
    if let Err(err) = margin_agent::chat_store::ChatStore::new(data).remove(&canonical) {
        log::warn!("cannot forget the chat of {}: {err:#}", file.display());
    }
    if let Err(err) = margin_agent::history::remove_history(data, &canonical) {
        log::warn!("cannot forget the history of {}: {err:#}", file.display());
    }
    let attachments = margin_agent::chat_store::attachments_dir(data, &canonical);
    let _ = std::fs::remove_dir_all(attachments);
}

/// Deletes a draft folder with everything Margin kept for it.
fn delete_draft(dir: &Path, file: Option<&Path>, cx: &App) {
    if let Some(file) = file {
        forget_chat(file, cx);
    }
    if let Err(err) = std::fs::remove_dir_all(dir)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("cannot delete the draft {}: {err}", dir.display());
    }
}

impl MarginWindow {
    /// The folder the Save panel starts in: the active tab's file's folder, or `~/Documents`.
    fn save_panel_dir(&self) -> PathBuf {
        self.active
            .and_then(|ix| self.tabs.get(ix))
            .and_then(|tab| match &tab.draft {
                Some(draft) => Some(draft.save_dir.clone()),
                None => tab.path.as_ref()?.parent().map(Path::to_path_buf),
            })
            .or_else(|| margin_agent::platform::home_dir().map(|h| h.join("Documents")))
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Opens a new untitled tab of `kind` at once, with the type's starting bytes.
    pub fn new_untitled(
        &mut self,
        kind: &NewFileType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let bytes = kind.initial_bytes()?;
        let save_dir = self.save_panel_dir();
        let dir = new_draft_dir(&self.support_dir)?;
        let file = dir.join(format!("Untitled.{}", kind.extension));
        let taken: Vec<String> = self.tabs.iter().map(|t| t.name()).collect();
        let name = untitled_name(&kind.extension, &taken);
        let result = self.open_draft(&dir, &file, name, save_dir, Some(bytes), window, cx);
        if result.is_err() {
            delete_draft(&dir, None, cx);
        }
        result
    }

    /// Opens the draft `file` in `dir` as an untitled tab named `name`. `initial` is what a new
    /// draft starts with; `None` reopens what is on disk, a draft left over from a crash.
    #[allow(clippy::too_many_arguments)]
    fn open_draft(
        &mut self,
        dir: &Path,
        file: &Path,
        name: String,
        save_dir: PathBuf,
        initial: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let recovered = initial.is_none();
        let bytes = match initial {
            Some(bytes) => bytes,
            None => std::fs::read(file).with_context(|| format!("reading {}", file.display()))?,
        };
        let head = &bytes[..bytes.len().min(8192)];
        let spec = self.resolve(file, Some(head), cx);
        let text = match spec.kind {
            EditorKind::Text(_) => String::from_utf8(bytes.clone()).ok(),
            _ => None,
        };
        let in_memory = text.is_some();
        match text {
            Some(text) => self.push_tab(None, name.clone(), spec, text, window, cx),
            None => {
                if !recovered {
                    write_atomically(file, &bytes)
                        .with_context(|| format!("writing {}", file.display()))?;
                }
                // A text type whose bytes are not UTF-8 opens as the registry's fallback.
                let spec = match spec.kind {
                    EditorKind::Text(_) => {
                        let head = read_head(file).unwrap_or_default();
                        self.resolve(file, Some(&head), cx)
                    }
                    _ => spec,
                };
                self.watcher.watch(file);
                self.push_tab(
                    Some(file.to_path_buf()),
                    name.clone(),
                    spec,
                    String::new(),
                    window,
                    cx,
                );
            }
        }
        let ix = self.tabs.len() - 1;
        self.tabs[ix].draft = Some(Draft {
            dir: dir.to_path_buf(),
            file: file.to_path_buf(),
            save_dir,
            changed: recovered,
            autosave: None,
        });
        // `push_tab` saved the session before the tab was known as untitled.
        self.save_session();
        // The chat works on the draft file, so the agent's working directory is its folder.
        let chat_file = file.to_path_buf();
        self.tabs[ix].chat.update(cx, |chat, cx| {
            // A chat opened from here on offers the agent `save_draft`.
            chat.set_untitled(true);
            chat.set_file_name(name, cx);
            if in_memory {
                chat.set_path(Some(chat_file), window, cx);
            }
        });
        cx.notify();
        Ok(())
    }

    /// Reopens the drafts left over from a crash as untitled tabs, and deletes those older than
    /// 30 days and those with nothing in them.
    pub(super) fn reopen_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.support_dir.join(DRAFTS);
        let Ok(entries) = std::fs::read_dir(&root) else {
            return;
        };
        let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .filter(|dir| {
                self.tabs
                    .iter()
                    .all(|t| t.draft_dir() != Some(dir.as_path()))
            })
            .map(|dir| {
                // The copy of an untitled text tab is newer than the draft file it stands for.
                let time = recovery::find_dot(&dir)
                    .map(|(dot, _)| dot)
                    .or_else(|| draft_file(&dir))
                    .unwrap_or_else(|| dir.clone())
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (time, dir)
            })
            .collect();
        dirs.sort();
        let now = std::time::SystemTime::now();
        for (time, dir) in dirs {
            // The recovery copy of an untitled text tab wins over the draft file, which a draft
            // that was never given text by the agent does not even have.
            let dot = recovery::find_dot(&dir);
            let file = dot
                .as_ref()
                .map(|(_, file)| file.clone())
                .or_else(|| draft_file(&dir));
            let old = now.duration_since(time).unwrap_or_default() > DRAFT_MAX_AGE;
            let Some(file) = file.filter(|_| !old) else {
                delete_draft(&dir, draft_file(&dir).as_deref(), cx);
                continue;
            };
            let recovered = match &dot {
                Some((dot, _)) => match std::fs::read(dot).map(String::from_utf8) {
                    Ok(Ok(text)) => Some(text),
                    Ok(Err(_)) | Err(_) => {
                        log::warn!("keeping {}: its copy cannot be read as text", dot.display());
                        if !file.exists() {
                            continue;
                        }
                        None
                    }
                },
                None => None,
            };
            let extension = file
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default();
            let taken: Vec<String> = self.tabs.iter().map(|t| t.name()).collect();
            let name = untitled_name(&extension, &taken);
            let save_dir = self.save_panel_dir();
            let initial = recovered.map(String::into_bytes);
            let from_copy = initial.is_some();
            match self.open_draft(&dir, &file, name, save_dir, initial, window, cx) {
                Ok(()) => {
                    if from_copy && let Some(tab) = self.tabs.last_mut() {
                        // Closing it asks, and the note says where the text came from.
                        if let Some(draft) = &mut tab.draft {
                            draft.changed = true;
                        }
                        tab.recovery.recovered = true;
                    }
                    log::info!("reopened the draft {}", dir.display())
                }
                Err(err) => log::warn!("cannot reopen the draft {}: {err:#}", dir.display()),
            }
        }
    }

    /// Something changed in tab `id`: an untitled tab now asks before it closes, and an
    /// extension editor's draft is written to disk a moment later.
    pub(super) fn note_draft_change(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_of(id) else { return };
        let is_extension = matches!(self.tabs[ix].editor, TabEditor::Extension(_));
        let Some(draft) = self.tabs[ix].draft.as_mut() else {
            return;
        };
        draft.changed = true;
        if !is_extension {
            return;
        }
        draft.autosave = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_AFTER).await;
            this.update(cx, |this, cx| {
                let Some(ix) = this.index_of(id) else { return };
                let tab = &this.tabs[ix];
                if let TabEditor::Extension(view) = &tab.editor
                    && view.read(cx).is_dirty()
                    && !tab.chat.read(cx).is_running()
                {
                    this.request_draft_autosave(id, cx);
                }
            })
            .ok();
        }));
    }

    /// Asks the extension editor of tab `id` for its bytes for the draft. Its answer settles no
    /// person's save: those wait for the answer to their own request.
    pub(super) fn request_draft_autosave(&mut self, id: TabId, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        let tab = &mut self.tabs[ix];
        if let TabEditor::Extension(view) = &tab.editor
            && view.read(cx).request_save()
        {
            tab.pending_saves.push_back(None);
        }
    }

    /// The first save of an untitled tab: the Save panel, then [`Self::draft_save_chosen`].
    pub(super) fn save_draft(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        let Some(ix) = self.index_of(id) else {
            return Task::ready(Ok(false));
        };
        let tab = &self.tabs[ix];
        let Some(draft) = &tab.draft else {
            return Task::ready(Ok(false));
        };
        // The agent's turn saves into the draft when it ends; moving it now would lose that.
        if tab.chat.read(cx).is_running() {
            let notice = "Margin saves this file when the agent's turn ends.".to_string();
            tab.chat.update(cx, |chat, cx| chat.push_notice(notice, cx));
            return Task::ready(Ok(false));
        }
        let rx = cx.prompt_for_new_path(&draft.save_dir, Some(&tab.untitled_name));
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await;
            crate::dialogs::log_failure(&result);
            let chosen = match result {
                Ok(Ok(path)) => path,
                _ => None,
            };
            let save = this.update_in(cx, |this, window, cx| {
                this.draft_save_chosen(id, chosen, window, cx)
            })?;
            save.await
        })
    }

    /// The Save panel answered for the untitled tab `id`: `None` when it was cancelled, which
    /// changes nothing. Otherwise the editor's bytes go to the draft, the draft moves to
    /// `chosen`, and the tab, its chat and its history follow. The capture steps call this
    /// directly, since the native panel can't be driven from there.
    pub(super) fn draft_save_chosen(
        &mut self,
        id: TabId,
        chosen: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        let Some(chosen) = chosen else {
            return Task::ready(Ok(false));
        };
        let target = match self.draft_target(id, &chosen) {
            Ok(target) => target,
            Err(err) => {
                let message = format!("Margin can't save {}.", file_name(&chosen));
                let detail = format!("{err:#}");
                drop(crate::alert::prompt(
                    window,
                    PromptLevel::Warning,
                    &message,
                    Some(&detail),
                    &["OK"],
                    cx,
                ));
                return Task::ready(Ok(false));
            }
        };
        let flushed = self.flush_draft(id, cx);
        cx.spawn_in(window, async move |this, cx| {
            let flushed = flushed.await;
            this.update_in(cx, |this, window, cx| {
                let result = flushed
                    .map_err(|_| anyhow::anyhow!("the editor stopped"))
                    .and_then(|r| r)
                    .and_then(|_| this.move_draft(id, &target, false, window, cx));
                match result {
                    Ok(()) => Ok(true),
                    Err(err) => {
                        this.show_save_error(&target, &err, window, cx);
                        Err(err)
                    }
                }
            })?
        })
    }

    /// [`Self::draft_save_chosen`] for the active tab, as if the Save panel answered `chosen`.
    /// For the capture steps and tests.
    pub fn save_active_untitled_to(
        &mut self,
        chosen: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        match self.active.and_then(|ix| self.tabs.get(ix)).map(|t| t.id) {
            Some(id) => self.draft_save_chosen(id, chosen, window, cx),
            None => Task::ready(Ok(false)),
        }
    }

    /// The agent's `save_draft` call for the untitled tab `id`: checks the target, brings an
    /// extension editor's bytes up to date, moves the draft there and answers `request`. The
    /// agent's session and the chat go on in place, so no dialog shows and nothing restarts.
    pub(super) fn agent_save_draft(
        &mut self,
        id: TabId,
        request: SaveRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = match self.agent_draft_target(id, &request.path) {
            Ok(target) => target,
            Err(message) => {
                request.answer(Err(message));
                return;
            }
        };
        if let Some(ix) = self.index_of(id) {
            self.tabs[ix].agent_saving = true;
        }
        let flushed = self.flush_draft(id, cx);
        cx.spawn_in(window, async move |this, cx| {
            let flushed = flushed.await;
            let answered = this.update_in(cx, |this, window, cx| {
                if let Some(ix) = this.index_of(id) {
                    this.tabs[ix].agent_saving = false;
                }
                let result = match flushed {
                    Ok(Ok(_)) => this.agent_move_draft(id, &target, window, cx),
                    Ok(Err(err)) => Err(format!("{err:#}")),
                    Err(_) => Err("The editor stopped before it could save.".to_string()),
                };
                request.answer(result);
            });
            if answered.is_err() {
                request.answer(Err("Margin closed this tab.".into()));
            }
        })
        .detach();
    }

    /// The target of the agent's save, or the reason it can't go there.
    fn agent_draft_target(
        &self,
        id: TabId,
        requested: &str,
    ) -> std::result::Result<PathBuf, String> {
        let ix = self
            .index_of(id)
            .ok_or_else(|| "Margin closed this tab.".to_string())?;
        let tab = &self.tabs[ix];
        let Some(draft) = &tab.draft else {
            return Err(match &tab.path {
                Some(path) => margin_agent::draft::already_saved(path),
                None => "This tab is not an untitled draft.".into(),
            });
        };
        let extension = draft
            .file
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let target = agent_target(requested, &extension, home.as_deref())?;
        if target.symlink_metadata().is_ok() {
            return Err(format!(
                "{} already exists. Nothing was saved. Choose another name or folder.",
                target.display()
            ));
        }
        let support = margin_agent::policy::canonical(&self.support_dir);
        if margin_agent::policy::canonical(&target).starts_with(&support) {
            return Err(
                "That folder belongs to Margin. Choose a folder of the person's, such as \
                        one in their Documents."
                    .into(),
            );
        }
        if self
            .tab_for_path(&target)
            .is_some_and(|other| self.tabs[other].id != id)
        {
            return Err(format!(
                "{} is open in another tab. Close that tab, or save under another name.",
                target.display()
            ));
        }
        Ok(target)
    }

    /// Moves the draft after the checks, creating the folders. The chat is running, so it moves
    /// itself; the tab only follows.
    fn agent_move_draft(
        &mut self,
        id: TabId,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::result::Result<PathBuf, String> {
        // The state may have changed while the editor encoded its bytes.
        let target = self.agent_draft_target(id, &target.to_string_lossy())?;
        // The top folder this save creates, so a failed save can take it back.
        let created = target
            .ancestors()
            .skip(1)
            .take_while(|dir| !dir.exists())
            .last()
            .map(Path::to_path_buf);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("Margin can't create {}: {err}", parent.display()))?;
        }
        if let Err(err) = self.move_draft(id, &target, true, window, cx) {
            if let Some(dir) = created {
                let _ = std::fs::remove_dir_all(dir);
            }
            return Err(format!(
                "Margin couldn't save {}: {err:#}",
                target.display()
            ));
        }
        Ok(target)
    }

    /// The agent's turn ended: the folder of a draft it saved goes now.
    pub(super) fn delete_leftover_draft(&mut self, id: TabId) {
        let Some(ix) = self.index_of(id) else { return };
        if let Some(dir) = self.tabs[ix].leftover_draft.take()
            && let Err(err) = std::fs::remove_dir_all(&dir)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("cannot delete the draft {}: {err}", dir.display());
        }
    }

    /// Whether the tab at `ix` is untitled: it has a draft and no place of its own yet.
    pub fn tab_untitled(&self, ix: usize) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|t| t.draft.is_some() || t.path.is_none())
    }

    /// The draft folder of the tab at `ix`, for tests and captures.
    pub fn tab_draft_dir(&self, ix: usize) -> Option<PathBuf> {
        Some(self.tabs.get(ix)?.draft.as_ref()?.dir.clone())
    }

    /// Where the untitled tab `id` goes for the name chosen in the Save panel.
    fn draft_target(&self, id: TabId, chosen: &Path) -> Result<PathBuf> {
        let ix = self.index_of(id).context("the tab is gone")?;
        let draft = self.tabs[ix].draft.as_ref().context("the tab is saved")?;
        let extension = draft
            .file
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (target, added) = with_type_extension(&absolute(chosen)?, &extension);
        if added && target.exists() {
            anyhow::bail!(
                "{} already exists. Choose another name.",
                file_name(&target)
            );
        }
        if self
            .tab_for_path(&target)
            .is_some_and(|other| self.tabs[other].id != id)
        {
            anyhow::bail!(
                "{} is open in another tab. Close that tab first, or save under another name.",
                file_name(&target)
            );
        }
        Ok(target)
    }

    /// Brings an extension editor's draft up to date: asks the editor for its bytes, which
    /// `write_extension_save` writes to the draft. Resolves at once for a text tab, which keeps
    /// its text in memory, and for an editor that is not running, whose draft holds its last
    /// bytes already.
    fn flush_draft(
        &mut self,
        id: TabId,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Result<bool>> {
        let (tx, rx) = oneshot::channel();
        let Some(ix) = self.index_of(id) else {
            let _ = tx.send(Ok(false));
            return rx;
        };
        let tab = &mut self.tabs[ix];
        if let Some(draft) = &mut tab.draft {
            draft.autosave = None;
        }
        match &tab.editor {
            TabEditor::Extension(view) if view.read(cx).request_save() => {
                tab.pending_saves.push_back(Some(tx));
            }
            _ => {
                let _ = tx.send(Ok(true));
            }
        }
        rx
    }

    /// Moves the untitled tab `id`'s draft to `target`, with its chat and history, and makes the
    /// tab a tab of that file.
    ///
    /// `live_chat` is set when the agent saves during its turn. Its chat moves its own data and
    /// keeps running, so this leaves the chat alone, and the draft folder stays until the turn
    /// ends.
    fn move_draft(
        &mut self,
        id: TabId,
        target: &Path,
        live_chat: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let ix = self.index_of(id).context("the tab is gone")?;
        let draft = self.tabs[ix].draft.as_ref().context("the tab is saved")?;
        let (dir, file) = (draft.dir.clone(), draft.file.clone());
        match &self.tabs[ix].editor {
            TabEditor::Text(editor) => {
                let editor = editor.clone();
                self.write_tab(id, &editor, target, cx)?;
            }
            _ => move_file(&file, target)
                .with_context(|| format!("moving the draft to {}", target.display()))?,
        }
        // While the draft folder still exists, so its paths come out canonical as the chat's.
        let hub = AgentHub::global(cx).filter(|_| !live_chat);
        if let Some(hub) = hub {
            let data = hub.data().clone();
            match margin_agent::chat_store::move_chat(&data, &file, target) {
                // `move_chat` leaves the record it copied; a draft keeps nothing.
                Ok(()) => {
                    let draft = margin_agent::policy::canonical(&file);
                    let _ = margin_agent::chat_store::ChatStore::new(&data).remove(&draft);
                }
                Err(err) => log::warn!("cannot move the chat to {}: {err:#}", target.display()),
            }
            if let Err(err) = margin_agent::history::move_history(&data, &file, target) {
                log::warn!("cannot move the history to {}: {err:#}", target.display());
            }
            let from = margin_agent::chat_store::attachments_dir(
                &data,
                &margin_agent::policy::canonical(&file),
            );
            if from.exists() {
                let to = margin_agent::chat_store::attachments_dir(
                    &data,
                    &margin_agent::policy::canonical(target),
                );
                let _ = std::fs::rename(from, to);
            }
        }
        self.tabs[ix].draft = None;
        self.tabs[ix].chat.read(cx).set_untitled(false);
        // The draft folder goes below, with its copy; no copy of the saved file is wanted.
        self.clear_recovery(id);
        self.watcher.unwatch(&file);
        if live_chat {
            self.follow_agent_save(id, target, cx);
            self.tabs[ix].leftover_draft = Some(dir.clone());
        } else {
            self.set_tab_path(id, target.to_path_buf(), window, cx);
        }
        let tab = &mut self.tabs[ix];
        tab.disk_stamp = super::DiskStamp::of(target);
        tab.disk_changed = false;
        if let TabEditor::Extension(view) = tab.editor.clone() {
            tab.set_known(super::read_known(view.read(cx).editor(), target));
            let path = target.to_path_buf();
            view.update(cx, |view, _| view.set_path(path));
        }
        self.note_recent(target);
        self.save_session();
        if !live_chat && let Err(err) = std::fs::remove_dir_all(&dir) {
            log::warn!("cannot delete the draft {}: {err}", dir.display());
        }
        cx.notify();
        Ok(())
    }

    /// The tab follows the file the agent saved the draft at. The chat moved itself, so only its
    /// panel learns the new path, and the turn goes on.
    fn follow_agent_save(&mut self, id: TabId, target: &Path, cx: &mut Context<Self>) {
        let Some(path) = self.point_tab_at(id, target.to_path_buf(), cx) else {
            return;
        };
        let Some(ix) = self.index_of(id) else { return };
        let name = file_name(&path);
        self.tabs[ix].chat.update(cx, |chat, cx| {
            chat.set_file_name(name, cx);
            chat.adopt_path(path.clone());
        });
    }

    /// The untitled tab closed without saving: its draft goes, with its chat and history.
    pub(super) fn discard_draft(&self, draft: &Draft, cx: &App) {
        delete_draft(&draft.dir, Some(&draft.file), cx);
    }

    /// Margin quits after the person chose what to save: the drafts still open go.
    pub(super) fn discard_drafts(&mut self, cx: &mut Context<Self>) {
        for tab in &mut self.tabs {
            if let Some(draft) = tab.draft.take() {
                delete_draft(&draft.dir, Some(&draft.file), cx);
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_name_gets_the_types_extension_when_typed_without_it() {
        let ext = |p: &str| with_type_extension(Path::new(p), "docx");
        assert_eq!(ext("/d/notes"), (PathBuf::from("/d/notes.docx"), true));
        assert_eq!(
            ext("/d/notes.docx"),
            (PathBuf::from("/d/notes.docx"), false)
        );
        assert_eq!(
            ext("/d/notes.DOCX"),
            (PathBuf::from("/d/notes.DOCX"), false)
        );
        assert_eq!(ext("/d/plan.v2"), (PathBuf::from("/d/plan.v2.docx"), true));
        assert_eq!(
            with_type_extension(Path::new("/d/README"), ""),
            (PathBuf::from("/d/README"), false)
        );
    }

    #[test]
    fn the_agents_target_is_absolute_and_keeps_the_drafts_type() {
        // A path is absolute with a drive letter on Windows.
        let (d, root, home) = if cfg!(windows) {
            ("C:/d", "C:/", "C:/Users/me")
        } else {
            ("/d", "/", "/Users/me")
        };
        let home_dir = home;
        let home = Some(Path::new(home));
        let p = |rest: &str| format!("{d}{rest}");
        let target = |p: &str| agent_target(p, "md", home);
        assert_eq!(target(&p("/notes.md")), Ok(PathBuf::from(p("/notes.md"))));
        // A missing extension is added, in any case that matches.
        assert_eq!(
            target(&p("/Weekly notes")),
            Ok(PathBuf::from(p("/Weekly notes.md")))
        );
        assert_eq!(target(&p("/NOTES.MD")), Ok(PathBuf::from(p("/NOTES.MD"))));
        assert_eq!(
            target("~/Docs/a"),
            Ok(PathBuf::from(home_dir).join("Docs/a.md"))
        );
        assert_eq!(
            target(&p("/./x/../notes.md")),
            Ok(PathBuf::from(p("/notes.md")))
        );
        // A draft without an extension takes the name as given.
        assert_eq!(
            agent_target(&p("/README"), "", home),
            Ok(PathBuf::from(p("/README")))
        );

        let relative = target("notes/plan.md").unwrap_err();
        assert!(relative.contains("not an absolute path"), "{relative}");
        // `~` needs a home, and a bare relative path is refused, not read from the current folder.
        assert!(agent_target("~/a.md", "md", None).is_err());
        let other = target(&p("/plan.txt")).unwrap_err();
        assert!(other.contains("has to end in .md"), "{other}");
        assert!(other.contains("not .txt"), "{other}");
        assert!(target(&p("/plan.v2")).is_err());
        assert!(target(root).unwrap_err().contains("folder"));
        assert!(target("").is_err());
    }

    #[test]
    fn untitled_names_take_the_first_free_number() {
        assert_eq!(untitled_name("md", &[]), "Untitled.md");
        let taken = ["Untitled.md".to_string(), "Untitled 3.md".to_string()];
        assert_eq!(untitled_name("md", &taken), "Untitled 2.md");
        assert_eq!(untitled_name("docx", &taken), "Untitled.docx");
    }

    #[test]
    fn a_draft_folder_has_a_random_name_and_only_margin_reads_it() {
        let support = tempfile::tempdir().unwrap();
        let a = new_draft_dir(support.path()).unwrap();
        let b = new_draft_dir(support.path()).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(support.path().join(DRAFTS).as_path()));
        assert_eq!(file_name(&a).len(), 24);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = a.metadata().map(|m| m.permissions().mode() & 0o777).ok();
            assert_eq!(mode, Some(0o700));
        }
    }

    #[test]
    fn a_draft_moves_by_rename_or_by_copy_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a");
        std::fs::write(&from, b"x").unwrap();
        let to = dir.path().join("b");
        move_file(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).ok(), Some(b"x".to_vec()));
        // Across volumes, where a rename fails.
        let other = dir.path().join("c");
        copy_and_delete(&to, &other).unwrap();
        assert!(!to.exists());
        assert_eq!(std::fs::read(&other).ok(), Some(b"x".to_vec()));
    }
}
