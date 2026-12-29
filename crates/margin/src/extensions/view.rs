//! A tab's extension editor: shows the editor's frames with `surface()`, forwards input and IME,
//! sends resizes, and runs the file lifecycle (`init`, `dirty`, `save`, `reload`, `selection`).
//! When the process dies it shows the stopped state with Restart, which reopens the file from disk.
//! It also shows the file panels the editor asks for (`files/pick`, through [`super::panels`]) and
//! hands files dropped on it to an editor that takes drops.
//!
//! The surface handling is the T1 spike's (`spikes/surface/src/host/view.rs`), for one document of
//! a shared process.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, DragMoveEvent, ElementInputHandler,
    EntityInputHandler, EventEmitter, ExternalPaths, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, SharedString, Task, TouchPhase, UTF16Selection,
    Window, actions, canvas, div, prelude::*, px,
};
use margin_editor_protocol::protocol::{
    CAP_FILES, CAP_FILES_DROP, CursorShape, EditorMessage, FileInfo, HostMessage, InputEvent,
    Modifiers, PickRequest, PointerButton, Rect, Selection, ThemeMode, View, WheelPhase, WheelUnit,
};

use super::ExtensionHost;
use super::agent::{DocLink, Wake};
use super::manifest::FileEditor;
use super::panels::{self, PanelRequest};
use super::process::{DocEvent, ExtensionProcess};
use super::surface::{
    HostSurface, fall_back_to_memfd, fallback_epoch, hide_cursor_until_mouse_moves,
};
use crate::menus;
use crate::theme::{self, Appearance};
use gpui_component::input;

/// The key context of an extension editor. Tab and Shift+Tab are bound in it, so they reach the
/// editor instead of the window's focus cycling (gpui-base's Root binds them window-wide).
pub const KEY_CONTEXT: &str = "ExtensionEditor";

actions!(extension_editor, [ForwardTab, ForwardShiftTab]);

/// The bindings that keep Tab and Shift+Tab in an extension editor.
pub fn key_bindings() -> [gpui::KeyBinding; 2] {
    [
        gpui::KeyBinding::new("tab", ForwardTab, Some(KEY_CONTEXT)),
        gpui::KeyBinding::new("shift-tab", ForwardShiftTab, Some(KEY_CONTEXT)),
    ]
}

const NONE: Modifiers = Modifiers {
    shift: false,
    ctrl: false,
    alt: false,
    cmd: false,
};
const CMD: Modifiers = Modifiers { cmd: true, ..NONE };
const CMD_SHIFT: Modifiers = Modifiers {
    cmd: true,
    shift: true,
    ..NONE
};

/// Work to run once a replaced surface is no longer read ([`ExtensionView::after_present`]).
type AfterPresent = Box<dyn FnOnce(&mut ExtensionView, &mut Context<ExtensionView>)>;

/// How long a replaced surface stays reserved when the window draws no frame first: two
/// refreshes at 60 Hz.
const PRESENT_DELAY: Duration = Duration::from_millis(34);

/// What the view tells its tab.
#[derive(Debug)]
pub enum ExtensionViewEvent {
    DirtyChanged(bool),
    SelectionChanged,
    /// The editor encoded the file for the person's save. The tab writes it and answers with
    /// [`ExtensionView::save_answered`].
    Save(Result<Vec<u8>, String>),
    /// The editor started, failed to open the file, or stopped.
    StatusChanged,
    /// The editor entered (`true`) or left presentation mode (`present` in the protocol). The
    /// window shows only this view, full screen, while it lasts.
    PresentChanged(bool),
    /// Files dropped on the view that the editor does not take (`dropRefused`). The window opens
    /// them as it opens files dropped anywhere else.
    OpenFiles(Vec<PathBuf>),
    /// The person did something that can change the document: a key, text, a pointer press, a
    /// drag or release, a scroll or a drop. At most once per frame, and never for a pointer that
    /// only moves. The editor's own `dirty` message can come later, or not at all for an edit it
    /// does not count.
    Edited,
    /// Something asked an idle editor to start ([`DocLink::wake`]): the tab shows it
    /// ([`Wake::Edit`]) or starts it behind the Preview ([`Wake::Background`]).
    WakeRequested(Wake),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// The view exists but its editor has not started: a tab with a Preview shows the media
    /// view until the person picks Edit, or something needs the editor. No process, no overlay.
    Idle,
    Starting,
    Running,
    /// The file did not open; the editor shows why and refuses to save.
    Failed(String),
    Stopped(String),
}

/// The size a tab opened in the background gets until it is shown.
const BACKGROUND_SIZE: PixelSize = PixelSize {
    width: 1600,
    height: 1000,
    scale: 2.0,
};

/// A surface size in device pixels plus the scale it was made for.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PixelSize {
    width: u32,
    height: u32,
    scale: f32,
}

pub struct ExtensionView {
    editor: Arc<FileEditor>,
    path: PathBuf,
    focus_handle: FocusHandle,
    process: Option<Arc<ExtensionProcess>>,
    doc: String,
    link: DocLink,
    /// Bumped on every start, so events for an earlier document are ignored.
    generation: u64,
    status: Status,
    /// The process checked in, so surfaces can go to it.
    ready: bool,
    /// The file's bytes, read at start and sent with `init`.
    initial: Option<Vec<u8>>,
    /// Bytes the first start sends with `init` instead of reading the file: the document as it
    /// was before Margin closed with unsaved changes. A restart reads the file again.
    start_with: Option<Vec<u8>>,
    /// A mouse button is down over the view, so moving the pointer drags something.
    pointer_down: bool,
    /// When [`ExtensionViewEvent::Edited`] was last emitted.
    edited_at: Option<Instant>,
    /// Every surface the editor may still draw into or that is still shown, by id.
    surfaces: HashMap<u32, HostSurface>,
    /// The surface fallback epoch this view last saw (Linux), see `surface::fallback_epoch`.
    fallback_seen: u64,
    current_pair: Option<[u32; 2]>,
    displayed: Option<u32>,
    origin: Point<Pixels>,
    wanted: Option<PixelSize>,
    sent: Option<PixelSize>,
    resize_in_flight: bool,
    /// The tab is not shown, so the editor is suspended.
    hidden: bool,
    /// Open the document at [`BACKGROUND_SIZE`] although the view is hidden and has no layout.
    /// For a tab opened behind the front one, whose export or tools need the editor running.
    open_when_hidden: bool,
    cursor: CursorShape,
    caret: Option<Rect>,
    caret_moved: bool,
    marked_text: Option<String>,
    started_at: Instant,
    first_frame: Option<Duration>,
    frames: u64,
    dirty: bool,
    selection: Option<Selection>,
    theme_sent: Option<ThemeMode>,
    /// The editor is presenting (a slide show).
    presenting: bool,
    /// When Esc was last pressed while presenting: a second one within [`ESCAPE_TWICE`] leaves
    /// presentation mode even if the editor does not.
    escape_at: Option<Instant>,
    /// The `files/pick` whose panel is on screen.
    pick: Option<u64>,
    /// The files held over the view that the editor was told about (`filesHovered`).
    hovering: Vec<PathBuf>,
    /// The person chose File › Export… while the editor was not ready: send `showExport` when
    /// it is.
    show_export_when_ready: bool,
    /// Every key event sent to the editor, for tests.
    #[cfg(test)]
    forwarded_keys: Vec<InputEvent>,
    /// Every message sent to the editor, for tests.
    #[cfg(test)]
    sent_messages: RefCell<Vec<HostMessage>>,
    /// The capabilities a test's editor declared, standing in for a process's `hello`.
    #[cfg(test)]
    test_capabilities: Option<Vec<String>>,
    _task: Option<Task<()>>,
    /// Forwards [`DocLink::wake`] requests of an idle view as events.
    _wake_task: Option<Task<()>>,
}

