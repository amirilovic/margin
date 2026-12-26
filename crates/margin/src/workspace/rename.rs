//! Renaming a file from its tab, and following a file that another program renamed or moved.
//!
//! Both halves end in [`MarginWindow::retarget_tab`], which moves everything the tab keeps for
//! the file (chat, history, recent entry, watcher, editor) to the file's new path. Nothing here
//! depends on the system: file identity and the exclusive rename live in `file_identity`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use gpui::{
    AppContext, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    PromptLevel, Styled, Subscription, Task, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};

use super::{DiskStamp, MarginWindow, Tab, TabEditor, TabId, absolute, file_name, read_head};
use crate::agents::AgentHub;
use crate::file_identity;
use crate::session::RecentFile;
use crate::theme::Tokens;

/// How long a file may stay gone before Margin looks for it, so a program that saves through a
/// temporary file has time to finish.
const MISSING_WAIT: Duration = Duration::from_millis(500);

/// A tab name being edited in place.
pub(super) struct Renaming {
    pub(super) tab: TabId,
    pub(super) input: gpui::Entity<InputState>,
    /// An error prompt is open. It takes focus from the field, which must not end the rename.
    prompting: bool,
    _subscription: Subscription,
}

/// The file at `old` under the name the person typed. `Ok(None)` when the name did not change.
/// The error is the reason to show.
pub(super) fn check_new_name(old: &Path, typed: &str) -> Result<Option<PathBuf>, String> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if name.contains(['/', '\\', '\0']) {
        return Err("A name can't contain / or \\.".into());
    }
    if name == "." || name == ".." {
        return Err("A name can't be . or ..".into());
    }
    if old.file_name().is_some_and(|current| current == name) {
        return Ok(None);
    }
    let target = old.with_file_name(name);
    if target.symlink_metadata().is_ok() && !file_identity::same_file(old, &target) {
        return Err(format!("{name} already exists."));
    }
    Ok(Some(target))
}

/// The byte length of the part of `name` before its extension, which is what the field selects.
/// A name without a dot, or whose only dot starts it (`.env`), is selected whole.
pub(super) fn stem_len(name: &str) -> usize {
    match name.rfind('.') {
        Some(0) | None => name.len(),
        Some(dot) => dot,
    }
}

/// Points the recent entry of `old` at `new`, keeping its place in the list and its time. An
/// entry already kept for `new` goes, so the file is listed once.
pub(super) fn rename_recent(recent: &mut Vec<RecentFile>, old: &Path, new: &Path) {
    let Some(at) = recent
        .iter()
        .position(|r| r.path == old || file_identity::same_file(&r.path, old))
    else {
        return;
    };
    recent[at].path = new.to_path_buf();
    let mut index = 0;
    recent.retain(|r| {
        let keep = index == at || r.path != new;
        index += 1;
        keep
    });
}

/// Whether the watcher's `changed` path names the file of a tab at `tab`. A file that is gone
/// cannot be resolved, and the watcher reports the resolved spelling (`/private/var` for
/// `/var`), so the folder and the name are compared separately.
pub(super) fn names_file(tab: &Path, changed: &Path) -> bool {
    if file_identity::same_file(tab, changed) {
        return true;
    }
    match (tab.parent(), changed.parent()) {
        (Some(a), Some(b)) => {
            tab.file_name() == changed.file_name() && file_identity::same_file(a, b)
        }
        _ => false,
    }
}

