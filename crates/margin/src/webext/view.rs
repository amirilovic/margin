//! A web extension's page as a view over the text the core keeps.
//!
//! The text stays in the tab's [`EditorState`]. The page shows it and edits it by sending
//! `replace` messages, which the view applies as steps of the editor's undo history. Every
//! change to the text, whoever made it, goes to the page afterwards as a small `changed`
//! message, so the page's own copy follows. The page is served by [`super::scheme`], and what
//! the page and the inspector in the user's frame may say is checked by the web view's frame
//! rules (`webview/macos.rs`).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, StatefulInteractiveElement, Styled, Subscription,
    Task, Window, canvas, div, px,
};
use gpui_component::input::EditorState;
use serde_json::Value;

use super::bridge::{self, PageMessage};
use super::scheme::{self, Document, SharedDocument};
use crate::extensions::manifest::FileEditor;
use crate::theme;
use crate::webview::{EXT_SCHEME, SchemeHandler, WebEvent, WebView, WebViewConfig, path_from_url};

/// The key context of the rendered page, where ⌘Z and ⇧⌘Z undo the page's own edits.
pub const KEY_CONTEXT: &str = "PageView";

/// The bridge as the page sees it: `margin.post(message)` and `margin.receive`. It is the only
/// script Margin adds to the page, and it runs in the main frame only.
// core-names: allow the web view's own page and bridge files
const BRIDGE_JS: &str = include_str!("bridge.js");
// core-names: end

/// How long the page has to say it is ready before the tab calls it stopped.
const READY_TIMEOUT: Duration = Duration::from_secs(30);

/// The host the pages of all web extensions are served from: the extension's id.
fn host_of(editor: &FileEditor) -> String {
    editor.extension.to_ascii_lowercase()
}

/// The `theme` message for a page that was last told `sent`, or `None` when `now` is the same.
/// `sent` is `now` afterwards.
fn theme_update(sent: &mut Value, now: Value) -> Option<Value> {
    if *sent == now {
        return None;
    }
    let message = bridge::theme_message(&now);
    *sent = now;
    Some(message)
}

/// A frame script as Margin runs it. The commands between `@capture-begin` and `@capture-end`
/// drive the page for evidence runs and exist only in builds with the `capture` feature.
fn strip_capture(script: &str) -> String {
    if cfg!(feature = "capture") {
        return script.to_string();
    }
    let mut out = String::with_capacity(script.len());
    let mut rest = script;
    while let Some(start) = rest.find("// @capture-begin") {
        let Some(end) = rest[start..].find("// @capture-end") else {
            break;
        };
        out.push_str(&rest[..start]);
        rest = &rest[start + end..];
    }
    out.push_str(rest);
    out
}

/// What the page tells the tab about its selection: the bytes the selected element stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageSelection {
    /// For the chip, for example `section.pricing > h2`.
    pub label: String,
    /// A way for the agent to find it again, such as a CSS selector.
    pub address: Option<String>,
    /// The sentence the agent gets instead of the default one, from a page that has no CSS
    /// selector to give.
    pub about: Option<String>,
    /// The element's bytes in the text, or `None` for one a script made.
    pub range: Option<Range<usize>>,
}

pub enum WebExtEvent {
    /// The person clicked a link to a local file.
    OpenPath(PathBuf),
    /// The selected element changed.
    SelectionChanged,
    /// The page says the document is better edited as text.
    PreferSource,
    /// The page stopped (its process ended, or it did not answer). The text is safe.
    Stopped,
}

/// Where a link the person clicked in the page opens.
#[derive(Debug, PartialEq, Eq)]
enum LinkTarget {
    /// A local file, in a Margin tab.
    Tab(PathBuf),
    /// A web or mail address, with the system.
    System(String),
    /// Anything else: another scheme, a missing file, a folder or an app. Nothing opens.
    Nothing,
}

