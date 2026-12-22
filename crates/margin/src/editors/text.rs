//! The built-in text editor: gpui-component's code editor, set up for
//! Markdown, HTML, code or plain text. Markdown has a rendered mode ([`MarkdownView`]), and so
//! has HTML ([`HtmlView`]).

use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use gpui_component::input::{Editor, EditorState, InputEvent, Redo, TabSize, Undo};

use super::html::{ElementSelection, HtmlEvent, HtmlView};
use super::markdown::MarkdownView;
use super::{TextDocument, TextKind};
use crate::theme::{self, PROSE_WIDTH};

pub enum TextEditorEvent {
    /// The dirty flag changed.
    DirtyChanged(bool),
    /// Open this file in a tab: a link in a rendered HTML page.
    OpenPath(PathBuf),
    /// The element selected in a rendered HTML page changed.
    SelectionChanged,
}

/// How a Markdown or HTML file shows: rendered (formatted blocks, the page), or its source in
/// the code editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkdownMode {
    #[default]
    Rendered,
    Source,
}

pub struct TextEditor {
    kind: TextKind,
    state: Entity<EditorState>,
    /// The text as last loaded from or written to disk.
    saved: String,
    dirty: bool,
    /// The rendered view of a Markdown file, over the same text.
    markdown: Option<Entity<MarkdownView>>,
    /// The rendered page of an HTML file, over the same text.
    html: Option<Entity<HtmlView>>,
    /// Whether the HTML page can show: the platform has a system web view.
    html_available: bool,
    /// Set while ⌘Z from the page is on its way to the source's history.
    undoing: std::rc::Rc<std::cell::Cell<bool>>,
    mode: MarkdownMode,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<TextEditorEvent> for TextEditor {}

impl TextEditor {
    pub fn new(kind: TextKind, text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial = text.clone();
        let state = cx.new(|cx| {
            let state = EditorState::new(window, cx)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .default_value(initial);
            match kind {
                TextKind::Markdown => state
                    .language("markdown")
                    .line_number(false)
                    .soft_wrap(true)
                    .indent_guides(false)
                    .folding(false),
                TextKind::Html => state
                    .language("html")
                    .line_number(true)
                    .soft_wrap(false)
                    .indent_guides(true),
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
                    }
                }),
            ];
        let markdown = (kind == TextKind::Markdown).then(|| {
            let state = state.clone();
            cx.new(|cx| MarkdownView::new(state, None, window, cx))
        });
        let html = (kind == TextKind::Html).then(|| {
            let state = state.clone();
            cx.new(|cx| HtmlView::new(state, window, cx))
        });
        if let Some(html) = &html {
            subscriptions.push(
                cx.subscribe(html, |_, _, event: &HtmlEvent, cx| match event {
                    HtmlEvent::OpenPath(path) => cx.emit(TextEditorEvent::OpenPath(path.clone())),
                    HtmlEvent::SelectionChanged => {
                        cx.emit(TextEditorEvent::SelectionChanged);
                        cx.notify();
                    }
                }),
            );
        }
        // An existing page opens rendered; an empty one (a new page's skeleton) opens in Source
        // to be written. Without a system web view there is only Source.
        let html_available = html.as_ref().is_some_and(|h| h.read(cx).available());
        let mode = match &html {
            Some(view)
                if !view.read(cx).available()
                    || !super::html::source::HtmlSource::parse(&text)
                        .is_some_and(|s| s.has_body_content()) =>
            {
                MarkdownMode::Source
            }
            _ => MarkdownMode::Rendered,
        };
        Self {
            kind,
            state,
            saved: text,
            dirty: false,
            markdown,
            html,
            html_available,
            undoing: Default::default(),
            mode,
            _subscriptions: subscriptions,
        }
    }

