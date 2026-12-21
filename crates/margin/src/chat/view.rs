//! Drawing the chat: the transcript rows, the composer and its footer.

use gpui::{
    AnyElement, Context, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative,
};
use gpui_component::input::Textarea;
use gpui_component::text::TextView;
use margin_agent::events::ToolStatus;

use super::history::{agent_tile, kbd, small_button};
use super::{ChatItem, ChatPanel, PermissionState};
use crate::agents::{AgentHub, badge_for};
use crate::icons;
use crate::theme::{self, Tokens};

impl ChatPanel {
    fn agent_display_name(&self, cx: &gpui::App) -> String {
        match self.agent.as_deref() {
            Some(agent) => AgentHub::global(cx).map_or(agent.to_string(), |h| h.agent_name(agent)),
            None => "the agent".into(),
        }
    }

    fn render_item(
        &self,
        ix: usize,
        item: &ChatItem,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match item {
            ChatItem::User { text, context } => div()
                .flex()
                .justify_end()
                .child(
                    div()
                        .max_w(relative(0.9))
                        .px(px(11.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(t.fill)
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when_some(context.clone(), |this, label| {
                            this.child(div().flex().child(context_chip(label, t)))
                        })
                        .child(div().line_height(px(19.)).child(text.clone())),
                )
                .into_any_element(),
            ChatItem::AgentLabel { agent } => {
                let badge = badge_for(agent);
                let name = AgentHub::global(cx).map_or(agent.clone(), |h| h.agent_name(agent));
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .child(agent_tile(badge.glyph, badge.color, 13.))
                    .child(name)
                    .into_any_element()
            }
            ChatItem::Agent { text } => div()
                .line_height(px(19.))
                .child(TextView::markdown(("agent-text", ix), text.clone()).selectable(true))
                .into_any_element(),
            ChatItem::Thought { text, open } => {
                let open = *open;
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(("thought", ix))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(12.))
                            .text_color(t.text_2)
                            .cursor_pointer()
                            .child(if open { "▾" } else { "▸" })
                            .child("Thought")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle_thought(ix, cx)),
                            ),
                    )
                    .when(open, |this| {
                        this.child(
                            div()
                                .pl(px(12.))
                                .border_l_1()
                                .border_color(t.border)
                                .text_size(px(12.))
                                .line_height(px(17.))
                                .text_color(t.text_2)
                                .child(text.clone()),
                        )
                    })
                    .into_any_element()
            }
            ChatItem::Tool { title, status, .. } => {
                let (mark, color) = match status {
                    ToolStatus::Completed => ("✓", t.ok),
                    ToolStatus::Failed => ("✕", t.danger),
                    ToolStatus::Pending | ToolStatus::InProgress => ("◌", t.text_3),
                };
                let state = match status {
                    ToolStatus::Pending => "Waiting",
                    ToolStatus::InProgress => "Running",
                    ToolStatus::Completed => "",
                    ToolStatus::Failed => "Failed",
                };
                div()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.bg_panel)
                    .text_size(px(12.5))
                    .child(div().w(px(12.)).text_color(color).child(mark))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(tool_title(title)),
                    )
                    .child(div().text_size(px(12.)).text_color(t.text_2).child(state))
                    .into_any_element()
            }
            ChatItem::Plan { entries } => div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .text_size(px(12.5))
                .children(entries.iter().map(|e| {
                    let (mark, color) = match e.status.as_str() {
                        "completed" => ("✓", t.ok),
                        "in_progress" => ("◐", t.accent_text),
                        _ => ("○", t.text_3),
                    };
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().w(px(12.)).text_color(color).child(mark))
                        .child(
                            div()
                                .text_color(if e.status == "completed" {
                                    t.text_2
                                } else {
                                    t.text
                                })
                                .child(e.content.clone()),
                        )
                }))
                .into_any_element(),
            ChatItem::Edited {
                entry_id,
                summary,
                bytes,
                change,
            } => self.render_edited(ix, entry_id, summary, *bytes, change.as_ref(), t, cx),
            ChatItem::Step { text } => div()
                .flex()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(t.text_2)
                .child(div().flex_none().child("↺"))
                .child(div().flex_1().min_w_0().child(text.clone()))
                .into_any_element(),
            ChatItem::Notice { text } => div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(t.text_2)
                .child(text.clone())
                .into_any_element(),
            ChatItem::Error { text } => div()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(6.))
                .bg(t.danger.opacity(0.08))
                .text_size(px(12.5))
                .line_height(px(18.))
                .text_color(t.danger)
                .child(text.clone())
                .into_any_element(),
            ChatItem::Permission { title, state } => {
                let name = self.agent_display_name(cx);
                let answer: AnyElement = match state {
                    PermissionState::Pending(_) => div()
                        .flex()
                        .gap(px(6.))
                        .child(primary_button(("allow", ix), "Allow", t).on_click(
                            cx.listener(move |this, _, _, cx| this.answer_permission(ix, true, cx)),
                        ))
                        .child(small_button(("deny", ix), "Deny", true, t).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.answer_permission(ix, false, cx)
                            }),
                        ))
                        .into_any_element(),
                    PermissionState::Allowed => status_text("Allowed", t.ok),
                    PermissionState::Denied => status_text("Denied", t.text_2),
                    PermissionState::Cancelled => status_text("No longer needed", t.text_3),
                };
                div()
                    .p(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(t.warn.opacity(0.6))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(t.warn)
                            .child(format!("{name} asks for permission")),
                    )
                    .child(
                        div()
                            .font_family(t.mono_font.clone())
                            .text_size(px(12.))
                            .child(title.clone()),
                    )
                    .child(answer)
                    .into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_edited(
        &self,
        ix: usize,
        entry_id: &str,
        summary: &str,
        bytes: usize,
        change: Option<&(String, String)>,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (what, size) = match change {
            Some((lines, size)) => (format!("Edited {lines}"), size.clone()),
            None => (
                format!("Edited {}", self.file_name),
                format!("{bytes} bytes"),
            ),
        };
        let id = entry_id.to_string();
        div()
            .id(("edited", ix))
            .rounded(px(8.))
            .border_1()
            .border_color(t.border)
            .overflow_hidden()
            .text_size(px(12.5))
            .child(
                div()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .bg(t.bg_panel)
                    .child(div().text_color(t.ok).child("✓"))
                    .child(div().flex_1().min_w_0().child(what))
                    .child(div().text_size(px(12.)).text_color(t.text_2).child(size)),
            )
            .child(
                div()
                    .px(px(10.))
                    .pt(px(2.))
                    .pb(px(6.))
                    .bg(t.bg_panel)
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(summary.to_string()),
            )
            .child(
                div()
                    .h(px(34.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .border_t_1()
                    .border_color(t.border)
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(t.text_2)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(format!("Applied to {}", self.file_name)),
                    )
                    .child(
                        small_button(("history", ix), "History", false, t)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx))),
                    )
                    .child(
                        small_button(("undo", ix), "Undo", true, t)
                            .gap(px(5.))
                            .child(kbd("⌘Z", t))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.undo(Some(id.clone()), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_empty(&self, t: &Tokens, cx: &gpui::App) -> AnyElement {
        let text = if self.path.is_none() {
            "Save the file to start its chat.".to_string()
        } else if self.editor.is_none() {
            "This file type has no editor yet, so it has no chat.".to_string()
        } else if AgentHub::global(cx).is_none() {
            "Agents are not available in this window.".to_string()
        } else if self.agent.is_none() {
            "No ACP agent is installed. Add one from the agent picker below.".to_string()
        } else {
            format!(
                "Ask {} about {}. Its edits land in the editor and are saved at once, and every step can be undone.",
                self.agent_display_name(cx),
                self.file_name
            )
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .px(px(32.))
            .text_size(px(12.5))
            .line_height(px(18.))
            .text_color(t.text_3)
            // A block child with the panel's width, so the line wraps
            // inside the padding instead of taking its one-line width.
            .child(div().w_full().text_center().child(text))
            .into_any_element()
    }

    fn render_composer(
        &self,
        window: &mut Window,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let path_badge = icons::badge_for(std::path::Path::new(self.file_name.as_ref()));
        let file_chip = div()
            .h(px(20.))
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
            .child(crate::workspace::badge(path_badge.letter, path_badge.color))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.file_name.clone()),
            );
        let selection = self.selection_chip().cloned().map(|chip| {
            context_chip(chip.label, t).gap(px(5.)).child(
                div()
                    .id("dismiss-selection")
                    .cursor_pointer()
                    .text_size(px(10.))
                    .child("✕")
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss_selection(cx))),
            )
        });
        let (glyph, color) = self
            .agent
            .as_deref()
            .map(|a| {
                let b = badge_for(a);
                (b.glyph, b.color)
            })
            .unwrap_or(("+", t.text_3));
        let model_label = match (&self.models, &self.agent) {
            (Some(models), _) => models.current_name().to_string(),
            (None, Some(_)) => self.agent_display_name(cx),
            (None, None) => "Choose an agent".into(),
        };
        let agent_button = div()
            .id("agent-button")
            .h(px(24.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .border_1()
            .border_color(if self.picker.is_some() {
                t.accent
            } else {
                t.border
            })
            .text_size(px(12.5))
            .cursor_pointer()
            .hover(|s| s.bg(t.fill))
            .child(agent_tile(glyph, color, 14.))
            .child(model_label)
            .child(div().text_size(px(9.)).text_color(t.text_3).child("▾"))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)));
        let action = if self.running {
            div()
                .id("stop")
                .h(px(26.))
                .px(px(9.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .bg(t.fill_strong)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .child(div().size(px(8.)).rounded(px(1.5)).bg(t.text))
                .child("Stop")
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            div()
                .id("send")
                .size(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(t.accent)
                .text_color(gpui::white())
                .text_size(px(14.))
                .font_weight(FontWeight::BOLD)
                .cursor_pointer()
                .child("↑")
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };
        let status = if self.connecting {
            Some(format!("Starting {}…", self.agent_display_name(cx)))
        } else if self.running {
            Some("Working…".to_string())
        } else {
            None
        };
        div()
            .relative()
            .flex_none()
            .p(px(12.))
            .bg(t.bg_panel)
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if focused { t.accent } else { t.border_strong })
                    .when(focused, |this| {
                        this.shadow(vec![gpui::BoxShadow {
                            color: t.accent.opacity(0.18),
                            offset: gpui::point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(3.),
                            inset: false,
                        }])
                    })
                    .bg(t.bg_editor)
                    .min_w_0()
                    .overflow_hidden()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.))
                            .child(file_chip)
                            .when_some(selection, |this, chip| this.child(chip)),
                    )
                    .child(
                        div().text_size(px(13.)).child(
                            Textarea::new(&self.composer)
                                .appearance(false)
                                .bordered(false),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(agent_button)
                            .when_some(status, |this, status| {
                                this.child(
                                    div().text_size(px(12.)).text_color(t.text_3).child(status),
                                )
                            })
                            .child(div().ml_auto().child(action)),
                    ),
            )
            .when(self.picker.is_some(), |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-6.))
                        .right(px(12.))
                        .size_0()
                        .child(self.render_picker(window, cx)),
                )
            })
            .into_any_element()
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let rows: Vec<AnyElement> = self
            .items
            .iter()
            .enumerate()
            .map(|(ix, item)| self.render_item(ix, item, &t, cx))
            .collect();
        let transcript = if rows.is_empty() {
            self.render_empty(&t, cx)
        } else {
            div()
                .id("transcript")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .px(px(16.))
                        .py(px(14.))
                        .children(rows),
                )
                .into_any_element()
        };
        let composer = self.render_composer(window, &t, cx);
        div()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(t.bg_editor)
            .text_size(px(13.))
            .text_color(t.text)
            .child(transcript)
            .child(composer)
            .when(self.history_open, |this| {
                this.child(self.render_history(window, cx))
            })
    }
}

