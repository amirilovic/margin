//! The built-in text editor: gpui-component's code editor, set up for
//! Markdown, code or plain text.

use std::ops::Range;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use gpui_component::input::{Editor, EditorState, InputEvent, TabSize};

use super::markdown::MarkdownView;
use super::{TextDocument, TextKind};
use crate::theme::{self, PROSE_WIDTH};

pub enum TextEditorEvent {
    /// The dirty flag changed.
    DirtyChanged(bool),
}

/// How a Markdown file shows: formatted blocks, or its source in the code editor.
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
    mode: MarkdownMode,
    _subscription: Subscription,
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
        let subscription = cx.subscribe(&state, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refresh_dirty(cx);
            }
        });
        let markdown = (kind == TextKind::Markdown).then(|| {
            let state = state.clone();
            cx.new(|cx| MarkdownView::new(state, None, window, cx))
        });
        Self {
            kind,
            state,
            saved: text,
            dirty: false,
            markdown,
            mode: MarkdownMode::Rendered,
            _subscription: subscription,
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

    /// The mode of a Markdown file; `None` for other text.
    pub fn markdown_mode(&self) -> Option<MarkdownMode> {
        self.markdown.as_ref().map(|_| self.mode)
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
        match (&self.markdown, self.mode) {
            (Some(view), MarkdownMode::Rendered) => view.read(cx).focus_handle(cx),
            _ => self.state.read(cx).focus_handle(cx),
        }
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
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