/// How often at most the view tells its tab that the person edited: once per frame at 60 Hz.
const EDITED_EVERY: Duration = Duration::from_millis(16);

/// How close two Esc presses must be for Margin to leave presentation mode itself.
const ESCAPE_TWICE: Duration = Duration::from_millis(600);

impl EventEmitter<ExtensionViewEvent> for ExtensionView {}

impl ExtensionView {
    pub fn new(
        editor: Arc<FileEditor>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_start_bytes(editor, path, None, window, cx)
    }

    /// Like [`Self::new`], but the editor opens `start_with` instead of the file's bytes when
    /// there are some. For a document that had unsaved changes when Margin closed.
    pub fn with_start_bytes(
        editor: Arc<FileEditor>,
        path: PathBuf,
        start_with: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(editor, path, start_with, true, window, cx)
    }

    /// A view whose editor has not started ([`Status::Idle`]) and which counts as hidden, for a
    /// tab that opens in its Preview. [`Self::start_idle`] starts it.
    pub fn idle(
        editor: Arc<FileEditor>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(editor, path, None, false, window, cx)
    }

    fn build(
        editor: Arc<FileEditor>,
        path: PathBuf,
        start_with: Option<Vec<u8>>,
        start: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            editor,
            path,
            focus_handle: cx.focus_handle(),
            process: None,
            doc: String::new(),
            link: DocLink::default(),
            generation: 0,
            status: if start {
                Status::Starting
            } else {
                Status::Idle
            },
            ready: false,
            initial: None,
            start_with,
            pointer_down: false,
            edited_at: None,
            surfaces: HashMap::new(),
            fallback_seen: fallback_epoch(),
            current_pair: None,
            displayed: None,
            origin: Point::default(),
            wanted: None,
            sent: None,
            resize_in_flight: false,
            hidden: !start,
            open_when_hidden: false,
            cursor: CursorShape::Default,
            caret: None,
            caret_moved: false,
            marked_text: None,
            started_at: Instant::now(),
            first_frame: None,
            frames: 0,
            dirty: false,
            selection: None,
            theme_sent: None,
            presenting: false,
            escape_at: None,
            pick: None,
            hovering: Vec::new(),
            #[cfg(test)]
            forwarded_keys: Vec::new(),
            show_export_when_ready: false,
            #[cfg(test)]
            sent_messages: RefCell::new(Vec::new()),
            #[cfg(test)]
            test_capabilities: None,
            _task: None,
            _wake_task: None,
        };
        cx.on_focus(&view.focus_handle, window, |this, _, _| {
            this.send_input(InputEvent::Focus { focused: true });
        })
        .detach();
        cx.on_blur(&view.focus_handle, window, |this, _, _| {
            this.send_input(InputEvent::Focus { focused: false });
        })
        .detach();
        cx.on_release(|this: &mut Self, cx| this.close_doc(cx))
            .detach();
        if start {
            view.start(window, cx);
        } else {
            view.link.set_idle(true);
            let (tx, mut rx) = mpsc::unbounded();
            view.link.set_wake(Some(tx));
            view._wake_task = Some(cx.spawn(async move |this, cx| {
                while let Some(wake) = rx.next().await {
                    if this
                        .update(cx, |_, cx| cx.emit(ExtensionViewEvent::WakeRequested(wake)))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        view
    }

    /// Whether File › Export is one "Export…" item that opens the editor's own screen. Before the
    /// editor starts the manifest's `exportScreen` says so. After that the process must have
    /// declared `export.screen` in its `hello`.
    pub fn has_export_screen(&self) -> bool {
        self.editor.export_screen
            && (self.is_idle()
                || self.has_capability(margin_editor_protocol::protocol::CAP_EXPORT_SCREEN))
    }

    /// Shows the editor's own export screen: sends `showExport` now, or when the editor is ready
    /// (it may still be starting, or idle behind a Preview, which this starts). Does nothing for
    /// an editor that did not declare `export.screen`, or one that stopped or failed.
    pub fn show_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.export_screen {
            return;
        }
        match self.status {
            Status::Running if self.has_export_screen() => self.send_show_export(),
            // The process has not said what it declares yet. `ready` comes after its `hello`,
            // so the check happens there.
            Status::Idle | Status::Starting => {
                self.show_export_when_ready = true;
                self.start_idle(window, cx);
            }
            Status::Running | Status::Failed(_) | Status::Stopped(_) => {}
        }
    }

    fn send_show_export(&self) {
        self.send(HostMessage::ShowExport {
            doc: self.doc.clone(),
        });
    }

    /// Whether the editor has not started yet ([`Status::Idle`]).
    pub fn is_idle(&self) -> bool {
        self.status == Status::Idle
    }

    /// Starts the editor of an idle view on the file. Does nothing for any other status. The
    /// view stays hidden until [`Self::set_hidden`] shows it, so a start for an export or a tool
    /// call can run behind the Preview ([`Self::open_in_background`]).
    pub fn start_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_idle() {
            self.start(window, cx);
        }
    }

    /// Opens the file in the editor's process, starting the process when none runs.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_doc(cx);
        self.generation += 1;
        let generation = self.generation;
        self.status = Status::Starting;
        self.ready = false;
        self.surfaces.clear();
        self.current_pair = None;
        self.displayed = None;
        self.sent = None;
        self.resize_in_flight = false;
        self.cursor = CursorShape::Default;
        self.caret = None;
        self.marked_text = None;
        self.first_frame = None;
        self.frames = 0;
        self.dirty = false;
        self.selection = None;
        self.theme_sent = None;
        self.pick = None;
        self.hovering.clear();
        self.started_at = Instant::now();
        cx.emit(ExtensionViewEvent::StatusChanged);

        // A file the editor opens by path is never read here: `init` has no bytes and the editor
        // opens `FileInfo.path` itself.
        let read = match self.start_with.take() {
            Some(bytes) => Ok(bytes),
            None if self.editor.opens_by_path(&self.path) => Ok(Vec::new()),
            None => std::fs::read(&self.path),
        };
        match read {
            Ok(bytes) => self.initial = Some(bytes),
            Err(err) => {
                self.status = Status::Stopped(format!("Margin can't read the file: {err}"));
                self.show_export_when_ready = false;
                self.sync_opening();
                cx.notify();
                return;
            }
        }
        let process = match ExtensionHost::process_for(&self.editor, cx) {
            Ok(process) => process,
            Err(err) => {
                self.status = Status::Stopped(format!("{err:#}"));
                self.show_export_when_ready = false;
                self.sync_opening();
                cx.notify();
                return;
            }
        };
        self.doc = ExtensionHost::next_doc_id(cx);
        let (tx, mut rx) = mpsc::unbounded();
        process.attach(&self.doc, tx);
        self.process = Some(process);
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    if this.generation == generation {
                        this.on_doc_event(event, window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
        self.sync_opening();
        cx.notify();
    }

    /// Tells the link whether this editor is starting and will open its document by itself: it
    /// has a process that has not sent `ready` for the document, and the tab is shown or was
    /// told to open behind the front tab. Callers that need the running editor wait only while
    /// this is true. It is derived from the state, so call it after any change to that state.
    fn sync_opening(&self) {
        let opening = self.process.is_some()
            && matches!(self.status, Status::Starting)
            && (self.sent.is_some() || !self.hidden || self.open_when_hidden);
        self.link.set_opening(opening);
        self.link.set_idle(self.status == Status::Idle);
    }

    /// Lets the editor forget the current document.
    fn close_doc(&mut self, cx: &mut App) {
        self.link.set(None);
        if let Some(process) = self.process.take() {
            process.close(&self.doc);
            ExtensionHost::release_if_idle(&self.editor.id, cx);
        }
        self.sync_opening();
    }

    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start(window, cx);
    }

    /// Opens the file again with `editor`, the same editor from a newer version of its
    /// extension. The file is read from disk, so call it only when the tab has nothing unsaved.
    pub fn switch_editor(
        &mut self,
        editor: Arc<FileEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_doc(cx);
        self.editor = editor;
        // An idle view starts when something needs the editor, with the new one.
        if !self.is_idle() {
            self.start(window, cx);
        }
    }

    /// Ends the editor's process at once, as a crash would. For tests and evidence.
    pub fn kill_process(&self) {
        if let Some(process) = &self.process {
            process.kill();
        }
    }

    pub fn editor(&self) -> &Arc<FileEditor> {
        &self.editor
    }

    /// The link the agent core reaches this tab's document through.
    pub fn link(&self) -> DocLink {
        self.link.clone()
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Takes the view as running without a process, so saves can be requested. For tests.
    #[cfg(test)]
    pub(crate) fn set_running_for_tests(&mut self) {
        self.status = Status::Running;
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    pub fn pid(&self) -> Option<i32> {
        self.process.as_ref().map(|p| p.pid)
    }

    pub fn first_frame(&self) -> Option<Duration> {
        self.first_frame
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The view's top left in window coordinates, from the last layout.
    pub fn origin(&self) -> Point<Pixels> {
        self.origin
    }

    pub fn doc_id(&self) -> &str {
        &self.doc
    }

    /// The file moved, for example after a `.jam` was first saved as `.figcraft`.
    pub fn set_path(&mut self, path: PathBuf) {
        self.path = path;
    }

    /// Asks the editor to encode the file for the person's save. The bytes come back as
    /// [`ExtensionViewEvent::Save`]. Returns false when the editor is not running.
    pub fn request_save(&self) -> bool {
        if !matches!(self.status, Status::Running | Status::Failed(_)) {
            return false;
        }
        self.send(HostMessage::RequestSave {
            doc: self.doc.clone(),
            id: None,
        });
        true
    }

    /// The tab wrote (or failed to write) the bytes of the last [`ExtensionViewEvent::Save`].
    pub fn save_answered(&self, result: Result<(), String>) {
        let doc = self.doc.clone();
        match result {
            Ok(()) => self.send(HostMessage::Saved { doc }),
            Err(error) => self.send(HostMessage::SaveFailed { doc, error }),
        }
    }

    /// The file changed on disk and the tab has no unsaved edits.
    pub fn reload(&self, bytes: Vec<u8>) {
        if matches!(self.status, Status::Running | Status::Failed(_)) {
            self.send_bytes(
                HostMessage::Reload {
                    doc: self.doc.clone(),
                },
                bytes,
            );
        }
    }

    /// The file changed on disk, and the editor opens it by path ([`FileEditor::opens_by_path`]):
    /// `reload` carries no bytes and the editor opens its file again.
    pub fn reload_by_path(&self) {
        self.reload(Vec::new());
    }

    /// Starts the editor on the document without a layout, for a tab that gets no frame: one
    /// behind the front tab, or the front tab of a window that draws none. A surface editor opens
    /// its document only once it has a size, so without this such a tab never runs, and nothing
    /// can export it. When the tab is shown,
    /// its real size replaces this one.
    pub fn open_in_background(&mut self, cx: &mut Context<Self>) {
        if self.sent.is_some() || self.is_idle() {
            return;
        }
        self.open_when_hidden = true;
        if self.wanted.is_none() {
            self.wanted = Some(BACKGROUND_SIZE);
        }
        self.sync_opening();
        self.sync_size(cx);
    }

    /// The tab was hidden or shown. A hidden editor releases its GPU memory and draws nothing;
    /// the last frame stays for when the tab comes back.
    pub fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
        self.sync_opening();
        if !matches!(self.status, Status::Running | Status::Failed(_)) || self.sent.is_none() {
            return;
        }
        if hidden {
            self.send(HostMessage::Suspend {
                doc: self.doc.clone(),
            });
            let displayed = self.displayed;
            self.surfaces.retain(|id, _| Some(*id) == displayed);
            self.current_pair = None;
            self.resize_in_flight = false;
        } else {
            self.send(HostMessage::Resume {
                doc: self.doc.clone(),
            });
            // The editor gave up its surfaces: a `resize` brings a new pair.
            self.sent = self.wanted.map(|size| PixelSize {
                width: 0,
                height: 0,
                scale: size.scale,
            });
            self.sync_size(cx);
        }
        cx.notify();
    }

    /// The frame on screen as RGBA rows: the editor's last frame, also while the tab is hidden.
    /// `None` until the editor has drawn one.
    pub fn frame_rgba(&self) -> Option<Result<(u32, u32, Vec<u8>)>> {
        let surface = self.displayed.and_then(|id| self.surfaces.get(&id))?;
        Some(surface.read_rgba())
    }

    /// Writes the frame on screen as a PNG. For evidence.
    pub fn write_png(&self, path: &Path) -> Result<()> {
        let (width, height, rgba) = self.frame_rgba().context("no frame on screen")??;
        write_png(path, width, height, &rgba)
    }

    fn send(&self, message: HostMessage) {
        #[cfg(test)]
        self.sent_messages.borrow_mut().push(message.clone());
        if let Some(process) = &self.process {
            process.send(message, None);
        }
    }

    fn send_bytes(&self, message: HostMessage, bytes: Vec<u8>) {
        if let Some(process) = &self.process {
            process.send(message, Some(bytes));
        }
    }

    /// Whether the editor is presenting (a slide show).
    pub fn presenting(&self) -> bool {
        self.presenting
    }

    /// Margin leaves presentation mode on its own (Esc twice, or the window left full screen)
    /// and tells the editor.
    pub fn end_presenting(&mut self, cx: &mut Context<Self>) {
        if !self.presenting {
            return;
        }
        self.presenting = false;
        self.escape_at = None;
        self.send(HostMessage::Present {
            doc: self.doc.clone(),
            on: false,
        });
        cx.emit(ExtensionViewEvent::PresentChanged(false));
        cx.notify();
    }

    /// Tells the tab the person did something that can change the document, at most once per
    /// frame.
    fn edited(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self
            .edited_at
            .is_some_and(|at| now.duration_since(at) < EDITED_EVERY)
        {
            return;
        }
        self.edited_at = Some(now);
        cx.emit(ExtensionViewEvent::Edited);
    }

    /// Stops the editor and shows `reason` with Restart, which opens the file from disk. For a
    /// document that did not open from the bytes Margin kept for it.
    pub fn stop_with(&mut self, reason: String, cx: &mut Context<Self>) {
        self.close_doc(cx);
        self.ready = false;
        self.dirty = false;
        self.status = Status::Stopped(reason);
        self.show_export_when_ready = false;
        self.sync_opening();
        cx.emit(ExtensionViewEvent::StatusChanged);
        cx.emit(ExtensionViewEvent::DirtyChanged(false));
        cx.notify();
    }

    fn send_input(&self, event: InputEvent) {
        if self.accepts_input() {
            self.send(HostMessage::Input {
                doc: self.doc.clone(),
                events: vec![event],
            });
        }
    }

    fn accepts_input(&self) -> bool {
        matches!(self.status, Status::Running | Status::Failed(_))
            && !self.hidden
            && self.sent.is_some()
    }

    fn on_doc_event(&mut self, event: DocEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DocEvent::Ready => {
                self.ready = true;
                self.sync_size(cx);
            }
            DocEvent::Message(message, bytes) => self.on_message(message, bytes, window, cx),
            DocEvent::Exited(status) => {
                self.link.set(None);
                self.process = None;
                self.ready = false;
                self.dirty = false;
                self.status = Status::Stopped(status);
                self.show_export_when_ready = false;
                self.sync_opening();
                self.cursor = CursorShape::Default;
                self.caret = None;
                self.marked_text = None;
                if std::mem::take(&mut self.presenting) {
                    cx.emit(ExtensionViewEvent::PresentChanged(false));
                }
                cx.emit(ExtensionViewEvent::StatusChanged);
                cx.emit(ExtensionViewEvent::DirtyChanged(false));
            }
        }
        cx.notify();
    }

    fn on_message(
        &mut self,
        message: EditorMessage,
        bytes: Option<Vec<u8>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match message {
            EditorMessage::Ready { error, .. } => {
                match error {
                    Some(error) => {
                        log::warn!("{} did not open: {error}", self.path.display());
                        self.status = Status::Failed(error);
                        self.show_export_when_ready = false;
                    }
                    None => {
                        self.status = Status::Running;
                        if let Some(process) = &self.process {
                            self.link.set(Some((process.clone(), self.doc.clone())));
                        }
                        if std::mem::take(&mut self.show_export_when_ready)
                            && self.has_export_screen()
                        {
                            self.send_show_export();
                        }
                    }
                }
                self.sync_opening();
                cx.emit(ExtensionViewEvent::StatusChanged);
            }
            EditorMessage::Frame { surface, .. } => self.on_frame(surface, window, cx),
            EditorMessage::SurfaceFailed { reason, .. } => {
                // Linux: the editor could not use the dma-buf pair. Every new pair is a memfd.
                let switched = fall_back_to_memfd(&reason);
                self.fallback_seen = fallback_epoch();
                if switched {
                    self.restart_surfaces(cx);
                } else {
                    log::error!("{}: the editor cannot use its surfaces: {reason}", self.doc);
                }
            }
            EditorMessage::ClipboardRead { id } => {
                // Linux: only this process may read the clipboard on Wayland.
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                log::info!(
                    "clipboard: the editor read {} bytes of text",
                    text.as_ref().map_or(0, String::len)
                );
                self.send(HostMessage::ClipboardText { id, text });
            }
            EditorMessage::ClipboardWrite { id, text } => {
                log::info!("clipboard: the editor wrote {} bytes of text", text.len());
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.send(HostMessage::ClipboardWritten { id, error: None });
            }
            EditorMessage::Caret { rect, .. } => {
                self.caret = rect;
                self.caret_moved = true;
            }
            EditorMessage::Cursor { shape, .. } => {
                if shape == CursorShape::Hidden && self.cursor != CursorShape::Hidden {
                    hide_cursor_until_mouse_moves();
                }
                self.cursor = shape;
            }
            EditorMessage::Present { on, .. } => {
                if self.presenting != on {
                    self.presenting = on;
                    self.escape_at = None;
                    cx.emit(ExtensionViewEvent::PresentChanged(on));
                }
            }
            EditorMessage::Dirty { dirty, .. } => {
                if self.dirty != dirty {
                    self.dirty = dirty;
                    cx.emit(ExtensionViewEvent::DirtyChanged(dirty));
                }
            }
            EditorMessage::Save { error, .. } => {
                let result = match error {
                    Some(error) => Err(error),
                    None => Ok(bytes.unwrap_or_default()),
                };
                cx.emit(ExtensionViewEvent::Save(result));
            }
            EditorMessage::Selection { selection, .. } => {
                if self.selection != selection {
                    self.selection = selection;
                    cx.emit(ExtensionViewEvent::SelectionChanged);
                }
            }
            EditorMessage::FilesPick { id, request, .. } => self.pick(id, request, window, cx),
            EditorMessage::DropRefused { paths, .. } => {
                let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
                if !paths.is_empty() {
                    cx.emit(ExtensionViewEvent::OpenFiles(paths));
                }
            }
            // Routed to the agent core by the process, or not about a document.
            EditorMessage::Hello { .. }
            | EditorMessage::Mcp { .. }
            | EditorMessage::Encoded { .. }
            | EditorMessage::Exported { .. }
            | EditorMessage::ExportProgress { .. } => {}
        }
    }

    fn on_frame(&mut self, surface: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.surfaces.get(&surface) else {
            log::debug!("frame for released surface {surface}");
            return;
        };
        shown.frame_arrived();
        if self.first_frame.is_none() {
            let elapsed = self.started_at.elapsed();
            log::info!(
                "{}: first frame {:.1} ms after the tab opened",
                self.editor.id,
                elapsed.as_secs_f64() * 1000.0
            );
            self.first_frame = Some(elapsed);
        }
        self.frames += 1;
        let previous = self.displayed.replace(surface);
        let in_current = self
            .current_pair
            .is_some_and(|pair| pair.contains(&surface));
        if in_current && self.resize_in_flight {
            // The editor moved to the new pair; the old one goes once it is off screen.
            self.resize_in_flight = false;
            let keep = self.current_pair;
            let stale: Vec<u32> = self
                .surfaces
                .keys()
                .copied()
                .filter(|id| !keep.is_some_and(|pair| pair.contains(id)))
                .collect();
            self.after_present(window, cx, move |this, _| {
                for id in stale {
                    this.surfaces.remove(&id);
                }
            });
            self.sync_size(cx);
        } else if let Some(previous) = previous
            && previous != surface
            && self
                .current_pair
                .is_some_and(|pair| pair.contains(&previous))
        {
            // Hand the old surface back once GPUI can no longer be reading it.
            let doc = self.doc.clone();
            self.after_present(window, cx, move |this, _| {
                this.send(HostMessage::FrameDone {
                    doc,
                    surface: previous,
                });
            });
        }
    }

    /// Runs `f` once the previous surface is surely no longer read: at the window's next frame,
    /// one display refresh after GPUI last drew it (the next-frame callbacks run before that
    /// frame draws, and the new surface is in it), so a moving editor keeps up with 60 or 120 Hz.
    /// GPUI draws no frames while the window is occluded, and the editor must not starve then,
    /// so a timer of two 60 Hz refreshes runs `f` if no frame came first.
    fn after_present(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let once: Rc<RefCell<Option<AfterPresent>>> = Rc::new(RefCell::new(Some(Box::new(f))));
        let on_frame = once.clone();
        let view = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            if let Some(f) = on_frame.borrow_mut().take() {
                log::trace!("surface released on the next frame");
                let _ = view.update(cx, |this, cx| f(this, cx));
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PRESENT_DELAY).await;
            let f = once.borrow_mut().take();
            if let Some(f) = f {
                log::trace!("surface released by the timer");
                let _ = this.update(cx, |this, cx| f(this, cx));
            }
        })
        .detach();
    }

    /// Replaces the pair the editor draws into by a new one at the same size, with a `resize`.
    fn restart_surfaces(&mut self, cx: &mut App) {
        if self.sent.is_none() {
            return;
        }
        self.resize_in_flight = false;
        self.sent = self.wanted.map(|size| PixelSize {
            width: 0,
            height: 0,
            scale: size.scale,
        });
        self.sync_size(cx);
    }

    /// Sends a new pair of surfaces, with `init` the first time, when the view's pixel size or
    /// scale changed.
    fn sync_size(&mut self, cx: &mut App) {
        let Some(wanted) = self.wanted else {
            return;
        };
        let Some(process) = self.process.clone() else {
            return;
        };
        let first_in_background = self.open_when_hidden && self.sent.is_none();
        if !self.ready
            || self.resize_in_flight
            || self.sent == Some(wanted)
            || (self.hidden && !first_in_background)
        {
            return;
        }
        if matches!(self.status, Status::Stopped(_)) {
            return;
        }
        let first = self.sent.is_none();
        if first && self.initial.is_none() {
            return;
        }
        let ids = process.surface_ids();
        let pair = match (
            HostSurface::new(wanted.width, wanted.height, wanted.scale),
            HostSurface::new(wanted.width, wanted.height, wanted.scale),
        ) {
            (Ok(a), Ok(b)) => [a, b],
            (Err(error), _) | (_, Err(error)) => {
                log::error!("creating surfaces: {error:#}");
                return;
            }
        };
        if let Err(error) = process.send_surfaces(
            &self.doc,
            ids,
            [pair[0].native(), pair[1].native()],
            wanted.width,
            wanted.height,
        ) {
            log::error!("sending surfaces: {error:#}");
            return;
        }
        let [a, b] = pair;
        self.surfaces.insert(ids[0], a);
        self.surfaces.insert(ids[1], b);
        let view = View {
            width: wanted.width as f32 / wanted.scale,
            height: wanted.height as f32 / wanted.scale,
            scale: wanted.scale,
        };
        if first {
            let theme = theme_mode(cx);
            self.theme_sent = Some(theme);
            let file = FileInfo {
                name: self
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: Some(self.path.to_string_lossy().into_owned()),
                read_only: false,
            };
            let bytes = self.initial.take().unwrap_or_default();
            process.send(
                HostMessage::Init {
                    doc: self.doc.clone(),
                    file,
                    theme,
                    view,
                    surfaces: ids,
                },
                Some(bytes),
            );
        } else {
            process.send(
                HostMessage::Resize {
                    doc: self.doc.clone(),
                    width: view.width,
                    height: view.height,
                    scale: view.scale,
                    surfaces: ids,
                },
                None,
            );
        }
        self.current_pair = Some(ids);
        self.sent = Some(wanted);
        self.sync_opening();
        self.resize_in_flight = true;
    }

    fn layout_changed(&mut self, bounds: Bounds<Pixels>, scale: f32, cx: &mut App) {
        self.origin = bounds.origin;
        let width = (f32::from(bounds.size.width) * scale).round() as u32;
        let height = (f32::from(bounds.size.height) * scale).round() as u32;
        if width == 0 || height == 0 {
            return;
        }
        self.wanted = Some(PixelSize {
            width,
            height,
            scale,
        });
        // Surfaces made before the dma-buf fallback cannot be shown.
        let epoch = fallback_epoch();
        if self.fallback_seen != epoch {
            self.fallback_seen = epoch;
            self.restart_surfaces(cx);
        }
        // Cheap when nothing changed; also retries a pair that failed to go out.
        self.sync_size(cx);
        // Margin's light or dark mode changed since the editor last heard.
        if self.sent.is_some()
            && let Some(sent) = self.theme_sent
            && sent != theme_mode(cx)
        {
            let mode = theme_mode(cx);
            self.theme_sent = Some(mode);
            self.send(HostMessage::Theme {
                doc: self.doc.clone(),
                mode,
            });
        }
    }

    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.origin;
        (f32::from(local.x), f32::from(local.y))
    }

