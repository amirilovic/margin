//! The Margin window: tabs in the title bar, the active tab's editor on the
//! left and its chat panel on the right, or the start screen with the recent
//! files when no tab is open.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::oneshot;
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, Entity, ExternalPaths, FocusHandle,
    Focusable, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, PathPromptOptions, Pixels, Point, PromptLevel, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, TextRun,
    Window, actions, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

use crate::agents::AgentHub;
use crate::chat::{ChatPanel, ChatPanelEvent, PanelEditor};
use crate::editors::{
    EditorKind, EditorRegistry, EditorSpec, TextEditor, TextEditorEvent, ViewMode,
};
use crate::extensions::agent::Wake;
use crate::extensions::view::Status;
use crate::extensions::{ExtensionHost, ExtensionView, ExtensionViewEvent};
use crate::file_identity;
use crate::icons;
use crate::preview::MediaView;
use crate::session::{RecentFile, Session};
use crate::settings::ChatSide;
use crate::settings_view::{Section, SettingsDialog, SettingsDialogEvent};
use crate::theme::{self, CHAT_MAX, CHAT_MIN, CHAT_WIDTH, TITLEBAR_HEIGHT, Tokens};
use crate::update::BannerKind;
use crate::watcher::FileWatcher;

#[cfg(target_os = "linux")]
mod applications_menu;
mod command;
mod control;
mod control_app;
mod control_chat;
mod control_document;
mod control_export;
mod control_tools;
mod export;
mod install;
mod new_file;
mod recovery;
mod rename;
mod start;
mod untitled;
pub use new_file::{NewFileType, new_file_types};
pub use untitled::with_type_extension;

/// Width of the fade at an edge of the tabs row that hides tabs.
const TAB_FADE_WIDTH: Pixels = px(24.);

/// Which edges of the tabs row fade, as (left, right), from the scroll offset (zero or negative
/// once scrolled) and the largest scroll distance. A row that fits has no fade.
fn edge_fades(offset_x: Pixels, max_x: Pixels) -> (bool, bool) {
    let scrolled = -offset_x;
    (scrolled > px(0.5), max_x - scrolled > px(0.5))
}

actions!(
    margin,
    [
        OpenFile,
        NewFile,
        NewDefaultFile,
        Save,
        SaveAs,
        CloseTab,
        Quit,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateTab9,
        ToggleHistory,
        RemoveExtension,
        InstallCommand,
        AddToApplicationsMenu,
        ToggleSource,
    ]
);

pub fn bind_keys(cx: &mut App) {
    // The blocks view's own keys.
    crate::editors::blocks::bind_keys(cx);
    cx.bind_keys([
        crate::keys::binding(cx, "secondary-o", OpenFile, None),
        crate::keys::binding(cx, "secondary-.", crate::chat::StopTurn, Some("ChatPanel")),
        crate::keys::binding(cx, "escape", crate::chat::StopTurn, Some("ChatPanel")),
        crate::keys::binding(cx, "secondary-n", NewFile, None),
        crate::keys::binding(cx, "secondary-s", Save, None),
        crate::keys::binding(cx, "secondary-shift-s", SaveAs, None),
        crate::keys::binding(cx, "secondary-w", CloseTab, None),
        crate::keys::binding(cx, "secondary-q", Quit, None),
        crate::keys::binding(cx, "secondary-1", ActivateTab1, None),
        crate::keys::binding(cx, "secondary-2", ActivateTab2, None),
        crate::keys::binding(cx, "secondary-3", ActivateTab3, None),
        crate::keys::binding(cx, "secondary-4", ActivateTab4, None),
        crate::keys::binding(cx, "secondary-5", ActivateTab5, None),
        crate::keys::binding(cx, "secondary-6", ActivateTab6, None),
        crate::keys::binding(cx, "secondary-7", ActivateTab7, None),
        crate::keys::binding(cx, "secondary-8", ActivateTab8, None),
        crate::keys::binding(cx, "secondary-9", ActivateTab9, None),
        crate::keys::binding(cx, "secondary-y", ToggleHistory, None),
        crate::keys::binding(cx, "alt-secondary-u", ToggleSource, None),
        // Find on the start screen focuses the recent files' filter. Editors bind ⌘F in their
        // own contexts, which come first.
        crate::keys::binding(
            cx,
            "secondary-f",
            gpui_component::input::Search,
            Some("Margin"),
        ),
    ]);
    cx.bind_keys(crate::extensions::view::key_bindings());
    cx.bind_keys(crate::preview::key_bindings());
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TabId(u64);

#[derive(Clone)]
enum TabEditor {
    Text(Entity<TextEditor>),
    Extension(Entity<ExtensionView>),
    /// No loaded editor opens the file; the catalog extension with this id does. The tab shows
    /// its install card.
    Install(String),
    /// The built-in image, video or audio preview.
    Preview(Entity<MediaView>),
    Unsupported,
}

/// The Preview of a tab whose extension editor declares one. The tab's [`ExtensionView`] stays
/// idle while the media view shows the file, and starts when the person picks Edit.
struct SurfacePreview {
    media: Entity<MediaView>,
    /// The tab shows the media view. `false` shows the editor.
    showing: bool,
}

struct Tab {
    id: TabId,
    /// `None` until an untitled file is saved.
    path: Option<PathBuf>,
    /// Name shown for an untitled file.
    untitled_name: String,
    /// An untitled tab's draft. An editor that reads from disk has `path` set to the draft's
    /// file, but the tab shows and saves as untitled.
    draft: Option<untitled::Draft>,
    editor: TabEditor,
    /// For an extension tab whose file has a Preview, the media view and which one shows.
    surface: Option<SurfacePreview>,
    /// For a text tab, the extension editor that claimed the file when it holds export formats
    /// and an exporter module.
    exporter: Option<std::sync::Arc<crate::extensions::manifest::FileEditor>>,
    /// The id of the editor the registry picked, as `margin list` reports it.
    editor_id: SharedString,
    chat: Entity<ChatPanel>,
    /// The file changed on disk while the tab had unsaved edits.
    disk_changed: bool,
    /// Modification time, size and identity when Margin last read or wrote the file.
    disk_stamp: Option<DiskStamp>,
    /// The canonical path the tab's chat and history are stored under. `None` for an untitled
    /// tab.
    key: Option<PathBuf>,
    /// The file is gone from disk and the tab keeps its text.
    missing: bool,
    /// Waits for a program that renames the file in two steps to finish, then looks again.
    missing_check: Option<Task<()>>,
    /// An extension tab's file as Margin last read or wrote it, to tell its own saves from
    /// changes by others.
    known_bytes: Option<Vec<u8>>,
    /// Saves Margin asked an extension editor for, oldest first, which the editor answers in
    /// order: a person's save with its waiter, or `None` for a draft's autosave. Only a save's
    /// own answer settles it, so it holds the bytes as of the moment it was asked for.
    pending_saves: VecDeque<Option<oneshot::Sender<Result<bool>>>>,
    /// The agent is saving this untitled tab: an extension editor's answer is written even
    /// though a turn is running.
    agent_saving: bool,
    /// The folder of a draft the agent saved. It goes when the agent's turn ends, so the agent's
    /// shell never sits in a folder that is gone.
    leftover_draft: Option<PathBuf>,
    /// The tab's recovery copy of unsaved changes, and the note that says it was recovered.
    recovery: recovery::TabRecovery,
    _subscription: Option<Subscription>,
    _chat_subscription: Subscription,
}

impl Tab {
    fn name(&self) -> String {
        match self.file_path() {
            Some(path) => file_name(path),
            None => self.untitled_name.clone(),
        }
    }

    /// The person's file: `None` for an untitled tab, even when its editor reads a draft.
    fn file_path(&self) -> Option<&Path> {
        self.path.as_deref().filter(|_| self.draft.is_none())
    }

    fn draft_dir(&self) -> Option<&Path> {
        self.draft.as_ref().map(|d| d.dir.as_path())
    }

    /// Whether the tab shows the dirty mark: it has unsaved changes, or it is untitled.
    fn is_dirty(&self, cx: &App) -> bool {
        self.draft.is_some() || self.has_changes(cx)
    }

    /// Whether closing the tab would lose something, so it asks first.
    fn has_changes(&self, cx: &App) -> bool {
        if self.draft.as_ref().is_some_and(|d| d.changed) {
            return true;
        }
        match &self.editor {
            TabEditor::Text(editor) => editor.read(cx).is_dirty(),
            // Recovered bytes make the tab dirty although the editor starts clean.
            TabEditor::Extension(view) => view.read(cx).is_dirty() || self.recovery.ext_dirty,
            TabEditor::Preview(_) | TabEditor::Install(_) | TabEditor::Unsupported => false,
        }
    }

    /// The tab shows its Preview, not its extension editor.
    fn in_preview(&self) -> bool {
        self.surface.as_ref().is_some_and(|s| s.showing)
    }

    fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        if let Some(surface) = self.surface.as_ref().filter(|s| s.showing) {
            return Some(surface.media.focus_handle(cx));
        }
        match &self.editor {
            TabEditor::Text(editor) => Some(editor.focus_handle(cx)),
            TabEditor::Extension(view) => Some(view.focus_handle(cx)),
            TabEditor::Preview(preview) => Some(preview.focus_handle(cx)),
            TabEditor::Install(_) | TabEditor::Unsupported => None,
        }
    }
}

/// The buttons of the tab-bar switch, as (element id, the mode it shows). A page whose editor
/// has a preview gets Preview, Edit and Source. Any other tab with a rendered mode gets Rendered
/// and Source.
fn view_switch_buttons(has_preview: bool) -> &'static [(&'static str, ViewMode)] {
    if has_preview {
        &[
            ("view-preview", ViewMode::Preview),
            ("view-edit", ViewMode::Rendered),
            ("view-source", ViewMode::Source),
        ]
    } else {
        &[
            ("view-rendered", ViewMode::Rendered),
            ("view-source", ViewMode::Source),
        ]
    }
}

/// The buttons for a tab whose extension editor has a Preview: Preview and Edit, with no Source.
fn surface_switch_buttons() -> &'static [(&'static str, ViewMode)] {
    &view_switch_buttons(true)[..2]
}

/// The mode a tab opens in. A file the person left as source opens as source, one left in
/// Preview opens in Preview (a tab without a preview ignores that). Any other file, new or
/// not, opens rendered, which is Edit for a page with a preview.
fn opening_mode(
    path: Option<&Path>,
    source_view: &[PathBuf],
    preview_view: &[PathBuf],
) -> ViewMode {
    let listed = |list: &[PathBuf]| path.is_some_and(|p| list.iter().any(|s| s == p));
    if listed(source_view) {
        ViewMode::Source
    } else if listed(preview_view) {
        ViewMode::Preview
    } else {
        ViewMode::Rendered
    }
}

/// Records `mode` for `path`, which is in at most one of the two lists.
fn remember_view(
    source_view: &mut Vec<PathBuf>,
    preview_view: &mut Vec<PathBuf>,
    path: &Path,
    mode: ViewMode,
) {
    source_view.retain(|p| p != path);
    preview_view.retain(|p| p != path);
    match mode {
        ViewMode::Source => source_view.push(path.to_path_buf()),
        ViewMode::Preview => preview_view.push(path.to_path_buf()),
        ViewMode::Rendered => {}
    }
}

/// The mode the Show Source command goes to: Source from a page mode, and from Source back to
/// the page mode the tab came from (`last_page_mode`), or Rendered when it has none.
fn next_after_toggle(current: ViewMode, last_page_mode: ViewMode) -> ViewMode {
    match current {
        ViewMode::Rendered | ViewMode::Preview => ViewMode::Source,
        ViewMode::Source if last_page_mode.shows_page() => last_page_mode,
        ViewMode::Source => ViewMode::Rendered,
    }
}

/// An extension tab's file as the core keeps it to tell its own saves from changes by others.
/// `None` for a file the editor opens by path: the core never reads it (a video), and tells a
/// change by its [`DiskStamp`].
fn read_known(editor: &crate::extensions::manifest::FileEditor, path: &Path) -> Option<Vec<u8>> {
    if editor.opens_by_path(path) {
        None
    } else {
        std::fs::read(path).ok()
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// The payload while a tab is dragged in the title bar.
#[derive(Clone)]
struct DraggedTab {
    id: TabId,
    name: SharedString,
    badge_letter: SharedString,
    badge_color: gpui::Hsla,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        div()
            .h(px(30.))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(7.))
            .bg(t.bg_editor)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(6.))
            .text_size(px(12.5))
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .child(badge(self.badge_letter.clone(), self.badge_color))
            .child(self.name.clone())
    }
}

pub struct MarginWindow {
    registry: EditorRegistry,
    tabs: Vec<Tab>,
    active: Option<usize>,
    next_id: u64,
    chat_width: f32,
    resizing_chat: bool,
    moving_window: bool,
    /// Scroll state of the tabs row, which also scrolls the active tab into view.
    tabs_scroll: ScrollHandle,
    /// Presentation mode: the tab whose editor presents, whether Margin put the window into full
    /// screen for it (and so takes it out again), and whether the window has been seen full
    /// screen since.
    presenting: Option<Presenting>,
    present_screen: PresentScreen,
    focus: FocusHandle,
    /// The "+" menu of file types, while it is open.
    new_file_menu: Option<new_file::NewFileMenu>,
    new_file_focus: FocusHandle,
    /// Where the press that last closed the "+" menu from outside it was, so the same press on
    /// the "+" button does not open it again.
    new_file_closed_at: Option<Point<Pixels>>,
    /// The window frame's system-specific parts: the app menu button on Windows.
    chrome: crate::chrome::Chrome,
    watcher: FileWatcher,
    support_dir: PathBuf,
    /// Set while restoring, so the half-built session is not written.
    restoring: bool,
    /// Set once the test action of an update has been started.
    #[cfg(feature = "update-test-key")]
    update_test_done: bool,
    /// The person chose how to handle unsaved tabs before quitting.
    quit_confirmed: bool,
    /// Which recovery copies may still land.
    recovery_gate: recovery::Gate,
    /// The bytes the next extension tab opens instead of its file's: recovered changes.
    restore_bytes: Option<Vec<u8>>,
    /// The [`ExtensionHost::generation`] the tabs and the registry were last brought up to.
    extensions_seen: u64,
    /// The extension being installed for the "+" menu, by name, while it installs.
    installing_for_new_file: Option<String>,
    /// Files opened lately, most recent first, for the start screen and File › Open Recent.
    recent: Vec<RecentFile>,
    /// The start screen's filter, type chip and highlighted row.
    start: start::StartScreen,
    /// Files with a rendered mode that are shown as source, remembered between openings.
    source_view: Vec<PathBuf>,
    /// Files whose page is shown as Preview, remembered between openings.
    preview_view: Vec<PathBuf>,
    /// View › Hide Chat.
    chat_hidden: bool,
    /// What the menu bar shows now, so it is set again only when that changes.
    menu_state: Option<crate::menus::MenuState>,
    /// The tabs whose export is running, from the Save panel to the written file.
    exporting: Vec<TabId>,
    /// Margin › Settings…, while it is open.
    settings_dialog: Option<Entity<SettingsDialog>>,
    /// The Set up Pi dialog, above everything, Settings included.
    pi_dialog: Option<Entity<crate::pi_dialog::PiDialog>>,
    _pi_dialog_events: Option<Subscription>,
    /// The tab name being edited in place, while a rename is open.
    renaming: Option<rename::Renaming>,
    _settings_dialog_events: Option<Subscription>,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The least width an inactive tab shrinks to when the row is full.
const TAB_MIN_WIDTH: Pixels = px(120.);
/// The widest a tab's name gets before it is cut in the middle.
const TAB_NAME_MAX_WIDTH: Pixels = px(200.);

/// The width of a tab's name at weight 500 and 12.5 px, up to 200 px.
fn tab_name_width(name: &SharedString, t: &Tokens, window: &Window) -> Pixels {
    let mut font = window.text_style().font();
    font.family = t.ui_font.clone();
    font.weight = FontWeight::MEDIUM;
    let run = TextRun {
        len: name.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(name.clone(), px(12.5), &[run], None);
    // One extra pixel, so rounding in the layout never cuts a name that fits.
    (line.width.ceil() + px(1.)).min(TAB_NAME_MAX_WIDTH)
}

impl MarginWindow {
    pub fn new(
        support_dir: PathBuf,
        initial_paths: Vec<PathBuf>,
        open_requests: UnboundedReceiver<Vec<PathBuf>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (watcher, mut changes) = FileWatcher::new();
        let session = Session::load(&support_dir);
        let mut this = Self {
            registry: EditorRegistry::empty().with_extensions(&ExtensionHost::editors(cx)),
            tabs: Vec::new(),
            active: None,
            next_id: 0,
            chat_width: session
                .chat_width
                .unwrap_or(CHAT_WIDTH)
                .clamp(CHAT_MIN, CHAT_MAX),
            resizing_chat: false,
            moving_window: false,
            tabs_scroll: ScrollHandle::new(),
            presenting: None,
            present_screen: PresentScreen::default(),
            focus: cx.focus_handle(),
            new_file_menu: None,
            new_file_focus: cx.focus_handle(),
            new_file_closed_at: None,
            chrome: crate::chrome::Chrome::new(cx),
            watcher,
            support_dir,
            restoring: true,
            #[cfg(feature = "update-test-key")]
            update_test_done: false,
            quit_confirmed: false,
            recovery_gate: recovery::Gate::default(),
            restore_bytes: None,
            extensions_seen: ExtensionHost::generation(cx),
            installing_for_new_file: None,
            recent: session.recent.clone(),
            start: start::StartScreen::new(window, cx),
            source_view: session.source_view.clone(),
            preview_view: session.preview_view.clone(),
            chat_hidden: false,
            menu_state: None,
            exporting: Vec::new(),
            settings_dialog: None,
            pi_dialog: None,
            _pi_dialog_events: None,
            renaming: None,
            _settings_dialog_events: None,
            _tasks: Vec::new(),
            _subscriptions: Vec::new(),
        };

        // The session's tabs come back with the changes Margin kept for them, and the untitled
        // tabs in their places. A file that is gone is skipped, so the saved active index is
        // mapped to the tab it ended up in.
        let restored_active = this.restore_tabs(&session, window, cx);
        if let Some(active) = restored_active {
            this.activate(active, window, cx);
        }
        this.restoring = false;
        this.open_paths(initial_paths, window, cx);
        if this.tabs.is_empty() {
            this.focus.focus(window, cx);
        }
        this.offer_pi_setup(window, cx);
        this.save_session();

        let watch_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(path) = changes.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    this.on_disk_change(&path, window, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut open_requests = open_requests;
        let open_task = cx.spawn_in(window, async move |this, cx| {
            while let Some(paths) = open_requests.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    this.open_paths(paths, window, cx);
                    window.activate_window();
                    cx.activate(true);
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        this._tasks = vec![watch_task, open_task];
        this._subscriptions
            .push(cx.observe_window_activation(window, |this, window, cx| {
                // FSEvents can miss changes, so check the files again when
                // the person comes back from another app.
                if window.is_window_active() {
                    let all: Vec<TabId> = this.tabs.iter().map(|t| t.id).collect();
                    this.check_disk_stamps(&all, window, cx);
                }
            }));
        this._subscriptions
            .push(
                cx.observe_global_in::<ExtensionHost>(window, |this, window, cx| {
                    this.extensions_changed(window, cx);
                }),
            );
        this._subscriptions
            .push(cx.observe_window_bounds(window, |this, window, cx| {
                this.check_presenting_fullscreen(window, cx);
            }));
        this._subscriptions
            .push(cx.observe_global::<crate::zoom::Zoom>(|_, cx| cx.notify()));
        this._subscriptions
            .push(
                cx.observe_global_in::<crate::update::Updates>(window, |this, window, cx| {
                    #[cfg(feature = "update-test-key")]
                    this.update_test_action(window, cx);
                    #[cfg(not(feature = "update-test-key"))]
                    let _ = (this, window);
                    cx.notify();
                }),
            );
        this._subscriptions
            .push(cx.observe_window_appearance(window, |_, window, cx| {
                theme::apply_for_window(window.appearance(), cx);
            }));
        // Settings changed in the dialog or in settings.json: theme, accent and text size apply
        // to every view, and the chat moves to its side.
        this._subscriptions
            .push(cx.observe_global_in::<crate::settings::SettingsStore>(
                window,
                |_, window, cx| {
                    theme::apply_for_window(window.appearance(), cx);
                    cx.notify();
                },
            ));
        // macOS has no notification GPUI passes on for the accent colour: read it again when the
        // person comes back from System Settings.
        this._subscriptions
            .push(cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active()
                    && crate::settings::get(cx).accent == crate::settings::AccentChoice::System
                {
                    theme::apply_for_window(window.appearance(), cx);
                }
            }));
        let view = cx.entity().downgrade();
        cx.set_global(QuitTarget {
            view,
            window: window.window_handle(),
        });
        this._subscriptions
            .push(cx.on_app_quit(|this: &mut Self, cx| {
                // A quit that did not ask (the Dock, logout) keeps what is unsaved.
                if !this.quit_confirmed {
                    this.flush_recovery(cx);
                }
                async {}
            }));
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.quit(window, cx)).ok();
            false
        });
        this
    }