/// A tool call title without Margin's MCP prefix, in sentence case:
/// `mcp__margin__insert_text` becomes `Insert text`.
pub fn tool_title(title: &str) -> String {
    let Some(rest) = title
        .strip_prefix("mcp__margin__")
        .or_else(|| title.strip_prefix("mcp__"))
    else {
        return title.to_string();
    };
    let words = rest.replace("__", " ").replace('_', " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => title.to_string(),
    }
}

fn context_chip(label: String, t: &Tokens) -> gpui::Div {
    div()
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(4.))
        .bg(t.context)
        .border_1()
        .border_color(t.context_line.opacity(0.5))
        .text_size(px(12.))
        .text_color(t.context_line)
        .child("¶")
        .child(label)
}

fn status_text(text: &'static str, color: gpui::Hsla) -> AnyElement {
    div()
        .text_size(px(12.))
        .text_color(color)
        .child(text)
        .into_any_element()
}

pub fn primary_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    let hover = t.accent.opacity(0.85);
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .bg(t.accent)
        .text_color(gpui::white())
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(label.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_titles_drop_the_mcp_prefix() {
        assert_eq!(tool_title("mcp__margin__insert_text"), "Insert text");
        assert_eq!(tool_title("Read notes.md"), "Read notes.md");
        assert_eq!(tool_title("mcp__other__do_it"), "Other do it");
    }
}