    fn send_ime(&self, preedit: Option<String>, commit: Option<String>) {
        if self.accepts_input() {
            self.send(HostMessage::Ime {
                doc: self.doc.clone(),
                preedit,
                commit,
            });
        }
    }

    fn marked_len(&self) -> usize {
        self.marked_text
            .as_deref()
            .map(|text| text.encode_utf16().count())
            .unwrap_or(0)
    }

    /// Whether the editor declared `capability` in its `hello`.
    fn has_capability(&self, capability: &str) -> bool {
        #[cfg(test)]
        if let Some(capabilities) = &self.test_capabilities {
            return capabilities.iter().any(|c| c == capability);
        }
        self.process
            .as_ref()
            .is_some_and(|p| p.has_capability(capability))
    }

    /// Shows the file panel the editor asked for, as a sheet on the window, and answers with the
    /// chosen paths. One panel at a time: a second request while one is open is answered
    /// cancelled, as is a request from an editor that did not declare `files`. The answer of a
    /// panel whose tab closed, or whose document was reopened meanwhile, is dropped.
    fn pick(&mut self, id: u64, request: PickRequest, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_capability(CAP_FILES) {
            log::warn!(
                "{} asked for a file panel without the `{CAP_FILES}` capability",
                self.editor.id
            );
            self.answer_pick(id, None);
            return;
        }
        if self.pick.is_some() {
            log::info!("{}: a file panel is already open", self.editor.id);
            self.answer_pick(id, None);
            return;
        }
        self.pick = Some(id);
        let panel = PanelRequest {
            kind: request.kind,
            title: request.title,
            filters: request.filters,
            directory: panels::start_directory(request.directory.as_deref(), &self.path),
            file_name: request.file_name,
        };
        let answer = panels::show(panel, window, cx);
        let doc = self.doc.clone();
        cx.spawn(async move |this, cx| {
            let paths = answer.await.ok().flatten();
            let _ = this.update(cx, |this, _| {
                if this.doc == doc && this.pick == Some(id) {
                    this.pick = None;
                    this.answer_pick(id, paths);
                }
            });
        })
        .detach();
    }

