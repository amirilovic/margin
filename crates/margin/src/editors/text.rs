//! The built-in text editor: gpui-component's code editor, set up for
//! Markdown, HTML, code or plain text. HTML also has a rendered mode ([`HtmlView`]).

use std::ops::Range;
use std::path::PathBuf;

use anyhow::{Result, bail};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use gpui_component::input::{Editor, EditorState, InputEvent, TabSize};

use super::html::{ElementSelection, HtmlEvent, HtmlView};
use super::{TextDocument, TextKind};
use crate::theme::{self, PROSE_WIDTH};

pub enum TextEditorEvent {
    /// The dirty flag changed.
    DirtyChanged(bool),
    /// Open this file in a tab: a link in a rendered HTML page.
    OpenPath(PathBuf),
    /// Rendered or Source mode changed, or the element selected in the page.
    ModeChanged,
}

pub struct TextEditor {
    kind: TextKind,
    state: Entity<EditorState>,
    /// The text as last loaded from or written to disk.
    saved: String,
    dirty: bool,
    /// The rendered page of an HTML file.
    html: Option<Entity<HtmlView>>,
    /// Whether an HTML file shows its rendered page instead of its source.
    rendered: bool,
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
        let mut subscriptions = vec![cx.subscribe(
            &state,
            |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_dirty(cx);
                    this.page_text_changed(cx);
                }
            },
        )];
        let html = (kind == TextKind::Html).then(|| {
            let state = state.clone();
            cx.new(|cx| HtmlView::new(state, window, cx))
        });
        if let Some(html) = &html {
            subscriptions.push(cx.subscribe(html, |_, _, event: &HtmlEvent, cx| match event {
                HtmlEvent::OpenPath(path) => cx.emit(TextEditorEvent::OpenPath(path.clone())),
                HtmlEvent::SelectionChanged => {
                    cx.emit(TextEditorEvent::ModeChanged);
                    cx.notify();
                }
            }));
        }
        // An existing page opens rendered; an empty file opens in Source to be written.
        let rendered = html.as_ref().is_some_and(|h| h.read(cx).available())
            && super::html::source::HtmlSource::parse(&text).is_some_and(|s| s.has_body_content());
        Self {
            kind,
            state,
            saved: text,
            dirty: false,
            html,
            rendered,
            _subscriptions: subscriptions,
        }
    }

    /// The file this editor shows, for a rendered page's relative URLs and its first load.
    pub fn set_path(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if let Some(html) = &self.html {
            html.update(cx, |html, cx| html.set_path(path, cx));
        }
    }

    /// The rendered page of an HTML file.
    pub fn html(&self) -> Option<&Entity<HtmlView>> {
        self.html.as_ref()
    }

    /// Whether the file has a rendered mode: HTML, with a system web view.
    pub fn can_render(&self, cx: &App) -> bool {
        self.html.as_ref().is_some_and(|h| h.read(cx).available())
    }

    pub fn is_rendered(&self) -> bool {
        self.rendered
    }

    /// Shows the rendered page or the source. The element selected in the page is the source's
    /// selection, so Source mode opens on it.
    pub fn set_rendered(&mut self, rendered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if rendered == self.rendered || (rendered && !self.can_render(cx)) {
            return;
        }
        self.rendered = rendered;
        if rendered {
            if let Some(html) = &self.html {
                html.read(cx).focus_handle(cx).focus(window, cx);
            }
        } else {
            self.state.update(cx, |state, cx| {
                state.focus(window, cx);
                let range = state.selected_range();
                state.set_selected_range(range, cx);
            });
        }
        cx.emit(TextEditorEvent::ModeChanged);
        cx.notify();
    }

    /// The element selected in the rendered page, while it shows.
    pub fn element_selection(&self, cx: &App) -> Option<ElementSelection> {
        if !self.rendered {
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
        match &self.html {
            Some(html) if self.rendered => html.read(cx).focus_handle(cx),
            _ => self.state.read(cx).focus_handle(cx),
        }
    }
}

impl Render for TextEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.rendered
            && let Some(html) = &self.html
        {
            return div().size_full().child(html.clone()).into_any_element();
        }
        let t = theme::tokens(cx);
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