fn link_target(url: &str) -> LinkTarget {
    if let Some(path) = path_from_url(url) {
        return if path.is_file() {
            LinkTarget::Tab(path)
        } else {
            LinkTarget::Nothing
        };
    }
    let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
    if matches!(scheme.as_str(), "http" | "https" | "mailto") {
        LinkTarget::System(url.to_string())
    } else {
        LinkTarget::Nothing
    }
}

// core-names: allow the web view's own page and bridge files
/// The name the user's frame is served under: the file's name, or `untitled.html` for a file
/// that was never saved, so the frame URL always names a document.
fn document_name(path: Option<&Path>) -> String {
    path.and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "untitled.html".to_string())
}
// core-names: end

/// The folder whose files the page may load next to it. An untitled file has none.
fn document_folder(path: Option<&Path>) -> Option<PathBuf> {
    path.and_then(Path::parent).map(PathBuf::from)
}

pub struct WebExtView {
    state: Entity<EditorState>,
    editor: Arc<FileEditor>,
    web: Option<WebView>,
    /// Why there is no web view, shown in its place.
    unavailable: Option<String>,
    focus: FocusHandle,
    path: Option<PathBuf>,
    document: SharedDocument,
    /// The text the page last heard about, to find what changed.
    last_text: String,
    /// Counts the text's changes. The page's `replace` names the version it refers to.
    version: u64,
    /// The page said it can take messages.
    ready: bool,
    /// The page stopped answering or its process ended.
    stopped: bool,
    selection: Option<PageSelection>,
    /// The tab shows Preview: the page is not an editor, and its selection stays empty.
    preview: bool,
    /// Where the page was last painted, in window coordinates, for offscreen captures.
    bounds: Option<Bounds<Pixels>>,
    /// Snapshots asked for before the page was ready, taken once it is.
    waiting: Vec<futures::channel::oneshot::Sender<anyhow::Result<Vec<u8>>>>,
    /// The last error from an edit in the page, shown until the next one.
    error: Option<String>,
    /// The theme the page was last told, so a change of the tokens that is not a change of what
    /// the page sees sends nothing.
    sent_theme: Value,
    _events: Option<Task<()>>,
    _ready_timeout: Option<Task<()>>,
    _theme: Option<Subscription>,
}

impl EventEmitter<WebExtEvent> for WebExtView {}

impl WebExtView {
    pub fn new(
        state: Entity<EditorState>,
        editor: Arc<FileEditor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = state.read(cx).text().to_string();
        let document: SharedDocument = Arc::new(Mutex::new(Document {
            name: document_name(None),
            folder: None,
            text: text.clone(),
        }));
        let (tx, rx) = unbounded::<WebEvent>();
        let (web, unavailable) = match Self::make_web(&editor, &document, tx, window, cx) {
            Ok(web) => {
                reserve_margin_keys(&web);
                (Some(web), None)
            }
            Err(err) => {
                log::info!("no rendered view for {}: {err:#}", editor.id);
                (None, Some(format!("{err:#}")))
            }
        };
        let events = web.as_ref().map(|_| Self::listen(rx, window, cx));
        let mut this = Self {
            state,
            editor,
            web,
            unavailable,
            focus: cx.focus_handle(),
            path: None,
            document,
            last_text: text,
            version: 0,
            ready: false,
            stopped: false,
            selection: None,
            preview: false,
            bounds: None,
            waiting: Vec::new(),
            error: None,
            sent_theme: bridge::theme_vars(theme::tokens(cx)),
            _events: events,
            _ready_timeout: None,
            _theme: None,
        };
        // Light and dark, the accent and the text size reach the page after `init` too.
        this._theme = Some(cx.observe_global::<theme::Tokens>(|this, cx| this.theme_changed(cx)));
        this.load_page(cx);
        this
    }