fn path_is_gone(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

impl MarginWindow {
    // Renaming from the tab

    /// Whether "Rename…" is available for the tab: a saved file whose chat runs no turn.
    pub(super) fn can_rename(&self, ix: usize, cx: &gpui::App) -> bool {
        self.tabs
            .get(ix)
            .is_some_and(|tab| tab.file_path().is_some() && !tab.chat.read(cx).is_running())
    }

    /// Opens the name field in the tab, with the part before the extension selected.
    pub(super) fn start_rename(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        if !self.can_rename(ix, cx) {
            return;
        }
        let name = self.tabs[ix].name();
        let stem = stem_len(&name);
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |state, cx| {
            state.set_value(name, window, cx);
            state.set_selected_range(0..stem, cx);
        });
        let subscription = cx.subscribe_in(
            &input,
            window,
            move |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
                InputEvent::Blur if this.renaming.as_ref().is_some_and(|r| !r.prompting) => {
                    this.cancel_rename(cx)
                }
                _ => {}
            },
        );
        self.renaming = Some(Renaming {
            tab: id,
            input: input.clone(),
            prompting: false,
            _subscription: subscription,
        });
        // The menu that started the rename gives focus back when it closes, so focus afterwards.
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.notify();
    }

    /// For captures: opens the name field in the active tab and, with `name`, types it and
    /// presses Return.
    #[cfg(feature = "capture")]
    pub fn capture_rename(
        &mut self,
        name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.active.and_then(|ix| self.tabs.get(ix)).map(|t| t.id) else {
            return;
        };
        self.start_rename(id, window, cx);
        if let (Some(name), Some(renaming)) = (name, &self.renaming) {
            let input = renaming.input.clone();
            input.update(cx, |state, cx| {
                state.set_value(name.to_string(), window, cx)
            });
            self.commit_rename(window, cx);
        }
    }

    /// Closes the name field and renames nothing.
    pub(super) fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.renaming.take().is_some() {
            cx.notify();
        }
    }

    /// Renames the file to what the field holds. A name that can't be used keeps the field open.
    pub(super) fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = &self.renaming else {
            return;
        };
        let (id, typed) = (renaming.tab, renaming.input.read(cx).value().to_string());
        let task = self.rename_tab(id, &typed, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            // The field closes when the file was renamed or the name did not change.
            let done = matches!(task.await, Ok(true));
            this.update_in(cx, |this, window, cx| {
                if let Some(renaming) = &mut this.renaming {
                    renaming.prompting = false;
                    if done {
                        this.renaming = None;
                    } else {
                        let input = renaming.input.clone();
                        input.update(cx, |state, cx| state.focus(window, cx));
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Renames the file of tab `id` to `typed`, in its own folder. Resolves to `true` when the
    /// name is unchanged or the file was renamed, `false` when nothing was renamed.
    pub(super) fn rename_tab(
        &mut self,
        id: TabId,
        typed: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        let Some(ix) = self.index_of(id) else {
            return Task::ready(Ok(false));
        };
        let Some(old) = self.tabs[ix].file_path().map(Path::to_path_buf) else {
            return Task::ready(Ok(false));
        };
        let new = match check_new_name(&old, typed) {
            Ok(Some(new)) => new,
            Ok(None) => return Task::ready(Ok(true)),
            Err(reason) => {
                self.show_rename_error(&old, &reason, window, cx);
                return Task::ready(Ok(false));
            }
        };
        if self.tabs[ix].chat.read(cx).is_running() {
            self.show_rename_error(&old, "Wait for the agent's turn to end.", window, cx);
            return Task::ready(Ok(false));
        }
        // An editor change reopens the tab from the file, so unsaved edits are saved first.
        if self.needs_reopen(ix, &old, &new, cx) && self.tabs[ix].has_changes(cx) {
            let message = format!("Save the changes to {} before renaming?", file_name(&old));
            let answer = crate::alert::prompt(
                window,
                PromptLevel::Warning,
                &message,
                Some("The file opens in another editor under its new name."),
                &["Save", "Cancel"],
                cx,
            );
            return cx.spawn_in(window, async move |this, cx| {
                if !matches!(answer.await, Ok(0)) {
                    return Ok(false);
                }
                let save =
                    this.update_in(cx, |this, window, cx| this.save_tab(id, false, window, cx))?;
                if !matches!(save.await, Ok(true)) {
                    return Ok(false);
                }
                this.update_in(cx, |this, window, cx| {
                    Ok(this.rename_on_disk(id, &old, new, window, cx))
                })?
            });
        }
        Task::ready(Ok(self.rename_on_disk(id, &old, new, window, cx)))
    }

    /// Renames the file and moves the tab to it. Shows the reason and returns `false` when the
    /// system refuses.
    fn rename_on_disk(
        &mut self,
        id: TabId,
        old: &Path,
        new: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        // The tab's key is read in `retarget_tab`, which runs before anything else could change
        // what `canonical(old)` means (a change of case resolves to the new case afterwards).
        if let Err(err) = file_identity::rename_no_replace(old, &new) {
            self.show_rename_error(old, &err.to_string(), window, cx);
            return false;
        }
        self.retarget_tab(id, new, window, cx);
        true
    }

    fn show_rename_error(
        &mut self,
        old: &Path,
        reason: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = format!("Margin can't rename {}.", file_name(old));
        let answer = crate::alert::prompt(
            window,
            PromptLevel::Warning,
            &message,
            Some(reason),
            &["OK"],
            cx,
        );
        if let Some(renaming) = &mut self.renaming {
            renaming.prompting = true;
        }
        cx.spawn_in(window, async move |this, cx| {
            let _ = answer.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(renaming) = &mut this.renaming {
                    renaming.prompting = false;
                    let input = renaming.input.clone();
                    input.update(cx, |state, cx| state.focus(window, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// The tab shows its name as a field while it is being renamed.
    pub(super) fn render_rename_field(
        &self,
        id: TabId,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let renaming = self.renaming.as_ref().filter(|r| r.tab == id)?;
        Some(
            div()
                .w(px(150.))
                .h(px(22.))
                .flex()
                .items_center()
                .bg(t.bg_editor)
                .border_1()
                .border_color(t.accent)
                .rounded(px(4.))
                .text_size(px(12.5))
                .text_color(t.text)
                // The tab's own click and drag must not start from inside the field.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // The field acts on Escape and Enter itself, so they are taken on the way down,
                // before it replaces the selected name with the key's own text.
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => this.cancel_rename(cx),
                        "enter" => this.commit_rename(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(
                    Input::new(&renaming.input)
                        .appearance(false)
                        .bordered(false),
                )
                .into_any_element(),
        )
    }

    // Moving the tab to a new path

    /// Where chats and history are kept. The agent hub owns it in the app, and it is the support
    /// folder itself, so a window without a hub (in tests) finds the same place.
    fn data_dir(&self, cx: &gpui::App) -> margin_agent::DataDir {
        AgentHub::global(cx).map_or_else(
            || margin_agent::DataDir::new(&self.support_dir),
            |hub| hub.data().clone(),
        )
    }

    /// Whether the file needs another editor under its new name.
    fn needs_reopen(&self, ix: usize, old: &Path, new: &Path, cx: &gpui::App) -> bool {
        let head = read_head(old).or_else(|_| read_head(new)).ok();
        if self.resolve(new, head.as_deref(), cx) != self.resolve(old, head.as_deref(), cx) {
            return true;
        }
        let extension = |p: &Path| {
            p.extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        matches!(self.tabs[ix].editor, TabEditor::Extension(_)) && extension(old) != extension(new)
    }

    /// The file of tab `id` is now at `new_path` on disk: its chat, history, recent entry,
    /// watcher and editor follow. Used by the rename in the tab and by a rename or move done by
    /// another program.
    pub(super) fn retarget_tab(
        &mut self,
        id: TabId,
        new_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_of(id) else { return };
        let Some(old) = self.tabs[ix].path.clone() else {
            return;
        };
        let new_path = absolute(&new_path).unwrap_or(new_path);
        let reopen = self.needs_reopen(ix, &old, &new_path, cx);
        // The key from before the rename. After it, `canonical(old)` may mean the new name.
        let key = self.tabs[ix]
            .key
            .clone()
            .unwrap_or_else(|| margin_agent::policy::canonical(&old));
        let data = self.data_dir(cx);
        let to = margin_agent::policy::canonical(&new_path);
        if let Err(err) = margin_agent::chat_store::move_file_data(&data, &key, &to) {
            log::warn!("cannot move the chat to {}: {err:#}", new_path.display());
        }
        rename_recent(&mut self.recent, &old, &new_path);
        // The chat reloads from the store at the new key, so the data moved first.
        self.set_tab_path(id, new_path.clone(), window, cx);
        let tab = &mut self.tabs[ix];
        match &tab.editor {
            TabEditor::Extension(view) => {
                view.update(cx, |view, _| view.set_path(new_path.clone()));
                if let Some(surface) = &tab.surface {
                    surface
                        .media
                        .update(cx, |media, _| media.set_path(new_path.clone()));
                }
            }
            TabEditor::Preview(preview) => {
                preview.update(cx, |preview, _| preview.set_path(new_path.clone()));
            }
            _ => {}
        }
        tab.disk_stamp = DiskStamp::of(&new_path);
        tab.missing = false;
        tab.missing_check = None;
        // A tab with unsaved edits keeps its editor, which still holds them.
        if reopen && !self.tabs[ix].has_changes(cx) {
            self.reopen_tab(ix, window, cx);
        }
        cx.notify();
    }

    // Following a file that changed place

    /// An event came for the file of tab `ix`. When the file is gone, looks for it again in a
    /// moment and returns `true`. When it is back, drops the message.
    pub(super) fn note_missing(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tab = &self.tabs[ix];
        let Some(path) = tab.file_path() else {
            return false;
        };
        if path_is_gone(path) {
            self.schedule_missing_check(tab.id, window, cx);
            return true;
        }
        let tab = &mut self.tabs[ix];
        tab.missing_check = None;
        if tab.missing {
            tab.missing = false;
            cx.notify();
        }
        false
    }

    /// Looks for the file once the wait is over. A new event replaces the wait.
    fn schedule_missing_check(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        self.tabs[ix].missing_check = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(MISSING_WAIT).await;
            this.update_in(cx, |this, window, cx| this.check_missing(id, window, cx))
                .ok();
        }));
    }

    /// The tabs among `ids` whose file is gone from its path.
    pub(super) fn gone_tabs(&self, ids: &[TabId]) -> Vec<TabId> {
        self.tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .filter(|tab| tab.file_path().is_some_and(path_is_gone))
            .map(|tab| tab.id)
            .collect()
    }

    /// Finds the file of tab `id` where it went, or marks the tab as missing. A file that is
    /// back at its path goes through the usual reload rules.
    pub(super) fn check_missing(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        self.tabs[ix].missing_check = None;
        // The chat saves and checks the disk itself when the turn ends.
        if self.tabs[ix].chat.read(cx).is_running() {
            return;
        }
        let Some(path) = self.tabs[ix].file_path().map(Path::to_path_buf) else {
            return;
        };
        if !path_is_gone(&path) {
            if self.tabs[ix].missing {
                self.tabs[ix].missing = false;
                cx.notify();
            }
            self.on_disk_change(&path, window, cx);
            return;
        }
        let identity = self.tabs[ix].disk_stamp.and_then(|s| s.identity);
        let found = identity.and_then(|identity| {
            let found = file_identity::locate(identity, &path)?;
            let same = file_identity::identity_of_path(&found) == Some(identity);
            let elsewhere = self.tabs.iter().any(|t| {
                t.id != id
                    && t.path
                        .as_deref()
                        .is_some_and(|p| file_identity::same_file(p, &found))
            });
            (same && !file_identity::in_trash(&found) && !elsewhere).then_some(found)
        });
        match found {
            // The file is still in its folder: keep the name of the folder the tab showed, not
            // the one the system answers with (`/private/tmp` for `/tmp`).
            Some(new) => {
                let new = match (path.parent(), new.file_name()) {
                    (Some(folder), Some(name))
                        if new
                            .parent()
                            .is_some_and(|p| file_identity::same_file(p, folder)) =>
                    {
                        folder.join(name)
                    }
                    _ => new,
                };
                self.retarget_tab(id, new, window, cx)
            }
            None => {
                self.tabs[ix].missing = true;
                cx.notify();
            }
        }
    }

    pub(super) fn render_missing_banner(&self, tab: &Tab, t: &Tokens) -> impl IntoElement {
        div()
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
            .child(format!("{} is no longer on disk.", tab.name()))
            .child(
                div()
                    .text_color(t.text_2)
                    .child("Margin keeps its text; saving creates the file again."),
            )
    }

    /// Saves a tab. A file that is gone from disk asks first, because the save creates it again.
    pub(super) fn save_tab(
        &mut self,
        id: TabId,
        save_as: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        let Some(ix) = self.index_of(id) else {
            return Task::ready(Ok(false));
        };
        let tab = &self.tabs[ix];
        if !tab.missing || save_as || tab.draft.is_some() {
            return self.save_tab_now(id, save_as, window, cx);
        }
        let folder = tab
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(crate::agents::display_path)
            .unwrap_or_default();
        let message = format!(
            "{} is no longer on disk. Save it at {folder} again?",
            tab.name()
        );
        let answer = crate::alert::prompt(
            window,
            PromptLevel::Warning,
            &message,
            None,
            &["Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(answer.await, Ok(0)) {
                return Ok(false);
            }
            let save = this.update_in(cx, |this, window, cx| {
                this.save_tab_now(id, false, window, cx)
            })?;
            let saved = save.await?;
            if saved {
                this.update(cx, |this, cx| {
                    if let Some(ix) = this.index_of(id) {
                        this.tabs[ix].missing = false;
                        cx.notify();
                    }
                })
                .ok();
            }
            Ok(saved)
        })
    }
}