    /// Opens Settings at `section`, or switches the open dialog to it.
    pub fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = &self.settings_dialog {
            dialog.update(cx, |dialog, cx| dialog.set_section(section, cx));
            dialog.read(cx).focus_handle(cx).focus(window, cx);
            return;
        }
        let dialog = cx.new(|cx| SettingsDialog::new(section, cx));
        self._settings_dialog_events = Some(cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &SettingsDialogEvent, window, cx| match event {
                SettingsDialogEvent::Close => this.close_settings(window, cx),
                SettingsDialogEvent::RemoveExtension { id, confirmed } => {
                    this.remove_extension_from_settings(id, *confirmed, window, cx)
                }
            },
        ));
        dialog.read(cx).focus_handle(cx).focus(window, cx);
        self.settings_dialog = Some(dialog);
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_dialog = None;
        self._settings_dialog_events = None;
        // Focus goes back to the tab's editor.
        match self.active.and_then(|ix| self.tabs.get(ix)) {
            Some(tab) => match tab.focus_handle(cx) {
                Some(focus) => focus.focus(window, cx),
                None => self.focus.focus(window, cx),
            },
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    pub fn settings_dialog(&self) -> Option<Entity<SettingsDialog>> {
        self.settings_dialog.clone()
    }

    /// Opens the Set up Pi dialog at the step Pi's setup is in. It does nothing when the dialog
    /// is open or Margin has no Pi setup service.
    pub fn open_pi_setup(
        &mut self,
        origin: crate::pi_dialog::Origin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pi_dialog.is_some() {
            return;
        }
        let Some(setup) = crate::pi_setup::PiSetup::global(cx) else {
            return;
        };
        let dialog = cx.new(|cx| crate::pi_dialog::PiDialog::new(setup, origin, window, cx));
        self._pi_dialog_events = Some(cx.subscribe_in(
            &dialog,
            window,
            |this, _, event: &crate::pi_dialog::PiDialogEvent, window, cx| match event {
                crate::pi_dialog::PiDialogEvent::Close => this.close_pi_setup(window, cx),
            },
        ));
        dialog.read(cx).focus_handle(cx).focus(window, cx);
        self.pi_dialog = Some(dialog);
        cx.notify();
    }

    /// Closes the Set up Pi dialog and puts focus back where it was opened.
    pub fn close_pi_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.pi_dialog.take() else {
            return;
        };
        self._pi_dialog_events = None;
        let origin = dialog.read(cx).origin();
        match (&self.settings_dialog, origin) {
            (Some(settings), crate::pi_dialog::Origin::Settings) => {
                settings.read(cx).focus_handle(cx).focus(window, cx)
            }
            _ => match self.active.and_then(|ix| self.tabs.get(ix)) {
                Some(tab) => match tab.focus_handle(cx) {
                    Some(focus) => focus.focus(window, cx),
                    None => self.focus.focus(window, cx),
                },
                None => self.focus.focus(window, cx),
            },
        }
        cx.notify();
    }

    pub fn pi_dialog(&self) -> Option<Entity<crate::pi_dialog::PiDialog>> {
        self.pi_dialog.clone()
    }

    /// At launch with the start screen: offers Pi once, when no agent can be used.
    fn offer_pi_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty()
            || self.pi_dialog.is_some()
            || crate::pi_setup::PiSetup::global(cx).is_none()
        {
            return;
        }
        let s = crate::settings::get(cx);
        let none_usable = AgentHub::global(cx).is_some_and(|hub| hub.default_agent(&s).is_none());
        if !none_usable || s.pi_setup_offered {
            return;
        }
        crate::settings::update(cx, |s| s.pi_setup_offered = true);
        self.open_pi_setup(crate::pi_dialog::Origin::FirstLaunch, window, cx);
    }

    /// The active tab's text editor, when it has one. T3a and T3b reach the
    /// document through this and the [`crate::editors::TextDocument`] seam.
    pub fn active_text_editor(&self) -> Option<Entity<TextEditor>> {
        let tab = self.tabs.get(self.active?)?;
        match &tab.editor {
            TabEditor::Text(editor) => Some(editor.clone()),
            _ => None,
        }
    }

    /// The text editor of the tab showing `path`, active or not.
    pub fn text_editor_for_path(&self, path: &Path) -> Option<Entity<TextEditor>> {
        let ix = self.tab_for_path(path)?;
        match &self.tabs[ix].editor {
            TabEditor::Text(editor) => Some(editor.clone()),
            _ => None,
        }
    }

    /// The media view of the tab at `ix`, for tests and captures.
    pub fn preview_at(&self, ix: usize) -> Option<Entity<MediaView>> {
        let tab = self.tabs.get(ix)?;
        match &tab.editor {
            TabEditor::Preview(preview) => Some(preview.clone()),
            _ => tab.surface.as_ref().map(|s| s.media.clone()),
        }
    }

    /// Whether the tab at `ix` shows the Preview of its extension editor.
    pub fn is_previewing(&self, ix: usize) -> bool {
        self.tabs.get(ix).is_some_and(Tab::in_preview)
    }

    /// [`Self::show_surface_preview`] for the active tab.
    pub fn show_active_surface_preview(
        &mut self,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.active {
            self.set_surface_preview(ix, preview, window, cx);
        }
    }

    /// Picks Preview (`true`) or Edit for the tab at `ix`, as the tab bar's switch does.
    pub fn show_surface_preview(
        &mut self,
        ix: usize,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_surface_preview(ix, preview, window, cx);
    }

    /// The extension view of the tab at `ix`, for tests and captures.
    pub fn extension_view_at(&self, ix: usize) -> Option<Entity<ExtensionView>> {
        match &self.tabs.get(ix)?.editor {
            TabEditor::Extension(view) => Some(view.clone()),
            _ => None,
        }
    }

    /// The active tab's extension view, if it has one.
    pub fn active_extension_view(&self) -> Option<Entity<ExtensionView>> {
        self.extension_view_at(self.active?)
    }

    /// Index of the active tab.
    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    /// The path of the tab at `ix`.
    pub fn tab_path(&self, ix: usize) -> Option<PathBuf> {
        self.tabs.get(ix)?.path.clone()
    }

    /// What the tab at `ix` shows: `text`, `extension`, `preview <image|video|audio>`,
    /// `install <id>` or `none`. For captures.
    pub fn tab_editor_kind(&self, ix: usize, cx: &App) -> Option<String> {
        Some(match &self.tabs.get(ix)?.editor {
            TabEditor::Text(_) => "text".into(),
            TabEditor::Extension(_) if self.tabs[ix].in_preview() => "extension preview".into(),
            TabEditor::Extension(_) => "extension".into(),
            TabEditor::Preview(preview) => format!("preview {}", preview.read(cx).kind().label()),
            TabEditor::Install(id) => format!("install {id}"),
            TabEditor::Unsupported => "none".into(),
        })
    }

    /// How many tabs are open.
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// The name the tab at `ix` shows.
    pub fn tab_name(&self, ix: usize) -> Option<String> {
        self.tabs.get(ix).map(Tab::name)
    }

    /// Whether the tab at `ix` has unsaved changes.
    pub fn tab_dirty(&self, ix: usize, cx: &App) -> bool {
        self.tabs.get(ix).is_some_and(|tab| tab.is_dirty(cx))
    }

    /// Moves the tab at `ix` to `path` the way a file saved under another name moves, so tests
    /// can check where its chats go.
    #[cfg(test)]
    pub(crate) fn move_tab_file_at(
        &mut self,
        ix: usize,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.tabs[ix].id;
        self.move_tab_file(id, path, window, cx);
    }

    fn tab_for_path(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|tab| {
            tab.path
                .as_deref()
                .is_some_and(|open| file_identity::same_file(open, path))
        })
    }

    // Opening

    fn open_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for path in paths {
            if let Err(err) = self.open_path(&path, window, cx) {
                log::warn!("cannot open {}: {err:#}", path.display());
                let message = format!("Margin can't open {}.", file_name(&path));
                let detail = format!("{err:#}");
                drop(crate::alert::prompt(
                    window,
                    PromptLevel::Warning,
                    &message,
                    Some(&detail),
                    &["OK"],
                    cx,
                ));
            }
        }
    }

    /// Opens `path` in a new tab, or focuses its tab when it is already open.
    /// A path that does not exist yet opens as an empty file there.
    pub fn open_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let path = absolute(path)?;
        if path.is_dir() {
            anyhow::bail!("{} is a folder; Margin opens files", path.display());
        }
        if let Some(ix) = self.tab_for_path(&path) {
            self.activate(ix, window, cx);
            return Ok(());
        }
        let (spec, text) = self.editor_for(&path, cx)?;
        self.watcher.watch(&path);
        self.note_recent(&path);
        self.push_tab(Some(path), String::new(), spec, text, window, cx);
        Ok(())
    }

    /// The editor for `path` and, for a text editor, the file's text.
    fn editor_for(&self, path: &Path, cx: &App) -> Result<(EditorSpec, String)> {
        let head = match read_head(path) {
            Ok(head) => Some(head),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        let mut spec = self.resolve(path, head.as_deref(), cx);
        // Only text editors need the whole file; a large binary is never read.
        let mut text = String::new();
        if head.is_some() && matches!(spec.kind, EditorKind::Text(_)) {
            let bytes =
                std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            match String::from_utf8(bytes) {
                Ok(full) => text = full,
                Err(_) => spec = self.resolve(path, Some(&[0]), cx),
            }
        }
        Ok((spec, text))
    }

    /// The registry's editor for `path`, the media view included. When no editor claims the
    /// type, a catalog extension that opens the file comes next, then the plain text and
    /// no-editor fallbacks.
    fn resolve(&self, path: &Path, head: Option<&[u8]>, cx: &App) -> EditorSpec {
        // The person's "Opens with" choice for the type, from Settings › Extensions.
        let prefer = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(|ext| crate::settings::get(cx).opens_with(ext).map(str::to_string));
        if let Some(spec) = self
            .registry
            .resolve_preferred(path, head, prefer.as_deref())
        {
            return spec;
        }
        if let Some(entry) = ExtensionHost::catalog_entry_for(path, cx) {
            return EditorSpec::new(entry.id, EditorKind::Install);
        }
        self.registry.resolve(path, head)
    }

    /// ⌘N's quick path: a new file of the first entry of the new file menu.
    fn new_default_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = new_file_types(cx).into_iter().next() else {
            return;
        };
        self.choose_new_file_type(first, window, cx);
    }

    fn push_tab(
        &mut self,
        path: Option<PathBuf>,
        untitled_name: String,
        spec: EditorSpec,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_tab_with(path, untitled_name, spec, text, true, window, cx);
    }

    /// Adds a tab. With `activate` false the tab in front stays in front (`control.rs`).
    #[allow(clippy::too_many_arguments)]
    fn push_tab_with(
        &mut self,
        path: Option<PathBuf>,
        untitled_name: String,
        spec: EditorSpec,
        text: String,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = TabId(self.next_id);
        self.next_id += 1;
        let mut known_bytes = None;
        let mut surface = None;
        let (editor, subscription) = match spec.kind {
            EditorKind::Text(kind) => {
                // The editor that renders the text, picked by the registry from the manifests.
                let rendered = spec.view.and_then(|index| ExtensionHost::editor(index, cx));
                // A file the person last left as source opens so. Any other tab, new or not,
                // opens in its visual view.
                let opening = opening_mode(path.as_deref(), &self.source_view, &self.preview_view);
                let dir = path
                    .as_ref()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let editor = cx.new(|cx| {
                    let mut editor = TextEditor::with_extensions(kind, text, rendered, window, cx);
                    editor.set_dir(dir, cx);
                    editor.set_path(path.clone(), cx);
                    if opening != ViewMode::Rendered {
                        editor.set_view_mode(opening, window, cx);
                    }
                    editor
                });
                let subscription = cx.subscribe_in(
                    &editor,
                    window,
                    move |this: &mut Self, _, event, window, cx| match event {
                        TextEditorEvent::DirtyChanged(dirty) => {
                            if *dirty {
                                this.note_draft_change(id, window, cx);
                                this.schedule_recovery(id, cx);
                            } else {
                                this.recovery_after_clean(id, cx);
                            }
                            cx.notify();
                        }
                        TextEditorEvent::Edited => this.schedule_recovery(id, cx),
                        TextEditorEvent::SelectionChanged => {
                            cx.notify();
                        }
                        TextEditorEvent::OpenPath(path) => {
                            if let Err(err) = this.open_path(path, window, cx) {
                                log::warn!("cannot open {}: {err:#}", path.display());
                            }
                        }
                    },
                );
                (TabEditor::Text(editor), Some(subscription))
            }
            EditorKind::Extension(index) => match (ExtensionHost::editor(index, cx), &path) {
                (Some(ext), Some(file)) => {
                    known_bytes = read_known(&ext, file);
                    let file = file.clone();
                    let start_with = self.restore_bytes.take();
                    // A file the media view shows opens in Preview, with the editor idle. Bytes
                    // kept from unsaved changes open in the editor.
                    // An untitled tab has a name and a draft file: it opens in the editor.
                    let preview = spec
                        .preview
                        .filter(|_| start_with.is_none() && untitled_name.is_empty());
                    let view = cx.new(|cx| match preview {
                        Some(_) => ExtensionView::idle(ext, file.clone(), window, cx),
                        None => ExtensionView::with_start_bytes(
                            ext,
                            file.clone(),
                            start_with,
                            window,
                            cx,
                        ),
                    });
                    if let Some(kind) = preview {
                        let media = cx.new(|cx| MediaView::new(file.clone(), kind, cx));
                        crate::preview::bar::attach(&media, cx);
                        surface = Some(SurfacePreview {
                            media,
                            showing: true,
                        });
                    }
                    let subscription = cx.subscribe_in(
                        &view,
                        window,
                        move |this: &mut Self, _, event: &ExtensionViewEvent, window, cx| {
                            this.on_extension_event(id, event, window, cx);
                        },
                    );
                    (TabEditor::Extension(view), Some(subscription))
                }
                _ => (TabEditor::Unsupported, None),
            },
            EditorKind::Preview(kind) => match &path {
                Some(file) => {
                    let file = file.clone();
                    let preview = cx.new(|cx| MediaView::new(file, kind, cx));
                    crate::preview::bar::attach(&preview, cx);
                    (TabEditor::Preview(preview), None)
                }
                None => (TabEditor::Unsupported, None),
            },
            EditorKind::Install => (TabEditor::Install(spec.id.to_string()), None),
            EditorKind::Unsupported => (TabEditor::Unsupported, None),
        };
        let disk_stamp = path.as_deref().and_then(DiskStamp::of);
        let name = match &path {
            Some(path) => file_name(path),
            None => untitled_name.clone(),
        };
        let panel_editor = match &editor {
            TabEditor::Text(editor) => Some(PanelEditor::Text(editor.clone())),
            TabEditor::Extension(view) => Some(PanelEditor::Extension(view.clone())),
            // A preview has no selection and no editor tools; the agent reads the file itself.
            TabEditor::Preview(preview) => Some(PanelEditor::Preview(preview.read(cx).kind())),
            TabEditor::Install(_) | TabEditor::Unsupported => None,
        };
        let chat_path = path.clone();
        let exporter = match &editor {
            TabEditor::Text(_) => spec
                .claimed_by
                .and_then(|index| ExtensionHost::editor(index, cx))
                .filter(|e| !e.exports.is_empty() && e.exporter.is_some()),
            _ => None,
        };
        let text_exporter = exporter.clone();
        let chat =
            cx.new(|cx| ChatPanel::new(chat_path, name, panel_editor, text_exporter, window, cx));
        let chat_subscription = cx.subscribe_in(
            &chat,
            window,
            move |this: &mut Self, _, event: &ChatPanelEvent, window, cx| match event {
                ChatPanelEvent::FileSaved => {
                    // An agent turn saved an untitled tab's draft: it has something to lose now.
                    this.note_draft_change(id, window, cx);
                    if let Some(ix) = this.index_of(id) {
                        let tab = &mut this.tabs[ix];
                        tab.disk_changed = false;
                        tab.disk_stamp = tab.path.as_deref().and_then(DiskStamp::of);
                        if let TabEditor::Extension(view) = &tab.editor {
                            let spec = view.read(cx).editor().clone();
                            let bytes = tab.path.as_deref().and_then(|p| read_known(&spec, p));
                            tab.set_known(bytes);
                            // The disk holds what the editor showed: nothing recovered is left.
                            tab.recovery.ext_dirty = false;
                        }
                        this.recovery_after_clean(id, cx);
                    }
                    cx.notify();
                }
                ChatPanelEvent::Moved(path) => this.follow_moved_file(id, path.clone(), cx),
                ChatPanelEvent::SaveUntitled(request) => {
                    this.agent_save_draft(id, request.clone(), window, cx)
                }
                ChatPanelEvent::TurnEnded => {
                    this.delete_leftover_draft(id);
                    // Disk changes were left to the chat while the turn ran.
                    this.check_disk_stamps(&[id], window, cx);
                    this.restart_outdated_tabs(window, cx);
                    // Copies were not written during the turn; any changes left get one now.
                    this.schedule_recovery(id, cx);
                }
                ChatPanelEvent::OpenPath(path) => {
                    this.open_paths(vec![path.clone()], window, cx);
                }
                ChatPanelEvent::UndoFinished(_) => {}
            },
        );
        let key = path.as_deref().map(margin_agent::policy::canonical);
        let tab = Tab {
            id,
            path,
            untitled_name,
            draft: None,
            editor,
            surface,
            exporter,
            editor_id: spec.id.clone(),
            chat,
            disk_changed: false,
            disk_stamp,
            key,
            missing: false,
            missing_check: None,
            known_bytes: None,
            pending_saves: VecDeque::new(),
            agent_saving: false,
            leftover_draft: None,
            recovery: recovery::TabRecovery::default(),
            _subscription: subscription,
            _chat_subscription: chat_subscription,
        };
        self.tabs.push(tab);
        let ix = self.tabs.len() - 1;
        self.tabs[ix].set_known(known_bytes);
        if activate {
            self.activate(ix, window, cx);
        } else {
            self.settle_background_tab(ix, cx);
        }
    }

    fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await;
            crate::dialogs::log_failure(&result);
            if let Ok(Ok(Some(paths))) = result {
                this.update_in(cx, |this, window, cx| this.open_paths(paths, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    // Tabs

    pub(crate) fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        let id = self.tabs[ix].id;
        // Another tab ends a presentation: the window shows only the presenting editor.
        if let Some(presenting) = self.presenting.as_ref().map(|p| p.tab)
            && presenting != id
        {
            self.end_presenting(presenting, window, cx);
        }
        self.active = Some(ix);
        self.tabs_scroll.scroll_to_item(ix);
        cx.notify();
        // Extension editors draw only while their tab shows, and a preview in another tab
        // pauses.
        for (i, tab) in self.tabs.iter().enumerate() {
            match &tab.editor {
                TabEditor::Extension(view) => {
                    // A tab in its Preview keeps its editor hidden, shown or not.
                    let hidden = i != ix || tab.in_preview();
                    view.update(cx, |view, cx| view.set_hidden(hidden, cx));
                    if let Some(surface) = tab.surface.as_ref().filter(|_| i != ix) {
                        surface.media.update(cx, |media, cx| media.pause(cx));
                    }
                }
                TabEditor::Preview(preview) if i != ix => {
                    preview.update(cx, |preview, cx| preview.pause(cx));
                }
                _ => {}
            }
        }
        self.check_disk_stamps(&[id], window, cx);
        if let Some(handle) = self.tabs[ix].focus_handle(cx) {
            handle.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        self.save_session();
        cx.notify();
    }

    fn activate_number(&mut self, number: usize, window: &mut Window, cx: &mut Context<Self>) {
        // ⌘9 always means the last tab, as in browsers and Zed.
        let ix = if number == 9 {
            self.tabs.len().saturating_sub(1)
        } else {
            number - 1
        };
        self.activate(ix, window, cx);
    }

    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn move_tab(&mut self, id: TabId, to: usize, cx: &mut Context<Self>) {
        let Some(from) = self.index_of(id) else {
            return;
        };
        let active_id = self.active.map(|ix| self.tabs[ix].id);
        let tab = self.tabs.remove(from);
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        self.active = active_id.and_then(|id| self.index_of(id));
        self.save_session();
        cx.notify();
    }

    fn remove_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        // A presenting tab gives the window back first.
        self.end_presenting(id, window, cx);
        // Closing without saving leaves no copy behind.
        self.clear_recovery(id);
        let tab = self.tabs.remove(ix);
        if let Some(path) = &tab.path {
            self.watcher.unwatch(path);
        }
        // An untitled tab closed without saving leaves nothing behind.
        if let Some(draft) = &tab.draft {
            self.discard_draft(draft, cx);
        }
        if let Some(dir) = &tab.leftover_draft {
            let _ = std::fs::remove_dir_all(dir);
        }
        if let TabEditor::Preview(preview) = &tab.editor {
            preview.update(cx, |preview, _| preview.stop());
        }
        if let Some(surface) = &tab.surface {
            surface.media.update(cx, |media, _| media.stop());
        }
        if self.tabs.is_empty() {
            self.active = None;
            self.focus.focus(window, cx);
            self.save_session();
        } else {
            let active = match self.active {
                Some(a) if a > ix => a - 1,
                Some(a) if a == ix => ix.min(self.tabs.len() - 1),
                Some(a) => a,
                None => 0,
            };
            self.activate(active, window, cx);
        }
        cx.notify();
    }

    /// Closes a tab, asking first when it has unsaved changes.
    fn close_tab(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        if !self.tabs[ix].has_changes(cx) {
            self.remove_tab(id, window, cx);
            return;
        }
        let message = format!(
            "Do you want to save the changes you made to {}?",
            self.tabs[ix].name()
        );
        let answer = crate::alert::prompt(
            window,
            PromptLevel::Warning,
            &message,
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            match answer {
                0 => {
                    let Ok(save) =
                        this.update_in(cx, |this, window, cx| this.save_tab(id, false, window, cx))
                    else {
                        return;
                    };
                    if let Ok(true) = save.await {
                        this.update_in(cx, |this, window, cx| this.remove_tab(id, window, cx))
                            .ok();
                    }
                }
                1 => {
                    this.update_in(cx, |this, window, cx| this.remove_tab(id, window, cx))
                        .ok();
                }
                _ => {}
            }
        })
        .detach();
    }

    // Saving

    /// Saves a tab. Resolves to `true` when the file was written and `false`
    /// when the person cancelled the Save As panel.
    fn save_tab_now(
        &mut self,
        id: TabId,
        save_as: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool>> {
        let Some(ix) = self.index_of(id) else {
            return Task::ready(Ok(false));
        };
        // An untitled tab's first save asks where, then moves its draft there.
        if self.tabs[ix].draft.is_some() {
            return self.save_draft(id, window, cx);
        }
        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
            // A tab that shows its Preview has no document to save, as a media tab has none.
            if view.read(cx).is_idle() {
                return Task::ready(Ok(false));
            }
            // During a turn the agent core saves the board when the turn ends, with every edit
            // in it. A save of its own now could land on disk before or after that one, or move
            // a `.jam` tab from under the running turn.
            if self.tabs[ix].chat.read(cx).is_running() {
                let notice = "Margin saves this file when the agent's turn ends.".to_string();
                self.tabs[ix]
                    .chat
                    .update(cx, |chat, cx| chat.push_notice(notice, cx));
                return Task::ready(Ok(false));
            }
            // The editor encodes the file; `on_extension_event` writes it and settles this.
            if save_as {
                log::info!("Save As is not available for {} yet", self.tabs[ix].name());
                return Task::ready(Ok(false));
            }
            if !view.read(cx).request_save() {
                return Task::ready(Err(anyhow::anyhow!("the editor is not running")));
            }
            let (tx, rx) = oneshot::channel();
            self.tabs[ix].pending_saves.push_back(Some(tx));
            return cx.spawn(async move |_, _| rx.await.unwrap_or(Ok(false)));
        }
        let TabEditor::Text(editor) = &self.tabs[ix].editor else {
            return Task::ready(Ok(false));
        };
        let editor = editor.clone();
        let existing = self.tabs[ix].path.clone().filter(|_| !save_as);
        if let Some(path) = existing {
            let result = self.write_tab(id, &editor, &path, cx).map(|_| true);
            if let Err(err) = &result {
                self.show_save_error(&path, err, window, cx);
            }
            return Task::ready(result);
        }
        let name = self.tabs[ix].name();
        let directory = self.tabs[ix]
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| margin_agent::platform::home_dir().map(|h| h.join("Documents")))
            .unwrap_or_else(|| PathBuf::from("/"));
        let rx = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let result = rx.await;
            crate::dialogs::log_failure(&result);
            let Ok(Ok(Some(path))) = result else {
                return Ok(false);
            };
            this.update_in(cx, |this, window, cx| {
                let path = absolute(&path).unwrap_or(path);
                if let Some(other) = this.tab_for_path(&path)
                    && this.tabs[other].id != id
                {
                    let message = format!("{} is open in another tab.", file_name(&path));
                    drop(crate::alert::prompt(
                        window,
                        PromptLevel::Warning,
                        &message,
                        Some("Close that tab first, or save under another name."),
                        &["OK"],
                        cx,
                    ));
                    return Ok(false);
                }
                let result = this.write_tab(id, &editor, &path, cx);
                match result {
                    Ok(()) => {
                        this.set_tab_path(id, path, window, cx);
                        Ok(true)
                    }
                    Err(err) => {
                        this.show_save_error(&path, &err, window, cx);
                        Err(err)
                    }
                }
            })?
        })
    }

    fn write_tab(
        &mut self,
        id: TabId,
        editor: &Entity<TextEditor>,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let text = editor.read(cx).text(cx);
        let before = editor.read(cx).saved_text().to_string();
        write_atomically(path, text.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        editor.update(cx, |editor, cx| editor.mark_saved(text.clone(), cx));
        if let Some(ix) = self.index_of(id) {
            // Same file, saved by the person: a step in the file's history.
            if self.tabs[ix].path.as_deref() == Some(path) {
                self.tabs[ix].chat.read(cx).record_person_save(
                    before.as_bytes(),
                    text.as_bytes(),
                    cx,
                );
            }
            self.tabs[ix].disk_changed = false;
            self.tabs[ix].disk_stamp = DiskStamp::of(path);
            self.recovery_after_clean(id, cx);
        }
        cx.notify();
        Ok(())
    }

    fn set_tab_path(
        &mut self,
        id: TabId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.point_tab_at(id, path, cx) else {
            return;
        };
        let Some(ix) = self.index_of(id) else { return };
        let name = file_name(&path);
        self.tabs[ix].chat.update(cx, |chat, cx| {
            chat.set_file_name(name, cx);
            chat.set_path(Some(path.clone()), window, cx);
        });
        self.save_session();
        cx.notify();
    }

    /// Points tab `id` at `path`: its path, watcher, key and editor. The chat is the caller's.
    /// Returns the path as the tab holds it.
    fn point_tab_at(
        &mut self,
        id: TabId,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let ix = self.index_of(id)?;
        let path = absolute(&path).unwrap_or(path);
        if let Some(old) = self.tabs[ix].path.replace(path.clone()) {
            self.watcher.unwatch(&old);
            // A file shown as source or as a preview stays so under its new name.
            for list in [&mut self.source_view, &mut self.preview_view] {
                if list.contains(&old) {
                    list.retain(|p| p != &old);
                    list.push(path.clone());
                }
            }
        } else if let TabEditor::Text(editor) = &self.tabs[ix].editor {
            let mode = editor.read(cx).view_mode();
            remember_view(
                &mut self.source_view,
                &mut self.preview_view,
                &path,
                mode.unwrap_or_default(),
            );
        }
        self.watcher.watch(&path);
        if let TabEditor::Text(editor) = &self.tabs[ix].editor {
            let dir = path.parent().map(Path::to_path_buf);
            editor.update(cx, |editor, cx| {
                editor.set_dir(dir, cx);
                editor.set_path(Some(path.clone()), cx);
            });
        }
        self.tabs[ix].key = Some(margin_agent::policy::canonical(&path));
        self.recovery_path_changed(id, cx);
        Some(path)
    }

    fn show_save_error(
        &self,
        path: &Path,
        err: &anyhow::Error,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = format!("Margin couldn't save {}.", file_name(path));
        let detail = format!("{err:#}");
        drop(crate::alert::prompt(
            window,
            PromptLevel::Critical,
            &message,
            Some(&detail),
            &["OK"],
            cx,
        ));
    }

    fn save_active(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        let id = self.tabs[ix].id;
        self.save_tab(id, save_as, window, cx).detach();
    }

    /// Quits, asking first when any tab has unsaved changes. A ready update is installed, and
    /// not started.
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_then_exit(false, window, cx);
    }

    /// For the runtime checks of an update, in builds with the test key only: once an update is
    /// ready, `MARGIN_UPDATE_TEST_ACTION=restart` clicks Restart to update and `quit` quits.
    /// `restart:<seconds>` waits that long first.
    #[cfg(feature = "update-test-key")]
    fn update_test_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_test_done || !cx.global::<crate::update::Updates>().is_ready() {
            return;
        }
        let Ok(action) = std::env::var("MARGIN_UPDATE_TEST_ACTION") else {
            return;
        };
        self.update_test_done = true;
        let (action, wait) = match action.split_once(':') {
            Some((action, secs)) => (action.to_string(), secs.parse().unwrap_or(0)),
            None => (action, 0),
        };
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(wait))
                .await;
            this.update_in(cx, |this, window, cx| match action.as_str() {
                "restart" => this.restart_to_update(window, cx),
                "quit" => this.quit(window, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// "Restart to update": the same prompt as quitting, then the update is installed and the
    /// new version opens with the same files.
    fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_then_exit(true, window, cx);
    }

    /// The save prompt both exits share. Cancel returns before anything changes.
    fn confirm_then_exit(&mut self, restart: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dirty: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|t| t.has_changes(cx))
            .map(|t| t.id)
            .collect();
        if dirty.is_empty() {
            self.exit(restart, window, cx);
            return;
        }
        let message = if dirty.len() == 1 {
            "You have unsaved changes in 1 file.".to_string()
        } else {
            format!("You have unsaved changes in {} files.", dirty.len())
        };
        let answer = crate::alert::prompt(
            window,
            PromptLevel::Warning,
            &message,
            Some("Your changes will be lost if you don't save them."),
            &["Save all", "Don't save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = answer.await else { return };
            match answer {
                0 => {
                    for id in dirty {
                        let Ok(save) = this
                            .update_in(cx, |this, window, cx| this.save_tab(id, false, window, cx))
                        else {
                            return;
                        };
                        if !matches!(save.await, Ok(true)) {
                            return;
                        }
                    }
                }
                1 => {}
                _ => return,
            }
            this.update_in(cx, |this, window, cx| this.exit(restart, window, cx))
                .ok();
        })
        .detach();
    }

    /// Saves the session, hands a ready update to its helper, and quits. When `restart` and the
    /// helper cannot start, Margin stays open and says so.
    fn exit(&mut self, restart: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.save_session();
        let started = crate::update::Updates::start_install(restart, cx);
        if let Err(err) = &started {
            log::warn!("cannot start the update: {err:#}");
        }
        if restart && !matches!(started, Ok(true)) {
            let detail = match &started {
                Err(err) => format!("{err:#}"),
                _ => "No update is ready.".to_string(),
            };
            drop(crate::alert::prompt(
                window,
                PromptLevel::Critical,
                "Margin couldn't start the update.",
                Some(&detail),
                &["OK"],
                cx,
            ));
            return;
        }
        self.discard_drafts(cx);
        self.discard_recovery();
        self.quit_confirmed = true;
        cx.quit();
    }

    // Chat

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active.and_then(|ix| self.tabs.get(ix)) {
            tab.chat.update(cx, |chat, cx| chat.toggle_history(cx));
        }
        cx.notify();
    }

    /// ⌘Z right after an agent turn undoes the turn; see
    /// [`ChatPanel::undo_last_turn`].
    fn undo_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        match self.active.and_then(|ix| self.tabs.get(ix)) {
            Some(tab) => tab.chat.update(cx, |chat, cx| chat.undo_last_turn(cx)),
            None => false,
        }
    }

    /// ⇧⌘Z right after ⌘Z undid a turn puts the turn back.
    fn redo_last_turn(&mut self, cx: &mut Context<Self>) -> bool {
        match self.active.and_then(|ix| self.tabs.get(ix)) {
            Some(tab) => tab.chat.update(cx, |chat, cx| chat.redo_last_turn(cx)),
            None => false,
        }
    }

    /// The active tab's chat, for tests and captures.
    pub fn active_chat(&self) -> Option<Entity<ChatPanel>> {
        Some(self.tabs.get(self.active?)?.chat.clone())
    }

    /// The chat of the tab at `ix`.
    pub fn chat_at(&self, ix: usize) -> Option<Entity<ChatPanel>> {
        Some(self.tabs.get(ix)?.chat.clone())
    }

    // Disk changes

    fn on_disk_change(&mut self, changed: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.tabs.iter().position(|tab| {
            tab.path
                .as_deref()
                .is_some_and(|path| rename::names_file(path, changed))
        }) else {
            return;
        };
        // During an agent turn the chat picks up disk changes itself when the
        // turn ends, and records them as part of it.
        if self.tabs[ix].chat.read(cx).is_running() {
            return;
        }
        // A file that is gone may have been renamed: look again shortly.
        if self.note_missing(ix, window, cx) {
            return;
        }
        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
            let view = view.clone();
            self.extension_disk_change(ix, &view, cx);
            return;
        }
        if let TabEditor::Preview(preview) = &self.tabs[ix].editor {
            let preview = preview.clone();
            let stamp = self.tabs[ix].path.as_deref().and_then(DiskStamp::of);
            // A file that is gone or half written keeps what the preview shows.
            if stamp.is_some() && stamp != self.tabs[ix].disk_stamp {
                self.tabs[ix].disk_stamp = stamp;
                preview.update(cx, |preview, cx| preview.reload(cx));
            }
            return;
        }
        let TabEditor::Text(editor) = &self.tabs[ix].editor else {
            return;
        };
        let editor = editor.clone();
        let Some(path) = self.tabs[ix].path.clone() else {
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        self.tabs[ix].disk_stamp = DiskStamp::of(&path);
        let Ok(text) = String::from_utf8(bytes) else {
            return;
        };
        if editor.read(cx).matches_saved(&text) {
            // Our own save, or a touch that changed nothing.
            return;
        }
        if editor.read(cx).text(cx) == text {
            // The disk already holds what the editor shows, for example the
            // chat's save whose notice has not arrived yet.
            editor.update(cx, |editor, cx| editor.mark_saved(text, cx));
            cx.notify();
            return;
        }
        if editor.read(cx).is_dirty() {
            self.tabs[ix].disk_changed = true;
        } else {
            editor.update(cx, |editor, cx| editor.reload(text, window, cx));
            log::info!("reloaded {} after it changed on disk", path.display());
        }
        cx.notify();
    }

    /// Reloads or flags tabs whose file's modification time or size differ
    /// from when Margin last read or wrote it. Runs on window activation and
    /// when a tab is shown, never on a timer, so an idle Margin stays idle.
    fn check_disk_stamps(&mut self, ids: &[TabId], window: &mut Window, cx: &mut Context<Self>) {
        let changed: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| ids.contains(&tab.id))
            .filter_map(|tab| {
                let path = tab.path.as_ref()?;
                let now = DiskStamp::of(path)?;
                (tab.disk_stamp != Some(now)).then(|| path.clone())
            })
            .collect();
        for path in changed {
            self.on_disk_change(&path, window, cx);
        }
        // A file that is gone is looked for at once, with no wait.
        for id in self.gone_tabs(ids) {
            self.check_missing(id, window, cx);
        }
    }

    fn reload_from_disk(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        self.tabs[ix].disk_changed = false;
        self.tabs[ix].disk_stamp = self.tabs[ix].path.as_deref().and_then(DiskStamp::of);
        // The saved file is what the tab shows now: no copy of anything else is wanted.
        self.clear_recovery(id);
        if let (TabEditor::Text(editor), Some(path)) = (&self.tabs[ix].editor, &self.tabs[ix].path)
        {
            match std::fs::read_to_string(path) {
                Ok(text) => editor.update(cx, |editor, cx| editor.reload(text, window, cx)),
                Err(err) => log::warn!("cannot reload {}: {err}", path.display()),
            }
        }
        if let (TabEditor::Extension(view), Some(path)) =
            (self.tabs[ix].editor.clone(), self.tabs[ix].path.clone())
        {
            if view.read(cx).editor().opens_by_path(&path) {
                // The editor reads its own file: no bytes pass through Margin.
                self.tabs[ix].set_known(None);
                view.read(cx).reload_by_path();
                self.reload_surface_preview(ix, cx);
            } else {
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        self.tabs[ix].set_known(Some(bytes.clone()));
                        view.read(cx).reload(bytes);
                        self.reload_surface_preview(ix, cx);
                    }
                    Err(err) => log::warn!("cannot reload {}: {err}", path.display()),
                }
            }
        }
        cx.notify();
    }

    /// An extension tab's file changed on disk: reload a clean tab, flag a dirty one.
    fn extension_disk_change(
        &mut self,
        ix: usize,
        view: &Entity<ExtensionView>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.tabs[ix].path.clone() else {
            return;
        };
        if view.read(cx).editor().opens_by_path(&path) {
            self.extension_disk_change_by_path(ix, view, &path, cx);
            return;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        self.tabs[ix].disk_stamp = DiskStamp::of(&path);
        if self.tabs[ix].known_bytes.as_deref() == Some(bytes.as_slice()) {
            // Our own save, or a touch that changed nothing.
            return;
        }
        if view.read(cx).is_dirty() || self.tabs[ix].recovery.ext_dirty {
            self.tabs[ix].disk_changed = true;
        } else {
            self.tabs[ix].set_known(Some(bytes.clone()));
            view.read(cx).reload(bytes);
            self.reload_surface_preview(ix, cx);
            log::info!("reloaded {} after it changed on disk", path.display());
        }
        cx.notify();
    }

    /// [`Self::extension_disk_change`] for a file the editor opens by path. The core never reads
    /// it, so a change is a new modification time, size or identity, not new bytes.
    fn extension_disk_change_by_path(
        &mut self,
        ix: usize,
        view: &Entity<ExtensionView>,
        path: &Path,
        cx: &mut Context<Self>,
    ) {
        let Some(stamp) = DiskStamp::of(path) else {
            return;
        };
        if self.tabs[ix].disk_stamp == Some(stamp) {
            return;
        }
        self.tabs[ix].disk_stamp = Some(stamp);
        if view.read(cx).is_dirty() || self.tabs[ix].recovery.ext_dirty {
            self.tabs[ix].disk_changed = true;
        } else {
            view.read(cx).reload_by_path();
            self.reload_surface_preview(ix, cx);
            log::info!("reloaded {} after it changed on disk", path.display());
        }
        cx.notify();
    }

    /// The Preview of a tab that shows it shows the file on disk again.
    fn reload_surface_preview(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(surface) = self.tabs[ix].surface.as_ref().filter(|s| s.showing) {
            surface.media.update(cx, |media, cx| media.reload(cx));
        }
    }

    /// Shows the Preview of the tab at `ix` (`preview`) or its extension editor. Edit starts an
    /// idle editor, and Preview of a running one shows the document as it encodes it now, with
    /// the unsaved changes. The editor keeps its process and document behind the Preview.
    fn set_surface_preview(
        &mut self,
        ix: usize,
        preview: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let (TabEditor::Extension(view), Some(surface)) = (&tab.editor, &tab.surface) else {
            return;
        };
        if surface.showing == preview {
            return;
        }
        let (view, media, id) = (view.clone(), surface.media.clone(), tab.id);
        let active = self.active == Some(ix);
        if preview {
            let running = *view.read(cx).status() == Status::Running;
            if running {
                let link = view.read(cx).link();
                let encoded = cx.background_spawn(async move { recovery::encode(&link) });
                cx.spawn_in(window, async move |this, cx| {
                    // A document that does not encode has no picture to show, and the file on
                    // disk would be an older one, so the tab stays in Edit.
                    let bytes = match encoded.await {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            log::warn!("no preview, the editor did not encode: {err:#}");
                            return;
                        }
                    };
                    this.update_in(cx, |this, window, cx| {
                        this.show_preview_with(id, Some(bytes), window, cx)
                    })
                    .ok();
                })
                .detach();
            } else {
                if !view.read(cx).is_idle() {
                    // An editor that is not running holds no edits: the file is the picture.
                    media.update(cx, |media, cx| media.reload(cx));
                }
                self.show_preview_with(id, None, window, cx);
            }
            return;
        }
        self.tabs[ix].surface = self.tabs[ix].surface.take().map(|s| SurfacePreview {
            showing: false,
            ..s
        });
        media.update(cx, |media, cx| media.pause(cx));
        view.update(cx, |view, cx| {
            view.start_idle(window, cx);
            view.set_hidden(!active, cx);
            // A tab behind the front one gets no frame, so its editor opens at a size of its own.
            if !active {
                view.open_in_background(cx);
            }
        });
        if active {
            window.focus(&view.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// The tab `id` goes to its Preview. `bytes` are the editor's document, shown in place of
    /// the file.
    fn show_preview_with(
        &mut self,
        id: TabId,
        bytes: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_of(id) else { return };
        let TabEditor::Extension(view) = &self.tabs[ix].editor else {
            return;
        };
        let view = view.clone();
        let Some(surface) = self.tabs[ix].surface.as_mut() else {
            return;
        };
        surface.showing = true;
        let media = surface.media.clone();
        if let Some(bytes) = bytes {
            media.update(cx, |media, cx| media.show_bytes(bytes, cx));
        }
        view.update(cx, |view, cx| view.set_hidden(true, cx));
        if self.active == Some(ix) {
            window.focus(&media.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn on_extension_event(
        &mut self,
        id: TabId,
        event: &ExtensionViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ExtensionViewEvent::Save(result) => {
                self.write_extension_save(id, result.clone(), window, cx);
                self.restart_outdated_tabs(window, cx);
            }
            ExtensionViewEvent::StatusChanged => {
                self.recovery_status_changed(id, cx);
                // Saves waiting on an editor that stopped or restarted get no answer.
                if let Some(ix) = self.index_of(id)
                    && let TabEditor::Extension(view) = &self.tabs[ix].editor
                    && !matches!(view.read(cx).status(), Status::Running | Status::Failed(_))
                {
                    for waiter in self.tabs[ix].pending_saves.drain(..).flatten() {
                        let _ = waiter.send(Err(anyhow::anyhow!("the editor stopped")));
                    }
                }
                cx.notify();
            }
            ExtensionViewEvent::DirtyChanged(dirty) => {
                if *dirty {
                    self.note_draft_change(id, window, cx);
                    self.schedule_recovery(id, cx);
                } else {
                    self.recovery_after_clean(id, cx);
                    self.restart_outdated_tabs(window, cx);
                }
                cx.notify()
            }
            ExtensionViewEvent::Edited => self.schedule_recovery(id, cx),
            ExtensionViewEvent::SelectionChanged => cx.notify(),
            ExtensionViewEvent::PresentChanged(on) => self.set_presenting(id, *on, window, cx),
            ExtensionViewEvent::OpenFiles(paths) => self.open_paths(paths.clone(), window, cx),
            ExtensionViewEvent::WakeRequested(wake) => {
                let Some(ix) = self.index_of(id) else { return };
                match wake {
                    Wake::Edit => self.set_surface_preview(ix, false, window, cx),
                    Wake::Background => {
                        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
                            view.update(cx, |view, cx| {
                                view.start_idle(window, cx);
                                view.open_in_background(cx);
                            });
                        }
                    }
                }
            }
        }
    }

    /// An extension editor entered or left presentation mode. Entering puts the window into
    /// macOS full screen (unless the person already had it there) with only that tab's editor in
    /// it; leaving restores the window as it was.
    fn set_presenting(&mut self, id: TabId, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if on {
            let Some(ix) = self.index_of(id) else { return };
            if self.active != Some(ix) {
                self.activate(ix, window, cx);
            }
            // Full screen the person chose stays theirs; otherwise Margin owes taking it out.
            let owns = self.present_screen.wants.is_some() || !window.is_fullscreen();
            if owns {
                self.present_screen.wants = Some(true);
            }
            self.presenting = Some(Presenting {
                tab: id,
                owns,
                seen_fullscreen: false,
            });
            if let TabEditor::Extension(view) = &self.tabs[ix].editor {
                window.focus(&view.focus_handle(cx), cx);
            }
        } else if let Some(presenting) = self.presenting.take_if(|p| p.tab == id)
            && presenting.owns
        {
            self.present_screen.wants = Some(false);
        }
        self.reconcile_fullscreen(window, cx);
        cx.notify();
    }

    /// Ends the presentation of the tab `id`, if it presents, and tells its editor.
    fn end_presenting(&mut self, id: TabId, window: &mut Window, cx: &mut Context<Self>) {
        if self.presenting.as_ref().is_none_or(|p| p.tab != id) {
            return;
        }
        if let Some(ix) = self.index_of(id)
            && let TabEditor::Extension(view) = &self.tabs[ix].editor
        {
            view.update(cx, |view, cx| view.end_presenting(cx));
        }
        self.set_presenting(id, false, window, cx);
    }

    /// Moves the window toward the full screen state presentation mode wants, one toggle at a
    /// time: a toggle animates, and another one during it would undo it.
    fn reconcile_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wants) = self.present_screen.wants else {
            return;
        };
        let is = window.is_fullscreen();
        if let Some(target) = self.present_screen.toggling {
            if is != target {
                // AppKit drops a toggle that arrives during another full screen animation: ask
                // again when it has not taken effect after one.
                if self
                    .present_screen
                    .toggled_at
                    .is_some_and(|at| at.elapsed() >= TOGGLE_RETRY)
                {
                    window.toggle_fullscreen();
                    self.present_screen.toggled_at = Some(std::time::Instant::now());
                }
                return;
            }
            self.present_screen.toggling = None;
        }
        if is != wants {
            window.toggle_fullscreen();
            self.present_screen.toggling = Some(wants);
            self.present_screen.toggled_at = Some(std::time::Instant::now());
            self.watch_fullscreen_toggle(window, cx);
        } else if !wants {
            // Restored: nothing is owed any more.
            self.present_screen.wants = None;
        }
    }

    /// Checks the window every 100 ms until the toggle it started is done and nothing more is
    /// owed: the window reports no bounds change at the end of a full screen animation, and a
    /// presentation that ended during one still owes leaving it.
    fn watch_fullscreen_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.present_screen.watching {
            return;
        }
        self.present_screen.watching = true;
        cx.spawn_in(window, async move |this, cx| {
            // A full screen animation takes under a second; give up after 6 s.
            for _ in 0..60 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let done = this.update_in(cx, |this, window, cx| {
                    this.check_presenting_fullscreen(window, cx);
                    let screen = &this.present_screen;
                    screen.toggling.is_none() && screen.wants != Some(false)
                });
                if done.unwrap_or(true) {
                    break;
                }
            }
            let _ = this.update(cx, |this, _| this.present_screen.watching = false);
        })
        .detach();
    }

    /// The window's bounds changed: finish a full screen toggle presentation mode owes, and end
    /// the presentation when the window left full screen another way (the green button, or
    /// Ctrl+Cmd+F), as Esc would.
    fn check_presenting_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reconcile_fullscreen(window, cx);
        let settled = self.present_screen.toggling.is_none();
        let Some(presenting) = self.presenting.as_mut() else {
            return;
        };
        if !settled {
            return;
        }
        if window.is_fullscreen() {
            presenting.seen_fullscreen = true;
            return;
        }
        if !presenting.seen_fullscreen {
            return;
        }
        let id = presenting.tab;
        // The window is out already, so nothing is owed.
        self.present_screen.wants = None;
        self.end_presenting(id, window, cx);
        cx.notify();
    }

    /// Writes the bytes an extension editor encoded for the person's save. A format the editor
    /// can't write is saved as `<name>.<ext>` next to it, and the tab moves to that file.
    fn write_extension_save(
        &mut self,
        id: TabId,
        result: Result<Vec<u8>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_of(id) else { return };
        let waiter = self.tabs[ix].pending_saves.pop_front().flatten();
        let settle = |waiter: Option<oneshot::Sender<Result<bool>>>, result: Result<bool>| {
            if let Some(waiter) = waiter {
                let _ = waiter.send(result);
            }
        };
        let (TabEditor::Extension(view), Some(path)) =
            (self.tabs[ix].editor.clone(), self.tabs[ix].path.clone())
        else {
            settle(waiter, Ok(false));
            return;
        };
        if self.tabs[ix].chat.read(cx).is_running() && !self.tabs[ix].agent_saving {
            // The editor's own File > Save during a turn: the turn's save will hold it.
            if result.is_ok() {
                view.read(cx)
                    .save_answered(Err("an agent turn is running".into()));
            }
            settle(waiter, Ok(false));
            return;
        }
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                let err = anyhow::anyhow!(error);
                self.show_save_error(&path, &err, window, cx);
                settle(waiter, Err(err));
                return;
            }
        };
        let target = view
            .read(cx)
            .editor()
            .save_path(&path)
            .unwrap_or_else(|| path.clone());
        let before = std::fs::read(&target).ok();
        match write_atomically(&target, &bytes)
            .with_context(|| format!("writing {}", target.display()))
        {
            Ok(()) => {
                view.read(cx).save_answered(Ok(()));
                let tab = &mut self.tabs[ix];
                tab.disk_changed = false;
                tab.set_known(Some(bytes.clone()));
                tab.disk_stamp = DiskStamp::of(&target);
                if target == path {
                    // A draft brought up to date is not a step in the file's history.
                    if tab.draft.is_none() {
                        tab.chat.read(cx).record_person_save(
                            before.as_deref().unwrap_or_default(),
                            &bytes,
                            cx,
                        );
                    }
                } else {
                    self.move_tab_file(id, target, window, cx);
                }
                // What the editor encoded is on disk now: no recovered bytes are left.
                self.clear_recovery(id);
                settle(waiter, Ok(true));
            }
            Err(err) => {
                view.read(cx).save_answered(Err(format!("{err:#}")));
                self.show_save_error(&target, &err, window, cx);
                settle(waiter, Err(err));
            }
        }
        cx.notify();
    }

    /// The person saved a file the editor can't write as another file: the tab, its chat and
    /// its history move there. The file it came from stays as it was.
    fn move_tab_file(
        &mut self,
        id: TabId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.index_of(id) else { return };
        let Some(old) = self.tabs[ix].path.clone() else {
            return;
        };
        if let Some(hub) = AgentHub::global(cx) {
            let data = hub.data().clone();
            if let Err(err) = margin_agent::chat_store::move_chat(&data, &old, &path) {
                log::warn!("cannot move the chat to {}: {err:#}", path.display());
            }
        }
        self.set_tab_path(id, path.clone(), window, cx);
        if let TabEditor::Extension(view) = &self.tabs[ix].editor {
            view.update(cx, |view, _| view.set_path(path.clone()));
            if let Some(surface) = &self.tabs[ix].surface {
                surface
                    .media
                    .update(cx, |media, _| media.set_path(path.clone()));
            }
        }
        let notice = format!(
            "Saved as {} next to {}, which stays as it was. This editor opens .{} files but can't write them.",
            file_name(&path),
            file_name(&old),
            old.extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        self.tabs[ix]
            .chat
            .update(cx, |chat, cx| chat.push_notice(notice, cx));
    }

    /// The chat moved to another file after the agent's first save there: the tab follows
    /// without restarting the chat, which already runs on the new file.
    fn follow_moved_file(&mut self, id: TabId, path: PathBuf, cx: &mut Context<Self>) {
        let Some(ix) = self.index_of(id) else { return };
        let path = absolute(&path).unwrap_or(path);
        if let Some(old) = self.tabs[ix].path.replace(path.clone()) {
            self.watcher.unwatch(&old);
        }
        self.watcher.watch(&path);
        let tab = &mut self.tabs[ix];
        tab.disk_stamp = DiskStamp::of(&path);
        tab.disk_changed = false;
        tab.key = Some(margin_agent::policy::canonical(&path));
        // A draft saved by the agent in another format stays a draft, in its own folder.
        if let Some(draft) = &mut tab.draft {
            draft.file = path.clone();
        }
        match tab.editor.clone() {
            TabEditor::Extension(view) => {
                let bytes = read_known(view.read(cx).editor(), &path);
                tab.set_known(bytes);
                view.update(cx, |view, _| view.set_path(path.clone()));
                if let Some(surface) = &tab.surface {
                    surface
                        .media
                        .update(cx, |media, _| media.set_path(path.clone()));
                }
            }
            TabEditor::Preview(preview) => {
                preview.update(cx, |preview, _| preview.set_path(path.clone()));
            }
            _ => {}
        }
        self.recovery_path_changed(id, cx);
        self.save_session();
        cx.notify();
    }

    fn keep_mine(&mut self, id: TabId, cx: &mut Context<Self>) {
        if let Some(ix) = self.index_of(id) {
            self.tabs[ix].disk_changed = false;
        }
        self.recovery_accepted_disk(id);
        cx.notify();
    }

    // Session

    fn save_session(&self) {
        if self.restoring {
            return;
        }
        // Untitled tabs come back from their drafts; the session keeps only their places.
        let mut tabs: Vec<PathBuf> = Vec::new();
        let mut untitled = Vec::new();
        for (at, tab) in self.tabs.iter().enumerate() {
            match (tab.file_path(), tab.draft_dir()) {
                (Some(path), _) => tabs.push(path.to_path_buf()),
                (None, Some(dir)) => untitled.push(crate::session::UntitledSlot {
                    at,
                    draft: file_name(dir),
                }),
                (None, None) => {}
            }
        }
        let session = Session {
            tabs,
            active: self.active.filter(|ix| *ix < self.tabs.len()),
            chat_width: Some(self.chat_width),
            recent: self.recent.clone(),
            source_view: self.source_view.clone(),
            preview_view: self.preview_view.clone(),
            untitled,
        };
        if let Err(err) = session.save(&self.support_dir) {
            log::warn!("cannot save the session: {err:#}");
        }
    }

    /// Puts `path` first in the recent files, opened now.
    fn note_recent(&mut self, path: &Path) {
        const RECENT_MAX: usize = 50;
        // Restoring the last session reopens files; it doesn't open them anew. Help is not a file
        // of the person's.
        if self.restoring || path == crate::menus::help_path() {
            return;
        }
        self.recent.retain(|r| r.path != path);
        self.recent.insert(0, RecentFile::now(path.to_path_buf()));
        self.recent.truncate(RECENT_MAX);
    }

    /// What the menu bar shows for this window now.
    pub fn menu_state(&self, window: &Window, cx: &App) -> crate::menus::MenuState {
        // ⌘Z undoes a turn only in the editor pane; in the composer it is the composer's own.
        let editor_focused = self
            .active
            .and_then(|ix| self.tabs.get(ix))
            .and_then(|tab| tab.focus_handle(cx))
            .is_some_and(|handle| handle.contains_focused(window, cx));
        let chat = self.active_chat().filter(|_| editor_focused);
        let (exports, exporting) = self.export_menu(cx);
        let export_screen = self.active.is_some_and(|ix| self.export_screen_at(ix, cx));
        crate::menus::MenuState {
            export_screen,
            tabs: self.tabs.iter().map(Tab::name).collect(),
            active: self.active,
            // A file that is gone would open as a new, empty file.
            recent: self
                .recent
                .iter()
                .map(|r| r.path.clone())
                .filter(|p| p.exists())
                .take(crate::menus::RECENT_IN_MENU)
                .collect(),
            chat_hidden: self.chat_hidden,
            undo_agent: chat.as_ref().is_some_and(|c| c.read(cx).can_undo_turn(cx)),
            redo_agent: chat.as_ref().is_some_and(|c| c.read(cx).can_redo_turn(cx)),
            source_label: self.active_source_label(cx),
            source_shown: self.active_view_mode(cx) == Some(ViewMode::Source),
            exports,
            exporting,
            appimage: cfg!(target_os = "linux")
                && std::env::var_os("APPIMAGE").is_some_and(|v| !v.is_empty()),
        }
    }

    /// The label of the editor that gives the active tab a rendered mode, for "Show <label>
    /// Source". `None` when the tab has no rendered mode.
    fn active_source_label(&self, cx: &App) -> Option<String> {
        self.active_view_mode(cx)?;
        self.active_text_editor()?
            .read(cx)
            .rendered_label()
            .map(str::to_string)
    }

    /// The active tab's mode, when its file has a rendered mode.
    fn active_view_mode(&self, cx: &App) -> Option<ViewMode> {
        let tab = self.active.and_then(|ix| self.tabs.get(ix))?;
        if let Some(surface) = &tab.surface {
            return Some(if surface.showing {
                ViewMode::Preview
            } else {
                ViewMode::Rendered
            });
        }
        match &tab.editor {
            TabEditor::Text(editor) => editor.read(cx).view_mode(),
            _ => None,
        }
    }

    /// Shows the active file as source, or rendered again, and remembers the choice for the file.
    fn toggle_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active.filter(|ix| *ix < self.tabs.len()) else {
            return;
        };
        let Some(mode) = self.active_view_mode(cx) else {
            return;
        };
        if self.tabs[ix].surface.is_some() {
            let target = if mode == ViewMode::Preview {
                ViewMode::Rendered
            } else {
                ViewMode::Preview
            };
            self.set_view_mode(ix, target, window, cx);
            return;
        }
        let last = match &self.tabs[ix].editor {
            TabEditor::Text(editor) => editor.read(cx).last_page_mode(),
            _ => ViewMode::Rendered,
        };
        self.set_view_mode(ix, next_after_toggle(mode, last), window, cx);
    }

    fn set_view_mode(
        &mut self,
        ix: usize,
        mode: ViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        if tab.surface.is_some() {
            // Preview and Edit are not remembered: the file opens in Preview.
            self.set_surface_preview(ix, mode == ViewMode::Preview, window, cx);
            return;
        }
        let TabEditor::Text(editor) = &tab.editor else {
            return;
        };
        editor.update(cx, |editor, cx| editor.set_view_mode(mode, window, cx));
        // A tab that cannot show a preview (no preview mode, or no page yet) does not take
        // Preview, so it is not remembered as one.
        let mode = if mode == ViewMode::Preview
            && editor.read(cx).view_mode() != Some(ViewMode::Preview)
        {
            ViewMode::Rendered
        } else {
            mode
        };
        if let Some(path) = tab.path.clone() {
            remember_view(&mut self.source_view, &mut self.preview_view, &path, mode);
            self.save_session();
        }
        cx.notify();
    }

    /// Sets the menu bar again when the tabs, the recent files or the chat's visibility changed.
    fn update_menus(&mut self, window: &Window, cx: &mut Context<Self>) {
        let state = self.menu_state(window, cx);
        if self.menu_state.as_ref() != Some(&state) {
            cx.set_menus(crate::menus::app_menus(&state));
            self.chrome.sync_menus(&state, cx);
            self.menu_state = Some(state);
        }
    }

    fn activate_relative(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len() as isize;
        if count == 0 {
            return;
        }
        let current = self.active.unwrap_or(0) as isize;
        let next = (current + step).rem_euclid(count) as usize;
        self.activate(next, window, cx);
    }

    fn revert_to_saved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active.and_then(|ix| self.tabs.get(ix)) {
            let id = tab.id;
            self.reload_from_disk(id, window, cx);
        }
    }

    fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = format!(
            "Version {}. An editor for any file type, with one chat per file.",
            env!("CARGO_PKG_VERSION")
        );
        drop(crate::alert::prompt(
            window,
            PromptLevel::Info,
            "Margin",
            Some(&detail),
            &["OK"],
            cx,
        ));
    }

    /// "Check for Updates…": checks now, whatever "Update automatically" says, and answers.
    pub fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let check = crate::update::Updates::check_now(cx);
        cx.spawn_in(window, async move |_, cx| {
            let outcome = check.await;
            cx.update(|window, cx| {
                let (message, detail) = crate::update::check::answer(&outcome, cx);
                drop(crate::alert::prompt(
                    window,
                    PromptLevel::Info,
                    &message,
                    detail.as_deref(),
                    &["OK"],
                    cx,
                ));
            })
            .ok();
        })
        .detach();
    }

    /// The banner's What's new: the notes of the release it offers, as plain text.
    fn show_whats_new(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(manifest) = cx.global::<crate::update::Updates>().banner().cloned() else {
            return;
        };
        let title = format!("What's new in Margin {}", manifest.version);
        let notes = if manifest.notes.trim().is_empty() {
            "The release has no notes.".to_string()
        } else {
            manifest.notes.trim().to_string()
        };
        drop(crate::alert::prompt(
            window,
            PromptLevel::Info,
            &title,
            Some(&notes),
            &["OK"],
            cx,
        ));
    }

    /// The bar under the title bar when a newer version is out: 36 px like the other banners.
    fn render_update_banner(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (kind, manifest) = {
            let (kind, manifest) = cx.try_global::<crate::update::Updates>()?.banner_kind()?;
            (kind, manifest.clone())
        };
        let url = manifest.release_url.clone();
        let text = match kind {
            BannerKind::Available => format!("Margin {} is available.", manifest.version),
            BannerKind::Ready => format!("Margin {} is ready.", manifest.version),
            BannerKind::CantInstall => format!(
                "Margin {} is available. Margin can't update itself in this folder.",
                manifest.version
            ),
        };
        let action = match kind {
            BannerKind::Ready => button(
                "update-restart",
                "Restart to update",
                ButtonStyle::Secondary,
                t,
            )
            .on_click(cx.listener(|this, _, window, cx| this.restart_to_update(window, cx)))
            .into_any_element(),
            _ => button("update-download", "Download", ButtonStyle::Secondary, t)
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element(),
        };
        Some(
            div()
                .id("update-banner")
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
                .child(text)
                .child(
                    div()
                        .ml_auto()
                        .flex()
                        .gap(px(8.))
                        .child(
                            button("update-whats-new", "What's new", ButtonStyle::Ghost, t)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_whats_new(window, cx)
                                })),
                        )
                        .child(action)
                        .child(
                            button("update-later", "Later", ButtonStyle::Ghost, t).on_click(
                                cx.listener(|_, _, _, cx| {
                                    crate::update::Updates::dismiss(cx);
                                }),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }

    // Rendering

    fn render_titlebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::tokens(cx).clone();
        let has_tabs = !self.tabs.is_empty();
        let bar = div()
            .id("titlebar")
            .h(TITLEBAR_HEIGHT)
            .flex_none()
            .flex()
            .flex_row()
            .bg(t.bg_titlebar)
            .border_b_1()
            .border_color(t.border);
        // Room for the traffic lights (macOS) or the menu button (Windows).
        let zoom = crate::zoom::Zoom::percent(cx) as f32 / 100.0;
        let lights_width = self.chrome.leading_width(zoom);
        let lights = self
            .window_drag_area(div().id("lights").w(lights_width).h_full().flex_none(), cx)
            .children(self.chrome.leading());
        if !has_tabs {
            let title = self.window_drag_area(
                div()
                    .id("title")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child("Margin"),
                cx,
            );
            // No "+" without tabs: the first-launch screen's New file entry opens the menu.
            return bar
                .child(lights)
                .child(title)
                .child(
                    div()
                        .w(lights_width)
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_end()
                        .children(self.render_zoom_indicator(&t, cx)),
                )
                .children(self.chrome.trailing(window, &t))
                .into_any_element();
        }
        let tabs: Vec<AnyElement> = (0..self.tabs.len())
            .map(|ix| self.render_tab(ix, &t, window, cx).into_any_element())
            .collect();
        // The "+" sits right after the last tab and stays in view when the tabs scroll.
        let new_file = self.render_new_file_button(&t, window, cx);
        let (fade_left, fade_right) =
            edge_fades(self.tabs_scroll.offset().x, self.tabs_scroll.max_offset().x);
        let fade = |left: bool| {
            let (from, to) = (t.bg_titlebar, t.bg_titlebar.opacity(0.));
            let (start, end) = if left { (from, to) } else { (to, from) };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(TAB_FADE_WIDTH)
                .when(left, |this| this.left_0())
                .when(!left, |this| this.right_0())
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(start, 0.),
                    linear_color_stop(end, 1.),
                ))
        };
        let filler = self
            .window_drag_area(div().id("titlebar-fill").flex_1().h_full(), cx)
            .drag_over::<DraggedTab>(|style, _, _, _| style)
            .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| {
                let end = this.tabs.len();
                this.move_tab(dragged.id, end, cx);
            }));
        let history_open = self
            .active
            .and_then(|ix| self.tabs.get(ix))
            .is_some_and(|tab| tab.chat.read(cx).history_open());
        let fill_strong = t.fill_strong;
        let history_button = div()
            .id("history-button")
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .when(history_open, |this| this.bg(fill_strong))
            .hover(move |s| s.bg(fill_strong))
            .child(crate::chat::clock_icon(t.text_2, 14.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_history(cx)));
        let chat_shown = !self.chat_hidden;
        let chat_button = div()
            .id("chat-button")
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .when(chat_shown, |this| this.bg(fill_strong))
            .hover(move |s| s.bg(fill_strong))
            .child(
                gpui::svg()
                    .path(crate::assets::CHAT)
                    .size(px(15.))
                    .text_color(t.text_2),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(if chat_shown {
                    "Hide Chat"
                } else {
                    "Show Chat"
                })
                .key_binding(
                    gpui_component::kbd::Kbd::new(crate::keys::keystroke(cx, "alt-secondary-b"))
                        .into(),
                )
                .build(window, cx)
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.chat_hidden = !this.chat_hidden;
                cx.notify();
            }));
        let view_switch = self
            .active_view_mode(cx)
            .map(|mode| self.render_view_switch(mode, &t, cx));
        bar.child(lights)
            .child(
                div()
                    .relative()
                    .flex_shrink(1.)
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .child(
                        div()
                            .id("tabs")
                            .flex_shrink(1.)
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .overflow_x_scroll()
                            .track_scroll(&self.tabs_scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .children(tabs),
                    )
                    .when(fade_left, |this| this.child(fade(true)))
                    .when(fade_right, |this| this.child(fade(false))),
            )
            .child(new_file)
            .child(filler)
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .children(self.render_zoom_indicator(&t, cx))
                    .children(view_switch)
                    .child(history_button)
                    .child(chat_button),
            )
            .children(self.chrome.trailing(window, &t))
            .into_any_element()
    }

    /// The Rendered and Source buttons for a tab with a rendered mode, left of the history clock.
    fn render_view_switch(&self, mode: ViewMode, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let source_tip = self.active_source_label(cx).unwrap_or_default();
        let fill_strong = t.fill_strong;
        let fill = t.fill;
        let button =
            |id: &'static str, active: bool, icon: AnyElement, tip: String, target: ViewMode| {
                div()
                    .id(id)
                    .w(px(24.))
                    .h(px(22.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(active, |this| this.bg(fill_strong))
                    .when(!active, |this| this.hover(move |s| s.bg(fill)))
                    .child(icon)
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone())
                            .key_binding(
                                gpui_component::kbd::Kbd::new(crate::keys::keystroke(
                                    cx,
                                    "alt-secondary-u",
                                ))
                                .into(),
                            )
                            .build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if let Some(ix) = this.active {
                            this.set_view_mode(ix, target, window, cx);
                        }
                    }))
            };
        let color = |active: bool| if active { t.text } else { t.text_2 };
        let surface = self
            .active
            .and_then(|ix| self.tabs.get(ix))
            .is_some_and(|tab| tab.surface.is_some());
        let has_preview = self
            .active_text_editor()
            .is_some_and(|e| e.read(cx).has_preview());
        let buttons = if surface {
            surface_switch_buttons()
        } else {
            view_switch_buttons(has_preview)
        };
        let mut row = div().flex().gap(px(2.));
        for &(id, target) in buttons {
            let active = mode == target;
            let (icon, tip) = match id {
                "view-preview" => (crate::assets::EYE, "Preview".to_string()),
                "view-edit" => (crate::assets::PENCIL, "Edit".to_string()),
                "view-source" => (crate::assets::SOURCE, format!("{source_tip} source")),
                _ => (crate::assets::RENDERED, "Rendered".to_string()),
            };
            let icon = gpui::svg()
                .path(icon)
                .size(px(15.))
                .text_color(color(active))
                .into_any_element();
            row = row.child(button(id, active, icon, tip, target));
        }
        row.into_any_element()
    }

    /// The zoom level, for a moment after it changes, as Chrome's zoom bubble.
    fn render_zoom_indicator(&self, t: &Tokens, cx: &App) -> Option<AnyElement> {
        if !crate::zoom::Zoom::showing(cx) {
            return None;
        }
        Some(
            div()
                .id("zoom-indicator")
                .px(px(7.))
                .py(px(2.))
                .rounded(px(5.))
                .bg(t.fill_strong)
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_2)
                .child(format!("{}%", crate::zoom::Zoom::percent(cx)))
                .into_any_element(),
        )
    }

    /// Lets the person drag the window by `element`, and zoom it with a
    /// double click, as the native title bar does.
    fn window_drag_area(
        &self,
        element: gpui::Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        self.chrome
            .drag_area(element)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, _| {
                    if event.click_count == 2 {
                        // The Linux platform layer has no native title bar to ask.
                        #[cfg(target_os = "linux")]
                        window.zoom_window();
                        #[cfg(not(target_os = "linux"))]
                        window.titlebar_double_click();
                    } else {
                        this.moving_window = true;
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.moving_window = false),
            )
            .on_mouse_move(cx.listener(|this, _: &MouseMoveEvent, window, _| {
                if this.moving_window {
                    this.moving_window = false;
                    window.start_window_move();
                }
            }))
    }

    fn render_tab(
        &mut self,
        ix: usize,
        t: &Tokens,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab = &self.tabs[ix];
        let id = tab.id;
        let is_active = self.active == Some(ix);
        let dirty = tab.is_dirty(cx);
        let name: SharedString = tab.name().into();
        let badge_path = tab
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from(&tab.untitled_name));
        let b = icons::badge_for(&badge_path, cx);
        let name_w = tab_name_width(&name, t, window);
        // Badge, name, close slot, the two gaps and the padding on both sides.
        let full_w = name_w + px(8. + 14. + 7. + 7. + 16. + 6.);
        let dragged = DraggedTab {
            id,
            name: name.clone(),
            badge_letter: b.letter.clone(),
            badge_color: b.color,
        };
        let close_color = t.text_3;
        let hover_text = t.text;
        let fill = t.fill;
        let close = div()
            .id(("close", id.0))
            .size(px(16.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_size(px(11.))
            .text_color(close_color)
            .when(dirty, |this| {
                this.child(div().size(px(7.)).rounded_full().bg(t.text_2))
            })
            .when(!dirty, |this| {
                // The slot is always reserved, so a tab keeps its width under the pointer.
                this.child(
                    div()
                        .when(!is_active, |this| this.invisible())
                        .group_hover("tab", |style| style.visible())
                        .child("✕"),
                )
            })
            .hover(move |style| style.bg(fill).text_color(hover_text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.close_tab(id, window, cx);
            }));

        let file_path = tab.file_path().map(Path::to_path_buf);
        let can_rename = self.can_rename(ix, cx);
        let rename_field = self.render_rename_field(id, t, cx);
        let view = cx.entity().downgrade();
        // The tooltip shows the full path (an untitled tab, its name). There is no breadcrumb bar.
        let full_path: SharedString = tab
            .file_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| tab.name())
            .into();
        div()
            .id(("tab", id.0))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(full_path.clone()).build(window, cx)
            })
            .group("tab")
            .relative()
            .h(px(26.))
            .rounded(px(6.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(7.))
            .pl(px(8.))
            .pr(px(6.))
            .text_size(px(12.5))
            .text_color(if is_active { t.text } else { t.text_2 })
            // Both states measure the name at weight 500, so the width never depends on
            // which tab is active.
            .font_weight(FontWeight::MEDIUM)
            .when(is_active, |this| this.bg(t.fill_strong).flex_none())
            .when(!is_active, |this| {
                this.hover(move |style| style.bg(fill))
                    .flex_shrink(1.)
                    .min_w(TAB_MIN_WIDTH.min(full_w))
            })
            .child(badge(b.letter, b.color))
            .child(match rename_field {
                Some(field) => field,
                None => div()
                    .w(name_w)
                    .flex_shrink(1.)
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .child(name)
                    .into_any_element(),
            })
            .child(close)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if let Some(ix) = this.index_of(id) {
                    this.activate(ix, window, cx);
                }
            }))
            .on_drag(dragged, |dragged, _offset: Point<Pixels>, _, cx| {
                cx.new(|_| dragged.clone())
            })
            .drag_over::<DraggedTab>(move |style, _, _, _| style.bg(fill))
            .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| {
                if let Some(to) = this.index_of(id) {
                    this.move_tab(dragged.id, to, cx);
                }
            }))
            // Right click: show the file in Finder or copy its path. An untitled tab has neither.
            .context_menu(move |menu, _, _| {
                let reveal = file_path.clone();
                let copy = file_path.clone();
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Rename…")
                        .icon(gpui_component::Icon::empty().path(crate::assets::PENCIL))
                        .disabled(!can_rename)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.start_rename(id, window, cx))
                                .ok();
                        }),
                )
                .item(
                    PopupMenuItem::new("Show in Finder")
                        .icon(gpui_component::Icon::empty().path(crate::assets::FOLDER_OPEN))
                        .disabled(reveal.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &reveal {
                                cx.reveal_path(path);
                            }
                        }),
                )
                .item(
                    PopupMenuItem::new("Copy Path")
                        .icon(gpui_component::Icon::empty().path(crate::assets::COPY))
                        .disabled(copy.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &copy {
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    path.display().to_string(),
                                ));
                            }
                        }),
                )
            })
    }

    fn render_banner(&self, tab: &Tab, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let id = tab.id;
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
            .child(format!("{} changed on disk.", tab.name()))
            .child(
                div()
                    .text_color(t.text_2)
                    .child("You have unsaved changes."),
            )
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button("reload", "Reload", ButtonStyle::Secondary, t).on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.reload_from_disk(id, window, cx)
                            }),
                        ),
                    )
                    .child(
                        button("keep", "Keep mine", ButtonStyle::Ghost, t)
                            .on_click(cx.listener(move |this, _, _, cx| this.keep_mine(id, cx))),
                    ),
            )
    }

    fn render_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::tokens(cx).clone();
        let Some(ix) = self.active.filter(|ix| *ix < self.tabs.len()) else {
            return self.render_start(&t, cx);
        };
        let tab = &self.tabs[ix];
        let editor: AnyElement = match &tab.editor {
            TabEditor::Text(editor) => editor.clone().into_any_element(),
            TabEditor::Extension(view) => match tab.surface.as_ref().filter(|s| s.showing) {
                Some(surface) => surface.media.clone().into_any_element(),
                None => view.clone().into_any_element(),
            },
            TabEditor::Install(id) => self.render_install_card(ix, id, &t, cx),
            TabEditor::Preview(preview) => self.render_preview(ix, preview.clone(), &t, cx),
            TabEditor::Unsupported => self.render_no_editor(ix, &t, cx),
        };
        let max_chat = (window.viewport_size().width.as_f32() - 320.).max(CHAT_MIN);
        let chat_width = self.chat_width.min(max_chat);
        let side = crate::settings::get(cx).chat_side;
        let editor_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .when(tab.disk_changed, |this| {
                this.child(self.render_banner(tab, &t, cx))
            })
            .when(tab.missing, |this| {
                this.child(self.render_missing_banner(tab, &t))
            })
            .children(self.render_recovered_note(tab, &t, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .capture_action(cx.listener(|this, _: &gpui_component::input::Undo, _, cx| {
                        if this.undo_last_turn(cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &gpui_component::input::Redo, _, cx| {
                        if this.redo_last_turn(cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .child(editor),
            )
            .into_any_element();
        if self.chat_hidden {
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(editor_pane)
                .into_any_element();
        }
        // The split handle: a hairline with a wider grab area, between the editor and the chat.
        let handle = div()
            .w(px(1.))
            .h_full()
            .flex_none()
            .bg(t.border)
            .relative()
            .child(
                div()
                    .id("split")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-3.))
                    .w(px(7.))
                    .cursor_col_resize()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing_chat = true;
                            cx.stop_propagation();
                        }),
                    ),
            )
            .into_any_element();
        let chat_pane = div()
            .id("chat-pane")
            .debug_selector(|| "chat-pane".into())
            .w(px(chat_width))
            .flex_none()
            .h_full()
            .overflow_hidden()
            .child(tab.chat.clone())
            .into_any_element();
        let panes = match side {
            ChatSide::Right => vec![editor_pane, handle, chat_pane],
            ChatSide::Left => vec![chat_pane, handle, editor_pane],
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .children(panes)
            .into_any_element()
    }
}

impl Focusable for MarginWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MarginWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::menus;
        self.update_menus(window, cx);
        // A presentation fills the display at its real resolution, whatever the zoom.
        crate::zoom::sync_window(window, self.presenting.is_some(), cx);
        let zoom = crate::zoom::Zoom::percent(cx);
        let has_tab = self.active.is_some_and(|ix| ix < self.tabs.len());
        let has_view_mode = self.active_view_mode(cx).is_some();
        let can_export = self.can_export(cx);
        let can_revert = self
            .active
            .and_then(|ix| self.tabs.get(ix))
            .is_some_and(|tab| {
                tab.file_path().is_some() && (tab.has_changes(cx) || tab.disk_changed)
            });
        let t = theme::tokens(cx).clone();
        let settings_open = self.settings_dialog.is_some() || self.pi_dialog.is_some();
        // The start screen's list: its keys, and Find for its filter.
        let start_list = !has_tab && !settings_open && !self.recent_rows(cx).is_empty();
        // Presentation mode shows only the presenting editor, filling the window.
        let presenting = self
            .presenting
            .as_ref()
            .and_then(|p| self.index_of(p.tab))
            .and_then(|ix| match &self.tabs[ix].editor {
                TabEditor::Extension(view) => Some(view.clone()),
                _ => None,
            });
        let content: Vec<AnyElement> = match presenting {
            Some(view) => vec![
                div()
                    .size_full()
                    .bg(gpui::black())
                    .child(view)
                    .into_any_element(),
            ],
            None => {
                let mut content = vec![self.render_titlebar(window, cx).into_any_element()];
                content.extend(self.render_update_banner(&t, cx));
                content.push(self.render_body(window, cx));
                content
            }
        };
        div()
            .id("margin")
            .key_context("Margin")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg_editor)
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .text_size(px(13.))
            .line_height(px(18.))
            .when(self.resizing_chat, |this| this.cursor_col_resize())
            // While Settings is open, the window's own shortcuts wait: ⌘W, ⌘S or ⌘1 typed in the
            // dialog must not act on the tab behind it.
            .when(!settings_open, |this| {
                this.on_action(
                    cx.listener(|this, _: &OpenFile, window, cx| this.prompt_open(window, cx)),
                )
                .on_action(cx.listener(|this, _: &NewFile, window, cx| {
                    this.toggle_new_file_menu(window, cx)
                }))
                .on_action(cx.listener(|this, _: &ToggleHistory, _, cx| this.toggle_history(cx)))
                .on_action(
                    cx.listener(|this, _: &ActivateTab1, w, cx| this.activate_number(1, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab2, w, cx| this.activate_number(2, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab3, w, cx| this.activate_number(3, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab4, w, cx| this.activate_number(4, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab5, w, cx| this.activate_number(5, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab6, w, cx| this.activate_number(6, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab7, w, cx| this.activate_number(7, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab8, w, cx| this.activate_number(8, w, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &ActivateTab9, w, cx| this.activate_number(9, w, cx)),
                )
            })
            .when(start_list, |this| {
                this.on_key_down(cx.listener(Self::start_key))
                    .on_action(cx.listener(
                        |this, _: &gpui_component::input::Search, window, cx| {
                            this.focus_start_filter(window, cx)
                        },
                    ))
            })
            .on_action(
                cx.listener(|this, _: &NewDefaultFile, window, cx| {
                    this.new_default_file(window, cx)
                }),
            )
            // Only with a tab open, so the menu items are disabled without one.
            .when(has_tab && !settings_open, |this| {
                this.on_action(
                    cx.listener(|this, _: &Save, window, cx| this.save_active(false, window, cx)),
                )
                .on_action(
                    cx.listener(|this, _: &SaveAs, window, cx| this.save_active(true, window, cx)),
                )
                .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                    if let Some(ix) = this.active {
                        let id = this.tabs[ix].id;
                        this.close_tab(id, window, cx);
                    }
                }))
                .on_action(|_: &menus::Copy, window, cx| {
                    window.dispatch_action(Box::new(gpui_component::input::Copy), cx)
                })
                .on_action(cx.listener(|this, _: &menus::ToggleChat, _, cx| {
                    this.chat_hidden = !this.chat_hidden;
                    cx.notify();
                }))
                .on_action(cx.listener(|this, _: &menus::ShowNextTab, window, cx| {
                    this.activate_relative(1, window, cx)
                }))
                .on_action(cx.listener(
                    |this, _: &menus::ShowPreviousTab, window, cx| {
                        this.activate_relative(-1, window, cx)
                    },
                ))
            })
            .when(has_view_mode, |this| {
                this.on_action(
                    cx.listener(|this, _: &ToggleSource, window, cx| {
                        this.toggle_source(window, cx)
                    }),
                )
            })
            .when(can_export && !settings_open, |this| {
                this.on_action(cx.listener(|this, action: &menus::ExportAs, window, cx| {
                    this.export_active(&action.format, window, cx)
                }))
                .on_action(cx.listener(
                    |this, _: &menus::ShowExportScreen, window, cx| {
                        this.show_export_screen(window, cx)
                    },
                ))
            })
            .when(can_revert, |this| {
                this.on_action(cx.listener(|this, _: &menus::RevertToSaved, window, cx| {
                    this.revert_to_saved(window, cx)
                }))
            })
            .on_action(
                cx.listener(|this, _: &menus::About, window, cx| this.show_about(window, cx)),
            )
            .on_action(cx.listener(|this, _: &menus::CheckForUpdates, window, cx| {
                this.check_for_updates(window, cx)
            }))
            .on_action(cx.listener(|this, _: &menus::OpenSettings, window, cx| {
                this.open_settings(Section::Appearance, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &menus::OpenAgentSettings, window, cx| {
                    this.open_settings(Section::Chat, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &menus::OpenPiSetup, window, cx| {
                let origin = if this.settings_dialog.is_some() {
                    crate::pi_dialog::Origin::Settings
                } else {
                    crate::pi_dialog::Origin::Chat
                };
                this.open_pi_setup(origin, window, cx)
            }))
            .on_action(cx.listener(|this, action: &menus::OpenRecent, window, cx| {
                this.open_paths(vec![action.path.clone()], window, cx)
            }))
            .when(!self.recent.is_empty(), |this| {
                this.on_action(cx.listener(|this, _: &menus::ClearRecent, _, cx| {
                    this.recent.clear();
                    this.save_session();
                    cx.notify();
                }))
            })
            .on_action(
                cx.listener(|this, action: &menus::ActivateTabAt, window, cx| {
                    if action.index < this.tabs.len() {
                        this.activate(action.index, window, cx);
                    }
                }),
            )
            .when(zoom < *crate::zoom::LEVELS.last().unwrap_or(&200), |this| {
                this.on_action(|_: &menus::ZoomIn, _, cx| {
                    crate::zoom::Zoom::set(crate::zoom::zoom_in(crate::zoom::Zoom::percent(cx)), cx)
                })
            })
            .when(zoom > crate::zoom::LEVELS[0], |this| {
                this.on_action(|_: &menus::ZoomOut, _, cx| {
                    crate::zoom::Zoom::set(
                        crate::zoom::zoom_out(crate::zoom::Zoom::percent(cx)),
                        cx,
                    )
                })
            })
            // Disabled at 100%, so the menu item is too.
            .when(zoom != 100, |this| {
                this.on_action(|_: &menus::ActualSize, _, cx| crate::zoom::Zoom::set(100, cx))
            })
            .on_action(cx.listener(|this, _: &menus::OpenAppMenu, window, cx| {
                this.chrome.toggle_menu(window, cx)
            }))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    this.chrome.modifiers_changed(event, window, cx)
                },
            ))
            .capture_key_down(
                cx.listener(|this, _: &gpui::KeyDownEvent, _, _| this.chrome.other_input()),
            )
            .on_action(cx.listener(|_, _: &menus::Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &menus::Zoom, window, _| window.zoom_window()))
            .on_action(
                cx.listener(|_, _: &menus::ToggleFullScreen, window, _| window.toggle_fullscreen()),
            )
            .on_action(cx.listener(|this, _: &menus::OpenHelp, window, cx| {
                this.open_paths(vec![menus::help_path()], window, cx)
            }))
            .on_action(cx.listener(|this, _: &Quit, window, cx| this.quit(window, cx)))
            .on_action(cx.listener(|this, _: &RemoveExtension, window, cx| {
                this.prompt_remove_extension(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &InstallCommand, window, cx| {
                    this.install_command(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &AddToApplicationsMenu, window, cx| {
                #[cfg(target_os = "linux")]
                this.add_to_applications_menu(window, cx);
                #[cfg(not(target_os = "linux"))]
                let _ = (this, window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.resizing_chat {
                    let x = event.position.x.as_f32();
                    let width = match crate::settings::get(cx).chat_side {
                        ChatSide::Right => window.viewport_size().width.as_f32() - x,
                        ChatSide::Left => x,
                    };
                    this.chat_width = width.clamp(CHAT_MIN, CHAT_MAX);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.moving_window = false;
                    if this.resizing_chat {
                        this.resizing_chat = false;
                        this.save_session();
                    }
                }),
            )
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(t.selection))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_paths(paths.paths().to_vec(), window, cx);
            }))
            .relative()
            .children(content)
            // Last, so the resize strips lie over the content.
            .children(self.chrome.edges(window))
            .when_some(self.settings_dialog.clone(), |this, dialog| {
                this.child(gpui::deferred(dialog).with_priority(2))
            })
            .when_some(self.pi_dialog.clone(), |this, dialog| {
                this.child(gpui::deferred(dialog).with_priority(3))
            })
    }
}

/// An extension editor's presentation mode ([`MarginWindow::set_presenting`]).
struct Presenting {
    tab: TabId,
    /// Margin put the window into full screen for it, and takes it out again.
    owns: bool,
    /// The window has been full screen since; leaving full screen then ends the presentation.
    seen_fullscreen: bool,
}

/// The full screen state presentation mode owes the window ([`MarginWindow::reconcile_fullscreen`]).
#[derive(Default)]
struct PresentScreen {
    /// Full screen (`true`) while Margin presents in a window it put there, out of it (`false`)
    /// until the window is restored after that; `None` when nothing is owed.
    wants: Option<bool>,
    /// A toggle Margin started and the window has not finished: to full screen (`true`) or out.
    toggling: Option<bool>,
    /// When the last toggle was asked for.
    toggled_at: Option<std::time::Instant>,
    /// [`MarginWindow::watch_fullscreen_toggle`] runs.
    watching: bool,
}

/// How long a full screen toggle may take before Margin asks again: longer than the animation.
const TOGGLE_RETRY: std::time::Duration = std::time::Duration::from_millis(1200);

#[derive(Clone, Copy)]
enum ButtonStyle {
    Secondary,
    Ghost,
}

fn button(
    id: &'static str,
    label: &'static str,
    style: ButtonStyle,
    t: &Tokens,
) -> gpui::Stateful<Div> {
    let (bg, fg, hover) = match style {
        ButtonStyle::Secondary => (t.fill_strong, t.text, t.fill_strong.opacity(1.5)),
        ButtonStyle::Ghost => (gpui::transparent_black(), t.text_2, t.fill),
    };
    div()
        .id(id)
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .bg(bg)
        .text_color(fg)
        .hover(move |s| s.bg(hover))
        .child(label)
}

pub fn badge(letter: impl Into<SharedString>, color: gpui::Hsla) -> impl IntoElement {
    let letter: SharedString = letter.into();
    div()
        .size(px(14.))
        .flex_none()
        .rounded(px(3.))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(7.5))
        .font_weight(FontWeight::BOLD)
        .text_color(gpui::white())
        .child(letter)
}

/// A file's modification time, size and identity, to notice changes FSEvents missed and to find
/// the file again after another program renamed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DiskStamp {
    modified: std::time::SystemTime,
    len: u64,
    identity: Option<file_identity::FileIdentity>,
}

impl DiskStamp {
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok()?,
            len: meta.len(),
            identity: file_identity::identity_of_path(path),
        })
    }
}

/// The window that handles the app-level Quit command, so quitting from the
/// menu with the window minimised still asks about unsaved changes.
pub struct QuitTarget {
    view: gpui::WeakEntity<MarginWindow>,
    window: gpui::AnyWindowHandle,
}

impl gpui::Global for QuitTarget {}

/// Quits through the Margin window when there is one.
pub fn quit_app(cx: &mut App) {
    let target = cx
        .try_global::<QuitTarget>()
        .map(|t| (t.view.clone(), t.window));
    let handled = target.is_some_and(|(view, window)| {
        window
            .update(cx, |_, window, cx| {
                view.update(cx, |this, cx| this.quit(window, cx)).is_ok()
            })
            .unwrap_or(false)
    });
    if !handled {
        cx.quit();
    }
}

/// Makes `path` absolute against the working directory and removes `.` and
/// `..` parts, without resolving symlinks, so the tab shows the name the
/// person used.
fn absolute(path: &Path) -> Result<PathBuf> {
    use std::path::Component;
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Reads up to the first 8 KiB, enough to tell text from binary.
fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::with_capacity(8192);
    std::fs::File::open(path)?
        .take(8192)
        .read_to_end(&mut head)?;
    Ok(head)
}

/// Writes through a temporary file in the same folder and renames it over
/// `path`, so a crash or a full disk never leaves a half-written file. The
/// original's permissions are kept.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.margin-save"));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::path::{Path, PathBuf};

    use futures::channel::mpsc::{UnboundedSender, unbounded};
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::editors::{TextDocument, TextKind};

    mod applications_menu;
    mod command;
    mod control;
    mod control_app;
    mod control_document;
    mod control_export;
    mod control_export_photocraft;
    mod control_tools;
    mod export;
    mod export_screen_photocraft;
    mod export_text;
    mod install_card;
    mod path_only;
    mod recovery;
    mod rename;
    mod settings_extensions;
    mod start_screen;
    mod surface_preview;
    mod tabs;
    mod text_editors;
    mod updates;

    struct Fixture {
        dir: tempfile::TempDir,
        home: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            std::fs::create_dir_all(&home).unwrap();
            Self { dir, home }
        }

        fn file(&self, name: &str, content: &[u8]) -> PathBuf {
            let path = self.dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            path
        }
    }

    fn init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
            bind_keys(cx);
            crate::menus::bind_keys(cx);
        });
    }

    /// [`init`], with the Markdown fixture loaded: the "+" menu lists Markdown only when the
    /// Markdown extension does.
    fn init_with_text_editors(cx: &mut TestAppContext) {
        init(cx);
        // The guest answers on a thread of its own.
        cx.executor().allow_parking();
        cx.update(|cx| crate::extensions::init_fixtures(&["markdown"], cx));
    }

    /// [`init`], with the Media fixture loaded: the preview opens the types its manifest
    /// declares and only while it is loaded.
    fn init_with_media(cx: &mut TestAppContext) {
        init(cx);
        // The media guest answers on a thread of its own.
        cx.executor().allow_parking();
        cx.update(|cx| crate::extensions::init_fixtures(&["media"], cx));
    }

    #[test]
    fn the_switch_has_three_buttons_with_a_preview_and_two_without() {
        use ViewMode::*;
        assert_eq!(
            view_switch_buttons(true)
                .iter()
                .map(|b| b.1)
                .collect::<Vec<_>>(),
            [Preview, Rendered, Source]
        );
        assert_eq!(
            view_switch_buttons(false)
                .iter()
                .map(|b| b.1)
                .collect::<Vec<_>>(),
            [Rendered, Source]
        );
    }

    #[test]
    fn the_toggle_returns_to_the_mode_the_tab_came_from() {
        use ViewMode::*;
        assert_eq!(next_after_toggle(Rendered, Rendered), Source);
        assert_eq!(next_after_toggle(Preview, Preview), Source);
        assert_eq!(next_after_toggle(Source, Preview), Preview);
        assert_eq!(next_after_toggle(Source, Rendered), Rendered);
        assert_eq!(next_after_toggle(Source, Source), Rendered);
    }

    #[test]
    fn a_file_opens_in_the_mode_it_was_left_in() {
        use ViewMode::*;
        let (a, b) = (PathBuf::from("/x/a.html"), PathBuf::from("/x/b.html"));
        let (source, preview) = (vec![a.clone()], vec![b.clone()]);
        assert_eq!(opening_mode(Some(&a), &source, &preview), Source);
        assert_eq!(opening_mode(Some(&b), &source, &preview), Preview);
        // Opened for the first time: Edit.
        let c = PathBuf::from("/x/c.html");
        assert_eq!(opening_mode(Some(&c), &source, &preview), Rendered);
        // A new untitled tab opens in its visual view too, with or without a preview.
        assert_eq!(opening_mode(None, &source, &preview), Rendered);
        // A saved drawing the person switched to Source opens in Source.
        let drawing = PathBuf::from("/x/d.excalidraw");
        assert_eq!(
            opening_mode(Some(&drawing), std::slice::from_ref(&drawing), &[]),
            Source
        );
        assert_eq!(opening_mode(Some(&drawing), &[], &[]), Rendered);
    }

    #[test]
    fn a_path_is_in_at_most_one_of_source_and_preview() {
        use ViewMode::*;
        let path = PathBuf::from("/x/a.html");
        let (mut source, mut preview) = (Vec::new(), Vec::new());
        remember_view(&mut source, &mut preview, &path, Preview);
        assert_eq!((source.len(), preview.len()), (0, 1));
        remember_view(&mut source, &mut preview, &path, Source);
        assert_eq!((source.len(), preview.len()), (1, 0));
        remember_view(&mut source, &mut preview, &path, Rendered);
        assert_eq!((source.len(), preview.len()), (0, 0));
    }

    #[gpui::test]
    fn tab_and_shift_tab_reach_an_extension_editor_and_focus_stays(cx: &mut TestAppContext) {
        use margin_editor_protocol::protocol::{InputEvent, Modifiers};
        init(cx);
        let f = Fixture::new();
        let board = f.file("plan.board", b"board");
        // An editor whose executable is missing: the tab stops, but it still takes the keys.
        let editor = crate::extensions::manifest::FileEditor {
            id: "test.board".into(),
            extension: "test".into(),
            label: "Test".into(),
            extensions: vec!["board".into()],
            file_names: Vec::new(),
            writes: Vec::new(),
            executable: f.dir.path().join("missing"),
            tools: Vec::new(),
            create: Vec::new(),

            ..Default::default()
        };
        cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
        let home = f.home.clone();
        let (_tx, rx) = unbounded();
        let margin = std::rc::Rc::new(std::cell::RefCell::new(None));
        let slot = margin.clone();
        // Inside gpui-component's Root, as main.rs builds the window: Root binds Tab to focus
        // cycling.
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let view = cx.new(|cx| MarginWindow::new(home, vec![board], rx, window, cx));
            *slot.borrow_mut() = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        cx.run_until_parked();
        let margin: Entity<MarginWindow> = margin.borrow().clone().unwrap();
        let ext = margin
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        cx.update(|window, cx| {
            let handle = ext.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        });
        cx.simulate_keystrokes("tab shift-tab");
        let downs: Vec<InputEvent> = ext.read_with(cx, |view, _| {
            view.forwarded_keys()
                .iter()
                .filter(|e| matches!(e, InputEvent::KeyDown { .. }))
                .cloned()
                .collect()
        });
        let tab = |shift| InputEvent::KeyDown {
            key: "tab".into(),
            mods: Modifiers {
                shift,
                ..Modifiers::default()
            },
            repeat: false,
        };
        assert_eq!(downs, vec![tab(false), tab(true)]);
        cx.update(|window, cx| {
            assert!(
                ext.read(cx).focus_handle(cx).is_focused(window),
                "focus left the tab"
            );
        });
    }

    #[gpui::test]
    fn files_dropped_on_an_extension_that_takes_none_open_as_tabs(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let board = f.file("plan.board", b"board");
        let notes = f.file("notes.md", b"# Notes\n");
        let photo = f.file("photo.md", b"photo\n");
        // An editor whose executable is missing: it declared no `files.drop`.
        let editor = crate::extensions::manifest::FileEditor {
            id: "test.board".into(),
            extension: "test".into(),
            label: "Test".into(),
            extensions: vec!["board".into()],
            file_names: Vec::new(),
            writes: Vec::new(),
            executable: f.dir.path().join("missing"),
            tools: Vec::new(),
            create: Vec::new(),

            ..Default::default()
        };
        cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
        let (view, cx, _tx) = open(cx, &f.home, vec![board]);
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        assert!(!ext.read_with(cx, |ext, _| ext.takes_drops()));
        // Let go over the middle of the editor area, as Finder's drop arrives.
        let bounds = cx.update(|window, _| window.bounds());
        let position = gpui::point(bounds.size.width / 3., bounds.size.height / 2.);
        cx.update(|window, cx| {
            for event in [
                gpui::FileDropEvent::Entered {
                    position,
                    paths: ExternalPaths(vec![notes.clone()].into()),
                },
                gpui::FileDropEvent::Pending { position },
                gpui::FileDropEvent::Submit { position },
            ] {
                window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
            }
        });
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["plan.board", "notes.md"]);

        // Files an editor that takes drops hands back (`dropRefused`) open the same way.
        ext.update(cx, |_, cx| {
            cx.emit(crate::extensions::ExtensionViewEvent::OpenFiles(vec![
                photo,
            ]))
        });
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["plan.board", "notes.md", "photo.md"]);
    }

    #[gpui::test]
    fn margin_shortcuts_are_never_forwarded_to_an_extension_editor(cx: &mut TestAppContext) {
        init(cx);
        cx.update(|cx| {
            let os = cx.platform_info().os;
            let owns = |key: &'static str| {
                let keystroke = gpui::Keystroke::parse_with_os(key, os).unwrap();
                crate::extensions::view::margin_owns(&keystroke, cx)
            };
            for key in [
                "secondary-s",
                "secondary-shift-s",
                "secondary-n",
                "secondary-o",
                "secondary-w",
                "secondary-q",
                "secondary-y",
                "secondary-1",
                "secondary-9",
            ] {
                assert!(owns(key), "{key} is Margin's");
            }
            // Editing keys and the editor's own shortcuts still reach it, even where a
            // gpui-component input binds them in its own context.
            for key in [
                "a",
                "backspace",
                "left",
                "secondary-a",
                "secondary-z",
                "secondary-c",
                "shift-1",
                "q",
            ] {
                assert!(!owns(key), "{key} goes to the editor");
            }
        });
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        home: &Path,
        paths: Vec<PathBuf>,
    ) -> (
        Entity<MarginWindow>,
        &'a mut VisualTestContext,
        UnboundedSender<Vec<PathBuf>>,
    ) {
        let (tx, rx) = unbounded();
        let home = home.to_path_buf();
        let (view, cx) =
            cx.add_window_view(move |window, cx| MarginWindow::new(home, paths, rx, window, cx));
        cx.run_until_parked();
        (view, cx, tx)
    }

    fn type_text(view: &Entity<MarginWindow>, text: &str, cx: &mut VisualTestContext) {
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let state = editor.read_with(cx, |editor, _| editor.state().clone());
        let text = text.to_string();
        cx.update(|window, cx| state.update(cx, |state, cx| state.insert(text, window, cx)));
        cx.run_until_parked();
    }

    fn tab_names(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
        view.read_with(cx, |this, _| this.tabs.iter().map(Tab::name).collect())
    }

    fn active_dirty(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> bool {
        view.read_with(cx, |this, cx| this.tabs[this.active.unwrap()].is_dirty(cx))
    }

    #[gpui::test]
    fn picks_editors_and_focuses_open_files(cx: &mut TestAppContext) {
        init(cx);
        // A Markdown extension opens .md, and a Code extension gives .rs its language.
        cx.executor().allow_parking();
        cx.update(|cx| crate::extensions::init_fixtures(&["markdown", "code"], cx));
        let f = Fixture::new();
        let md = f.file("notes.md", b"# Notes\n");
        let rs = f.file("lib.rs", b"fn main() {}\n");
        let txt = f.file("todo.txt", b"milk\n");
        let xlsx = f.file("budget.xlsx", b"PK\x03\x04\0\0");
        let (view, cx, _tx) = open(cx, &f.home, vec![md.clone(), rs, txt, xlsx]);
        assert_eq!(
            tab_names(&view, cx),
            ["notes.md", "lib.rs", "todo.txt", "budget.xlsx"]
        );
        view.read_with(cx, |this, cx| {
            let kinds: Vec<EditorKind> = this
                .tabs
                .iter()
                .map(|t| match &t.editor {
                    TabEditor::Text(editor) => EditorKind::Text(editor.read(cx).kind()),
                    TabEditor::Extension(_) => EditorKind::Extension(0),
                    TabEditor::Install(_) => EditorKind::Install,
                    TabEditor::Preview(p) => EditorKind::Preview(p.read(cx).kind()),
                    TabEditor::Unsupported => EditorKind::Unsupported,
                })
                .collect();
            assert_eq!(
                kinds,
                [
                    EditorKind::Text(TextKind::Code("markdown")),
                    EditorKind::Text(TextKind::Code("rust")),
                    EditorKind::Text(TextKind::Plain),
                    EditorKind::Unsupported,
                ]
            );
            assert_eq!(this.active, Some(3));
        });

        // Opening an open file focuses its tab instead of adding one.
        view.update_in(cx, |this, window, cx| this.open_path(&md, window, cx))
            .unwrap();
        view.read_with(cx, |this, _| {
            assert_eq!(this.tabs.len(), 4);
            assert_eq!(this.active, Some(0));
        });
    }

    #[gpui::test]
    fn html_opens_in_its_web_extension_and_the_core_applies_only_the_pages_bytes(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        load_html_extension(&f, cx);
        let page = "\u{feff}<!doctype html>\r\n<html>\r\n<body>\r\n  <h1>Coffee</h1>\r\n  <p class=\"lede\">Pause or cancel\r\n    whenever you like.</p>\r\n  <p>Gone</p>\r\n</body>\r\n</html>\r\n";
        let html = f.file("index.html", page.as_bytes());
        let (view, cx, _tx) = open(cx, &f.home, vec![html]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        editor.read_with(cx, |editor, cx| {
            assert_eq!(editor.kind(), TextKind::Code("html"));
            // GPUI's test platform has no native views, so there is no rendered page and the
            // tab shows the source.
            assert!(!editor.can_render(cx));
            assert!(!editor.is_rendered());
        });
        let page_view = editor
            .read_with(cx, |e, _| e.page().cloned())
            .expect("the bundled html extension is the page");
        let text = |cx: &mut VisualTestContext| editor.read_with(cx, |e, cx| e.text(cx));
        let send = |json: String, cx: &mut VisualTestContext| {
            page_view.update_in(cx, |h, window, cx| h.receive(&json, window, cx))
        };
        let version = |cx: &mut VisualTestContext| page_view.read_with(cx, |h, _| h.version());

        // A selection in the page selects its bytes in the source.
        let start = page.find("<p class").unwrap();
        let end = page.find("</p>").unwrap() + 4;
        send(
            format!(
                r#"{{"t":"selection","range":[{start},{end}],"label":"body > p.lede","address":"p.lede"}}"#
            ),
            cx,
        );
        page_view.read_with(cx, |h, _| {
            let selection = h.selection().unwrap();
            assert_eq!(selection.range, Some(start..end));
            assert_eq!(selection.address.as_deref(), Some("p.lede"));
        });
        editor.read_with(cx, |e, cx| {
            assert_eq!(e.state().read(cx).selected_range(), start..end);
        });

        // An in-place edit changes only those bytes; everything else stays byte for byte.
        let from = page.find("Pause or").unwrap() + "Pause".len();
        let v = version(cx);
        send(
            format!(r#"{{"t":"replace","base":{v},"range":[{from},{from}],"text":", skip"}}"#),
            cx,
        );
        assert_eq!(text(cx), page.replace("Pause or", "Pause, skip or"));
        assert!(active_dirty(&view, cx));
        assert_eq!(version(cx), v + 1, "the page hears of its own edit");

        // ⌘Z puts it back as one step of the source's history, and ⇧⌘Z does it again.
        let undo = |redo: bool, cx: &mut VisualTestContext| {
            editor.update_in(cx, |editor, window, cx| {
                let focus = editor.state().read(cx).focus_handle(cx);
                if redo {
                    focus.dispatch_action(&gpui_component::input::Redo, window, cx);
                } else {
                    focus.dispatch_action(&gpui_component::input::Undo, window, cx);
                }
            })
        };
        undo(false, cx);
        assert_eq!(text(cx), page);
        undo(true, cx);
        assert_eq!(text(cx), page.replace("Pause or", "Pause, skip or"));

        // An edit computed from an older text is refused: the page is handed the text again.
        let before = text(cx);
        send(
            format!(r#"{{"t":"replace","base":{},"range":[0,3],"text":""}}"#, v),
            cx,
        );
        assert_eq!(text(cx), before);
        // So is one outside the text, or inside a character.
        let v = version(cx);
        send(
            format!(r#"{{"t":"replace","base":{v},"range":[0,99999],"text":""}}"#),
            cx,
        );
        send(
            format!(r#"{{"t":"replace","base":{v},"range":[1,2],"text":""}}"#),
            cx,
        );
        assert_eq!(text(cx), before);

        // A delete removes the second paragraph's whole line, as one step.
        let line = "  <p>Gone</p>\r\n";
        let at = before.find(line).unwrap();
        send(
            format!(
                r#"{{"t":"replace","base":{v},"range":[{at},{}],"text":""}}"#,
                at + line.len()
            ),
            cx,
        );
        assert_eq!(text(cx), before.replace(line, ""));
        undo(false, cx);
        assert_eq!(text(cx), before);

        // A page that cannot go on says so, and the tab shows its text with the Reload card.
        page_view.read_with(cx, |h, _| assert!(!h.is_stopped()));
        send(r#"{"t":"failed","message":"x"}"#.to_string(), cx);
        page_view.read_with(cx, |h, _| assert!(h.is_stopped()));
        assert_eq!(text(cx), before);
    }

    #[gpui::test]
    fn edit_marks_dirty_and_save_writes_and_clears(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let md = f.file("notes.md", b"# Notes\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![md.clone()]);
        assert!(!active_dirty(&view, cx));
        type_text(&view, "Hello. ", cx);
        assert!(active_dirty(&view, cx));
        cx.dispatch_action(Save);
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&md).unwrap(), "Hello. # Notes\n");
        assert!(!active_dirty(&view, cx));
    }

    #[gpui::test]
    fn close_dirty_tab_asks_save_dont_save_cancel(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"a\n");
        let b = f.file("b.md", b"b\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![a.clone(), b.clone()]);

        // b.md is active. Edit it and press ⌘W.
        type_text(&view, "x", cx);
        cx.simulate_keystrokes("secondary-w");
        let (message, detail) = cx.pending_prompt().expect("a save prompt");
        assert_eq!(message, "Do you want to save the changes you made to b.md?");
        assert_eq!(detail, "Your changes will be lost if you don't save them.");

        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["a.md", "b.md"]);

        cx.simulate_keystrokes("secondary-w");
        cx.simulate_prompt_answer("Save");
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["a.md"]);
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "xb\n");

        type_text(&view, "y", cx);
        cx.simulate_keystrokes("secondary-w");
        cx.simulate_prompt_answer("Don't save");
        cx.run_until_parked();
        assert!(tab_names(&view, cx).is_empty());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a\n");
    }

    #[gpui::test]
    fn clean_tab_closes_without_asking(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"a\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![a]);
        cx.simulate_keystrokes("secondary-w");
        assert!(!cx.has_pending_prompt());
        assert!(tab_names(&view, cx).is_empty());
    }

    #[gpui::test]
    fn disk_change_reloads_clean_tab_and_flags_dirty_tab(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"one\n");
        let b = f.file("b.md", b"two\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![a.clone(), b.clone()]);

        std::fs::write(&a, "one, changed\n").unwrap();
        view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
        let text = view.read_with(cx, |this, cx| match &this.tabs[0].editor {
            TabEditor::Text(editor) => editor.read(cx).text(cx),
            _ => String::new(),
        });
        assert_eq!(text, "one, changed\n");
        view.read_with(cx, |this, _| assert!(!this.tabs[0].disk_changed));

        // b.md is active and gets an unsaved edit, then changes on disk.
        type_text(&view, "mine ", cx);
        std::fs::write(&b, "theirs\n").unwrap();
        view.update_in(cx, |this, window, cx| this.on_disk_change(&b, window, cx));
        view.read_with(cx, |this, _| assert!(this.tabs[1].disk_changed));
        let id = view.read_with(cx, |this, _| this.tabs[1].id);

        view.update(cx, |this, cx| this.keep_mine(id, cx));
        view.read_with(cx, |this, _| assert!(!this.tabs[1].disk_changed));
        assert!(active_dirty(&view, cx));

        view.update_in(cx, |this, window, cx| this.reload_from_disk(id, window, cx));
        let text = view.read_with(cx, |this, cx| {
            this.active_text_editor().unwrap().read(cx).text(cx)
        });
        assert_eq!(text, "theirs\n");
        assert!(!active_dirty(&view, cx));
    }

    #[gpui::test]
    fn activation_and_tab_switch_pick_up_missed_disk_changes(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"one\n");
        let b = f.file("b.md", b"two\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![a.clone(), b.clone()]);
        let text_of = |ix: usize, view: &Entity<MarginWindow>, cx: &mut VisualTestContext| {
            view.read_with(cx, |this, cx| match &this.tabs[ix].editor {
                TabEditor::Text(editor) => editor.read(cx).text(cx),
                _ => String::new(),
            })
        };

        // No watcher runs in tests, so these writes are "missed" events.
        // The size changes, so the stamp differs even within one mtime tick.
        std::fs::write(&a, "one, edited elsewhere\n").unwrap();
        std::fs::write(&b, "two, edited elsewhere\n").unwrap();
        assert_eq!(text_of(0, &view, cx), "one\n");

        // Coming back to the window checks every open file.
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        assert_eq!(text_of(0, &view, cx), "one, edited elsewhere\n");
        assert_eq!(text_of(1, &view, cx), "two, edited elsewhere\n");

        // Showing a tab checks that tab.
        std::fs::write(&a, "one, again and longer\n").unwrap();
        cx.simulate_keystrokes("secondary-1");
        assert_eq!(text_of(0, &view, cx), "one, again and longer\n");

        // A dirty tab gets the banner instead.
        type_text(&view, "mine ", cx);
        std::fs::write(&b, "two, theirs and much longer\n").unwrap();
        cx.simulate_keystrokes("secondary-2");
        view.read_with(cx, |this, _| assert!(!this.tabs[1].disk_changed));
        std::fs::write(&a, "x\n").unwrap();
        cx.simulate_keystrokes("secondary-1");
        view.read_with(cx, |this, _| assert!(this.tabs[0].disk_changed));
    }

    #[gpui::test]
    fn our_own_save_is_not_a_disk_change(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"one\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![a.clone()]);
        type_text(&view, "x", cx);
        cx.dispatch_action(Save);
        type_text(&view, "y", cx);
        // The watcher reports our save after we typed again.
        view.update_in(cx, |this, window, cx| this.on_disk_change(&a, window, cx));
        view.read_with(cx, |this, _| assert!(!this.tabs[0].disk_changed));
        assert!(active_dirty(&view, cx));
    }

    #[gpui::test]
    fn tabs_reorder_switch_and_restore(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"a");
        let b = f.file("b.rs", b"b");
        let c = f.file("c.txt", b"c");
        let home = f.home.clone();
        {
            let (view, cx, _tx) = open(cx, &home, vec![a.clone(), b.clone(), c.clone()]);
            // Drag c.txt to the front.
            let c_id = view.read_with(cx, |this, _| this.tabs[2].id);
            view.update(cx, |this, cx| this.move_tab(c_id, 0, cx));
            assert_eq!(tab_names(&view, cx), ["c.txt", "a.md", "b.rs"]);
            // The active tab follows the move.
            view.read_with(cx, |this, _| assert_eq!(this.active, Some(0)));

            cx.simulate_keystrokes("secondary-2");
            view.read_with(cx, |this, _| assert_eq!(this.active, Some(1)));
            cx.simulate_keystrokes("secondary-9");
            view.read_with(cx, |this, _| assert_eq!(this.active, Some(2)));
        }
        let session = Session::load(&home);
        assert_eq!(session.tabs, vec![c.clone(), a.clone(), b.clone()]);
        assert_eq!(session.active, Some(2));

        // A new window restores the same tabs in the same order.
        let (view, cx, _tx) = open(cx, &home, vec![]);
        assert_eq!(tab_names(&view, cx), ["c.txt", "a.md", "b.rs"]);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(2)));
    }

    #[gpui::test]
    fn second_launch_paths_open_as_tabs(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"a");
        let notes = f.file("notes.md", b"n");
        let (view, cx, tx) = open(cx, &f.home, vec![a.clone()]);
        tx.unbounded_send(vec![notes.clone()]).unwrap();
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["a.md", "notes.md"]);
        // Sending an open file again focuses it.
        tx.unbounded_send(vec![a]).unwrap();
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["a.md", "notes.md"]);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(0)));
    }

    fn editor_kinds(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
        view.read_with(cx, |this, _| {
            this.tabs
                .iter()
                .map(|tab| match &tab.editor {
                    TabEditor::Text(_) => "text".to_string(),
                    TabEditor::Extension(_) => "extension".to_string(),
                    TabEditor::Install(id) => format!("install {id}"),
                    TabEditor::Preview(_) => "preview".to_string(),
                    TabEditor::Unsupported => "none".to_string(),
                })
                .collect()
        })
    }

    #[gpui::test]
    fn a_file_only_the_catalog_opens_installs_in_its_tab_and_removal_brings_the_card_back(
        cx: &mut TestAppContext,
    ) {
        use crate::extensions::catalog;
        init(cx);
        let f = Fixture::new();
        let catalog = catalog::packed_for_tests(f.dir.path(), "gridcraft", "0.20.0", true);
        let installs = f.home.join("extensions");
        cx.update(|cx| {
            ExtensionHost::init_with(Vec::new(), cx);
            ExtensionHost::set_catalog_for_tests(catalog, installs.clone(), cx);
        });
        let sheet = f.file("budget.xlsx", b"PK\x03\x04\0\0");
        let csv = f.file("costs.csv", b"a,b\n1,2\n");
        let notes = f.file("notes.md", b"# Notes\n");
        let blob = f.file("blob.bin", &[0, 1, 2]);
        let (view, cx, _tx) = open(cx, &f.home, vec![notes, sheet.clone(), csv.clone(), blob]);
        // Nothing is installed: both files only GridCraft opens show its card, and a type nobody
        // opens keeps the placeholder.
        assert_eq!(
            editor_kinds(&view, cx),
            ["text", "install gridcraft", "install gridcraft", "none"]
        );
        assert!(!installs.join("gridcraft").exists());
        // The + menu has the catalog's type under More.
        let more: Vec<NewFileType> = cx.update(|_, cx| {
            new_file_types(cx)
                .into_iter()
                .filter(|k| k.install.is_some())
                .collect()
        });
        assert_eq!(more.len(), 1);
        assert_eq!(more[0].label.as_ref(), "Spreadsheet");
        assert_eq!(more[0].group.as_deref(), Some(new_file::MORE_GROUP));

        // Install, as the card's button does. Both tabs follow, in place, and the active tab stays.
        view.update_in(cx, |this, window, cx| this.activate(1, window, cx));
        cx.update(|_, cx| drop(ExtensionHost::install("gridcraft", cx)));
        cx.run_until_parked();
        assert_eq!(
            editor_kinds(&view, cx),
            ["text", "extension", "extension", "none"]
        );
        assert_eq!(
            tab_names(&view, cx),
            ["notes.md", "budget.xlsx", "costs.csv", "blob.bin"]
        );
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(1)));
        assert!(
            installs
                .join("gridcraft/0.20.0/margin-extension.json")
                .is_file()
        );
        let created: Vec<NewFileType> = cx.update(|_, cx| {
            new_file_types(cx)
                .into_iter()
                .filter(|k| k.label.as_ref() == "Spreadsheet")
                .collect()
        });
        assert_eq!(created.len(), 1);
        assert_eq!(
            (created[0].install.clone(), created[0].group.clone()),
            (None, None)
        );

        // Remove it: the card is back and the files are gone from the support folder.
        view.update_in(cx, |this, window, cx| {
            this.remove_extension("gridcraft", window, cx)
        });
        cx.run_until_parked();
        assert_eq!(
            editor_kinds(&view, cx),
            ["text", "install gridcraft", "install gridcraft", "none"]
        );
        assert!(!installs.join("gridcraft").exists());
        assert!(std::fs::read(&sheet).is_ok_and(|b| b.starts_with(b"PK")));
    }

    #[gpui::test]
    fn a_tampered_archive_shows_the_error_and_installs_nothing(cx: &mut TestAppContext) {
        use crate::extensions::catalog;
        init(cx);
        let f = Fixture::new();
        let catalog = catalog::packed_for_tests(f.dir.path(), "gridcraft", "0.20.0", true);
        // Someone changed the archive after the catalog was written.
        let archive = f.dir.path().join("catalog/gridcraft-0.20.0.tar.gz");
        let mut bytes = std::fs::read(&archive).unwrap();
        bytes.extend_from_slice(b"tampered");
        std::fs::write(&archive, bytes).unwrap();
        let installs = f.home.join("extensions");
        cx.update(|cx| {
            ExtensionHost::init_with(Vec::new(), cx);
            ExtensionHost::set_catalog_for_tests(catalog, installs.clone(), cx);
        });
        let sheet = f.file("budget.xlsx", b"PK\x03\x04\0\0");
        let (view, cx, _tx) = open(cx, &f.home, vec![sheet]);
        cx.update(|_, cx| drop(ExtensionHost::install("gridcraft", cx)));
        cx.run_until_parked();
        assert_eq!(editor_kinds(&view, cx), ["install gridcraft"]);
        let status = cx.update(|_, cx| ExtensionHost::install_status("gridcraft", cx));
        assert!(
            matches!(&status, Some(crate::extensions::InstallStatus::Failed(m)) if m.contains("checksum")),
            "expected a failed install, got {status:?}"
        );
        assert!(cx.update(|_, cx| ExtensionHost::installed(cx)).is_empty());
        assert_eq!(std::fs::read_dir(&installs).unwrap().count(), 0);
    }

    fn available(action: &dyn gpui::Action, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| window.is_action_available(action, cx))
    }

    /// The same keys, whatever order the modifiers are written in.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn same_keys(a: &str, b: &str) -> bool {
        let norm = |s: &str| {
            let mut parts: Vec<String> = s.split('-').map(str::to_string).collect();
            parts.sort_unstable();
            parts
        };
        norm(a) == norm(b)
    }

    fn dispatch(action: impl gpui::Action, cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.dispatch_action(Box::new(action), cx));
        cx.run_until_parked();
    }

    /// The Markdown extension of the core's tests: its manifest and a guest in plain Rust.
    fn markdown_extension(cx: &mut TestAppContext) {
        // The guest answers on a thread of its own.
        cx.executor().allow_parking();
        let md = crate::extensions::manifest::load_extension(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/extensions/markdown"),
        )
        .unwrap();
        cx.update(|cx| ExtensionHost::init_with(md, cx));
    }

    #[gpui::test]
    fn markdown_opens_rendered_and_toggles_to_the_source(cx: &mut TestAppContext) {
        use gpui_component::input;
        init(cx);
        markdown_extension(cx);
        let f = Fixture::new();
        let md = f.file("notes.md", b"# Notes\n\nFirst.\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![md.clone()]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        assert_eq!(
            editor.read_with(cx, |e, _| e.view_mode()),
            Some(ViewMode::Rendered)
        );
        let markdown = editor
            .read_with(cx, |e, _| e.blocks_view().cloned())
            .unwrap();
        let text = |cx: &mut VisualTestContext| editor.read_with(cx, |e, cx| e.text(cx));
        // The guest read the text: the view has its blocks. It answers on its own thread.
        wait_until(cx, "the guest's blocks", |cx| {
            markdown.read_with(cx, |md, _| md.doc().blocks.len()) == 2
        });
        assert_eq!(markdown.read_with(cx, |md, _| md.doc().blocks.len()), 2);

        // Typing goes into the text at once, and undo takes it back.
        let end = text(cx).len();
        cx.update(|window, cx| {
            markdown.update(cx, |md, cx| {
                md.select_source(end, end, window, cx);
                md.type_for_capture("Plan", window, cx);
            })
        });
        assert_eq!(text(cx), "# Notes\n\nFirst.\nPlan");
        cx.run_until_parked();
        dispatch(input::Undo, cx);
        assert_eq!(text(cx), "# Notes\n\nFirst.\n");

        // Copy gives the text and Paste puts it back in.
        dispatch(input::SelectAll, cx);
        dispatch(crate::menus::Copy, cx);
        dispatch(input::MoveToEnd, cx);
        dispatch(input::Paste, cx);
        cx.run_until_parked();
        assert_eq!(text(cx).matches("# Notes").count(), 2, "{:?}", text(cx));

        // ⌥⌘U shows the source, and the choice is remembered for the file.
        assert!(available(&ToggleSource, cx));
        dispatch(ToggleSource, cx);
        assert_eq!(
            editor.read_with(cx, |e, _| e.view_mode()),
            Some(ViewMode::Source)
        );
        assert_eq!(Session::load(&f.home).source_view, vec![md.clone()]);
        let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
        assert_eq!(state.source_label.as_deref(), Some("Markdown"));
        assert!(state.source_shown);
        dispatch(ToggleSource, cx);
        assert_eq!(
            editor.read_with(cx, |e, _| e.view_mode()),
            Some(ViewMode::Rendered)
        );
        assert!(Session::load(&f.home).source_view.is_empty());
        let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
        assert!(!state.source_shown);
    }

    #[gpui::test]
    fn a_new_markdown_version_takes_over_an_open_tab_and_keeps_its_text(cx: &mut TestAppContext) {
        init(cx);
        cx.executor().allow_parking();
        let f = Fixture::new();
        // The same extension in two versions, as two installed folders.
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/extensions/markdown");
        let load = |version: &str| {
            let dir = f.dir.path().join("markdown").join(version);
            std::fs::create_dir_all(&dir).unwrap();
            for entry in std::fs::read_dir(&source).unwrap() {
                let entry = entry.unwrap();
                std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
            }
            crate::extensions::manifest::load_extension(&dir).unwrap()
        };
        let (v1, v2) = (load("1.0.0"), load("1.1.0"));
        cx.update(|cx| ExtensionHost::init_with(v1, cx));
        let md = f.file("notes.md", b"# Notes\n\nFirst.\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![md]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let markdown = editor
            .read_with(cx, |e, _| e.blocks_view().cloned())
            .unwrap();
        cx.run_until_parked();
        let version = |cx: &mut VisualTestContext| {
            markdown.read_with(cx, |md, _| md.guest_version().map(str::to_string))
        };
        assert_eq!(version(cx).as_deref(), Some("1.0.0"));
        let end = editor.read_with(cx, |e, cx| e.text(cx)).len();
        cx.update(|window, cx| {
            markdown.update(cx, |md, cx| {
                md.select_source(end, end, window, cx);
                md.type_for_capture("more", window, cx);
            })
        });
        cx.run_until_parked();
        let typed = editor.read_with(cx, |e, cx| e.text(cx));
        // 1.1.0 is installed: the open tab starts on it.
        cx.update(|_, cx| ExtensionHost::init_with(v2, cx));
        view.update_in(cx, |this, window, cx| {
            this.restart_outdated_tabs(window, cx)
        });
        wait_until(cx, "the new version's answer", |cx| {
            version(cx).as_deref() == Some("1.1.0")
                && markdown.read_with(cx, |md, _| md.caret_offset()) == end + 4
        });
        assert_eq!(version(cx).as_deref(), Some("1.1.0"));
        assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)), typed);
        assert_eq!(markdown.read_with(cx, |md, _| md.caret_offset()), end + 4);
        assert_eq!(markdown.read_with(cx, |md, _| md.doc().src.clone()), typed);
    }

    #[gpui::test]
    fn without_the_markdown_extension_a_markdown_file_is_its_source(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let md = f.file("notes.md", b"# Notes\n");
        let (view, cx, _tx) = open(cx, &f.home, vec![md]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        assert_eq!(editor.read_with(cx, |e, _| e.view_mode()), None);
        assert!(editor.read_with(cx, |e, _| e.blocks_view().is_none()));
        assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)), "# Notes\n");
    }

    #[gpui::test]
    fn the_menu_bar_has_the_standard_menus_items_and_shortcuts(cx: &mut TestAppContext) {
        use crate::menus::{self, MenuState};
        init(cx);
        cx.update(menus::bind_keys);
        let state = MenuState {
            tabs: vec!["a.md".into(), "b.rs".into(), "c.figcraft".into()],
            active: Some(1),
            recent: vec![PathBuf::from("/x/notes/a.md")],
            ..MenuState::default()
        };
        let described = menus::describe(&menus::app_menus(&state));
        let titles: Vec<&str> = described.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(titles, ["Margin", "File", "Edit", "View", "Window", "Help"]);
        let items = |menu: &str| -> String {
            described
                .iter()
                .find(|(t, _)| t == menu)
                .map(|(_, items)| items.join("\n"))
                .unwrap_or_default()
        };
        for expected in [
            "About Margin",
            "Check for Updates…",
            "Settings…",
            "Services (system)",
            "Hide Margin",
            "Hide Others",
            "Show All",
            "Quit Margin",
        ] {
            assert!(items("Margin").contains(expected), "Margin › {expected}");
        }
        for expected in [
            "New File…",
            "Open…",
            "Open Recent ›",
            "  a.md — notes",
            "  Clear Menu",
            "Close Tab",
            "Save",
            "Save As…",
            "Revert to Saved",
        ] {
            assert!(items("File").contains(expected), "File › {expected}");
        }
        for expected in [
            "Undo [input::Undo]",
            "Redo [input::Redo]",
            "Cut",
            "Copy [edit::Copy]",
            "Paste",
            "Paste and Match Style",
            "Delete",
            "Select All",
            "Find…",
            "Find Next",
            "Find Previous",
        ] {
            assert!(items("Edit").contains(expected), "Edit › {expected}");
        }
        for expected in [
            "Hide Chat",
            "Show History",
            "Zoom In",
            "Zoom Out",
            "Actual Size",
            "Enter Full Screen",
        ] {
            assert!(items("View").contains(expected), "View › {expected}");
        }
        for expected in [
            "Minimize",
            "Zoom",
            "Show Previous Tab",
            "Show Next Tab",
            "a.md [margin::ActivateTab1]",
            "b.rs [margin::ActivateTab2] ✓",
            "c.figcraft [margin::ActivateTab3]",
            "Bring All to Front",
        ] {
            assert!(items("Window").contains(expected), "Window › {expected}");
        }
        assert!(items("Help").contains("Margin Help"));

        // The shortcuts the menus show are the keymap's.
        #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
        let keys = |action: &dyn gpui::Action, cx: &mut TestAppContext| -> Vec<String> {
            cx.update(|cx| {
                cx.key_bindings()
                    .borrow()
                    .bindings_for_action(action)
                    .map(|b| {
                        b.keystrokes()
                            .iter()
                            .map(|k| k.unparse(gpui::OperatingSystem::Mac))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect()
            })
        };
        // The key names are macOS's. The Windows menu shows the same keymap with Ctrl.
        #[cfg(target_os = "macos")]
        for (action, key) in [
            (Box::new(NewFile) as Box<dyn gpui::Action>, "cmd-n"),
            (Box::new(OpenFile), "cmd-o"),
            (Box::new(CloseTab), "cmd-w"),
            (Box::new(Save), "cmd-s"),
            (Box::new(SaveAs), "cmd-shift-s"),
            (Box::new(Quit), "cmd-q"),
            (Box::new(menus::HideMargin), "cmd-h"),
            (Box::new(menus::HideOthers), "alt-cmd-h"),
            (Box::new(menus::OpenSettings), "cmd-,"),
            (Box::new(gpui_component::input::Undo), "cmd-z"),
            (Box::new(gpui_component::input::Redo), "cmd-shift-z"),
            (Box::new(menus::Copy), "cmd-c"),
            (Box::new(gpui_component::input::SelectAll), "cmd-a"),
            (Box::new(gpui_component::input::Search), "cmd-f"),
            (Box::new(menus::FindNext), "cmd-g"),
            (Box::new(menus::FindPrevious), "cmd-shift-g"),
            (Box::new(ToggleHistory), "cmd-y"),
            (Box::new(menus::ToggleFullScreen), "ctrl-cmd-f"),
            (Box::new(menus::Minimize), "cmd-m"),
            (Box::new(menus::ShowNextTab), "ctrl-tab"),
            (Box::new(menus::ShowPreviousTab), "ctrl-shift-tab"),
            (Box::new(ActivateTab1), "cmd-1"),
            (Box::new(menus::ZoomIn), "cmd-+"),
            (Box::new(menus::ZoomIn), "cmd-="),
            (Box::new(menus::ZoomOut), "cmd--"),
            (Box::new(menus::ActualSize), "cmd-0"),
        ] {
            let found = keys(action.as_ref(), cx);
            assert!(
                found.iter().any(|k| same_keys(k, key)),
                "{} is bound to {found:?}, not {key}",
                action.name()
            );
        }
    }

    #[gpui::test]
    fn cmd_plus_and_minus_step_the_zoom_and_actual_size_resets_it(cx: &mut TestAppContext) {
        use crate::menus::{ActualSize, ZoomIn, ZoomOut};
        use crate::zoom::{INDICATOR, Zoom};
        init(cx);
        let f = Fixture::new();
        std::fs::write(f.home.join("settings.json"), br#"{"default_agent":"x"}"#).unwrap();
        cx.update(|cx| Zoom::init(&f.home, cx));
        let doc = f.file("a.md", b"hello");
        let (_view, cx) = {
            let (view, cx, _tx) = open(cx, &f.home, vec![doc]);
            (view, cx)
        };
        let percent = |cx: &mut VisualTestContext| cx.update(|_, cx| Zoom::percent(cx));
        let showing = |cx: &mut VisualTestContext| cx.update(|_, cx| Zoom::showing(cx));
        assert_eq!(percent(cx), 100);
        assert!(!showing(cx));
        // The menu shows ⌘+, the first binding.
        let first = cx.update(|_, cx| {
            cx.key_bindings()
                .borrow()
                .bindings_for_action(&ZoomIn)
                .next()
                .map(|b| b.keystrokes()[0].unparse(gpui::OperatingSystem::Mac))
        });
        let expected = if cfg!(target_os = "macos") {
            "cmd-+"
        } else {
            "ctrl-+"
        };
        assert_eq!(first.as_deref(), Some(expected));

        assert!(
            !available(&ActualSize, cx),
            "Actual Size is disabled at 100%"
        );
        // ⌘= and ⌘+ (⇧⌘=) both step up: 110, then 125, then 150.
        cx.simulate_keystrokes("secondary-=");
        assert_eq!(percent(cx), 110);
        cx.simulate_keystrokes("secondary-shift-=");
        assert_eq!(percent(cx), 125);
        cx.simulate_keystrokes("secondary-=");
        assert_eq!(percent(cx), 150);
        cx.simulate_keystrokes("secondary--");
        assert_eq!(percent(cx), 125);
        assert!(showing(cx), "the level shows after a change");
        assert!(available(&ActualSize, cx));
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.home.join("settings.json")).unwrap()).unwrap();
        assert_eq!(saved["zoom"], 125);
        assert_eq!(saved["default_agent"], "x", "other settings are kept");

        // The level goes away after a moment, and nothing keeps running.
        cx.executor()
            .advance_clock(INDICATOR + std::time::Duration::from_millis(100));
        cx.run_until_parked();
        assert!(!showing(cx));

        cx.simulate_keystrokes("secondary--");
        assert_eq!(percent(cx), 110);
        cx.simulate_keystrokes("secondary-0");
        assert_eq!(percent(cx), 100);
        assert!(!available(&ActualSize, cx));
        for _ in 0..20 {
            dispatch(ZoomOut, cx);
        }
        assert_eq!(percent(cx), 50);
        assert!(!available(&ZoomOut, cx), "Zoom Out is disabled at 50%");
        for _ in 0..20 {
            dispatch(ZoomIn, cx);
        }
        assert_eq!(percent(cx), 200);
        assert!(!available(&ZoomIn, cx), "Zoom In is disabled at 200%");
        assert_eq!(crate::zoom::load(&f.home), 200);
    }

    #[gpui::test]
    fn with_no_tab_save_close_and_edit_are_disabled_and_new_and_open_work(cx: &mut TestAppContext) {
        use gpui_component::input;
        init(cx);
        let f = Fixture::new();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        for (name, action) in [
            ("Save", Box::new(Save) as Box<dyn gpui::Action>),
            ("Save As", Box::new(SaveAs)),
            ("Close Tab", Box::new(CloseTab)),
            ("Revert", Box::new(crate::menus::RevertToSaved)),
            ("Undo", Box::new(input::Undo)),
            ("Copy", Box::new(crate::menus::Copy)),
            ("Paste", Box::new(input::Paste)),
            ("Select All", Box::new(input::SelectAll)),
            ("Find", Box::new(input::Search)),
            ("Find Next", Box::new(crate::menus::FindNext)),
            ("Hide Chat", Box::new(crate::menus::ToggleChat)),
            ("Actual Size", Box::new(crate::menus::ActualSize)),
        ] {
            assert!(!available(action.as_ref(), cx), "{name} should be disabled");
        }
        for (name, action) in [
            ("New File", Box::new(NewFile) as Box<dyn gpui::Action>),
            ("Open", Box::new(OpenFile)),
            ("About", Box::new(crate::menus::About)),
            ("Minimize", Box::new(crate::menus::Minimize)),
            ("Settings", Box::new(crate::menus::OpenSettings)),
            ("Zoom In", Box::new(crate::menus::ZoomIn)),
            ("Zoom Out", Box::new(crate::menus::ZoomOut)),
        ] {
            assert!(available(action.as_ref(), cx), "{name} should be enabled");
        }
        dispatch(NewFile, cx);
        assert!(view.read_with(cx, |this, _| this.new_file_menu_open()));
    }

    #[gpui::test]
    fn the_window_menu_lists_the_tabs_and_switches_to_them(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let paths = vec![
            f.file("a.md", b"a"),
            f.file("b.md", b"b"),
            f.file("c.md", b"c"),
        ];
        let (view, cx, _tx) = open(cx, &f.home, paths.clone());
        let state = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
        assert_eq!(state.tabs, ["a.md", "b.md", "c.md"]);
        assert_eq!(state.active, Some(2));
        // Recent files, newest first.
        assert_eq!(state.recent[0], paths[2]);
        dispatch(ActivateTab1, cx);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(0)));
        dispatch(crate::menus::ActivateTabAt { index: 1 }, cx);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(1)));
        dispatch(crate::menus::ShowNextTab, cx);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(2)));
        dispatch(crate::menus::ShowNextTab, cx);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(0)));
        dispatch(crate::menus::ShowPreviousTab, cx);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(2)));
        // View › Hide Chat, and the item's title follows.
        dispatch(crate::menus::ToggleChat, cx);
        assert!(cx.update(|window, cx| view.read(cx).menu_state(window, cx).chat_hidden));
        // Open Recent reopens a closed file.
        dispatch(CloseTab, cx);
        assert_eq!(tab_names(&view, cx), ["a.md", "b.md"]);
        dispatch(
            crate::menus::OpenRecent {
                path: paths[2].clone(),
            },
            cx,
        );
        assert_eq!(tab_names(&view, cx), ["a.md", "b.md", "c.md"]);
        assert_eq!(Session::load(&f.home).recent[0].path, paths[2]);
    }

    #[gpui::test]
    fn edit_menu_items_act_on_the_focused_view(cx: &mut TestAppContext) {
        use gpui_component::input;
        init(cx);
        let f = Fixture::new();
        let md = f.file("notes.md", b"hello");
        let board = f.file("plan.board", b"board");
        // An editor whose executable is missing: the tab stops, but it still takes the keys.
        let editor = crate::extensions::manifest::FileEditor {
            id: "test.board".into(),
            extension: "test".into(),
            label: "Test".into(),
            extensions: vec!["board".into()],
            file_names: Vec::new(),
            writes: Vec::new(),
            executable: f.dir.path().join("missing"),
            tools: Vec::new(),
            create: Vec::new(),

            ..Default::default()
        };
        cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
        let (view, cx, _tx) = open(cx, &f.home, vec![md, board]);

        // The Markdown tab: Copy, then Paste at the end, then Undo.
        dispatch(ActivateTab1, cx);
        let text = |cx: &mut VisualTestContext| {
            view.read_with(cx, |this, cx| {
                this.active_text_editor()
                    .map(|e| e.read(cx).text(cx))
                    .unwrap_or_default()
            })
        };
        assert!(available(&crate::menus::Copy, cx));
        dispatch(input::SelectAll, cx);
        dispatch(crate::menus::Copy, cx);
        dispatch(input::MoveToEnd, cx);
        dispatch(input::Paste, cx);
        assert_eq!(text(cx), "hellohello");
        dispatch(input::Undo, cx);
        assert_eq!(text(cx), "hello");

        // The chat composer.
        let composer = view.read_with(cx, |this, cx| {
            this.active_chat().map(|c| c.read(cx).composer().clone())
        });
        let composer = composer.unwrap();
        cx.update(|window, cx| {
            composer.update(cx, |c, cx| c.set_value("draft".to_string(), window, cx));
            composer.read(cx).focus_handle(cx).focus(window, cx);
        });
        dispatch(input::SelectAll, cx);
        dispatch(crate::menus::Copy, cx);
        dispatch(input::MoveToEnd, cx);
        dispatch(input::Paste, cx);
        assert_eq!(
            cx.update(|_, cx| composer.read(cx).value().to_string()),
            "draftdraft"
        );
        dispatch(input::Undo, cx);
        assert_eq!(
            cx.update(|_, cx| composer.read(cx).value().to_string()),
            "draft"
        );
        // The Markdown text is untouched by the composer's edits.
        dispatch(ActivateTab1, cx);
        assert_eq!(text(cx), "hello");

        // The board: each item reaches the editor as the key it handles.
        dispatch(ActivateTab2, cx);
        let board_view = view
            .read_with(cx, |this, _| this.active_extension_view())
            .unwrap();
        cx.update(|window, cx| board_view.read(cx).focus_handle(cx).focus(window, cx));
        assert!(available(&crate::menus::Copy, cx));
        assert!(available(&crate::menus::ZoomIn, cx));
        for action in [
            Box::new(crate::menus::Copy) as Box<dyn gpui::Action>,
            Box::new(input::Paste),
            Box::new(input::Undo),
            Box::new(input::Redo),
        ] {
            cx.update(|window, cx| window.dispatch_action(action, cx));
        }
        cx.run_until_parked();
        let keys: Vec<String> = board_view.read_with(cx, |b, _| {
            b.forwarded_keys()
                .iter()
                .filter_map(|e| match e {
                    margin_editor_protocol::protocol::InputEvent::KeyDown { key, mods, .. } => {
                        Some(format!(
                            "{}{}{}",
                            if mods.cmd { "cmd-" } else { "" },
                            if mods.shift { "shift-" } else { "" },
                            key
                        ))
                    }
                    _ => None,
                })
                .collect()
        });
        assert_eq!(keys, ["cmd-c", "cmd-v", "cmd-z", "cmd-shift-z"]);

        // A pressed key is bound to the same action, so it reaches the editor once, and macOS
        // finds it handled and does not also run the menu item with that key equivalent.
        cx.update(|window, cx| board_view.read(cx).focus_handle(cx).focus(window, cx));
        cx.simulate_keystrokes("secondary-v secondary-g");
        let downs = board_view.read_with(cx, |b, _| {
            b.forwarded_keys()
                .iter()
                .filter(|e| {
                    matches!(e, margin_editor_protocol::protocol::InputEvent::KeyDown { key, mods, .. }
                        if mods.cmd && (key == "v" || key == "g"))
                })
                .count()
        });
        assert_eq!(downs, 3, "one more cmd-v and one cmd-g");
    }

    #[gpui::test]
    fn new_file_menu_moves_with_arrows_and_filters_as_you_type(cx: &mut TestAppContext) {
        init(cx);
        // The Markdown fixture's guest answers on a thread of its own.
        cx.executor().allow_parking();
        cx.update(|cx| crate::extensions::init_fixtures(&["markdown", "code"], cx));
        let f = Fixture::new();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.simulate_keystrokes("secondary-n");
        // Markdown is highlighted; down twice reaches the Code file row, → opens it on Rust.
        cx.simulate_keystrokes("down down right");
        view.read_with(cx, |this, _| {
            let menu = this.new_file_menu.as_ref().unwrap();
            assert_eq!(menu.highlight, 2);
            assert_eq!(menu.sub_highlight, Some(0));
        });
        // ← leaves the submenu, and typing filters the whole list.
        cx.simulate_keystrokes("left");
        cx.simulate_input("pyt");
        view.read_with(cx, |this, _| {
            let menu = this.new_file_menu.as_ref().unwrap();
            assert_eq!(menu.query, "pyt");
            assert_eq!(menu.highlight, 0);
        });
        // Return chooses the first match, Python, which opens untitled at once.
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["Untitled.py"]);
        // Escape clears a filter first, then closes the menu.
        cx.simulate_keystrokes("secondary-n");
        cx.simulate_input("zz");
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |this, _| this.new_file_menu_open()));
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |this, _| !this.new_file_menu_open()));
    }

    fn draft_dirs(home: &Path) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(home.join("drafts"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        dirs
    }

    fn untitled(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<bool> {
        view.read_with(cx, |this, _| {
            (0..this.tabs.len())
                .map(|ix| this.tab_untitled(ix))
                .collect()
        })
    }

    /// Copies the folder `from` and what is in it to `to`.
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    /// Installs the bundled HTML fixture as the app's HTML extension.
    fn load_html_extension(f: &Fixture, cx: &mut TestAppContext) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/extensions/html");
        let app = f.dir.path().join("app-extensions");
        let target = app.join("html/1.0.0");
        std::fs::create_dir_all(&target).unwrap();
        copy_dir(&source, &target);
        let installs = f.home.join("extensions");
        cx.update(|cx| {
            ExtensionHost::init_installed_with_bundled_for_tests(
                crate::extensions::catalog::Catalog::default(),
                installs,
                Some(app),
                cx,
            )
        });
    }

    #[gpui::test]
    fn a_new_html_file_gets_the_web_editor_and_keeps_both_on_the_first_save(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        load_html_extension(&f, cx);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let web_page = cx
            .update(|_, cx| new_file_types(cx))
            .into_iter()
            .find(|t| t.extension == "html")
            .expect("the New file menu offers a web page");
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(web_page, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(untitled(&view, cx), [true]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        editor.read_with(cx, |e, _| {
            assert_eq!(e.kind(), TextKind::Code("html"));
            assert!(e.page().is_some());
        });
        let page_view = editor.read_with(cx, |e, _| e.page().cloned()).unwrap();
        page_view.read_with(cx, |h, _| assert_eq!(h.path(), None));

        // An edit from the page changes the source.
        let v = page_view.read_with(cx, |h, _| h.version());
        page_view.update_in(cx, |h, window, cx| {
            h.receive(
                &format!(r#"{{"t":"replace","base":{v},"range":[0,0],"text":"<p>hi</p>"}}"#),
                window,
                cx,
            )
        });
        let typed = editor.read_with(cx, |e, cx| e.text(cx));
        assert!(typed.starts_with("<p>hi</p><!doctype html>"));

        // The first save keeps the same page, now with the folder of the new file.
        let target = f.dir.path().join("page.html");
        let chosen = target.clone();
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(move |_| Some(chosen));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), typed);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let after = editor.read_with(cx, |e, _| e.page().cloned()).unwrap();
        assert_eq!(after.entity_id(), page_view.entity_id());
        after.read_with(cx, |h, _| assert_eq!(h.path(), Some(target.as_path())));
        // The Source mode moving to `source_view` needs a native web view, which the test
        // platform does not have (`view_mode()` is `None`), so the real app covers it.
    }

    #[gpui::test]
    fn an_untitled_html_page_is_served_from_its_text_and_after_saving_from_its_folder(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        load_html_extension(&f, cx);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let web_page = cx
            .update(|_, cx| new_file_types(cx))
            .into_iter()
            .find(|t| t.extension == "html")
            .expect("the New file menu offers a web page");
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(web_page, window, cx)
        });
        cx.run_until_parked();
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let page_view = editor.read_with(cx, |e, _| e.page().cloned()).unwrap();
        // A neighbour that exists somewhere is still not served to an unsaved page.
        std::fs::write(f.dir.path().join("style.css"), "h1{}").unwrap();

        let text = editor.read_with(cx, |e, cx| e.text(cx));
        let (status, body) = page_view.read_with(cx, |h, _| h.user_file("untitled.html"));
        assert_eq!((status, body), (200, text));
        assert_eq!(
            page_view.read_with(cx, |h, _| h.user_file("style.css").0),
            404
        );

        // Typed text reaches the frame.
        type_text(&view, "<h1>Hi</h1>", cx);
        let text = editor.read_with(cx, |e, cx| e.text(cx));
        assert!(text.contains("<h1>Hi</h1>"));
        let (status, body) = page_view.read_with(cx, |h, _| h.user_file("untitled.html"));
        assert_eq!((status, body), (200, text.clone()));

        // After the first save the name and folder are the file's.
        let target = f.dir.path().join("page.html");
        let chosen = target.clone();
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(move |_| Some(chosen));
        cx.run_until_parked();
        let (status, body) = page_view.read_with(cx, |h, _| h.user_file("page.html"));
        assert_eq!((status, body), (200, text));
        assert_eq!(
            page_view.read_with(cx, |h, _| h.user_file("style.css")),
            (200, "h1{}".to_string())
        );
    }

    #[gpui::test]
    fn an_html_draft_left_from_a_crash_comes_back_with_the_web_editor(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        load_html_extension(&f, cx);
        let left = f.home.join("drafts").join("leftover");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("Untitled.html"), b"<p>typed</p>").unwrap();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        assert_eq!(untitled(&view, cx), [true]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        editor.read_with(cx, |e, _| assert!(e.page().is_some()));
    }

    #[gpui::test]
    fn a_new_text_file_opens_untitled_and_asks_where_on_the_first_save(cx: &mut TestAppContext) {
        init_with_text_editors(cx);
        let f = Fixture::new();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.simulate_keystrokes("secondary-n");
        assert!(view.read_with(cx, |this, _| this.new_file_menu_open()));
        let markdown = cx.update(|_, cx| new_file_types(cx).remove(0));
        assert_eq!(markdown.extension, "md");

        // No panel: an untitled tab, in memory, with the dirty mark.
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(markdown.clone(), window, cx)
        });
        cx.run_until_parked();
        assert!(!cx.did_prompt_for_new_path());
        assert!(view.read_with(cx, |this, _| !this.new_file_menu_open()));
        assert_eq!(tab_names(&view, cx), ["Untitled.md"]);
        assert_eq!(untitled(&view, cx), [true]);
        assert!(active_dirty(&view, cx));
        assert_eq!(view.read_with(cx, |this, _| this.tab_path(0)), None);
        let drafts = draft_dirs(&f.home);
        assert_eq!(drafts.len(), 1);
        // The text stays in memory: nothing is written in the draft folder.
        assert_eq!(std::fs::read_dir(&drafts[0]).unwrap().count(), 0);

        // With no changes since it opened, it closes without asking and leaves nothing.
        cx.simulate_keystrokes("secondary-w");
        assert!(!cx.has_pending_prompt());
        assert!(tab_names(&view, cx).is_empty());
        assert!(draft_dirs(&f.home).is_empty());

        // A second one, typed in: a cancelled Save panel keeps it untitled and dirty.
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(markdown.clone(), window, cx)
        });
        cx.run_until_parked();
        type_text(&view, "# Draft\n", cx);
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["Untitled.md"]);
        assert!(active_dirty(&view, cx));
        assert_eq!(draft_dirs(&f.home).len(), 1);

        // A name without the extension gets it.
        let target = f.dir.path().join("draft.md");
        let typed = f.dir.path().join("draft");
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(move |_| Some(typed));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "# Draft\n");
        assert_eq!(tab_names(&view, cx), ["draft.md"]);
        assert_eq!(untitled(&view, cx), [false]);
        assert!(!active_dirty(&view, cx));
        assert!(draft_dirs(&f.home).is_empty());
        assert_eq!(Session::load(&f.home).tabs, vec![target]);
    }

    /// An extension editor for `.board` files that creates them from a template. Its executable
    /// is missing, so its tabs stop, which is enough for the draft's life.
    fn board_editor(f: &Fixture, cx: &mut TestAppContext) {
        let template = f.file("template.board", b"empty board");
        let editor = crate::extensions::manifest::FileEditor {
            id: "test.board".into(),
            extension: "test".into(),
            label: "Test".into(),
            extensions: vec!["board".into()],
            file_names: Vec::new(),
            writes: Vec::new(),
            executable: f.dir.path().join("missing"),
            tools: Vec::new(),
            create: vec![crate::extensions::manifest::CreateEntry {
                label: "Board".into(),
                extension: "board".into(),
                template: Some(template),
                group: None,
                order: crate::extensions::manifest::DEFAULT_CREATE_ORDER,
            }],

            ..Default::default()
        };
        cx.update(|cx| ExtensionHost::init_with(vec![editor], cx));
    }

    fn new_board(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) {
        let board = cx.update(|_, cx| {
            new_file_types(cx)
                .into_iter()
                .find(|k| k.label == "Board")
                .unwrap()
        });
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(board, window, cx)
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_new_drawing_and_a_new_diagram_open_untitled_in_their_own_editors(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        cx.update(|cx| {
            crate::extensions::init_fixtures(&["excalidraw", "drawio"], cx);
        });
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let cases = [
            ("Excalidraw", "excalidraw.editor"),
            ("Diagram", "drawio.editor"),
        ];
        for (ix, (label, editor_id)) in cases.into_iter().enumerate() {
            let kind = cx.update(|_, cx| {
                new_file_types(cx)
                    .into_iter()
                    .find(|k| k.label == label)
                    .unwrap()
            });
            let template = kind.initial_bytes().unwrap();
            view.update_in(cx, |this, window, cx| {
                this.choose_new_file_type(kind, window, cx)
            });
            cx.run_until_parked();
            assert!(untitled(&view, cx)[ix]);
            let opened = view.read_with(cx, |this, _| this.tabs[ix].editor_id.to_string());
            assert_eq!(opened, editor_id);
            assert_eq!(
                view.read_with(cx, |this, cx| this.tab_editor_kind(ix, cx))
                    .as_deref(),
                Some("text")
            );
            let editor = view
                .read_with(cx, |this, _| this.active_text_editor())
                .unwrap();
            let text = editor.read_with(cx, |e, cx| e.text(cx));
            assert_eq!(text.as_bytes(), template.as_slice());
            assert!(editor.read_with(cx, |e, _| e.page().is_some()));
        }
    }

    /// Opens a new Excalidraw drawing and returns its editor.
    fn new_drawing(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Entity<TextEditor> {
        let kind = cx.update(|_, cx| {
            new_file_types(cx)
                .into_iter()
                .find(|k| k.label == "Excalidraw")
                .unwrap()
        });
        view.update_in(cx, |this, window, cx| {
            this.choose_new_file_type(kind, window, cx)
        });
        cx.run_until_parked();
        view.read_with(cx, |this, _| this.active_text_editor())
            .unwrap()
    }

    #[gpui::test]
    fn a_new_drawing_opens_in_its_drawing_editor_and_ignores_a_page_that_asks_for_source(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        cx.update(|cx| crate::extensions::init_fixtures(&["excalidraw"], cx));
        // The test platform has no web view; this says one is there.
        crate::editors::WEB_VIEW_FOR_TEST.with(|f| f.set(true));
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let editor = new_drawing(&view, cx);
        editor.read_with(cx, |e, _| {
            assert_eq!(e.view_mode(), Some(ViewMode::Rendered));
        });
        // An older page that asks for Source does not move the tab.
        let page = editor.read_with(cx, |e, _| e.page().cloned()).unwrap();
        page.update_in(cx, |p, window, cx| {
            p.receive(r#"{"t":"mode","mode":"source"}"#, window, cx)
        });
        editor.read_with(cx, |e, _| {
            assert_eq!(e.view_mode(), Some(ViewMode::Rendered));
        });
        crate::editors::WEB_VIEW_FOR_TEST.with(|f| f.set(false));
    }

    #[gpui::test]
    fn a_new_drawing_opens_in_source_when_the_system_has_no_web_view(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        cx.update(|cx| crate::extensions::init_fixtures(&["excalidraw"], cx));
        crate::editors::WEB_VIEW_FOR_TEST.with(|f| f.set(false));
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let editor = new_drawing(&view, cx);
        editor.read_with(cx, |e, _| {
            assert!(e.page().is_some());
            assert_eq!(e.mode_for_test(), ViewMode::Source);
        });
    }

    #[gpui::test]
    fn an_empty_markdown_file_opens_with_the_focus_and_a_caret(cx: &mut TestAppContext) {
        init_with_text_editors(cx);
        let f = Fixture::new();
        let path = f.file("empty.md", b"");
        let (view, cx, _tx) = open(cx, &f.home, vec![path]);
        cx.run_until_parked();
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let blocks = editor
            .read_with(cx, |e, _| e.blocks_view().cloned())
            .unwrap();
        let focused = cx.update(|window, cx| blocks.read(cx).focus_handle(cx).is_focused(window));
        assert!(focused, "the blocks view has the focus");
        assert_eq!(blocks.read_with(cx, |b, _| b.caret_offset()), 0);
        cx.simulate_input("a");
        cx.run_until_parked();
        assert_eq!(editor.read_with(cx, |e, cx| e.text(cx)), "a");
    }

    #[gpui::test]
    fn a_new_image_and_a_new_video_project_open_untitled_and_save_where_the_person_chooses(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        cx.update(|cx| crate::extensions::init_fixtures(&["photocraft", "filmcraft"], cx));
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        let cases = [
            (
                "Image",
                "photocraft.image",
                "Untitled.psd",
                "picture",
                "picture.psd",
            ),
            (
                "Video project",
                "filmcraft.video",
                "Untitled.fcproj",
                "cut",
                "cut.fcproj",
            ),
        ];
        for (label, editor_id, draft_name, typed, saved) in cases {
            let kind = cx.update(|_, cx| {
                new_file_types(cx)
                    .into_iter()
                    .find(|k| k.label == label)
                    .unwrap()
            });
            view.update_in(cx, |this, window, cx| {
                this.choose_new_file_type(kind, window, cx)
            });
            cx.run_until_parked();
            assert_eq!(tab_names(&view, cx), [draft_name]);
            assert_eq!(untitled(&view, cx), [true]);
            let opened = view.read_with(cx, |this, _| this.tabs[0].editor_id.to_string());
            assert_eq!(opened, editor_id);
            let draft = view.read_with(cx, |this, _| this.tab_path(0)).unwrap();
            let dir = view.read_with(cx, |this, _| this.tab_draft_dir(0)).unwrap();
            assert_eq!(std::fs::read(&draft).unwrap(), b"template");
            // The first save asks where, writes there and leaves no draft folder.
            let chosen = f.dir.path().join(typed);
            cx.simulate_keystrokes("secondary-s");
            cx.simulate_new_path_selection(move |_| Some(chosen));
            cx.run_until_parked();
            let target = f.dir.path().join(saved);
            assert_eq!(std::fs::read(&target).unwrap(), b"template");
            assert!(!dir.exists());
            assert_eq!(tab_names(&view, cx), [saved]);
            assert_eq!(untitled(&view, cx), [false]);
            assert_eq!(view.read_with(cx, |this, _| this.tab_path(0)), Some(target));
            cx.simulate_keystrokes("secondary-w");
            cx.run_until_parked();
            assert!(tab_names(&view, cx).is_empty());
        }
        assert!(draft_dirs(&f.home).is_empty());
    }

    #[gpui::test]
    fn a_save_during_an_autosave_writes_the_bytes_of_its_own_request(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        board_editor(&f, cx);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        new_board(&view, cx);
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        ext.update(cx, |view, _| view.set_running_for_tests());
        let id = view.read_with(cx, |this, _| this.tabs[0].id);
        let draft = view.read_with(cx, |this, _| this.tab_path(0)).unwrap();

        // An autosave is asked for, then the person edits and presses ⌘S before it is answered.
        view.update(cx, |this, cx| this.request_draft_autosave(id, cx));
        let typed = f.dir.path().join("plan");
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(move |_| Some(typed));
        cx.run_until_parked();
        let target = f.dir.path().join("plan.board");
        let pending = view.read_with(cx, |this, _| this.tabs[0].pending_saves.len());
        assert_eq!(pending, 2, "the autosave and the save are both waiting");

        // The autosave's answer, from before the edit, goes to the draft and settles nothing.
        view.update_in(cx, |this, window, cx| {
            this.write_extension_save(id, Ok(b"before the edit".to_vec()), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read(&draft).unwrap(), b"before the edit");
        assert!(!target.exists());
        assert_eq!(untitled(&view, cx), [true]);

        // The save's own answer holds the edit, and that is what the saved file holds.
        view.update_in(cx, |this, window, cx| {
            this.write_extension_save(id, Ok(b"after the edit".to_vec()), window, cx)
        });
        cx.run_until_parked();
        assert_eq!(std::fs::read(&target).unwrap(), b"after the edit");
        assert_eq!(tab_names(&view, cx), ["plan.board"]);
        assert_eq!(untitled(&view, cx), [false]);
    }

    #[gpui::test]
    fn an_extension_type_opens_a_draft_that_moves_on_the_first_save(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        board_editor(&f, cx);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        new_board(&view, cx);
        new_board(&view, cx);
        assert!(!cx.did_prompt_for_new_path());
        assert_eq!(tab_names(&view, cx), ["Untitled.board", "Untitled 2.board"]);
        assert_eq!(untitled(&view, cx), [true, true]);
        assert_eq!(editor_kinds(&view, cx), ["extension", "extension"]);
        // The editor opens the draft file, which starts as the template.
        let draft = view.read_with(cx, |this, _| this.tab_path(1)).unwrap();
        let dir = view.read_with(cx, |this, _| this.tab_draft_dir(1)).unwrap();
        assert_eq!(draft, dir.join("Untitled.board"));
        assert_eq!(std::fs::read(&draft).unwrap(), b"empty board");
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(1))
            .unwrap();
        assert_eq!(ext.read_with(cx, |v, _| v.path().to_path_buf()), draft);
        // The session keeps no draft, and Open Recent does not list it.
        assert!(Session::load(&f.home).tabs.is_empty());
        assert!(view.read_with(cx, |this, _| this.recent.is_empty()));

        // A clean one closes without asking and leaves nothing behind.
        cx.simulate_keystrokes("secondary-w");
        assert!(!cx.has_pending_prompt());
        assert!(!dir.exists());
        assert_eq!(tab_names(&view, cx), ["Untitled.board"]);

        // One with changes asks; Don't save deletes its draft.
        let dir = view.read_with(cx, |this, _| this.tab_draft_dir(0)).unwrap();
        let id = view.read_with(cx, |this, _| this.tabs[0].id);
        view.update_in(cx, |this, window, cx| {
            this.note_draft_change(id, window, cx)
        });
        cx.simulate_keystrokes("secondary-w");
        let (message, _) = cx.pending_prompt().expect("a save prompt");
        assert_eq!(
            message,
            "Do you want to save the changes you made to Untitled.board?"
        );
        cx.simulate_prompt_answer("Don't save");
        cx.run_until_parked();
        assert!(tab_names(&view, cx).is_empty());
        assert!(!dir.exists());
        assert!(draft_dirs(&f.home).is_empty());

        // The first save moves the draft, as the editor last wrote it, to the chosen place.
        new_board(&view, cx);
        let draft = view.read_with(cx, |this, _| this.tab_path(0)).unwrap();
        let dir = view.read_with(cx, |this, _| this.tab_draft_dir(0)).unwrap();
        std::fs::write(&draft, b"a board with a title").unwrap();
        let typed = f.dir.path().join("plan");
        cx.simulate_keystrokes("secondary-s");
        cx.simulate_new_path_selection(move |_| Some(typed));
        cx.run_until_parked();
        let target = f.dir.path().join("plan.board");
        assert_eq!(std::fs::read(&target).unwrap(), b"a board with a title");
        assert!(!dir.exists());
        assert_eq!(tab_names(&view, cx), ["plan.board"]);
        assert_eq!(untitled(&view, cx), [false]);
        assert!(!active_dirty(&view, cx));
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_path(0)),
            Some(target.clone())
        );
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        assert_eq!(ext.read_with(cx, |v, _| v.path().to_path_buf()), target);
        assert_eq!(Session::load(&f.home).tabs, vec![target]);
    }

    #[gpui::test]
    fn the_agent_saves_an_extension_draft_with_the_editors_current_bytes(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        board_editor(&f, cx);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        new_board(&view, cx);
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        ext.update(cx, |view, _| view.set_running_for_tests());
        let id = view.read_with(cx, |this, _| this.tabs[0].id);
        let dir = view.read_with(cx, |this, _| this.tab_draft_dir(0)).unwrap();
        let taken = f.file("taken.board", b"somebody else's board");

        // A target that exists is refused, and nothing is asked of the editor or changed.
        let (request, answer) = crate::chat::SaveRequest::channel(taken.display().to_string());
        view.update_in(cx, |this, window, cx| {
            this.agent_save_draft(id, request, window, cx)
        });
        cx.run_until_parked();
        let refused = answer.try_recv().unwrap().unwrap_err();
        assert!(refused.contains("already exists"), "{refused}");
        assert_eq!(untitled(&view, cx), [true]);
        assert_eq!(std::fs::read(&taken).unwrap(), b"somebody else's board");
        assert_eq!(
            view.read_with(cx, |this, _| this.tabs[0].pending_saves.len()),
            0
        );

        // The folder does not exist yet. The editor is asked for its bytes before anything moves.
        let wanted = f.dir.path().join("Plans/plan");
        let (request, answer) = crate::chat::SaveRequest::channel(wanted.display().to_string());
        view.update_in(cx, |this, window, cx| {
            this.agent_save_draft(id, request, window, cx)
        });
        cx.run_until_parked();
        let target = f.dir.path().join("Plans/plan.board");
        assert!(
            answer.try_recv().is_err(),
            "the answer waits for the editor"
        );
        assert!(!target.exists());
        view.update_in(cx, |this, window, cx| {
            this.write_extension_save(id, Ok(b"a board with a title".to_vec()), window, cx)
        });
        cx.run_until_parked();

        assert_eq!(answer.try_recv().unwrap(), Ok(target.clone()));
        assert_eq!(std::fs::read(&target).unwrap(), b"a board with a title");
        assert_eq!(tab_names(&view, cx), ["plan.board"]);
        assert_eq!(untitled(&view, cx), [false]);
        assert!(!active_dirty(&view, cx));
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_path(0)),
            Some(target.clone())
        );
        let ext = view
            .read_with(cx, |this, _| this.extension_view_at(0))
            .unwrap();
        assert_eq!(ext.read_with(cx, |v, _| v.path().to_path_buf()), target);
        assert_eq!(Session::load(&f.home).tabs, vec![target]);
        // The draft folder stays until the agent's turn ends, then goes.
        assert!(dir.exists());
        view.update(cx, |this, _| this.delete_leftover_draft(id));
        assert!(!dir.exists());
        assert!(draft_dirs(&f.home).is_empty());

        // A second call after the save says where the file is.
        let (request, answer) = crate::chat::SaveRequest::channel("/elsewhere/plan.board".into());
        view.update_in(cx, |this, window, cx| {
            this.agent_save_draft(id, request, window, cx)
        });
        cx.run_until_parked();
        let again = answer.try_recv().unwrap().unwrap_err();
        assert!(again.contains("already saved at"), "{again}");
    }

    #[gpui::test]
    fn drafts_left_from_a_crash_come_back_and_old_ones_go(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        board_editor(&f, cx);
        let drafts = f.home.join("drafts");
        let left = drafts.join("leftover");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("Untitled.board"), b"typed before the crash").unwrap();
        let old = drafts.join("old");
        std::fs::create_dir_all(&old).unwrap();
        let old_file = std::fs::File::create(old.join("Untitled.board")).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(31 * 86400);
        old_file.set_modified(long_ago).unwrap();
        let empty = drafts.join("empty");
        std::fs::create_dir_all(&empty).unwrap();

        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        assert_eq!(tab_names(&view, cx), ["Untitled.board"]);
        assert_eq!(untitled(&view, cx), [true]);
        assert_eq!(draft_dirs(&f.home), vec![left.clone()]);
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_path(0)),
            Some(left.join("Untitled.board"))
        );
        // It has something to lose, so closing it asks.
        cx.simulate_keystrokes("secondary-w");
        assert!(cx.has_pending_prompt());
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        assert!(left.exists());
    }

    #[cfg(unix)]
    #[gpui::test]
    fn same_file_through_dot_dot_or_symlink_opens_once(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let notes = f.file("notes.md", b"n");
        std::fs::create_dir_all(f.dir.path().join("sub")).unwrap();
        let link = f.dir.path().join("link.md");
        std::os::unix::fs::symlink(&notes, &link).unwrap();
        let dotted = f.dir.path().join("sub/../notes.md");
        let (view, cx, _tx) = open(cx, &f.home, vec![notes, dotted, link]);
        assert_eq!(tab_names(&view, cx), ["notes.md"]);
    }

    #[gpui::test]
    fn restore_maps_active_tab_past_missing_files(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let b = f.file("b.md", b"b");
        let c = f.file("c.md", b"c");
        Session {
            tabs: vec![f.dir.path().join("gone.md"), b, c],
            active: Some(1),
            chat_width: None,
            recent: Vec::new(),
            source_view: Vec::new(),
            preview_view: Vec::new(),
            untitled: Vec::new(),
        }
        .save(&f.home)
        .unwrap();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        assert_eq!(tab_names(&view, cx), ["b.md", "c.md"]);
        view.read_with(cx, |this, _| assert_eq!(this.active, Some(0)));
    }

    /// Twelve recent files of four types, newest first, saved in the session, and one that is
    /// gone from disk.
    fn twelve_recent_files(f: &Fixture) -> Vec<PathBuf> {
        let names = [
            "plan.md",
            "main.rs",
            "budget.xlsx",
            "report.pdf",
            "notes.md",
            "lib.rs",
            "plan-costs.xlsx",
            "invoice.pdf",
            "todo.md",
            "plan.rs",
            "sales.xlsx",
            "manual.pdf",
        ];
        let paths: Vec<PathBuf> = names.iter().map(|n| f.file(n, b"x")).collect();
        let mut recent: Vec<RecentFile> = paths
            .iter()
            .enumerate()
            .map(|(ix, path)| RecentFile {
                path: path.clone(),
                opened: Some(1_766_400_000 - ix as u64 * 3600),
            })
            .collect();
        recent.insert(
            3,
            RecentFile {
                path: f.dir.path().join("deleted.md"),
                opened: Some(1_766_390_000),
            },
        );
        Session {
            recent,
            ..Session::default()
        }
        .save(&f.home)
        .unwrap();
        paths
    }

    fn start_names(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
        view.read_with(cx, |this, cx| {
            this.start_rows(cx).into_iter().map(|r| r.name).collect()
        })
    }

    fn click_at(cx: &mut VisualTestContext, selector: &'static str) {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let bounds = cx.debug_bounds(selector).expect("the element is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_start_screen_lists_recent_files_newest_first_with_their_type_chips(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        // The Markdown fixture's guest answers on a thread of its own.
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::extensions::init_fixtures(
                &["markdown", "html", "code", "media", "gridcraft", "pdfcraft"],
                cx,
            )
        });
        let f = Fixture::new();
        let paths = twelve_recent_files(&f);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("start-screen").is_some());
        // The deleted file is left out; the rest are newest first.
        let rows = view.read_with(cx, |this, cx| this.recent_rows(cx));
        let listed: Vec<PathBuf> = rows.iter().map(|r| r.path.clone()).collect();
        assert_eq!(listed, paths);
        assert!(rows.iter().all(|r| r.opened.is_some()));
        assert_eq!(
            start::groups(&rows),
            [
                start::FileGroup::new("Markdown", 10),
                start::FileGroup::new("Code", 30),
                start::FileGroup::new("Spreadsheets", 60),
                start::FileGroup::new("PDF", 80),
            ]
        );
        for chip in [
            "chip-All",
            "chip-Markdown",
            "chip-Code",
            "chip-Spreadsheets",
            "chip-PDF",
        ] {
            assert!(cx.debug_bounds(chip).is_some(), "{chip} is drawn");
        }
        assert!(cx.debug_bounds("chip-Images").is_none());
        assert!(cx.debug_bounds("drop-zone").is_none());
        // File › Open Recent still shows the newest ten.
        let menu = cx.update(|window, cx| view.read(cx).menu_state(window, cx));
        assert_eq!(menu.recent, paths[..10]);
    }

    #[gpui::test]
    fn the_filter_matches_name_or_folder_and_a_chip_narrows_it(cx: &mut TestAppContext) {
        init(cx);
        // The Markdown fixture's guest answers on a thread of its own.
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::extensions::init_fixtures(
                &["markdown", "html", "code", "media", "gridcraft", "pdfcraft"],
                cx,
            )
        });
        let f = Fixture::new();
        twelve_recent_files(&f);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        // ⌘F focuses the filter, and typing filters as you type.
        cx.simulate_keystrokes("secondary-f");
        cx.simulate_input("PLAN");
        assert_eq!(
            start_names(&view, cx),
            ["plan.md", "plan-costs.xlsx", "plan.rs"]
        );
        click_at(cx, "chip-Markdown");
        assert_eq!(start_names(&view, cx), ["plan.md"]);
        click_at(cx, "chip-All");
        assert_eq!(start_names(&view, cx).len(), 3);
        // The folder matches too: every file is in the fixture's folder.
        let folder = f
            .dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        view.update_in(cx, |this, window, cx| {
            this.set_start_filter(&folder, window, cx)
        });
        assert_eq!(start_names(&view, cx).len(), 12);
        // No match: the list is empty, and one line says so. The text is longer than any folder
        // name (a temporary folder has a random one that a short text can match in order).
        view.update_in(cx, |this, window, cx| {
            this.set_start_filter("no such file in any folder at all", window, cx)
        });
        assert!(start_names(&view, cx).is_empty());
    }

    #[gpui::test]
    fn arrows_and_return_open_the_highlighted_recent_file(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let paths = twelve_recent_files(&f);
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        // The first file is highlighted at first. With the window focused, down twice and up once
        // highlight the second.
        cx.simulate_keystrokes("down down up");
        assert_eq!(
            view.read_with(cx, |this, cx| this.start_highlight(cx)),
            Some(1)
        );
        cx.simulate_keystrokes("enter");
        assert_eq!(tab_names(&view, cx), ["main.rs"]);
        assert_eq!(
            view.read_with(cx, |this, _| this.tab_path(0)),
            Some(paths[1].clone())
        );
        // Opening put it first in the recent files.
        dispatch(CloseTab, cx);
        assert_eq!(start_names(&view, cx)[0], "main.rs");
        // From the filter: typing goes to it, and the arrows still move the highlight.
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.simulate_input("pdf");
        assert_eq!(
            start_names(&view, cx),
            ["report.pdf", "invoice.pdf", "manual.pdf"]
        );
        cx.simulate_keystrokes("down down enter");
        assert_eq!(tab_names(&view, cx), ["manual.pdf"]);
    }

    #[gpui::test]
    fn old_recent_paths_list_without_times_and_no_recent_files_show_the_drop_area(
        cx: &mut TestAppContext,
    ) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", b"a");
        let b = f.file("b.rs", b"b");
        let json = serde_json::json!({
            "tabs": [],
            "active": null,
            "chat_width": null,
            "recent": [a, b],
        });
        std::fs::write(Session::path(&f.home), serde_json::to_vec(&json).unwrap()).unwrap();
        let (view, cx, _tx) = open(cx, &f.home, vec![]);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let rows = view.read_with(cx, |this, cx| this.recent_rows(cx));
        assert_eq!(
            rows.iter().map(|r| r.path.clone()).collect::<Vec<_>>(),
            [a.clone(), b.clone()]
        );
        assert!(rows.iter().all(|r| r.opened.is_none()));
        assert!(cx.debug_bounds("start-screen").is_some());

        // Clearing the recent files brings the drop area back, and a drop opens the file.
        dispatch(crate::menus::ClearRecent, cx);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let zone = cx.debug_bounds("drop-zone").expect("the drop area shows");
        let at = zone.center();
        let dropped = gpui::ExternalPaths(std::iter::once(b.clone()).collect());
        cx.update(|window, cx| {
            for event in [
                gpui::FileDropEvent::Entered {
                    position: at,
                    paths: dropped,
                },
                gpui::FileDropEvent::Pending { position: at },
                gpui::FileDropEvent::Submit { position: at },
            ] {
                window.dispatch_event(gpui::PlatformInput::FileDrop(event), cx);
            }
        });
        cx.run_until_parked();
        assert_eq!(tab_names(&view, cx), ["b.rs"]);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_replaces_content_and_keeps_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        write_atomically(&path, b"new").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o755);
        let leftovers: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[gpui::test]
    fn text_document_seam_reads_and_replaces(cx: &mut TestAppContext) {
        init(cx);
        let f = Fixture::new();
        let a = f.file("a.md", "héllo world\n".as_bytes());
        let (view, cx, _tx) = open(cx, &f.home, vec![a]);
        let editor = view
            .read_with(cx, |this, _| this.active_text_editor())
            .unwrap();
        let doc: &dyn TextDocument = &editor;
        cx.update(|window, cx| {
            assert_eq!(doc.text(cx), "héllo world\n");
            assert_eq!(doc.selection(cx), 0..0);
            doc.replace_range(7..12, "there", window, cx).unwrap();
            assert_eq!(doc.text(cx), "héllo there\n");
            assert!(
                doc.replace_range(2..3, "x", window, cx).is_err(),
                "splits é"
            );
            assert!(
                doc.replace_range(5..99, "x", window, cx).is_err(),
                "out of range"
            );
        });
        assert!(active_dirty(&view, cx));
    }

    /// A `width` × `height` RGBA PNG, transparent when `alpha` is below 255.
    fn png_bytes(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..width * height)
            .flat_map(|_| [200, 80, 40, alpha])
            .collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    fn kinds(view: &Entity<MarginWindow>, cx: &mut VisualTestContext) -> Vec<String> {
        view.read_with(cx, |this, cx| {
            (0..this.tabs.len())
                .map(|ix| this.tab_editor_kind(ix, cx).unwrap())
                .collect()
        })
    }

    #[gpui::test]
    fn images_video_and_audio_open_in_the_preview(cx: &mut TestAppContext) {
        init_with_media(cx);
        let f = Fixture::new();
        let png = f.file("shot.png", &png_bytes(40, 30, 128));
        let svg = f.file(
            "logo.svg",
            br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#,
        );
        let mp4 = f.file("clip.mp4", include_bytes!("preview/fixtures/tiny.mp4"));
        let m4a = f.file("tone.m4a", include_bytes!("preview/fixtures/tiny.m4a"));
        let webm = f.file(
            "clip.webm",
            &[0x1a, 0x45, 0xdf, 0xa3, 0x9f, 0x42, 0x86, 0x81],
        );
        // A PNG name on bytes that are not a PNG gets no preview.
        let fake = f.file("fake.png", b"not a picture");
        let (view, cx, _tx) = open(cx, &f.home, vec![png, svg, mp4, m4a, webm.clone(), fake]);
        cx.run_until_parked();
        assert_eq!(
            kinds(&view, cx),
            [
                "preview image",
                "preview image",
                "preview video",
                "preview audio",
                "preview video",
                "text"
            ]
        );
        view.read_with(cx, |this, cx| {
            // The chat works and gets no editor: no selection and no editor tools.
            for ix in 0..4 {
                let chat = this.chat_at(ix).unwrap();
                assert!(chat.read(cx).selection_chip().is_none());
            }
            let png = this.preview_at(0).unwrap();
            assert_eq!(png.read(cx).pixel_size(), Some((40, 30)));
            assert_eq!(png.read(cx).status(), crate::preview::Status::Ready);
            let svg = this.preview_at(1).unwrap();
            assert_eq!(svg.read(cx).pixel_size(), Some((20, 10)));
            // A WebM opens in the preview. Where the player cannot play it, the card's line is the
            // one the types macOS cannot play declare, and the WebM type has none of its own.
            let types = crate::extensions::ExtensionHost::file_types(cx);
            assert_eq!(types.no_editor_detail(&webm), None);
            assert_eq!(
                types.playback_failed_detail().as_deref(),
                Some("macOS can't play this file in Margin.")
            );
        });
    }

    #[gpui::test]
    fn the_image_preview_zooms_and_pans(cx: &mut TestAppContext) {
        init_with_media(cx);
        let f = Fixture::new();
        let png = f.file("big.png", &png_bytes(4000, 3000, 255));
        let (view, cx, _tx) = open(cx, &f.home, vec![png]);
        cx.run_until_parked();
        let preview = view.read_with(cx, |this, _| this.preview_at(0).unwrap());
        // Draw once, so the stage has its size.
        cx.update(|window, cx| {
            window.refresh();
            let _ = cx;
        });
        cx.run_until_parked();
        let zoom = preview.read_with(cx, |p, _| p.zoom().unwrap());
        assert!(zoom.is_fit());
        assert!(zoom.scale() < 1.);
        assert!(zoom.stage.0 > 0.);
        preview.update(cx, |p, cx| p.zoom_action("100", cx));
        let zoom = preview.read_with(cx, |p, _| p.zoom().unwrap());
        assert_eq!(zoom.scale(), 1.);
        assert!(zoom.can_pan());
        // The keys a focused preview takes.
        cx.update(|window, cx| preview.read(cx).focus_handle(cx).focus(window, cx));
        cx.simulate_keystrokes("=");
        let zoomed = preview.read_with(cx, |p, _| p.zoom().unwrap().scale());
        assert!((zoomed - 1.25).abs() < 0.001);
        cx.simulate_keystrokes("0");
        assert!(preview.read_with(cx, |p, _| p.zoom().unwrap().is_fit()));
    }

    #[gpui::test]
    fn a_catalog_editor_for_pngs_shows_the_edit_with_bar_and_install_opens_it(
        cx: &mut TestAppContext,
    ) {
        use crate::extensions::catalog;
        init_with_media(cx);
        let f = Fixture::new();
        let catalog = catalog::packed_with_selector_for_tests(
            f.dir.path(),
            "photocraft",
            "1.0.0",
            true,
            &["*.png"],
        );
        let installs = f.home.join("extensions");
        cx.update(|cx| {
            ExtensionHost::init_with(crate::extensions::fixture_editors(&["media"]), cx);
            ExtensionHost::set_catalog_for_tests(catalog, installs.clone(), cx);
        });
        let png = f.file("shot.png", &png_bytes(8, 8, 255));
        let (view, cx, _tx) = open(cx, &f.home, vec![png.clone()]);
        cx.run_until_parked();
        // The preview comes before the install card, and the bar offers the editor.
        assert_eq!(kinds(&view, cx), ["preview image"]);
        let entry = cx.update(|_, cx| ExtensionHost::catalog_entry_for(&png, cx));
        assert_eq!(entry.map(|e| e.id), Some("photocraft".to_string()));
        // Install, as the bar's button does: the tab opens in the editor.
        cx.update(|_, cx| drop(ExtensionHost::install("photocraft", cx)));
        cx.run_until_parked();
        assert_eq!(kinds(&view, cx), ["extension"]);
    }

    #[gpui::test]
    fn the_preview_reloads_when_the_file_changes(cx: &mut TestAppContext) {
        init_with_media(cx);
        let f = Fixture::new();
        let png = f.file("shot.png", &png_bytes(40, 30, 255));
        let (view, cx, _tx) = open(cx, &f.home, vec![png.clone()]);
        cx.run_until_parked();
        std::fs::write(&png, png_bytes(64, 48, 255)).unwrap();
        view.update_in(cx, |this, window, cx| this.on_disk_change(&png, window, cx));
        let size = |cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |this, cx| {
                this.preview_at(0).unwrap().read(cx).pixel_size()
            })
        };
        wait_until(cx, "the reloaded size", |cx| size(cx) == Some((64, 48)));
        assert_eq!(size(cx), Some((64, 48)));
    }

    /// Runs the GPUI side until `done` holds. An extension guest (Markdown, media) answers on
    /// its own thread, so this waits in real time, for up to a minute.
    fn wait_until(
        cx: &mut gpui::VisualTestContext,
        what: &str,
        mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        loop {
            cx.run_until_parked();
            if done(cx) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
