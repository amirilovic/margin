//! The core's text editor: gpui-component's code editor, set up for prose, code or plain text.
//! A text format whose editor renders it has a rendered mode next to the source: blocks, from a
//! component extension ([`BlocksView`]), or a page, from a web extension ([`WebExtView`]).

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use gpui_component::input::{Editor, EditorState, InputEvent, Redo, TabSize, Undo};

use super::blocks::{BlocksEnv, BlocksView, BlocksViewEvent};
use super::figure_view::FigureView;
use super::{TextDocument, TextKind};
use crate::extensions::manifest::FileEditor;
use crate::theme::{self, PROSE_WIDTH};
use crate::webext::{PageSelection, WebExtEvent, WebExtView};

pub enum TextEditorEvent {
    /// The dirty flag changed.
    DirtyChanged(bool),
    /// Open this file in a tab: a link in a rendered page.
    OpenPath(PathBuf),
    /// The element selected in a rendered page changed.
    SelectionChanged,
    /// The text changed, from any source: typing in the code editor, the blocks view
    /// or the page, an undo, or the agent. Not for [`TextEditor::mark_saved`] and
    /// [`TextEditor::reload`], which leave the text as it was or replace it with the disk's.
    Edited,
}

/// How a file with a rendered mode shows: rendered (formatted blocks, the editable page), its
/// source in the code editor, or, for a page whose editor has a preview, the page as a browser
/// shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    /// The blocks, or the editable page ("Edit" when the editor has a preview).
    #[default]
    Rendered,
    Source,
    /// The page with nothing of Margin on it. Only an editor with a preview has it.
    Preview,
}

impl ViewMode {
    /// Whether the mode shows the rendered page (or blocks) rather than the source.
    pub fn shows_page(self) -> bool {
        matches!(self, ViewMode::Rendered | ViewMode::Preview)
    }
}

pub struct TextEditor {
    kind: TextKind,
    state: Entity<EditorState>,
    /// The text as last loaded from or written to disk.
    saved: String,
    /// Counts every time `saved` was replaced, so a cache of something computed from it knows
    /// when to start over.
    saved_rev: u64,
    dirty: bool,
    /// The editor that renders the text, whose label the Show Source item carries.
    rendered_by: Option<Arc<FileEditor>>,
    /// The blocks of a text file whose editor is a component extension, over the same text.
    blocks: Option<Entity<BlocksView>>,
    /// Why the blocks editor stopped, while the tab shows the source instead.
    blocks_stopped: Option<String>,
    /// The drawing of a text file whose editor names a figure module, over the same text.
    figure: Option<Entity<FigureView>>,
    /// The rendered page of a text file whose editor is a web extension, over the same text.
    page: Option<Entity<WebExtView>>,
    /// Whether the rendered page can show: the platform has a system web view.
    page_available: bool,
    /// The person chose Source or Rendered, so the page's own preference no longer applies.
    mode_chosen: bool,
    /// Set while ⌘Z from the page is on its way to the source's history.
    undoing: std::rc::Rc<std::cell::Cell<bool>>,
    mode: ViewMode,
    /// The last mode that showed the page, which Source goes back to and a restart returns to.
    last_page_mode: ViewMode,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TextEditorEvent> for TextEditor {}

impl TextEditor {
    pub fn new(kind: TextKind, text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_extensions(kind, text, None, window, cx)
    }