    fn answer_pick(&self, id: u64, paths: Option<Vec<PathBuf>>) {
        let paths = paths.map(|paths| {
            paths
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        });
        self.send(HostMessage::FilesPicked {
            doc: self.doc.clone(),
            id,
            paths,
        });
    }

    /// Whether files dropped on the view go to the editor. Otherwise the window opens them.
    pub fn takes_drops(&self) -> bool {
        self.accepts_input() && self.has_capability(CAP_FILES_DROP)
    }

    /// Files from another app moved over the window: the editor hears which are held over its
    /// view, and when they leave it.
    fn drag_move(
        &mut self,
        event: &DragMoveEvent<ExternalPaths>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let over = event.bounds.contains(&event.event.position);
        let paths: Vec<PathBuf> = match event.dragged_item().downcast_ref::<ExternalPaths>() {
            Some(paths) if over => paths.paths().to_vec(),
            _ => Vec::new(),
        };
        self.set_hovering(paths);
    }

    fn set_hovering(&mut self, paths: Vec<PathBuf>) {
        if self.hovering == paths {
            return;
        }
        self.hovering = paths;
        let paths = self
            .hovering
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        self.send_input(InputEvent::FilesHovered { paths });
    }

    /// Files let go over the view: the editor gets them at the pointer and answers `dropRefused`
    /// with those it does not take.
    pub fn drop_files(&mut self, paths: &[PathBuf], position: Point<Pixels>) {
        self.hovering.clear();
        let (x, y) = self.local(position);
        self.send_input(InputEvent::FilesDropped {
            x,
            y,
            paths: paths
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
        });
    }