    fn make_web(
        editor: &Arc<FileEditor>,
        document: &SharedDocument,
        events: futures::channel::mpsc::UnboundedSender<WebEvent>,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<WebView> {
        let folder = editor.folder.clone();
        let host = host_of(editor);
        let version = folder
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let page_script = BRIDGE_JS.to_string();
        let inspector_script = editor
            .web
            .as_ref()
            .and_then(|w| w.inspector.as_ref())
            .and_then(|name| std::fs::read_to_string(folder.join(name)).ok())
            .map(|script| strip_capture(&script))
            .unwrap_or_default();
        let ext: SchemeHandler = {
            let (folder, host, version) = (folder.clone(), host.clone(), version);
            Arc::new(move |request| scheme::ext_response(&folder, &host, &version, request))
        };
        let user: SchemeHandler = {
            let document = document.clone();
            Arc::new(move |request| scheme::user_response(&document, request))
        };
        WebView::new(
            WebViewConfig {
                host,
                page_script,
                inspector_script,
                ext,
                user,
            },
            events,
            window,
            cx,
        )
    }

    /// The URL of the extension's entry page.
    fn entry_url(&self) -> Option<String> {
        let web = self.editor.web.as_ref()?;
        let version = self
            .editor
            .folder
            .file_name()?
            .to_string_lossy()
            .into_owned();
        Some(format!(
            "{EXT_SCHEME}://{}/{version}/{}",
            host_of(&self.editor),
            web.entry
        ))
    }

    /// Loads the extension's page, and waits for it to say it is ready.
    fn load_page(&mut self, cx: &mut Context<Self>) {
        let (Some(web), Some(url)) = (&self.web, self.entry_url()) else {
            return;
        };
        self.ready = false;
        self.stopped = false;
        web.load_url(&url);
        self._ready_timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY_TIMEOUT).await;
            let _ = this.update(cx, |this, cx| {
                if !this.ready && !this.stopped {
                    this.stop("the page did not answer", cx);
                }
            });
        }));
    }

    /// The page ended or did not answer. The text stays in the editor, and the tab goes on as
    /// plain text.
    fn stop(&mut self, why: &str, cx: &mut Context<Self>) {
        log::warn!("the page of {} stopped: {why}", self.editor.id);
        self.stopped = true;
        self.ready = false;
        self.fail_snapshots("the page stopped");
        cx.emit(WebExtEvent::Stopped);
        cx.notify();
    }

    /// Whether the extension offers the agent a picture of the page: one of its tools in
    /// `tools.json` has `annotations.margin.snapshot` set, and the core serves it.
    pub fn serves_snapshot(&self) -> bool {
        self.editor.tools.iter().any(|tool| {
            tool.pointer("/annotations/margin/snapshot")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
    }

    /// Whether the page can show at all; without a system web view only Source mode works.
    pub fn available(&self) -> bool {
        self.web.is_some()
    }

    /// Whether the page stopped, so the tab shows its text instead.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    pub fn selection(&self) -> Option<&PageSelection> {
        self.selection.as_ref()
    }

    /// Whether the page is not ready for use yet.
    pub fn is_loading(&self) -> bool {
        self.web.is_some() && !self.ready && !self.stopped
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds
    }

    /// The version of the text the page's `replace` must name. For tests.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The file the page is, or `None` while it is untitled. For tests.
    #[cfg(test)]
    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    /// The response for `path` in the user's frame, as the scheme handler gives it. For tests.
    #[cfg(test)]
    #[allow(clippy::expect_used)]
    pub fn user_file(&self, path: &str) -> (u16, String) {
        let request =
            crate::webview::http::Request::get(scheme::user_url(&host_of(&self.editor), path, 0))
                .body(Vec::new())
                .expect("a request");
        let response = scheme::user_response(&self.document, &request);
        (
            response.status().as_u16(),
            String::from_utf8_lossy(response.body()).into_owned(),
        )
    }

    /// The file the page is, so relative URLs resolve and the user's frame finds its neighbours.
    pub fn set_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.path == path {
            return;
        }
        self.path = path;
        if let Ok(mut doc) = self.document.lock() {
            doc.name = document_name(self.path.as_deref());
            doc.folder = document_folder(self.path.as_deref());
        }
        if self.ready {
            self.send_init(cx);
        }
    }

    /// The text changed, whoever changed it: the page hears the difference.
    pub fn text_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).text().to_string();
        let Some(change) = bridge::diff(&self.last_text, &text) else {
            return;
        };
        self.last_text = text.clone();
        self.version += 1;
        if let Ok(mut doc) = self.document.lock() {
            doc.text = text;
        }
        if self.ready {
            self.send(&bridge::changed_message(self.version, &[change]));
        }
    }

    /// The tokens changed: tells the page, when what it sees differs from what it was told.
    fn theme_changed(&mut self, cx: &mut Context<Self>) {
        let now = bridge::theme_vars(theme::tokens(cx));
        if let Some(message) = theme_update(&mut self.sent_theme, now)
            && self.ready
        {
            self.send(&message);
        }
    }

    fn send(&self, message: &Value) {
        if let Some(web) = &self.web {
            web.eval_page(&bridge::receive_script(message));
        }
    }

    fn frame_url(&self) -> String {
        let name = self
            .document
            .lock()
            .map(|d| d.name.clone())
            .unwrap_or_default();
        crate::webview::address(&scheme::user_url(&host_of(&self.editor), &name, 0))
    }

    fn send_init(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).text().to_string();
        self.last_text = text.clone();
        if let Ok(mut doc) = self.document.lock() {
            doc.text = text.clone();
        }
        let name = self
            .document
            .lock()
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let theme = bridge::theme_vars(theme::tokens(cx));
        let message =
            bridge::init_message(&name, false, self.version, &text, &self.frame_url(), &theme);
        self.send(&message);
        if self.editor.preview_mode {
            self.send(&bridge::view_message(self.preview));
        }
    }

    /// Shows the page as Preview or as Edit. Preview drops the selection at once, so the chat's
    /// chip goes without waiting for the page, and tells the page to turn the inspector off. The
    /// frame is not loaded again.
    pub fn set_view(&mut self, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editor.preview_mode || self.preview == preview {
            return;
        }
        self.preview = preview;
        if preview {
            self.set_selection(None, window, cx);
        }
        if self.ready {
            self.send(&bridge::view_message(preview));
        }
        cx.notify();
    }

    /// A PNG of the page as it is now. A snapshot asked for before the page is ready waits for it.
    pub fn snapshot(
        &mut self,
        _cx: &mut Context<Self>,
    ) -> Option<futures::channel::oneshot::Receiver<anyhow::Result<Vec<u8>>>> {
        self.web.as_ref()?;
        if self.stopped {
            return None;
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        if let Err(why) = scheme::check_frame(&self.document, &host_of(&self.editor)) {
            let _ = tx.send(Err(anyhow::anyhow!(why)));
            return Some(rx);
        }
        if self.ready {
            self.take_snapshot_later(vec![tx], _cx);
        } else {
            self.waiting.push(tx);
        }
        Some(rx)
    }

    fn fail_snapshots(&mut self, why: &str) {
        for tx in std::mem::take(&mut self.waiting) {
            let _ = tx.send(Err(anyhow::anyhow!("{why}")));
        }
    }

    /// Takes the snapshots asked for, once the page had a moment to draw what it was told.
    fn take_snapshot_later(
        &mut self,
        waiting: Vec<futures::channel::oneshot::Sender<anyhow::Result<Vec<u8>>>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let shot = this
                .update(cx, |this, _| this.web.as_ref().map(WebView::snapshot))
                .ok()
                .flatten();
            let result = match shot {
                Some(shot) => shot
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("the page went away"))),
                None => Err(anyhow::anyhow!("the page went away")),
            };
            // A PNG is cheap to copy; every waiter gets the same one.
            for tx in waiting {
                let _ = tx.send(match &result {
                    Ok(png) => Ok(png.clone()),
                    Err(err) => Err(anyhow::anyhow!("{err:#}")),
                });
            }
        })
        .detach();
    }

    /// Runs `js` in the page, for evidence runs.
    pub fn eval(&self, js: &str) {
        if let Some(web) = &self.web {
            web.eval_page(js);
        }
    }

    /// Runs `js` in the user's frame, in the inspector's world, for evidence runs.
    pub fn eval_frame(&self, js: &str) {
        if let Some(web) = &self.web {
            web.eval_inspector(js);
        }
    }

    fn listen(
        mut events: UnboundedReceiver<WebEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.next().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Handles a message as if the page sent it, for tests without a web view.
    #[cfg(test)]
    pub(crate) fn receive(&mut self, json: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.on_event(WebEvent::Page(json.to_string()), window, cx);
    }

    fn on_event(&mut self, event: WebEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            WebEvent::Page(json) => match serde_json::from_str::<PageMessage>(&json) {
                Ok(message) => self.on_message(message, window, cx),
                Err(err) => log::warn!("page message not understood: {err}: {json}"),
            },
            // The inspector says hello at the start of every load of the user's frame, and the
            // page answers with a `configure`.
            WebEvent::Inspector(raw) => {
                if self.ready {
                    self.send(&bridge::inspect_message(&raw));
                }
            }
            WebEvent::Crashed => self.stop("the web content process ended", cx),
            WebEvent::Unavailable(reason) => {
                log::warn!("no rendered view for {}: {reason}", self.editor.id);
                self.web = None;
                self.unavailable = Some(reason);
                self.ready = false;
                self.stopped = false;
                self.fail_snapshots("the page cannot open");
                cx.notify();
            }
            WebEvent::Committed => log::info!("the page of {} started loading", self.editor.id),
            WebEvent::Loaded => log::info!("the page of {} finished loading", self.editor.id),
        }
    }

    fn on_message(&mut self, message: PageMessage, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            PageMessage::Mode { mode } => {
                if mode == "source" {
                    cx.emit(WebExtEvent::PreferSource);
                }
            }
            PageMessage::Ready => {
                self.ready = true;
                self._ready_timeout = None;
                self.send_init(cx);
                let waiting = std::mem::take(&mut self.waiting);
                if !waiting.is_empty() {
                    self.take_snapshot_later(waiting, cx);
                }
                cx.notify();
            }
            PageMessage::Replace { base, range, text } => {
                let current = self.state.read(cx).text().to_string();
                if base != self.version {
                    // The text moved on under the page's edit; the page starts again from here.
                    self.fail("the page was changing; try again", &current, cx);
                    return;
                }
                match bridge::valid_range(&current, range) {
                    Some(range) => {
                        self.error = None;
                        self.replace(range, &text, window, cx);
                    }
                    None => self.fail("the page's edit does not fit the text", &current, cx),
                }
            }
            PageMessage::Selection {
                range,
                label,
                address,
                about,
            } => {
                if self.preview {
                    return;
                }
                let selection = (range.is_some() || !label.is_empty()).then(|| {
                    let text_len = self.state.read(cx).text().len();
                    PageSelection {
                        label,
                        address,
                        about,
                        range: range
                            .filter(|[s, e]| s <= e && *e <= text_len)
                            .map(|[s, e]| s..e),
                    }
                });
                self.set_selection(selection, window, cx);
            }
            PageMessage::Open { url } => self.navigate(&url, cx),
            PageMessage::Configure { command } => {
                if let Some(web) = &self.web {
                    web.eval_inspector(&bridge::configure_script(&command));
                }
            }
            PageMessage::Failed { message } => {
                self.stop(&format!("the page failed: {message}"), cx)
            }
            PageMessage::Log { message } => log::info!("{}: {message}", self.editor.id),
        }
    }

    fn navigate(&mut self, url: &str, cx: &mut Context<Self>) {
        log::info!("link clicked in the page: {url}");
        match link_target(url) {
            LinkTarget::Tab(path) => cx.emit(WebExtEvent::OpenPath(path)),
            LinkTarget::System(url) => cx.open_url(&url),
            LinkTarget::Nothing => log::info!("a link to {url} opens nothing"),
        }
    }

    fn fail(&mut self, reason: &str, current: &str, cx: &mut Context<Self>) {
        log::info!("page edit refused: {reason}");
        self.error = Some(reason.to_string());
        // The page shows what the source refused; hand it the text again.
        self.send(&bridge::rebase_message(self.version, current));
        cx.notify();
    }

    /// Selects an element: the source's selection becomes the element's bytes, so the chat's
    /// chip and Source mode show the same element.
    fn set_selection(
        &mut self,
        selection: Option<PageSelection>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selection == selection {
            return;
        }
        let range = selection
            .as_ref()
            .and_then(|s| s.range.clone())
            .unwrap_or_else(|| {
                let at = self.state.read(cx).selected_range().start;
                at..at
            });
        self.selection = selection;
        self.state
            .update(cx, |state, cx| state.set_selected_range(range, cx));
        cx.emit(WebExtEvent::SelectionChanged);
        cx.notify();
    }

    /// Replaces `range` with `with` as one step of the source's undo history, which ⌘Z in the
    /// page goes to. The selected element's range grows or shrinks with an edit inside it.
    fn replace(
        &mut self,
        range: Range<usize>,
        with: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keep = self
            .selection
            .as_ref()
            .and_then(|s| s.range.clone())
            .map(|keep| shift_selection(keep, &range, with.len()));
        if let (Some(keep), Some(selection)) = (&keep, &mut self.selection) {
            selection.range = Some(keep.clone());
        }
        let with = with.to_string();
        self.state.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(with, window, cx);
            if let Some(keep) = keep {
                let len = state.text().len();
                let keep = keep.start.min(len)..keep.end.min(len);
                state.set_selected_range(keep, cx);
            }
        });
    }

    /// Loads the page again after it stopped, with the text as it is now.
    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A view whose helper process ended (Linux) cannot load anything: make a new one.
        if self.web.as_ref().is_some_and(|web| !web.is_alive()) {
            let (tx, rx) = unbounded::<WebEvent>();
            match Self::make_web(&self.editor, &self.document, tx, window, cx) {
                Ok(web) => {
                    reserve_margin_keys(&web);
                    self.web = Some(web);
                    self._events = Some(Self::listen(rx, window, cx));
                }
                Err(err) => {
                    log::info!("no rendered view for {}: {err:#}", self.editor.id);
                    self.web = None;
                    self.unavailable = Some(format!("{err:#}"));
                    self._events = None;
                }
            }
        }
        self.load_page(cx);
        cx.notify();
    }
}