    /// A text editor that also has a rendered view, from `rendered`: a page when it is a web
    /// extension's editor, blocks when it is a component extension's.
    pub fn with_extensions(
        kind: TextKind,
        text: String,
        rendered: Option<Arc<FileEditor>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        use crate::extensions::manifest::ExtensionType;
        let (web, figure, blocks) = match &rendered {
            Some(e) if e.kind == ExtensionType::Web => (Some(e.clone()), None, None),
            Some(e) if e.figure.is_some() => (None, Some(e.clone()), None),
            Some(e) => (None, None, Some(e.clone())),
            None => (None, None, None),
        };
        let initial = text.clone();
        let initial_is_blank = text.trim().is_empty();
        let state = cx.new(|cx| {
            let state = EditorState::new(window, cx)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(initial);
            match kind {
                TextKind::Prose(language) => state
                    .language(language)
                    .line_number(false)
                    .soft_wrap(true)
                    .indent_guides(false)
                    .folding(false),
                TextKind::Code(language) => state
                    .language(language)
                    .line_number(true)
                    .soft_wrap(false)
                    .indent_guides(true),
                TextKind::Plain => state
                    .language("text")
                    .line_number(false)
                    .soft_wrap(true)
                    .indent_guides(false)
                    .folding(false),
            }
        });
        let mut subscriptions =
            vec![
                cx.subscribe(&state, |this: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.refresh_dirty(cx);
                        this.page_text_changed(cx);
                        this.figure_text_changed(cx);
                        cx.emit(TextEditorEvent::Edited);
                    }
                }),
            ];
        let figure = figure.and_then(|editor| {
            let runtime = crate::component::shared()?;
            let name = editor.figure.as_deref()?;
            let (_, module) = super::blocks::view::figure_modules(&editor, &runtime)
                .into_iter()
                .find(|(n, _)| n == name)?;
            let state = state.clone();
            Some(cx.new(|cx| FigureView::new(state, module, cx)))
        });
        let setup = blocks.as_deref().and_then(BlocksEnv::from_editor);
        let blocks = setup.map(|setup| {
            let state = state.clone();
            cx.new(|cx| {
                let mut view = BlocksView::new(state, None, window, cx);
                view.set_guest(setup, window, cx);
                view
            })
        });
        if let Some(view) = &blocks {
            subscriptions.push(cx.subscribe_in(
                view,
                window,
                |this, _, event: &BlocksViewEvent, window, cx| match event {
                    // The extension stopped: the tab goes on as the text, which is safe.
                    BlocksViewEvent::Stopped(reason) => {
                        this.blocks_stopped = Some(reason.clone());
                        this.set_view_mode(ViewMode::Source, window, cx);
                    }
                    BlocksViewEvent::ShowSource => {
                        this.set_view_mode(ViewMode::Source, window, cx);
                    }
                },
            ));
        }
        let page = web.map(|web| {
            let state = state.clone();
            cx.new(|cx| WebExtView::new(state, web, window, cx))
        });
        if let Some(page) = &page {
            subscriptions.push(cx.subscribe_in(
                page,
                window,
                |this, _, event: &WebExtEvent, window, cx| match event {
                    WebExtEvent::OpenPath(path) => cx.emit(TextEditorEvent::OpenPath(path.clone())),
                    WebExtEvent::SelectionChanged => {
                        cx.emit(TextEditorEvent::SelectionChanged);
                        cx.notify();
                    }
                    // An empty page (a new page's skeleton) opens in Source to be written.
                    WebExtEvent::PreferSource => {
                        if !this.mode_chosen {
                            this.set_page_mode(ViewMode::Source, window, cx);
                            this.mode_chosen = false;
                        }
                    }
                    // The page stopped: the tab goes on as the text, which is safe.
                    WebExtEvent::Stopped => {
                        this.set_page_mode(ViewMode::Source, window, cx);
                        this.mode_chosen = false;
                    }
                },
            ));
        }
        // A diagram with no text opens in Source to be written, as an empty page does.
        let empty_figure = figure.is_some() && initial_is_blank;
        // An existing page opens rendered; the page asks for Source when it is empty. Without a
        // system web view there is only Source.
        let page_drawn = page.as_ref().is_some_and(|h| h.read(cx).available());
        let mode = if (page.is_some() && !page_drawn) || empty_figure {
            ViewMode::Source
        } else {
            ViewMode::Rendered
        };
        // On Linux the Rendered mode stays selectable when the web view cannot start (no
        // WebKitGTK, or its sandbox is blocked), because it shows the card that says why and what
        // to run. The tab still opens in Source.
        let page_available = page_drawn || (cfg!(target_os = "linux") && page.is_some());
        Self {
            kind,
            state,
            rendered_by: rendered,
            saved: text,
            saved_rev: 0,
            dirty: false,
            blocks,
            blocks_stopped: None,
            figure,
            page,
            page_available,
            mode_chosen: false,
            undoing: Default::default(),
            mode,
            last_page_mode: ViewMode::Rendered,
            _subscriptions: subscriptions,
        }
    }

    /// The file this editor shows, for a rendered page's relative URLs and its first load.
    pub fn set_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(page) = &self.page {
            page.update(cx, |page, cx| page.set_path(path, cx));
        }
    }

    /// The rendered page of a web file.
    pub fn page(&self) -> Option<&Entity<WebExtView>> {
        self.page.as_ref()
    }

    /// Whether the file has a rendered page the agent can ask for a picture of: a web
    /// extension with a system web view, whose `tools.json` has a snapshot tool.
    pub fn can_render(&self, cx: &App) -> bool {
        self.page.as_ref().is_some_and(|page| {
            let page = page.read(cx);
            page.available() && page.serves_snapshot()
        })
    }

    /// Whether a web file shows its rendered page, or a figure file its drawing.
    pub fn is_rendered(&self) -> bool {
        (self.page.is_some() || self.figure.is_some()) && self.mode.shows_page()
    }

    /// The drawing of a figure file.
    pub fn figure_view(&self) -> Option<&Entity<FigureView>> {
        self.figure.as_ref()
    }

    /// Whether the editor's page has a Preview next to Edit and Source.
    pub fn has_preview(&self) -> bool {
        self.page.is_some() && self.rendered_by.as_ref().is_some_and(|e| e.preview_mode)
    }

    /// The last mode that showed the page: Edit (`Rendered`) or Preview.
    pub fn last_page_mode(&self) -> ViewMode {
        self.last_page_mode
    }

    /// The element selected in the rendered page, while it shows.
    pub fn element_selection(&self, cx: &App) -> Option<PageSelection> {
        if !self.is_rendered() || self.mode != ViewMode::Rendered {
            return None;
        }
        self.page.as_ref()?.read(cx).selection().cloned()
    }

    fn figure_text_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(figure) = &self.figure {
            figure.update(cx, |figure, cx| figure.text_changed(cx));
        }
    }

    fn page_text_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.page {
            page.update(cx, |page, cx| page.text_changed(cx));
        }
    }

    /// The folder of the file, for images with relative paths.
    pub fn set_dir(&mut self, dir: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        if let Some(view) = &self.blocks {
            view.update(cx, |view, cx| {
                view.set_base_dir(dir);
                cx.notify();
            });
        }
    }

    /// The mode of a file that has a rendered view it can show; `None` for other text.
    pub fn view_mode(&self) -> Option<ViewMode> {
        let page = self.page.is_some() && self.page_available;
        (self.blocks.is_some() || self.figure.is_some() || page).then_some(self.mode)
    }

    /// The label of the editor that renders the text, for "Show <label> Source".
    pub fn rendered_label(&self) -> Option<&str> {
        self.rendered_by.as_deref().map(|e| e.label.as_str())
    }

    /// The editor that renders the text, as the registry gave it to this tab.
    pub fn rendered_editor(&self) -> Option<&Arc<FileEditor>> {
        self.rendered_by.as_ref()
    }

    pub fn blocks_view(&self) -> Option<&Entity<BlocksView>> {
        self.blocks.as_ref()
    }

    /// Shows the page although the test platform has no web view, so the chip follows its selection.
    #[cfg(test)]
    pub fn show_page_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.page_available = true;
        self.set_page_mode(ViewMode::Rendered, window, cx);
    }

    /// Shows the file rendered or as source. The caret stays in the same block.
    pub fn set_view_mode(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.page.is_some() {
            self.mode_chosen = true;
            self.set_page_mode(mode, window, cx);
            return;
        }
        if let Some(figure) = self.figure.clone() {
            self.set_figure_mode(figure, mode, window, cx);
            return;
        }
        let Some(view) = self.blocks.clone() else {
            return;
        };
        if mode == self.mode || mode == ViewMode::Preview {
            return;
        }
        let had_focus = self.focus_handle(cx).contains_focused(window, cx);
        // Typing in the rendered view ends with it, so source edits are steps of their own.
        view.update(cx, |view, cx| view.end_typing(cx));
        self.mode = mode;
        match mode {
            ViewMode::Source => {
                let range = self.state.read(cx).selected_range();
                let reversed = self.state.read(cx).is_selection_reversed();
                self.state.update(cx, |state, cx| {
                    state.set_selected_range_with_direction(range, reversed, cx);
                    let position = state.cursor_position();
                    state.set_cursor_position(position, window, cx);
                });
            }
            ViewMode::Rendered | ViewMode::Preview => {
                view.update(cx, |view, cx| {
                    let offset = view.caret_offset();
                    view.reveal_offset(offset, cx);
                });
            }
        }
        if had_focus {
            self.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// Shows a figure file's drawing or its source. The drawing has no caret, so the source
    /// keeps the selection it had.
    fn set_figure_mode(
        &mut self,
        figure: Entity<FigureView>,
        mode: ViewMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if mode == self.mode || mode == ViewMode::Preview {
            return;
        }
        let had_focus = self.focus_handle(cx).contains_focused(window, cx);
        self.mode = mode;
        if mode == ViewMode::Rendered {
            // The text may have changed while the source showed; the drawing follows it.
            figure.update(cx, |figure, cx| figure.shown_again(cx));
        }
        if had_focus {
            self.focus_handle(cx).focus(window, cx);
        }
        cx.emit(TextEditorEvent::SelectionChanged);
        cx.notify();
    }

    /// Shows a web file's page or its source. The element selected in the page is the
    /// source's selection, so Source mode opens on it.
    /// Loads the page again after it stopped, and shows it when it is ready.
    pub fn reload_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = self.page.clone() else {
            return;
        };
        log::info!(
            "the Reload button was pressed; mode to return to: {:?}",
            self.last_page_mode
        );
        page.update(cx, |page, cx| page.restart(window, cx));
        self.set_page_mode(self.last_page_mode, window, cx);
    }

    /// Starts the blocks extension again after it stopped, and shows the blocks.
    fn restart_blocks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.blocks.clone() else {
            return;
        };
        self.blocks_stopped = None;
        view.update(cx, |view, cx| view.restart_guest(window, cx));
        self.set_view_mode(ViewMode::Rendered, window, cx);
    }

    fn set_page_mode(&mut self, mode: ViewMode, window: &mut Window, cx: &mut Context<Self>) {
        if mode == self.mode
            || (mode.shows_page() && !self.page_available)
            || (mode == ViewMode::Preview && !self.has_preview())
        {
            return;
        }
        let had_focus = self.focus_handle(cx).contains_focused(window, cx);
        self.mode = mode;
        if mode.shows_page() {
            self.last_page_mode = mode;
            if let Some(page) = &self.page {
                page.update(cx, |page, cx| {
                    page.set_view(mode == ViewMode::Preview, window, cx)
                });
            }
        }
        if mode == ViewMode::Source {
            self.state.update(cx, |state, cx| {
                // Moving the cursor scrolls it into view but collapses the selection, so the
                // element's range is set again after it.
                let range = state.selected_range();
                let reversed = state.is_selection_reversed();
                let position = state.cursor_position();
                state.set_cursor_position(position, window, cx);
                state.set_selected_range_with_direction(range, reversed, cx);
            });
        }
        if had_focus {
            self.focus_handle(cx).focus(window, cx);
        }
        cx.emit(TextEditorEvent::SelectionChanged);
        cx.notify();
    }

    pub fn kind(&self) -> TextKind {
        self.kind
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).text().to_string()
    }

    /// Whether `text` equals what this editor last loaded or saved.
    pub fn matches_saved(&self, text: &str) -> bool {
        self.saved == text
    }

    /// The text as last loaded from or written to disk.
    pub fn saved_text(&self) -> &str {
        &self.saved
    }

    /// Records that the current text is now on disk.
    pub fn mark_saved(&mut self, text: String, cx: &mut Context<Self>) {
        self.saved = text;
        self.saved_rev += 1;
        self.refresh_dirty(cx);
    }

    /// How many times the saved text was replaced. It changes whenever [`Self::saved_text`] does.
    pub fn saved_rev(&self) -> u64 {
        self.saved_rev
    }

    /// Puts `text`, changes that were not saved before Margin closed, in the editor. The saved
    /// text stays what is on disk, so the tab is dirty, and the undo history starts at `text`.
    pub fn restore_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.set_value(text, window, cx));
        // Setting the value is silent; the rendered view reads the new text now.
        if let Some(view) = &self.blocks {
            view.update(cx, |view, cx| view.sync_from_state(cx));
        }
        self.refresh_dirty(cx);
        self.page_text_changed(cx);
        self.figure_text_changed(cx);
    }

    /// Replaces the whole text with what is on disk and clears the dirty flag.
    /// The editor's undo history starts over, as after opening the file.
    pub fn reload(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let value = text.clone();
        let cursor = self.state.read(cx).selected_range().start;
        let scroll = self.state.read(cx).scroll_offset();
        self.state.update(cx, |state, cx| {
            state.set_value(value, window, cx);
            let offset = clamp_to_char_boundary(&text, cursor);
            state.set_selected_range(offset..offset, cx);
            state.set_scroll_offset(scroll, cx);
        });
        self.saved = text;
        self.saved_rev += 1;
        // Setting the value is silent; the rendered view reads the new text now.
        if let Some(view) = &self.blocks {
            view.update(cx, |view, cx| view.sync_from_state(cx));
        }
        self.refresh_dirty(cx);
        self.page_text_changed(cx);
        self.figure_text_changed(cx);
    }

    fn refresh_dirty(&mut self, cx: &mut Context<Self>) {
        let rope = self.state.read(cx).text();
        // Lengths differ on most keystrokes, which skips the full comparison.
        let dirty = rope.len() != self.saved.len() || {
            let text = rope.to_string();
            text != self.saved
        };
        if dirty != self.dirty {
            self.dirty = dirty;
            cx.emit(TextEditorEvent::DirtyChanged(dirty));
        }
        cx.notify();
    }

    pub fn state(&self) -> &Entity<EditorState> {
        &self.state
    }
}