    /// The messages sent to the editor so far, for tests.
    #[cfg(test)]
    pub(crate) fn take_sent(&self) -> Vec<HostMessage> {
        std::mem::take(&mut *self.sent_messages.borrow_mut())
    }

    /// Acts as if the editor had opened the file and drawn, for tests with no process.
    #[cfg(test)]
    pub(crate) fn run_for_tests(&mut self) {
        self.status = Status::Running;
        self.sent = Some(PixelSize {
            width: 800,
            height: 600,
            scale: 2.0,
        });
    }

    /// Stands in for a process's `hello`, for tests.
    #[cfg(test)]
    pub(crate) fn set_test_capabilities(&mut self, capabilities: &[&str]) {
        self.test_capabilities = Some(capabilities.iter().map(|c| c.to_string()).collect());
    }

    /// Delivers `message` as if the editor had sent it, for tests.
    #[cfg(test)]
    pub(crate) fn deliver(
        &mut self,
        message: EditorMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.on_message(message, None, window, cx);
    }

    /// Test and capture path: runs a key down and up through the same code a real key takes.
    pub fn simulate_key(&mut self, key: &str, mods: Modifiers) {
        self.send_input(InputEvent::KeyDown {
            key: key.into(),
            mods,
            repeat: false,
        });
        self.send_input(InputEvent::KeyUp {
            key: key.into(),
            mods,
        });
    }
}