/// Where the selected element's bytes are after `edited` was replaced by `new_len` bytes: an
/// edit inside the element changes its end, an edit before it moves it.
fn shift_selection(keep: Range<usize>, edited: &Range<usize>, new_len: usize) -> Range<usize> {
    let removed = edited.end - edited.start;
    let shift = |offset: usize| (offset + new_len).saturating_sub(removed);
    if edited.end <= keep.start {
        shift(keep.start)..shift(keep.end)
    } else if edited.start >= keep.start && edited.end <= keep.end {
        keep.start..shift(keep.end)
    } else {
        keep
    }
}

/// Margin's window-wide shortcuts reach Margin before the page, so a page cannot take ⌘S, ⌘W,
/// ⌘Y or ⌘1 to ⌘9.
fn reserve_margin_keys(web: &WebView) {
    use crate::menus::{ActualSize, OpenSettings, ToggleChat, ZoomIn, ZoomOut};
    use crate::workspace::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseTab, NewFile, OpenFile, Quit, Save, SaveAs,
        ToggleHistory,
    };
    let view = web;
    view.reserve_action::<Save>();
    view.reserve_action::<SaveAs>();
    view.reserve_action::<CloseTab>();
    view.reserve_action::<NewFile>();
    view.reserve_action::<OpenFile>();
    view.reserve_action::<Quit>();
    view.reserve_action::<ToggleHistory>();
    view.reserve_action::<OpenSettings>();
    view.reserve_action::<ToggleChat>();
    view.reserve_action::<ZoomIn>();
    view.reserve_action::<ZoomOut>();
    view.reserve_action::<ActualSize>();
    view.reserve_action::<ActivateTab1>();
    view.reserve_action::<ActivateTab2>();
    view.reserve_action::<ActivateTab3>();
    view.reserve_action::<ActivateTab4>();
    view.reserve_action::<ActivateTab5>();
    view.reserve_action::<ActivateTab6>();
    view.reserve_action::<ActivateTab7>();
    view.reserve_action::<ActivateTab8>();
    view.reserve_action::<ActivateTab9>();
}

