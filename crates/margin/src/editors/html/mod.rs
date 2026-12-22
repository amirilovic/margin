//! The HTML editor's rendered mode: the page in the system web view, with Margin's inspector.
//!
//! The source in the tab's [`gpui_component::input::EditorState`] stays the document. The page
//! shows it (from disk when it is saved, from the text when it has unsaved edits), and each
//! change made in the page (an in-place text edit, a deletion) replaces only that element's
//! bytes in the source, then the page reloads with its scroll position kept.

pub mod source;

use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, Styled, Task, Window, canvas, div, px,
};
use gpui_component::input::EditorState;
use serde::Deserialize;

use crate::theme;
use crate::webview::{WebEvent, WebView, path_from_url};
use source::{HtmlSource, PathStep, Signature};

/// The key context of the rendered page, where ⌘Z and ⇧⌘Z undo the page's own edits.
pub const KEY_CONTEXT: &str = "HtmlRendered";

const INSPECTOR: &str = include_str!("inspector.js");

/// The inspector as Margin runs it. The commands between `@capture-begin` and `@capture-end`
/// drive the page for evidence runs and exist only in builds with the `capture` feature.
fn inspector_script() -> String {
    if cfg!(feature = "capture") {
        return INSPECTOR.to_string();
    }
    let mut script = String::with_capacity(INSPECTOR.len());
    let mut rest = INSPECTOR;
    while let Some(start) = rest.find("// @capture-begin") {
        let Some(end) = rest[start..].find("// @capture-end") else {
            break;
        };
        script.push_str(&rest[..start]);
        rest = &rest[start + end..];
    }
    script.push_str(rest);
    script
}

/// How long the page waits after a change to the source before it reloads, so a burst of
/// agent edits or keystrokes reloads once.
const RELOAD_DELAY: Duration = Duration::from_millis(120);

/// The element selected in the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ElementSelection {
    /// For the chip, for example `section.pricing > h2`.
    pub label: String,
    /// A CSS selector that matches only this element.
    pub selector: String,
    /// The element's bytes in the source, or `None` for an element a script made.
    pub range: Option<Range<usize>>,
}

pub enum HtmlEvent {
    /// The person clicked a link to another local HTML file.
    OpenPath(PathBuf),
    /// The selected element changed.
    SelectionChanged,
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Message {
    Select {
        path: Option<Vec<PathStep>>,
        #[serde(default)]
        sig: Signature,
        #[serde(default)]
        label: String,
        #[serde(default)]
        selector: String,
        #[serde(default, rename = "gen")]
        load: u64,
    },
    Edit {
        path: Vec<PathStep>,
        #[serde(default)]
        sig: Signature,
        old: String,
        new: String,
        #[serde(default, rename = "gen")]
        load: u64,
    },
    /// A run of text beside child elements, edited in place (see `SourceElement::gaps`).
    Editgap {
        path: Vec<PathStep>,
        #[serde(default)]
        sig: Signature,
        gap: usize,
        old: String,
        new: String,
        #[serde(default, rename = "gen")]
        load: u64,
    },
    Delete {
        path: Vec<PathStep>,
        #[serde(default)]
        sig: Signature,
        #[serde(default, rename = "gen")]
        load: u64,
    },
    /// An in-place edit started or ended; the page does not reload under it.
    Editing {
        on: bool,
        #[serde(default, rename = "gen")]
        load: u64,
    },
    /// The person clicked a link (a real click: the inspector ignores synthetic ones).
    Link {
        href: String,
    },
    Scroll {
        x: f64,
        y: f64,
    },
}

/// Why an edit in the page was refused because the page was not the source's latest.
const STALE: &str = "the page was changing; try again";

pub struct HtmlView {
    state: Entity<EditorState>,
    web: Option<WebView>,
    /// Why there is no web view, shown in its place.
    unavailable: Option<String>,
    focus: FocusHandle,
    path: Option<PathBuf>,
    /// Whether the text equals the file on disk, so the page can load the file itself.
    on_disk: bool,
    selection: Option<ElementSelection>,
    scroll: (f64, f64),
    /// Where the page was last painted, in window coordinates, for offscreen captures.
    bounds: Option<Bounds<Pixels>>,
    /// The text the page last loaded; a reload with the same text is skipped.
    loaded: Option<String>,
    /// The person or Margin changed the page's source while it waited to reload.
    reload: Option<Task<()>>,
    /// The last error from an edit in the page, shown until the next one.
    error: Option<String>,
    /// Set from a load until the page says it finished.
    loading: bool,
    /// Snapshots asked for while the page was loading, taken once it finished.
    waiting: Vec<futures::channel::oneshot::Sender<anyhow::Result<Vec<u8>>>>,
    /// Counts loads. The page's messages carry the load they came from, and only those from
    /// the latest load, with nothing pending, may change the source.
    generation: u64,
    /// The person is typing in an element; a reload waits until they finish.
    editing: bool,
    _events: Option<Task<()>>,
}

impl EventEmitter<HtmlEvent> for HtmlView {}

impl HtmlView {
    pub fn new(state: Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = unbounded::<WebEvent>();
        let (web, unavailable) = match WebView::new(&inspector_script(), tx, window, cx) {
            Ok(web) => {
                reserve_margin_keys(&web);
                (Some(web), None)
            }
            Err(err) => {
                log::info!("no rendered HTML view: {err:#}");
                (None, Some(format!("{err:#}")))
            }
        };
        let events = web.as_ref().map(|_| Self::listen(rx, window, cx));
        Self {
            state,
            web,
            unavailable,
            focus: cx.focus_handle(),
            path: None,
            on_disk: true,
            selection: None,
            scroll: (0., 0.),
            bounds: None,
            loaded: None,
            reload: None,
            error: None,
            loading: false,
            waiting: Vec::new(),
            generation: 0,
            editing: false,
            _events: events,
        }
    }

