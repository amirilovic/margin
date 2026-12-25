//! Asking about text selected in a message: the "Ask about this" button, the quote chip in the
//! composer and the quote shown with a sent message.

use gpui::{
    AnyElement, App, ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use gpui_base::TextSelection;
use gpui_component::ElementExt as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};

use super::ChatPanel;
use crate::theme::Tokens;

/// The "Ask about this" button while text in a message is selected.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionAsk {
    /// The row the selection started in.
    pub ix: usize,
    /// The selected text, as Cmd+C copies it.
    pub text: String,
    /// Where the mouse went up, in the transcript content's own coordinates, so the button
    /// scrolls with the text.
    pub at: Point<Pixels>,
}

/// How wide the button is, for keeping it inside the transcript.
const BUTTON_WIDTH: f32 = 140.;

/// Characters of the quote the composer chip shows.
const CHIP_CHARS: usize = 40;

/// Characters of the quote a sent message shows.
const SENT_CHARS: usize = 300;

/// Each line of `quote` as a quote line (`> ` prefix).
pub(super) fn quoted_lines(quote: &str) -> String {
    quote
        .lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The first `max` characters of `text`, with an ellipsis when it is cut.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// The composer chip's text: the start of the quote's first line in quotation marks.
pub(super) fn chip_text(quote: &str) -> String {
    let line = quote.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let cut = line.trim().chars().count() > CHIP_CHARS || quote.trim().lines().count() > 1;
    let shown: String = line.trim().chars().take(CHIP_CHARS).collect();
    format!("\u{201c}{shown}{}\u{201d}", if cut { "…" } else { "" })
}

impl ChatPanel {
    /// The quote waiting in the composer.
    pub fn quote(&self) -> Option<&str> {
        self.quote.as_deref()
    }

    /// The quote of the queued message at `ix`, for tests.
    #[cfg(test)]
    pub(super) fn queue_quote(&self, ix: usize) -> Option<String> {
        self.queue.get(ix)?.context.as_ref()?.quote.clone()
    }

    /// The "Ask about this" button's state, when it shows.
    pub fn selection_ask(&self) -> Option<&SelectionAsk> {
        self.selection_ask.as_ref()
    }

    /// The mouse went up in the transcript: show the button for what is selected now, or hide
    /// it when nothing is. The selection settles after this event, so it is read right after.
    pub(super) fn selection_released(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pressed = self.pressed_row.take();
        let at = position - self.scroll.bounds().origin - self.scroll.offset();
        // A task runs once this event is done, so the selection is final.
        cx.spawn_in(window, async move |this, cx| {
            this.update_in(cx, |this, window, cx| {
                this.settle_selection(pressed, at, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn settle_selection(
        &mut self,
        pressed: Option<usize>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = TextSelection::selected_text(window, cx).trim().to_string();
        if text.is_empty() {
            if self.selection_ask.take().is_some() {
                cx.notify();
            }
            return;
        }
        // A press outside every row, such as on the button itself, leaves the button as it is.
        let Some(ix) = pressed else {
            return;
        };
        self.selection_ask = Some(SelectionAsk { ix, text, at });
        cx.notify();
    }

    /// The button was clicked: the selected text becomes the composer's quote.
    pub fn ask_about_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.selection_ask.take() else {
            return;
        };
        self.ask_about(ask.ix, ask.text, window, cx);
    }

    /// Puts `text` of message `ix` in the composer as the quote and focuses the composer.
    pub fn ask_about(
        &mut self,
        _ix: usize,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.trim().to_string();
        self.selection_ask = None;
        TextSelection::clear(window, cx);
        if !text.is_empty() {
            self.quote = Some(text);
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Copies `text` of message `ix`, the selected part or the whole message.
    pub fn copy_message(&mut self, _ix: usize, text: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
    }

    /// Removes the quote from the composer.
    pub fn dismiss_quote(&mut self, cx: &mut Context<Self>) {
        self.quote = None;
        cx.notify();
    }

    /// Hides the button once the window has no selection left.
    pub(super) fn drop_stale_selection_ask(&mut self, window: &mut Window, cx: &mut App) {
        if self.selection_ask.is_some() && !TextSelection::has_selection(window, cx) {
            self.selection_ask = None;
        }
    }

    /// The text the row menu works on: the selection in row `ix` when the button shows for it,
    /// otherwise the whole message.
    pub(super) fn menu_text(&self, ix: usize, whole: &str) -> (String, bool) {
        match &self.selection_ask {
            Some(ask) if ask.ix == ix => (ask.text.clone(), true),
            _ => (whole.to_string(), false),
        }
    }

    /// Makes `row` the row of message `ix`: it knows where a selection starts and has the right
    /// click menu with "Ask about selection" and "Copy". The menu works on the selection in this
    /// row, or on the whole message `whole` when nothing in it is selected. The text is read
    /// now, because the menu's own click may clear the selection.
    pub(super) fn message_row(
        &self,
        ix: usize,
        whole: &str,
        row: gpui::Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (text, _) = self.menu_text(ix, whole);
        let panel = cx.entity().downgrade();
        row.id(("chat-row", ix))
            .debug_selector(move || format!("chat-row-{ix}"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, _| this.pressed_row = Some(ix)),
            )
            .context_menu(move |menu, _, _| {
                let ask_text = text.clone();
                let copy_text = text.clone();
                let ask_panel = panel.clone();
                let copy_panel = panel.clone();
                menu.item(PopupMenuItem::new("Ask about selection").on_click(
                    move |_, window, cx| {
                        let text = ask_text.clone();
                        ask_panel
                            .update(cx, |this, cx| this.ask_about(ix, text, window, cx))
                            .ok();
                    },
                ))
                .item(PopupMenuItem::new("Copy").on_click(move |_, _, cx| {
                    copy_panel
                        .update(cx, |this, cx| this.copy_message(ix, &copy_text, cx))
                        .ok();
                }))
            })
            .into_any_element()
    }

    /// The button, placed next to the selection. `None` when it does not show.
    pub(super) fn render_selection_ask(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ask = self.selection_ask.as_ref()?;
        let width = self.scroll.bounds().size.width;
        let left = if width > px(BUTTON_WIDTH) {
            ask.at.x.min(width - px(BUTTON_WIDTH)).max(px(0.))
        } else {
            px(0.)
        };
        Some(
            div()
                .id("ask-about-selection")
                .debug_selector(|| "ask-about-selection".into())
                .absolute()
                .left(left)
                .top(ask.at.y + px(8.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(6.))
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border)
                .shadow_sm()
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(t.text)
                .whitespace_nowrap()
                .cursor_pointer()
                // A press on the button must not clear the selection it is about.
                .keep_text_selection("ask-about-selection-keep")
                .child("Ask about this")
                .on_click(cx.listener(|this, _, window, cx| this.ask_about_selection(window, cx)))
                .into_any_element(),
        )
    }

    /// The composer chip for the quote.
    pub(super) fn render_quote_chip(
        &self,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let quote = self.quote.as_deref()?;
        Some(
            div()
                .id("quote-chip")
                .debug_selector(|| "quote-chip".into())
                .h(px(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .bg(t.fill)
                .text_size(px(12.))
                .text_color(t.text_2)
                .max_w_full()
                .min_w_0()
                .overflow_hidden()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(SharedString::from(chip_text(quote))),
                )
                .child(
                    div()
                        .id("dismiss-quote")
                        .flex_none()
                        .cursor_pointer()
                        .text_size(px(10.))
                        .aria_label("Remove")
                        .child("✕")
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_quote(cx))),
                )
                .into_any_element(),
        )
    }
}

/// The quote above the text of a sent message, drawn on the accent bubble.
pub(super) fn sent_quote(ix: usize, quote: &str) -> AnyElement {
    let white = gpui::white();
    div()
        .id(("sent-quote", ix))
        .flex()
        .rounded(px(6.))
        .bg(white.opacity(0.18))
        .overflow_hidden()
        .child(div().w(px(3.)).flex_none().bg(white.opacity(0.8)))
        .child(
            div()
                .min_w_0()
                .p(px(6.))
                .text_size(px(12.))
                .text_color(white)
                .line_clamp(3)
                .child(SharedString::from(clip(quote, SENT_CHARS))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_shows_the_start_of_the_first_line() {
        assert_eq!(chip_text("short"), "\u{201c}short\u{201d}");
        assert_eq!(
            chip_text("one\ntwo"),
            "\u{201c}one…\u{201d}",
            "more lines are cut"
        );
        let long = "x".repeat(60);
        assert_eq!(
            chip_text(&long),
            format!("\u{201c}{}…\u{201d}", "x".repeat(40))
        );
    }

    #[test]
    fn a_sent_quote_is_cut_at_300_characters() {
        assert_eq!(clip("abc", 300), "abc");
        let long = "é".repeat(400);
        assert_eq!(clip(&long, 300).chars().count(), 301);
    }

    #[test]
    fn quoted_lines_prefix_every_line() {
        assert_eq!(quoted_lines("a\nb"), "> a\n> b");
    }
}