impl Focusable for WebExtView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.web {
            Some(web) => web.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for WebExtView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let Some(web) = &self.web else {
            let reason = self.unavailable.clone().unwrap_or_default();
            return div()
                .track_focus(&self.focus)
                .size_full()
                .bg(t.bg_editor)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .px(px(32.))
                .text_size(px(13.))
                .text_color(t.text_2)
                .debug_selector(|| "web-unavailable".into())
                .child(
                    div()
                        .text_center()
                        .child("The rendered page needs the system web view."),
                )
                .child(
                    div()
                        .w_full()
                        .max_w(px(560.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(t.text_3)
                        .debug_selector(|| "web-unavailable-detail".into())
                        .child(reason),
                )
                .into_any_element();
        };
        if self.stopped {
            return div()
                .track_focus(&self.focus)
                .size_full()
                .bg(t.bg_editor)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(13.))
                .text_color(t.text_2)
                .child("The page stopped. Your text is safe in Source.")
                .child(
                    div()
                        .id("web-extension-reload")
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(t.border_strong)
                        .text_color(t.text)
                        .cursor_pointer()
                        .child("Reload")
                        .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
                )
                .into_any_element();
        }
        web.set_zoom(f64::from(crate::zoom::Zoom::percent(cx)) / 100.);
        let entity = cx.entity();
        div()
            .key_context(KEY_CONTEXT)
            .size_full()
            .relative()
            .bg(t.bg_editor)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        entity.update(cx, |this, _| this.bounds = Some(bounds));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(web.element())
            .children(self.error.clone().map(|error| {
                div()
                    .absolute()
                    .bottom(px(12.))
                    .left(px(12.))
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_strong)
                    .text_size(px(12.))
                    .text_color(t.warn)
                    .child(error)
            }))
            .into_any_element()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use gpui::AppContext as _;
    use serde_json::json;