    /// The file this editor shows, for a rendered HTML page's relative URLs and its first load.
    pub fn set_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(html) = &self.html {
            html.update(cx, |html, cx| html.set_path(path, cx));
        }
    }

    /// The rendered page of an HTML file.
    pub fn html(&self) -> Option<&Entity<HtmlView>> {
        self.html.as_ref()
    }

    /// Whether the file has a rendered page: HTML, with a system web view.
    pub fn can_render(&self, _cx: &App) -> bool {
        self.html_available
    }

    /// Whether an HTML file shows its rendered page.
    pub fn is_rendered(&self) -> bool {
        self.html.is_some() && self.mode == MarkdownMode::Rendered
    }

    /// The element selected in the rendered page, while it shows.
    pub fn element_selection(&self, cx: &App) -> Option<ElementSelection> {
        if !self.is_rendered() {
            return None;
        }
        self.html.as_ref()?.read(cx).selection().cloned()
    }

    fn page_text_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(html) = &self.html {
            let on_disk = !self.dirty;
            html.update(cx, |html, cx| html.text_changed(on_disk, cx));
        }
    }

    /// The folder of the file, for images with relative paths.
    pub fn set_dir(&mut self, dir: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        if let Some(view) = &self.markdown {
            view.update(cx, |view, cx| {
                view.set_base_dir(dir);
                cx.notify();
            });
        }
    }

    /// The mode of a Markdown file, or of an HTML file that can show its page; `None` for other
    /// text.
    pub fn markdown_mode(&self) -> Option<MarkdownMode> {
        let html = self.html.is_some() && self.html_available;
        (self.markdown.is_some() || html).then_some(self.mode)
    }

    pub fn markdown_view(&self) -> Option<&Entity<MarkdownView>> {
        self.markdown.as_ref()
    }

    /// Shows the file rendered or as source. The caret stays in the same block.
    pub fn set_markdown_mode(
        &mut self,
        mode: MarkdownMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.html.is_some() {
            self.set_html_mode(mode, window, cx);
            return;
        }
        let Some(view) = self.markdown.clone() else {
            return;
        };
        if mode == self.mode {
            return;
        }
        let had_focus = self.focus_handle(cx).contains_focused(window, cx);
        // Typing in the rendered view ends with it, so source edits are steps of their own.
        view.update(cx, |view, cx| view.end_typing(cx));
        self.mode = mode;
        match mode {
            MarkdownMode::Source => {
                let range = self.state.read(cx).selected_range();
                let reversed = self.state.read(cx).is_selection_reversed();
                self.state.update(cx, |state, cx| {
                    state.set_selected_range_with_direction(range, reversed, cx);
                    let position = state.cursor_position();
                    state.set_cursor_position(position, window, cx);
                });
            }
            MarkdownMode::Rendered => {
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

    /// Shows an HTML file's page or its source. The element selected in the page is the
    /// source's selection, so Source mode opens on it.
    fn set_html_mode(&mut self, mode: MarkdownMode, window: &mut Window, cx: &mut Context<Self>) {
        if mode == self.mode || (mode == MarkdownMode::Rendered && !self.html_available) {
            return;
        }
        let had_focus = self.focus_handle(cx).contains_focused(window, cx);
        self.mode = mode;
        if mode == MarkdownMode::Source {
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
        self.refresh_dirty(cx);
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
        // Setting the value is silent; the rendered view reads the new text now.
        if let Some(view) = &self.markdown {
            view.update(cx, |view, cx| view.sync_from_state(cx));
        }
        self.refresh_dirty(cx);
        self.page_text_changed(cx);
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
        match (&self.markdown, &self.html, self.mode) {
            (Some(view), _, MarkdownMode::Rendered) => view.read(cx).focus_handle(cx),
            (_, Some(html), MarkdownMode::Rendered) => html.read(cx).focus_handle(cx),
            _ => self.state.read(cx).focus_handle(cx),
        }
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        if let (Some(html), MarkdownMode::Rendered) = (&self.html, self.mode) {
            // As for Markdown, the code editor stays in the frame out of sight, and ⌘Z and ⇧⌘Z
            // in the page go to its history: every edit made in the page is one step of it.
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
                .child(html.clone())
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
        if let (Some(view), MarkdownMode::Rendered) = (&self.markdown, self.mode) {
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
            TextKind::Markdown => (t.prose_size, t.prose_line_height),
            _ => (t.code_size, t.code_line_height),
        };
        let view = match self.kind {
            // Prose in a centred column at a readable width.
            TextKind::Markdown | TextKind::Plain => div()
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
            TextKind::Code(_) | TextKind::Html => div()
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
            .child(view)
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