/// Writes tightly packed RGBA rows as a PNG.
pub(crate) fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

fn theme_mode(cx: &App) -> ThemeMode {
    match theme::tokens(cx).appearance {
        Appearance::Light => ThemeMode::Light,
        Appearance::Dark => ThemeMode::Dark,
    }
}

/// The protocol's `cmd` is the command key of the system: Cmd on macOS, Ctrl on Windows and Linux
/// (where GPUI's `platform` modifier is the Windows or Super key).
fn mods(modifiers: &gpui::Modifiers) -> Modifiers {
    let ctrl_is_cmd = !cfg!(target_os = "macos");
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.control && !ctrl_is_cmd,
        alt: modifiers.alt,
        cmd: if ctrl_is_cmd {
            modifiers.control
        } else {
            modifiers.platform
        },
    }
}

fn pointer_button(button: MouseButton) -> Option<PointerButton> {
    match button {
        MouseButton::Left => Some(PointerButton::Left),
        MouseButton::Right => Some(PointerButton::Right),
        MouseButton::Middle => Some(PointerButton::Middle),
        _ => None,
    }
}

fn cursor_style(shape: CursorShape) -> CursorStyle {
    match shape {
        CursorShape::Default => CursorStyle::Arrow,
        CursorShape::Text => CursorStyle::IBeam,
        CursorShape::Pointer => CursorStyle::PointingHand,
        CursorShape::Crosshair => CursorStyle::Crosshair,
        CursorShape::Grab => CursorStyle::OpenHand,
        CursorShape::Grabbing => CursorStyle::ClosedHand,
        CursorShape::ResizeH => CursorStyle::ResizeLeftRight,
        CursorShape::ResizeV => CursorStyle::ResizeUpDown,
        CursorShape::NotAllowed => CursorStyle::OperationNotAllowed,
        // GPUI has no hidden cursor style; `hide_cursor_until_mouse_moves` hides it.
        CursorShape::Hidden => CursorStyle::Arrow,
    }
}

