//! The built-in text editor: gpui-component's code editor, set up for
//! Markdown, code or plain text.

use std::ops::Range;

use anyhow::{Result, bail};
use gpui::{
    Anchor, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, anchored, deferred, div,
    point, prelude::FluentBuilder, px,
};
use gpui_component::input::{
    Editor, EditorState, InputEvent, RangeDecoration, RangeDecorationCollection,
    RangeDecorationStyle, RopeExt, TabSize,
};

use super::{TextDocument, TextKind};
use crate::theme::{self, PROSE_WIDTH};

pub enum TextEditorEvent {
    /// The dirty flag changed.
    DirtyChanged(bool),
}

pub struct TextEditor {
    kind: TextKind,
    state: Entity<EditorState>,
    /// The text as last loaded from or written to disk.
    saved: String,
    dirty: bool,
    /// The range the chat refers to, drawn with the `context` colour.
    chat_context: Option<RangeDecorationCollection>,
    _subscription: Subscription,
    _observe_state: Subscription,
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
        // The "In chat" label is placed from the editor's layout, so redraw
        // it when the editor scrolls or reflows.
        let observe_state = cx.observe(&state, |this: &mut Self, _, cx| {
            if this.chat_context.is_some() {
                cx.notify();
            }
        });
        Self {
            kind,
            state,
            saved: text,
            dirty: false,
            chat_context: None,
            _subscription: subscription,
            _observe_state: observe_state,
        }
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

    /// Marks `range` as the range the chat refers to, or clears the mark.
    /// The range follows later edits.
    pub fn set_chat_context(&mut self, range: Option<Range<usize>>, cx: &mut Context<Self>) {
        let t = theme::tokens(cx);
        let decorations = match range {
            Some(range) if range.start < range.end => vec![
                RangeDecoration::new(range.clone())
                    .with_style(RangeDecorationStyle::Fill)
                    .with_color(t.context),
                RangeDecoration::new(range)
                    .with_style(RangeDecorationStyle::Frame)
                    .with_color(t.context_line),
            ],
            _ => Vec::new(),
        };
        match &self.chat_context {
            Some(collection) => collection.set(decorations, cx),
            None if decorations.is_empty() => {}
            None => {
                let collection = self.state.update(cx, |state, cx| {
                    state.create_range_decorations_collection(decorations, cx)
                });
                self.chat_context = Some(collection);
            }
        }
        cx.notify();
    }

    /// The range the chat refers to, moved by edits since it was set.
    pub fn chat_context(&self, cx: &App) -> Option<Range<usize>> {
        self.chat_context
            .as_ref()?
            .get_ranges(cx)
            .into_iter()
            .next()
            .filter(|r| r.start < r.end)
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
        self.state.read(cx).focus_handle(cx)
    }
}

impl TextEditor {
    /// The small "In chat" label above the top-right corner of the range the
    /// chat refers to, placed from the editor's last layout.
    fn render_context_label(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let range = self.chat_context(cx)?;
        let state = self.state.read(cx);
        let row = state.text().offset_to_point(range.start).row;
        let bounds = state.row_bounds(row)?;
        let t = theme::tokens(cx);
        let label = div()
            .px(px(5.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(t.bg_editor)
            .border_1()
            .border_color(t.context_line)
            .text_size(px(11.))
            .line_height(px(14.))
            .font_family(t.ui_font.clone())
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.context_line)
            .child("In chat");
        Some(deferred(
            anchored()
                .anchor(Anchor::BottomRight)
                .position(point(bounds.right() - px(8.), bounds.top() - px(2.)))
                .child(label),
        ))
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = self.render_context_label(cx);
        let t = theme::tokens(cx);
        let editor = Editor::new(&self.state)
            .bordered(false)
            .appearance(false)
            .h_full();
        let body = match self.kind {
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
                                .text_size(px(15.))
                                .line_height(px(24.)),
                        ),
                ),
            TextKind::Code(_) => div()
                .size_full()
                .bg(t.bg_editor)
                .pt(px(8.))
                .child(editor.text_size(px(12.5)).line_height(px(20.))),
        };
        body.when_some(label, |this, label| this.child(label))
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