/// Sends ⌘Z or ⇧⌘Z from the rendered page to the hidden code editor's history. When that
/// history has nothing to undo, the editor hands the action back up through the page's frame,
/// to this handler again, which must then stop.
fn send_once(
    guard: &std::cell::Cell<bool>,
    focus: &FocusHandle,
    action: &dyn gpui::Action,
    window: &mut Window,
    cx: &mut App,
) {
    if guard.replace(true) {
        return;
    }
    focus.dispatch_action(action, window, cx);
    guard.set(false);
}

/// Where `selection` ends up after `edited` was replaced by `new_len` bytes.
/// Offsets inside the edited range move to the end of the new text.
fn shift_range(selection: Range<usize>, edited: &Range<usize>, new_len: usize) -> Range<usize> {
    let shift = |offset: usize| {
        if offset <= edited.start {
            offset
        } else if offset >= edited.end {
            offset - (edited.end - edited.start) + new_len
        } else {
            edited.start + new_len
        }
    };
    shift(selection.start)..shift(selection.end)
}

fn clamp_to_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

impl Focusable for TextEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match (&self.blocks, &self.page, self.mode.shows_page()) {
            (Some(view), _, true) => view.read(cx).focus_handle(cx),
            (_, Some(page), true) => page.read(cx).focus_handle(cx),
            _ => match (&self.figure, self.mode.shows_page()) {
                (Some(figure), true) => figure.read(cx).focus_handle(cx),
                _ => self.state.read(cx).focus_handle(cx),
            },
        }
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        let drawn: Option<gpui::AnyElement> = match (&self.page, &self.figure) {
            (Some(page), _) => Some(page.clone().into_any_element()),
            (None, Some(figure)) => Some(figure.clone().into_any_element()),
            _ => None,
        };
        if let (Some(rendered), true) = (drawn, self.mode.shows_page()) {
            // As for the blocks view, the code editor stays in the frame out of sight, and ⌘Z and ⇧⌘Z
            // in the page or the drawing go to its history: every edit made in the page is one step of it.
            let focus = self.state.read(cx).focus_handle(cx);
            return div()
                .size_full()
                .relative()
                .on_action({
                    let (focus, guard) = (focus.clone(), self.undoing.clone());
                    move |_: &Undo, window, cx| send_once(&guard, &focus, &Undo, window, cx)
                })
                .on_action({
                    let (focus, guard) = (focus.clone(), self.undoing.clone());
                    move |_: &Redo, window, cx| send_once(&guard, &focus, &Redo, window, cx)
                })
                .child(rendered)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_0()
                        .overflow_hidden()
                        .child(Editor::new(&self.state).bordered(false).appearance(false)),
                )
                .into_any_element();
        }
        if let (Some(view), true) = (&self.blocks, self.mode.shows_page()) {
            // The code editor stays in the frame, out of sight, so its undo and redo can be
            // sent to it while the rendered view has the focus.
            return div()
                .size_full()
                .relative()
                .child(view.clone())
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_0()
                        .overflow_hidden()
                        .child(Editor::new(&self.state).bordered(false).appearance(false)),
                )
                .into_any_element();
        }
        let editor = Editor::new(&self.state)
            .bordered(false)
            .appearance(false)
            .h_full();
        // The reading text sizes, scaled by the Text size setting.
        let (size, line_height) = match self.kind {
            TextKind::Prose(_) => (t.prose_size, t.prose_line_height),
            _ => (t.code_size, t.code_line_height),
        };
        let stopped = self.page.as_ref().is_some_and(|h| h.read(cx).is_stopped());
        let view = match self.kind {
            // Prose in a centred column at a readable width.
            TextKind::Prose(_) | TextKind::Plain => div()
                .size_full()
                .bg(t.bg_editor)
                .flex()
                .justify_center()
                .child(
                    div()
                        .h_full()
                        .w_full()
                        .max_w(PROSE_WIDTH)
                        .pt(px(16.))
                        .child(
                            editor
                                .font_family(t.ui_font.clone())
                                .text_size(size)
                                .line_height(line_height),
                        ),
                ),
            TextKind::Code(_) => div()
                .size_full()
                .bg(t.bg_editor)
                .pt(px(8.))
                .child(editor.text_size(size).line_height(line_height)),
        };
        div()
            .size_full()
            // Edit › Find Next and Find Previous, and ⌘G and ⇧⌘G.
            .on_action(cx.listener(|this, _: &crate::menus::FindNext, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.next_search_match(cx);
                })
            }))
            .on_action(cx.listener(|this, _: &crate::menus::FindPrevious, _, cx| {
                this.state.update(cx, |state, cx| {
                    state.previous_search_match(cx);
                })
            }))
            .flex()
            .flex_col()
            .children(self.blocks_stopped.as_ref().map(|_| {
                crate::banner::stopped(
                    t,
                    "blocks-stopped-restart",
                    &format!(
                        "The {} editor stopped. Your text is safe.",
                        self.rendered_label().unwrap_or("rendered")
                    ),
                    "Restart",
                    cx.listener(|this, _, window, cx| this.restart_blocks(window, cx)),
                )
                .into_any_element()
            }))
            .children(stopped.then(|| {
                // The page's process ended or it did not answer. The text is all here.
                crate::banner::stopped(
                    t,
                    "page-stopped-reload",
                    "The page stopped. Your text is safe.",
                    "Reload",
                    cx.listener(|this, _, window, cx| this.reload_page(window, cx)),
                )
            }))
            .child(div().flex_1().min_h_0().child(view))
            .into_any_element()
    }
}