    /// The 24.04 sandbox reason as `hint.rs` words it, long enough to wrap in a narrow pane.
    const LONG_REASON: &str = "The page cannot open safely because the system blocks the sandbox it runs in: AppArmor restricts unprivileged user namespaces. On Ubuntu, run: sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict";

    /// The bounds of the pane and of the detail text, with the card drawn in a pane `width` wide.
    fn card_bounds(width: f32, cx: &mut gpui::TestAppContext) -> (Bounds<Pixels>, Bounds<Pixels>) {
        cx.update(|cx| {
            gpui_component::init(cx);
            theme::apply(theme::Appearance::Light, cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let state = cx.new(|cx| EditorState::new(window, cx));
            let editor = Arc::new(FileEditor::default());
            WebExtView::new(state, editor, window, cx)
        });
        cx.simulate_resize(gpui::size(px(width), px(400.)));
        view.update_in(cx, |this, window, cx| {
            this.on_event(WebEvent::Unavailable(LONG_REASON.to_string()), window, cx);
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let pane = cx
            .debug_bounds("web-unavailable")
            .expect("the card is drawn");
        let detail = cx
            .debug_bounds("web-unavailable-detail")
            .expect("the detail is drawn");
        (pane, detail)
    }

    #[gpui::test]
    fn the_unavailable_card_keeps_a_side_margin_and_wraps(cx: &mut gpui::TestAppContext) {
        let (pane, detail) = card_bounds(600., cx);
        assert!(
            detail.left() - pane.left() >= px(32.),
            "{pane:?} {detail:?}"
        );
        assert!(
            pane.right() - detail.right() >= px(32.),
            "{pane:?} {detail:?}"
        );
        assert!(detail.size.width <= px(560.), "{detail:?}");
        // 12 px text is about 16 px a line, so more than one line is taller than 20 px.
        assert!(detail.size.height > px(20.), "{detail:?}");
    }

    #[gpui::test]
    fn the_unavailable_card_detail_is_centred_in_a_wide_pane(cx: &mut gpui::TestAppContext) {
        let (pane, detail) = card_bounds(1200., cx);
        assert!(detail.size.width <= px(560.), "{detail:?}");
        let left = detail.left() - pane.left();
        let right = pane.right() - detail.right();
        assert!((left - right).abs() <= px(1.), "{left:?} {right:?}");
    }

    #[test]
    fn a_theme_change_is_sent_once_and_the_same_theme_is_not() {
        let light = json!({"mode": "light", "vars": {"bg-editor": "#fff"}});
        let dark = json!({"mode": "dark", "vars": {"bg-editor": "#111"}});
        let mut sent = light.clone();
        assert_eq!(theme_update(&mut sent, light.clone()), None);
        assert_eq!(
            theme_update(&mut sent, dark.clone()),
            Some(json!({"t": "theme", "theme": dark}))
        );
        assert_eq!(sent, dark);
        assert_eq!(theme_update(&mut sent, dark), None);
    }

    #[test]
    fn capture_commands_are_left_out_of_normal_builds() {
        let script = "a();\n// @capture-begin\ncommand.click();\n// @capture-end\nb();";
        let out = strip_capture(script);
        if cfg!(feature = "capture") {
            assert!(out.contains("command.click"));
        } else {
            assert!(!out.contains("command.click"));
            assert!(out.contains("a();") && out.contains("b();"));
        }
    }

    #[test]
    fn the_selection_follows_edits() {
        // An edit inside the element (a word in its text) moves its end.
        assert_eq!(shift_selection(10..40, &(20..25), 11), 10..46);
        // An edit before it moves it; one after it leaves it.
        assert_eq!(shift_selection(10..40, &(0..2), 0), 8..38);
        assert_eq!(shift_selection(10..40, &(50..60), 0), 10..40);
    }

    #[test]
    fn local_files_open_in_tabs_web_and_mail_with_the_system_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("other page.html");
        std::fs::write(&other, "<p>x</p>").unwrap();
        let url = crate::webview::file_url(&other);
        assert_eq!(link_target(&url), LinkTarget::Tab(other.clone()));
        assert_eq!(link_target(&format!("{url}#top")), LinkTarget::Tab(other));
        assert_eq!(
            link_target("https://example.com/brewing"),
            LinkTarget::System("https://example.com/brewing".into())
        );
        assert_eq!(
            link_target("mailto:hi@example.com"),
            LinkTarget::System("mailto:hi@example.com".into())
        );
        let pdf = dir.path().join("menu.pdf");
        std::fs::write(&pdf, "%PDF").unwrap();
        assert_eq!(
            link_target(&crate::webview::file_url(&pdf)),
            LinkTarget::Tab(pdf)
        );
        let missing = crate::webview::file_url(&dir.path().join("gone.html"));
        assert_eq!(link_target(&missing), LinkTarget::Nothing);
        assert_eq!(
            link_target("file:///Applications/Safari.app"),
            LinkTarget::Nothing
        );
        assert_eq!(link_target("vscode://open?x"), LinkTarget::Nothing);
        assert_eq!(link_target("javascript:alert(1)"), LinkTarget::Nothing);
    }
}