    /// Whether the page can show at all; without a system web view only Source mode works.
    pub fn available(&self) -> bool {
        self.web.is_some()
    }

    pub fn selection(&self) -> Option<&ElementSelection> {
        self.selection.as_ref()
    }

    /// Whether a load is under way.
    pub fn is_loading(&self) -> bool {
        self.loading || self.reload.is_some()
    }

    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds
    }

    /// The file the page is, so relative URLs resolve and the first load comes from disk.
    pub fn set_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.path != path {
            self.path = path;
            self.loaded = None;
            self.reload_now(cx);
        }
    }

    /// The source changed. `on_disk` says whether it now equals the file.
    pub fn text_changed(&mut self, on_disk: bool, cx: &mut Context<Self>) {
        self.on_disk = on_disk;
        if self.web.is_none() {
            return;
        }
        self.reload = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RELOAD_DELAY).await;
            let _ = this.update(cx, |this, cx| this.reload_now(cx));
        }));
    }

    fn reload_now(&mut self, cx: &mut Context<Self>) {
        // Typing in the page goes on undisturbed; the reload runs when it ends.
        if self.editing && self.loaded.is_some() {
            return;
        }
        self.reload = None;
        let Some(web) = &self.web else { return };
        let text = self.state.read(cx).text().to_string();
        if self.loaded.as_deref() == Some(text.as_str()) {
            return;
        }
        self.generation += 1;
        match &self.path {
            Some(path) if self.on_disk && self.loaded.is_none() => web.load_file(path),
            Some(path) => web.load_html(&text, Some(path)),
            None => web.load_html(&text, None),
        }
        self.loaded = Some(text);
        self.loading = true;
    }

    /// A PNG of the page with the source as it is now: a pending reload runs first, and the
    /// snapshot waits for it to finish.
    pub fn snapshot(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<futures::channel::oneshot::Receiver<anyhow::Result<Vec<u8>>>> {
        self.web.as_ref()?;
        if self.reload.is_some() {
            self.reload_now(cx);
        }
        if !self.loading {
            return self.web.as_ref().map(WebView::snapshot);
        }
        let (tx, rx) = futures::channel::oneshot::channel();
        self.waiting.push(tx);
        Some(rx)
    }

    /// Takes the snapshots asked for during a load, once the page had a moment to draw.
    fn take_waiting_snapshots(&mut self, cx: &mut Context<Self>) {
        if self.waiting.is_empty() {
            return;
        }
        let waiting = std::mem::take(&mut self.waiting);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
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
            web.eval(js);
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

    /// Handles a message as if the page's inspector sent it, for tests without a web view.
    #[cfg(test)]
    pub(crate) fn receive(&mut self, json: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.on_event(WebEvent::Message(json.to_string()), window, cx);
    }

    fn on_event(&mut self, event: WebEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // The new document is the page now: it gets its load number at once, so it can be
            // inspected before its images and iframes finish.
            WebEvent::Committed => {
                self.editing = false;
                self.configure(cx);
            }
            WebEvent::Loaded => {
                self.loading = false;
                self.configure(cx);
                self.take_waiting_snapshots(cx);
            }
            WebEvent::Message(json) => match serde_json::from_str::<Message>(&json) {
                Ok(message) => self.on_message(message, window, cx),
                Err(err) => log::warn!("inspector message not understood: {err}: {json}"),
            },
        }
    }

    /// After each load: the accent colour, the selection and the scroll position carry over.
    fn configure(&mut self, cx: &mut Context<Self>) {
        let Some(web) = &self.web else { return };
        let accent = gpui::Rgba::from(theme::tokens(cx).accent);
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (accent.r * 255.).round() as u8,
            (accent.g * 255.).round() as u8,
            (accent.b * 255.).round() as u8
        );
        // The selection is found again by its bytes in the source, which the editor shifted
        // through every edit since; the selector is the fallback.
        let text = self.state.read(cx).text().to_string();
        let path = self
            .selection
            .as_ref()
            .map(|_| self.state.read(cx).selected_range())
            .filter(|range| !range.is_empty())
            .and_then(|range| HtmlSource::parse(&text)?.path_of(range))
            .map(|path| {
                path.into_iter()
                    .map(|PathStep(tag, nth)| serde_json::json!([tag, nth]))
                    .collect::<Vec<_>>()
            });
        let command = serde_json::json!({
            "gen": self.generation,
            "accent": hex,
            "scroll": [self.scroll.0, self.scroll.1],
            "select": self.selection.as_ref().map(|s| s.selector.clone()),
            "path": path,
        });
        web.eval(&format!(
            "window.__marginInspector&&__marginInspector({command})"
        ));
    }

    fn navigate(&mut self, url: &str, cx: &mut Context<Self>) {
        log::info!("link clicked in the page: {url}");
        match link_target(url) {
            LinkTarget::Tab(path) => cx.emit(HtmlEvent::OpenPath(path)),
            LinkTarget::System(url) => cx.open_url(&url),
            LinkTarget::Nothing => log::info!("a link to {url} opens nothing"),
        }
    }

    /// Whether a message comes from the page as it is now: the latest load, with no reload
    /// pending, so the source is the text the page shows.
    fn is_current(&self, load: u64) -> bool {
        load == self.generation && self.reload.is_none()
    }

    /// The source element a message names, if the source has it and it is the same element.
    fn find(
        &self,
        text: &str,
        path: &[PathStep],
        sig: &Signature,
    ) -> Option<source::SourceElement> {
        HtmlSource::parse(text)?
            .find(path)
            .filter(|el| sig.tag.is_empty() || el.matches(sig))
    }

    fn on_message(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        match message {
            Message::Select {
                path,
                sig,
                label,
                selector,
                load,
            } => {
                if load != self.generation {
                    return;
                }
                let selection = path.map(|path| {
                    let text = self.state.read(cx).text().to_string();
                    let range = self.find(&text, &path, &sig).map(|el| el.range);
                    ElementSelection {
                        label,
                        selector,
                        range,
                    }
                });
                self.set_selection(selection, window, cx);
            }
            Message::Edit {
                path,
                sig,
                old,
                new,
                load,
            } => {
                if !self.is_current(load) {
                    self.fail(STALE, cx);
                    return;
                }
                let text = self.state.read(cx).text().to_string();
                let edit = self
                    .find(&text, &path, &sig)
                    .ok_or("this element is not in the source; a script made it")
                    .and_then(|el| source::text_edit(&text, &el, &old, &new));
                match edit {
                    Ok(Some((range, with))) => self.edit(range, with, window, cx),
                    Ok(None) => {}
                    Err(reason) => self.fail(reason, cx),
                }
            }
            Message::Editgap {
                path,
                sig,
                gap,
                old,
                new,
                load,
            } => {
                if !self.is_current(load) {
                    self.fail(STALE, cx);
                    return;
                }
                let text = self.state.read(cx).text().to_string();
                let edit = self
                    .find(&text, &path, &sig)
                    .ok_or("this element is not in the source; a script made it")
                    .and_then(|el| source::gap_edit(&text, &el, gap, &old, &new));
                match edit {
                    Ok(Some((range, with))) => self.edit(range, with, window, cx),
                    Ok(None) => {}
                    Err(reason) => self.fail(reason, cx),
                }
            }
            Message::Delete { path, sig, load } => {
                if !self.is_current(load) {
                    self.fail(STALE, cx);
                    return;
                }
                let text = self.state.read(cx).text().to_string();
                match self.find(&text, &path, &sig) {
                    Some(el) => {
                        let range = source::delete_range(&text, &el);
                        self.selection = None;
                        cx.emit(HtmlEvent::SelectionChanged);
                        self.edit(range, String::new(), window, cx);
                    }
                    None => self.fail("this element is not in the source; a script made it", cx),
                }
            }
            Message::Editing { on, load } => {
                // From a page already replaced: its edit is gone with it.
                if load != self.generation {
                    return;
                }
                self.editing = on;
                if !on {
                    self.reload_now(cx);
                }
            }
            Message::Link { href } => self.navigate(&href, cx),
            Message::Scroll { x, y } => self.scroll = (x, y),
        }
    }

    fn fail(&mut self, reason: &str, cx: &mut Context<Self>) {
        log::info!("page edit refused: {reason}");
        self.error = Some(reason.to_string());
        // The page shows the edit the source refused; show the source again.
        self.loaded = None;
        self.reload_now(cx);
        cx.notify();
    }

    /// Selects an element: the source's selection becomes the element's bytes, so the chat's
    /// chip and Source mode show the same element.
    fn set_selection(
        &mut self,
        selection: Option<ElementSelection>,
        window: &mut Window,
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
        let _ = window;
        self.state
            .update(cx, |state, cx| state.set_selected_range(range, cx));
        cx.emit(HtmlEvent::SelectionChanged);
        cx.notify();
    }

    /// Replaces `range` of the source with `with`, as one step of the editor's undo history.
    fn edit(
        &mut self,
        range: Range<usize>,
        with: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.replace(range, &with, window, cx);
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

/// Where a link the person clicked in the page opens.
#[derive(Debug, PartialEq, Eq)]
enum LinkTarget {
    /// A local file, in a Margin tab (another page opens in the HTML editor).
    Tab(PathBuf),
    /// A web or mail address, with the system: the default browser or mail app.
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

/// Margin's window-wide shortcuts reach Margin before the page, so a page cannot take ⌘S, ⌘W,
/// ⌘Y or ⌘1 to ⌘9.
fn reserve_margin_keys(web: &WebView) {
    use crate::menus::{ActualSize, OpenSettings, ToggleChat, ZoomIn, ZoomOut};
    use crate::workspace::{
        ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5, ActivateTab6,
        ActivateTab7, ActivateTab8, ActivateTab9, CloseTab, NewFile, OpenFile, Quit, Save, SaveAs,
        ToggleHistory,
    };
    let view = web.element();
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

impl Focusable for HtmlView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.web {
            Some(web) => web.element().focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Render for HtmlView {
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
                .text_size(px(13.))
                .text_color(t.text_2)
                .child("The rendered page needs the system web view.")
                .child(div().text_size(px(12.)).text_color(t.text_3).child(reason))
                .into_any_element();
        };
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

    #[test]
    fn the_selection_follows_edits() {
        // An edit inside the element (a word in its text) moves its end.
        assert_eq!(shift_selection(10..40, &(20..25), 11), 10..46);
        // An edit before it moves it; one after it leaves it.
        assert_eq!(shift_selection(10..40, &(0..2), 0), 8..38);
        assert_eq!(shift_selection(10..40, &(50..60), 0), 10..40);
    }

    #[test]
    fn capture_commands_are_left_out_of_normal_builds() {
        let script = inspector_script();
        if cfg!(feature = "capture") {
            assert!(script.contains("command.click"));
        } else {
            assert!(!script.contains("command.click"));
            assert!(script.contains("trustedOnly = true"));
            assert!(!script.contains("trustedOnly = false"));
        }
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
        // Any existing local file opens in a tab; a missing one, a folder, an app or another
        // scheme opens nothing.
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