impl TextDocument for Entity<TextEditor> {
    fn text(&self, cx: &App) -> String {
        self.read(cx).text(cx)
    }

    fn selection(&self, cx: &App) -> Range<usize> {
        self.read(cx).state.read(cx).selected_range()
    }

    fn replace_range(
        &self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<()> {
        let state = self.read(cx).state.clone();
        let current = state.read(cx).text().to_string();
        if range.start > range.end || range.end > current.len() {
            bail!(
                "range {}..{} is outside the document (length {})",
                range.start,
                range.end,
                current.len()
            );
        }
        if !current.is_char_boundary(range.start) || !current.is_char_boundary(range.end) {
            bail!("range {}..{} splits a character", range.start, range.end);
        }
        let new_len = text.len();
        let text = text.to_string();
        state.update(cx, |state, cx| {
            // Keep the person's caret and selection where they were, shifted
            // by the edit, instead of jumping to the replaced range.
            let before = state.selected_range();
            let reversed = state.is_selection_reversed();
            state.set_selected_range(range.clone(), cx);
            state.replace(text, window, cx);
            let after = shift_range(before, &range, new_len);
            state.set_selected_range_with_direction(after, reversed, cx);
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_shifts_around_an_edit() {
        // Edit 10..14 replaced by 2 bytes.
        assert_eq!(shift_range(2..5, &(10..14), 2), 2..5);
        assert_eq!(shift_range(20..22, &(10..14), 2), 18..20);
        assert_eq!(shift_range(12..20, &(10..14), 2), 12..18);
        assert_eq!(shift_range(14..14, &(10..14), 6), 16..16);
    }

    #[test]
    fn clamps_inside_multibyte_chars() {
        assert_eq!(clamp_to_char_boundary("aé", 2), 1);
        assert_eq!(clamp_to_char_boundary("aé", 9), 3);
    }
}