impl Focusable for ExtensionView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ExtensionView {
    fn render_overlay(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let t = theme::tokens(cx).clone();
        let (title, detail, restart) = match &self.status {
            Status::Starting if self.displayed.is_none() => (
                SharedString::from(format!("Starting {}…", self.editor.label)),
                None,
                false,
            ),
            Status::Stopped(reason) => (
                SharedString::from("The editor stopped"),
                Some(SharedString::from(reason.clone())),
                true,
            ),
            _ => return None,
        };
        let mut overlay = div()
            .absolute()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .bg(t.bg_editor)
            .font_family(t.ui_font.clone())
            .text_color(t.text)
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );
        if let Some(detail) = detail {
            overlay = overlay.child(div().text_size(px(12.)).text_color(t.text_2).child(detail));
        }
        if restart {
            overlay = overlay.child(
                div()
                    .id("restart")
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .bg(t.accent)
                    .text_color(gpui::white())
                    .text_size(px(13.))
                    .cursor(CursorStyle::PointingHand)
                    .child("Restart")
                    .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            );
        }
        Some(overlay)
    }
}

impl Render for ExtensionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.caret_moved) {
            window.invalidate_character_coordinates();
        }
        let entity = cx.entity();
        let t = theme::tokens(cx).clone();
        let displayed = self
            .displayed
            .and_then(|id| self.surfaces.get(&id))
            .map(|surface| {
                surface.element(
                    surface.width as f32 / surface.scale,
                    surface.height as f32 / surface.scale,
                )
            });

        let mut content = div()
            .id("extension-editor")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(t.bg_editor)
            .track_focus(&self.focus_handle)
            .cursor(cursor_style(self.cursor))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .when(self.takes_drops(), |content| {
                content
                    .on_drag_move(cx.listener(Self::drag_move))
                    // Taking the drop here stops it: the window does not open the files too.
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                        this.drop_files(paths.paths(), window.mouse_position());
                        this.edited(cx);
                    }))
            })
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                if !hovered {
                    this.send_input(InputEvent::PointerLeave);
                }
            }))
            .on_scroll(cx.listener(Self::scroll))
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &ForwardTab, _, cx| {
                this.forward_tab(false);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &ForwardShiftTab, _, cx| {
                this.forward_tab(true);
                this.edited(cx);
            }))
            // Menu items arrive as actions; the editor gets the key it already handles for them.
            .on_action(cx.listener(|this, _: &input::Undo, _, cx| {
                this.press("z", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Redo, _, cx| {
                this.press("z", CMD_SHIFT);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Cut, _, cx| {
                this.press("x", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Copy, _, cx| {
                // core-names: allow the C key
                this.press("c", CMD);
                // core-names: end
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Paste, _, cx| {
                this.press("v", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Delete, _, cx| {
                this.press("delete", NONE);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::SelectAll, _, cx| {
                this.press("a", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &input::Search, _, cx| {
                this.press("f", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &menus::FindNext, _, cx| {
                this.press("g", CMD);
                this.edited(cx);
            }))
            .on_action(cx.listener(|this, _: &menus::FindPrevious, _, cx| {
                this.press("g", CMD_SHIFT);
                this.edited(cx);
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up));

        if let Some(frame) = displayed {
            content = content.child(frame);
        }
        let input_entity = entity.clone();
        content = content.child(
            canvas(
                move |bounds, window, cx| {
                    let scale = window.scale_factor();
                    entity.update(cx, |this, cx| this.layout_changed(bounds, scale, cx));
                    bounds
                },
                move |bounds, _, window, cx| {
                    let focus = input_entity.read(cx).focus_handle.clone();
                    window.handle_input(&focus, ElementInputHandler::new(bounds, input_entity), cx);
                },
            )
            .absolute()
            .size_full(),
        );
        content = content.children(self.render_overlay(cx));
        content
    }
}

impl ExtensionView {
    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(button) = pointer_button(event.button) else {
            return;
        };
        let (x, y) = self.local(event.position);
        self.pointer_down = true;
        self.send_input(InputEvent::PointerDown {
            x,
            y,
            button,
            mods: mods(&event.modifiers),
            clicks: u32::try_from(event.click_count).unwrap_or(1),
        });
        self.edited(cx);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(button) = pointer_button(event.button) else {
            return;
        };
        let (x, y) = self.local(event.position);
        let dragged = std::mem::take(&mut self.pointer_down);
        self.send_input(InputEvent::PointerUp {
            x,
            y,
            button,
            mods: mods(&event.modifiers),
        });
        if dragged {
            self.edited(cx);
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        // Held files left the window without a drop.
        if !self.hovering.is_empty() && !cx.has_active_drag() {
            self.set_hovering(Vec::new());
        }
        let (x, y) = self.local(event.position);
        self.send_input(InputEvent::PointerMove {
            x,
            y,
            mods: mods(&event.modifiers),
        });
        // A pointer that only moves changes nothing; one that drags may.
        if self.pointer_down {
            self.edited(cx);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy, unit) = match event.delta {
            ScrollDelta::Pixels(delta) => {
                (f32::from(delta.x), f32::from(delta.y), WheelUnit::Pixel)
            }
            ScrollDelta::Lines(delta) => (delta.x, delta.y, WheelUnit::Line),
        };
        let phase = match event.touch_phase {
            TouchPhase::Started => WheelPhase::Started,
            TouchPhase::Moved => WheelPhase::Moved,
            TouchPhase::Ended | TouchPhase::Cancelled => WheelPhase::Ended,
        };
        self.send_input(InputEvent::Wheel {
            dx,
            dy,
            unit,
            phase,
            mods: mods(&event.modifiers),
        });
        self.edited(cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.presenting && event.keystroke.key == "escape" && !event.is_held {
            if self
                .escape_at
                .is_some_and(|at| at.elapsed() <= ESCAPE_TWICE)
            {
                // The editor did not leave on the first Esc: Margin leaves on the second.
                self.end_presenting(cx);
                return;
            }
            self.escape_at = Some(Instant::now());
        }
        // Margin's own shortcuts (⌘S, ⌘N, ⌘W, ⌘1 and the rest) are Margin's, even when an action
        // let the key through: the editor never sees them, so it can't save, open or switch
        // files of its own.
        if margin_owns(&event.keystroke, cx) {
            return;
        }
        // Text arrives through the input handler; this forwards the key itself, for editing keys
        // and shortcuts. Propagation continues so the IME still sees the key.
        self.forward_key(InputEvent::KeyDown {
            key: event.keystroke.key.clone(),
            mods: mods(&event.keystroke.modifiers),
            repeat: event.is_held,
        });
        self.edited(cx);
    }

    /// Tab and Shift+Tab arrive as actions, because a binding matches them before any key
    /// listener runs. Their key up comes through [`Self::key_up`].
    fn forward_tab(&mut self, shift: bool) {
        self.forward_key(InputEvent::KeyDown {
            key: "tab".into(),
            mods: Modifiers {
                shift,
                ..Modifiers::default()
            },
            repeat: false,
        });
    }

    /// A key pressed and released, as a menu item's key equivalent.
    fn press(&mut self, key: &str, mods: Modifiers) {
        self.forward_key(InputEvent::KeyDown {
            key: key.into(),
            mods,
            repeat: false,
        });
        self.forward_key(InputEvent::KeyUp {
            key: key.into(),
            mods,
        });
    }

    fn forward_key(&mut self, event: InputEvent) {
        #[cfg(test)]
        self.forwarded_keys.push(event.clone());
        self.send_input(event);
    }

    /// The key events sent to the editor so far, for tests.
    /// Marks the document as having unsaved edits or not, as the editor's `dirty` message does.
    #[cfg(test)]
    pub(crate) fn set_dirty_for_tests(&mut self, dirty: bool, cx: &mut Context<Self>) {
        self.dirty = dirty;
        cx.emit(ExtensionViewEvent::DirtyChanged(dirty));
    }

    #[cfg(test)]
    pub(crate) fn forwarded_keys(&self) -> &[InputEvent] {
        &self.forwarded_keys
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if margin_owns(&event.keystroke, cx) {
            return;
        }
        self.forward_key(InputEvent::KeyUp {
            key: event.keystroke.key.clone(),
            mods: mods(&event.keystroke.modifiers),
        });
    }
}

/// Whether `keystroke` is bound to one of Margin's own actions, which the editor never gets.
pub(crate) fn margin_owns(keystroke: &gpui::Keystroke, cx: &App) -> bool {
    cx.all_bindings_for_input(std::slice::from_ref(keystroke))
        .iter()
        .any(|binding| {
            // Only Margin's window-wide bindings: one scoped to a context, such as a menu's own
            // Escape, applies only where that context has focus.
            binding.predicate().is_none() && binding.action().name().starts_with("margin::")
        })
}

/// The host keeps no copy of the document. It tracks only the marked (composing) text, which is
/// all AppKit needs to drive dead keys and input methods.
impl EntityInputHandler for ExtensionView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let marked: Vec<u16> = self.marked_text.as_deref()?.encode_utf16().collect();
        let end = range.end.min(marked.len());
        let start = range.start.min(end);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&marked[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self.marked_len();
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_ref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.marked_text.take() {
            self.send_ime(None, Some(text));
            self.edited(cx);
        }
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        self.send_ime(None, Some(text.to_string()));
        self.edited(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_string());
        self.send_ime(Some(new_text.to_string()), None);
        self.edited(cx);
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let caret = self.caret?;
        Some(Bounds::new(
            element_bounds.origin + gpui::point(px(caret.x), px(caret.y)),
            gpui::size(px(caret.width.max(1.0)), px(caret.height)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
