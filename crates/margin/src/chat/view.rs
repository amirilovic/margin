//! Drawing the chat: the transcript rows, the composer and its footer.

use gpui::StyledImage as _;
use gpui::{
    AnyElement, Context, Focusable, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, relative,
    svg,
};
use gpui_base::SelectableText;
use gpui_component::input::{Enter, IndentInline, MoveDown, MoveUp, Textarea};
use gpui_component::text::TextView;
use margin_agent::chat_store::Attachment;

use super::history::{agent_tile, kbd, small_button};
use super::tools::{group_end, working_dots};
use super::{ChatItem, ChatPanel, ChatPanelEvent, PanelEditor, PermissionState, links, quote};
use crate::agents::{AgentHub, badge_for};
use crate::theme::{self, Tokens};
use gpui::SharedString;
use gpui_base::TextSelection;

/// How far, in pixels, the pointer may move between press and release for a click on a link.
const LINK_CLICK_SLOP: f32 = 4.;

/// Opens a link from the agent's text: files in a tab, folders in Finder,
/// anything else with the system.
pub(super) fn open_link(
    chat: &gpui::WeakEntity<ChatPanel>,
    href: &str,
    base: Option<&std::path::Path>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    match links::link_target(href, base) {
        links::LinkTarget::Url(url) => cx.open_url(&url),
        links::LinkTarget::Folder(path) => cx.open_with_system(&path),
        links::LinkTarget::File(path) => {
            chat.update(cx, |_, cx| cx.emit(ChatPanelEvent::OpenPath(path)))
                .ok();
        }
        links::LinkTarget::Missing(path) => {
            let message = format!("{} doesn't exist.", path.display());
            drop(crate::alert::prompt(
                window,
                gpui::PromptLevel::Info,
                &message,
                None,
                &["OK"],
                cx,
            ));
        }
    }
}

impl ChatPanel {
    /// The folder links in the agent's text are relative to: the agent's working directory.
    fn link_base(&self) -> Option<std::path::PathBuf> {
        self.path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(std::path::Path::to_path_buf)
    }

    /// An empty element over the composer that records its width, which the agent menu takes.
    fn composer_measure(&self, cx: &Context<Self>) -> impl IntoElement {
        let width = self.composer_width.clone();
        let panel = cx.entity().downgrade();
        gpui::canvas(
            move |bounds, _, cx| {
                let now: f32 = bounds.size.width.into();
                if (width.get() - now).abs() > 0.5 {
                    width.set(now);
                    panel.update(cx, |_, cx| cx.notify()).ok();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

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
            ChatItem::User {
                text,
                context,
                quote,
                attachments,
                sender,
            } => {
                let bubble = div().flex().justify_end().child(
                    div()
                        .max_w(relative(0.9))
                        .px(px(11.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .rounded_br(px(0.))
                        .bg(t.accent)
                        .text_color(gpui::white())
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when_some(context.clone(), |this, label| {
                            // On the accent bubble the blue chip would vanish: draw it in white.
                            let white = gpui::white();
                            this.child(
                                div().flex().child(
                                    context_chip(label, t)
                                        .bg(white.opacity(0.18))
                                        .border_color(white.opacity(0.45))
                                        .text_color(white),
                                ),
                            )
                        })
                        .when_some(quote.as_deref(), |this, quote| {
                            this.child(quote::sent_quote(ix, quote))
                        })
                        .when(!attachments.is_empty(), |this| {
                            this.child(sent_attachments(ix, attachments, t))
                        })
                        .when(!text.is_empty(), |this| {
                            this.child(
                                div().line_height(t.chat_line_height).child(
                                    SelectableText::new(("user-text", ix), text.clone())
                                        .in_paint_order()
                                        .selection_color(gpui::white().opacity(0.35)),
                                ),
                            )
                        }),
                );
                // A message from outside the window says who sent it, above the bubble.
                let row = div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .when_some(sender.as_deref(), |this, sender| {
                        this.child(
                            div()
                                .id(("sender", ix))
                                .flex()
                                .justify_end()
                                .text_size(px(11.))
                                .text_color(t.text_2)
                                .child(format!("From {sender}")),
                        )
                    })
                    .child(bubble);
                self.message_row(ix, text, row, cx)
            }
            ChatItem::Agent { text } => {
                let base = self.link_base();
                let text = links::link_code_spans(
                    text,
                    base.as_deref(),
                    &mut self.link_cache.borrow_mut(),
                )
                .map_or_else(|| SharedString::from(text.clone()), SharedString::from);
                let chat = cx.entity().downgrade();
                let whole = match item {
                    ChatItem::Agent { text } => text.clone(),
                    _ => String::new(),
                };
                let hover = chat.clone();
                let release_base = base.clone();
                let row = div().line_height(t.chat_line_height).child(
                    // core-names: allow the markdown view of agent text in gpui_component
                    TextView::markdown(("agent-text", ix), text)
                        // core-names: end
                        .selectable(true)
                        .on_link_hover(move |href, _, cx| {
                            hover
                                .update(cx, |this, _| match href {
                                    Some(href) => this.hovered_link = Some((ix, href.clone())),
                                    None => {
                                        if this.hovered_link.as_ref().is_some_and(|h| h.0 == ix) {
                                            this.hovered_link = None;
                                        }
                                    }
                                })
                                .ok();
                        })
                        .on_link_click(move |href, event, window, cx| {
                            // The view hands every button to the handler; only a left click opens.
                            if let gpui::ClickEvent::Mouse(click) = event
                                && click.up.button != gpui::MouseButton::Left
                            {
                                return;
                            }
                            chat.update(cx, |this, _| {
                                if let Some(press) = this.link_press.as_mut() {
                                    press.opened = true;
                                }
                            })
                            .ok();
                            open_link(&chat, href, base.as_deref(), window, cx)
                        }),
                );
                let row = row
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, _| {
                            this.link_press = match &this.hovered_link {
                                Some((hovered, href))
                                    if *hovered == ix && event.click_count == 1 =>
                                {
                                    Some(super::LinkPress {
                                        ix,
                                        href: href.clone(),
                                        at: event.position,
                                        opened: false,
                                    })
                                }
                                _ => None,
                            };
                        }),
                    )
                    .on_mouse_up(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| {
                            let Some(press) = this.link_press.take() else {
                                return;
                            };
                            let (dx, dy) = (
                                f32::from(event.position.x - press.at.x),
                                f32::from(event.position.y - press.at.y),
                            );
                            if press.ix != ix
                                || press.opened
                                || press.href.starts_with('#')
                                || dx.hypot(dy) > LINK_CLICK_SLOP
                            {
                                return;
                            }
                            let chat = cx.entity().downgrade();
                            let base = release_base.clone();
                            // After the selection layer has handled this release, and outside
                            // this update, which `open_link` would re-enter.
                            window.defer(cx, move |window, cx| {
                                open_link(&chat, &press.href, base.as_deref(), window, cx);
                                TextSelection::clear(window, cx);
                            });
                        }),
                    );
                self.message_row(ix, &whole, row, cx)
            }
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
            // The render loop draws runs of calls as groups; a lone call is a group of one.
            ChatItem::Tool { .. } => self.render_tool_group(ix, ix + 1, t, cx),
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
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(t.text_2)
                .child(format!("↺ {text}"))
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
            ChatItem::Permission { title, state, .. } => {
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
                            .child(kbd(crate::keys::hint("⌘Z"), t))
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
        } else if matches!(self.editor, Some(PanelEditor::Preview(_))) {
            format!(
                "Ask {} about {}. It reads and changes the file with its own tools.",
                self.agent_display_name(cx),
                self.file_name
            )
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

    /// No agent can be used: what is missing, a button that opens the Set up Pi dialog and one
    /// that opens Settings › Chat. The composer is hidden meanwhile.
    fn render_agent_setup(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let pi_offered = crate::pi_setup::PiSetup::global(cx).is_some();
        let computer = if cfg!(target_os = "macos") {
            "Mac"
        } else {
            "computer"
        };
        div()
            .debug_selector(|| "chat-agent-setup".into())
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .px(px(32.))
            .py(px(16.))
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child("No chat agent yet"),
            )
            .child(
                div()
                    .w_full()
                    .mt(px(4.))
                    .text_center()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(t.text_2)
                    .child(format!(
                        "The chat needs a coding agent, and Margin did not find one on this {computer}."
                    )),
            )
            // Pi setup is not offered on every system (Windows has none), and the service is the
            // sign that it is.
            .when(pi_offered, |this| {
                this.child(
                primary_button("set-up-pi", "Set up Pi\u{2026}", t)
                    .debug_selector(|| "set-up-pi".into())
                    .mt(px(16.))
                    .h(px(26.))
                    .text_size(px(13.))
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(crate::menus::OpenPiSetup), cx)
                    })),
                        )
            })
            .child(
                div()
                    .id("use-another-agent")
                    .debug_selector(|| "use-another-agent".into())
                    .mt(px(16.))
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .bg(t.fill_strong)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text)
                    .cursor_pointer()
                    .child("Use another agent\u{2026}")
                    .on_click(cx.listener(|_, _, window, cx| {
                        window.dispatch_action(Box::new(crate::menus::OpenAgentSettings), cx)
                    })),
            )
            .into_any_element()
    }

    /// The messages waiting for the turn to end, above the composer: one row each with Edit and
    /// Remove, and the paused line with Resume after an error.
    fn render_queue(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.queue.is_empty() {
            return None;
        }
        let waits = self.queue_waits_for_permission();
        let rows: Vec<AnyElement> =
            self.queue
                .iter()
                .enumerate()
                .map(|(ix, message)| {
                    let id = message.id;
                    let sending = self.is_being_steered(id);
                    let first_line = message.text.lines().next().unwrap_or_default().to_string();
                    let attached = message.attachments.len();
                    let icon_button =
                        |name: &'static str, icon: &'static str, label: &'static str| {
                            div()
                                .id((name, ix))
                                .debug_selector(move || format!("{name}-{ix}"))
                                .size(px(20.))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(t.fill_strong))
                                .aria_label(label)
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(label).build(window, cx)
                                })
                                .child(gpui::svg().path(icon).size(px(13.)).text_color(t.text_2))
                        };
                    div()
                        .id(("queued", ix))
                        .debug_selector(move || format!("queued-row-{ix}"))
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .rounded(px(6.))
                        .bg(t.fill)
                        .text_size(px(12.5))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(if first_line.is_empty() {
                                    "Attachments".to_string()
                                } else {
                                    first_line
                                }),
                        )
                        .when(attached > 0, |this| {
                            this.child(div().flex_none().text_color(t.text_3).child(
                                if attached == 1 {
                                    "1 attachment".to_string()
                                } else {
                                    format!("{attached} attachments")
                                },
                            ))
                        })
                        .when(waits, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_color(t.text_3)
                                    .child("Sent after you answer"),
                            )
                        })
                        .when(!sending, |this| {
                            this.child(
                                icon_button("queued-edit", crate::assets::PENCIL, "Edit").on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.edit_queued(id, window, cx)
                                    }),
                                ),
                            )
                            .child(
                                icon_button("queued-remove", crate::assets::CLOSE, "Remove")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_queued(id, cx)
                                    })),
                            )
                        })
                        .into_any_element()
                })
                .collect();
        let paused = self.queue_paused().then(|| {
            div()
                .h(px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(12.5))
                .child(div().text_color(t.text_3).child("Paused after the error."))
                .child(
                    div()
                        .id("resume-queue")
                        .debug_selector(|| "resume-queue".into())
                        .cursor_pointer()
                        .text_color(t.accent)
                        .child("Resume")
                        .on_click(cx.listener(|this, _, _, cx| this.resume_queue(cx))),
                )
        });
        Some(
            div()
                .debug_selector(|| "message-queue".into())
                .mb(px(6.))
                .p(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .rounded(px(8.))
                .bg(t.bg_panel)
                .children(rows)
                .when_some(paused, |this, line| this.child(line))
                .into_any_element(),
        )
    }

    /// The `/` menu above the composer: the agent's commands, or one loading row.
    fn render_slash(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.slash.as_ref()?;
        let width = match self.composer_width.get() {
            w if w > 0. => w,
            _ => 376.,
        };
        let list = self.agent_commands.as_deref().unwrap_or_default();
        let failure = self
            .agent_commands
            .is_none()
            .then(|| self.start_error.clone())
            .flatten();
        let loading = menu.loading_since.is_some() || failure.is_some();
        let selected = menu.selected;
        let rows: Vec<AnyElement> = self
            .slash_rows()
            .into_iter()
            .enumerate()
            .filter_map(|(row, ix)| Some((row, list.get(ix)?)))
            .map(|(row, command)| {
                div()
                    .id(("slash-command", row))
                    .debug_selector(move || format!("slash-row-{row}"))
                    .h(px(28.))
                    .flex_none()
                    .px(px(8.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_pointer()
                    .when(row == selected, |this| this.bg(t.selection))
                    .child(
                        div()
                            .flex_none()
                            .font_family(t.mono_font.clone())
                            .child(format!("/{}", command.name)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t.text_2)
                            .child(command.description.clone()),
                    )
                    .when_some(command.hint.clone(), |this, hint| {
                        this.child(
                            div()
                                .flex_none()
                                .max_w(px(width * 0.35))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(t.mono_font.clone())
                                .text_size(px(11.))
                                .text_color(t.text_3)
                                .child(hint),
                        )
                    })
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(menu) = &mut this.slash
                            && menu.selected != row
                        {
                            menu.selected = row;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.slash_choose(row, window, cx);
                    }))
                    .into_any_element()
            })
            .collect();
        let footer = div()
            .flex_none()
            .px(px(12.))
            .py(px(6.))
            .border_t_1()
            .border_color(t.border)
            .flex()
            .gap(px(12.))
            .text_size(px(11.))
            .text_color(t.text_3)
            .child("\u{2191}\u{2193} to choose")
            .child("\u{21a9} to insert")
            .child("esc to close");
        let body = if loading {
            div()
                .p(px(4.))
                .child(
                    div()
                        .min_h(px(28.))
                        .px(px(8.))
                        .py(px(4.))
                        .flex()
                        .items_center()
                        .text_color(t.text_3)
                        .child(failure.unwrap_or_else(|| "Loading commands\u{2026}".into())),
                )
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("slash-list")
                        .debug_selector(|| "slash-list".into())
                        .size_full()
                        .p(px(4.))
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .track_scroll(&self.slash_scroll)
                        .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                        .children(rows),
                )
                .child(super::picker::scrollbar(
                    self.slash_scroll.clone(),
                    t.text_3,
                ))
                .into_any_element()
        };
        let panel = div()
            .id("slash-menu")
            .debug_selector(|| "slash-menu".into())
            .occlude()
            .w(px(width))
            .max_h(px(288.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(8.))
            .shadow(theme::popover_shadow(t))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .child(body)
            .child(footer);
        Some(
            gpui::deferred(
                gpui::anchored()
                    .anchor(gpui::Anchor::BottomLeft)
                    .child(panel),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }

    fn render_composer(
        &self,
        window: &mut Window,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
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
        let quote = self.render_quote_chip(t, cx);
        let command_hint = self
            .slash_hint(cx)
            .map(|(name, hint)| command_hint_chip(&name, hint, t));
        let (glyph, color) = self
            .agent
            .as_deref()
            .map(|a| {
                let b = badge_for(a);
                (b.glyph, b.color)
            })
            .unwrap_or(("+", t.text_3));
        let agent_name = match &self.agent {
            Some(_) => self.agent_display_name(cx),
            None => "Choose an agent".into(),
        };
        let model_name = self.models.as_ref().map(|m| m.current_name().to_string());
        // With little room the model name shortens first, then the agent name.
        let model_text = div()
            .min_w_0()
            .flex_shrink(1000.)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_color(t.text_2)
            .children(model_name);
        let agent_button = div()
            .id("agent-button")
            .h(px(24.))
            .min_w_0()
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(if self.picker.is_some() {
                t.accent
            } else {
                t.border
            })
            .text_size(px(12.5))
            .line_height(px(18.))
            .cursor_pointer()
            .hover(|s| s.bg(t.fill))
            .child(agent_tile(glyph, color, 14.))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(t.text)
                    .child(agent_name),
            )
            .child(model_text)
            .child(
                svg()
                    .path(crate::assets::CHEVRON_DOWN)
                    .size(px(10.))
                    .flex_none()
                    .text_color(t.text_2),
            )
            .on_click(cx.listener(|this, _, window, cx| this.toggle_picker(window, cx)));
        // Send and Stop share one size and shape; both are icons only. During a turn Stop stays
        // at the end and Send, when there is something to send, sits before it.
        let ready = self.has_message(cx);
        let stop_button = div()
            .id("stop")
            .debug_selector(|| "stop-button".into())
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(t.fill_strong)
            .cursor_pointer()
            .aria_label("Stop")
            .tooltip(|window, cx| gpui_component::tooltip::Tooltip::new("Stop").build(window, cx))
            .child(div().size(px(9.)).rounded(px(1.5)).bg(t.text))
            .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx)));
        // Greyed out, and not clickable, while there is nothing to send.
        let send_button = div()
            .id("send")
            .debug_selector(|| "send-button".into())
            .size(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(if ready { t.accent } else { t.fill_strong })
            .when(ready, |this| this.cursor_pointer())
            .aria_label("Send")
            .child(
                gpui::svg()
                    .path(crate::assets::SEND)
                    .size(px(14.))
                    .text_color(if ready { gpui::white() } else { t.text_3 }),
            )
            .when(ready, |this| {
                this.on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
            });
        let action = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(!self.running || ready, |this| this.child(send_button))
            .when(self.running, |this| this.child(stop_button));
        let attach_button = div()
            .id("attach")
            .debug_selector(|| "attach-button".into())
            .size(px(24.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(t.fill))
            .aria_label("Attach files")
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new("Attach files").build(window, cx)
            })
            .child(
                gpui::svg()
                    .path(crate::assets::PAPERCLIP)
                    .size(px(15.))
                    .text_color(t.text_2),
            )
            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)));
        let no_images = (self.agent_takes_images(cx) == Some(false))
            .then(|| format!("{} can't take images", self.agent_display_name(cx)));
        let chips: Vec<AnyElement> = self
            .attachments
            .iter()
            .enumerate()
            .map(|(ix, attachment)| {
                let warning = attachment.image.as_ref().and(no_images.clone());
                attachment_chip(attachment, warning, t)
                    .child(
                        div()
                            .id(("remove-attachment", ix))
                            .cursor_pointer()
                            .text_size(px(10.))
                            .aria_label("Remove")
                            .child("✕")
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.remove_attachment(ix, cx)),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let panel = cx.entity().downgrade();
        let queue = self.render_queue(t, cx);
        div()
            .relative()
            .flex_none()
            // One surface with the transcript: no line, no fill of its own and no
            // space above the box, only the side and bottom inset.
            .px(px(12.))
            .pb(px(12.))
            .when_some(queue, |this, queue| this.child(queue))
            .child(
                div()
                    .relative()
                    .child(self.composer_measure(cx))
                    .child(
                        div()
                            .debug_selector(|| "composer-box".into())
                            // Clicking or typing in the composer starts the agent in the background,
                            // so its models and commands are there when the person needs them.
                            // Focus alone does not: a tab switch focuses the composer.
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    // After a failed start only "Try again" or `/` retries,
                                    // so a click or key does not wipe the reason.
                                    if this.start_error.is_none() {
                                        this.start_in_background(cx)
                                    }
                                }),
                            )
                            .on_key_down(cx.listener(|this, _: &gpui::KeyDownEvent, _, cx| {
                                if this.start_error.is_none() {
                                    this.start_in_background(cx)
                                }
                            }))
                            // While the `/` menu is open its keys come before the input's own
                            // actions: Enter and Tab choose, Up and Down move.
                            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                                // Shift+Enter stays the input's newline.
                                if !action.shift && this.slash_choose_selected(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                                if this.slash_choose_selected(window, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                                if this.slash_move(false, cx) {
                                    cx.stop_propagation();
                                }
                            }))
                            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                                if this.slash_move(true, cx) {
                                    cx.stop_propagation();
                                }
                            }))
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
                            // The chat always refers to the tab's file, so only a selection gets a chip.
                            .when(
                                selection.is_some()
                                    || quote.is_some()
                                    || command_hint.is_some()
                                    || !chips.is_empty(),
                                |this| {
                                    this.child(
                                        div()
                                            .min_w_0()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(6.))
                                            .when_some(selection, |this, chip| this.child(chip))
                                            .children(command_hint)
                                            .children(quote)
                                            .children(chips),
                                    )
                                },
                            )
                            .child(
                                div().child(
                                    // The same size as the messages: the input sets its own text
                                    // size, so it is set on the input itself.
                                    Textarea::new(&self.composer)
                                        .text_size(t.chat_size)
                                        .line_height(t.chat_line_height)
                                        .appearance(false)
                                        .bordered(false)
                                        .on_paste(move |item, _, cx| {
                                            panel
                                                .update(cx, |panel, cx| panel.paste(item, cx))
                                                .unwrap_or(false)
                                        }),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(attach_button)
                                    .child(div().min_w_0().flex_shrink(1.).child(agent_button))
                                    .child(div().ml_auto().flex_none().child(action)),
                            ),
                    )
                    // The agent menu opens above the composer, from its top left corner.
                    .when(self.picker.is_some(), |this| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(-6.))
                                .left_0()
                                .size_0()
                                .child(self.render_picker(window, cx)),
                        )
                    })
                    // The `/` menu opens the same way.
                    .children(
                        self.render_slash(t, cx).map(|menu| {
                            div().absolute().top(px(-6.)).left_0().size_0().child(menu)
                        }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        self.drop_stale_selection_ask(window, cx);
        // The caret moved with the arrow keys or the mouse: the open rule reads the text before it.
        self.sync_slash(cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut ix = 0;
        while ix < self.items.len() {
            if matches!(self.items[ix], ChatItem::Tool { .. }) {
                let end = group_end(&self.items, ix);
                rows.push(self.render_tool_group(ix, end, &t, cx));
                // Thoughts and plan updates between the calls show after the group.
                for (n, item) in self.items[ix..end].iter().enumerate() {
                    if !matches!(item, ChatItem::Tool { .. }) {
                        rows.push(self.render_item(ix + n, item, &t, cx));
                    }
                }
                ix = end;
            } else {
                rows.push(self.render_item(ix, &self.items[ix], &t, cx));
                ix += 1;
            }
        }
        if self.working_dots_visible() {
            rows.push(
                div()
                    .h(px(19.))
                    .flex()
                    .items_center()
                    .child(working_dots("working", t.text_3))
                    .into_any_element(),
            );
        }
        let setup = self.needs_agent_setup(cx);
        let transcript = if rows.is_empty() && setup {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .child(self.render_agent_setup(&t, cx))
                .into_any_element()
        } else if rows.is_empty() {
            self.render_empty(&t, cx)
        } else {
            if setup {
                rows.push(self.render_agent_setup(&t, cx));
            }
            let wheel_up = |this: &mut Self, event: &gpui::ScrollEvent, window: &mut Window| {
                let line = window.line_height();
                if event.delta.pixel_delta(line).y > px(0.) && this.scroll.max_offset().y > px(0.) {
                    this.follow = false;
                }
            };
            // Back at the end by hand: follow again. Render runs after every wheel step.
            if !self.follow && self.at_end() {
                self.follow = true;
            }
            let hover = jump_to_end_hover_bg(&t);
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("transcript")
                        .debug_selector(|| "chat-transcript".into())
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .on_scroll(
                            cx.listener(move |this, event, window, _| {
                                wheel_up(this, event, window)
                            }),
                        )
                        // The button shows once the mouse goes up with text selected.
                        .on_mouse_up(
                            gpui::MouseButton::Left,
                            cx.listener(|this, e: &gpui::MouseUpEvent, window, cx| {
                                this.selection_released(e.position, window, cx)
                            }),
                        )
                        .on_mouse_up_out(
                            gpui::MouseButton::Left,
                            cx.listener(|this, e: &gpui::MouseUpEvent, window, cx| {
                                this.selection_released(e.position, window, cx)
                            }),
                        )
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .gap(px(12.))
                                .px(px(16.))
                                .py(px(14.))
                                .children(rows)
                                .children(self.render_selection_ask(&t, cx)),
                        ),
                )
                .when(!self.follow, |this| {
                    this.child(
                        div()
                            .absolute()
                            .bottom(px(8.))
                            .left_0()
                            .right_0()
                            .flex()
                            .justify_center()
                            .child(
                                div()
                                    .id("chat-jump-to-end")
                                    .debug_selector(|| "chat-jump-to-end".into())
                                    .h(px(26.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(t.border_strong)
                                    .bg(t.bg_elevated)
                                    .text_size(px(13.))
                                    .text_color(t.text)
                                    .hover(move |s| s.bg(hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| this.jump_to_end(cx)))
                                    .child("\u{2193} Jump to end"),
                            ),
                    )
                })
                .into_any_element()
        };
        // Without an agent there is nothing to send to: the composer is hidden, and keeps its text.
        let composer = (!setup).then(|| self.render_composer(window, &t, cx));
        let drop_tint = t.selection;
        div()
            .key_context("ChatPanel")
            .on_action(cx.listener(|this, _: &super::StopTurn, window, cx| {
                // Esc reaches this action before the picker's own key handler: it clears
                // the picker's filter, then closes it.
                if this.picker.is_some() {
                    this.picker_escape(window, cx);
                } else if this.slash.is_some() {
                    // The text stays, and so does a running turn.
                    this.close_slash(cx);
                } else if this.running {
                    this.stop(window, cx);
                } else {
                    cx.propagate();
                }
            }))
            // Files dropped on the chat become attachments; the window's own drop
            // target, which opens files in tabs, does not see them.
            .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.bg(drop_tint))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.attach_paths(paths.paths().to_vec(), cx);
            }))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(t.bg_editor)
            .text_size(t.chat_size)
            .text_color(t.text)
            .child(transcript)
            .children(composer)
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

/// The line above the input after a command with an input hint was chosen: `/name`, then
/// what the agent expects after it.
fn command_hint_chip(name: &str, hint: String, t: &Tokens) -> gpui::Div {
    div()
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .bg(t.fill)
        .border_1()
        .border_color(t.border)
        .text_size(px(12.))
        .child(
            div()
                .font_family(t.mono_font.clone())
                .text_color(t.text)
                .child(format!("/{name}")),
        )
        .child(div().text_color(t.text_3).child(hint))
}

/// A composer chip for an attachment: a thumbnail for an image, then its
/// name; with `warning`, the chip says why the image cannot go as one.
fn attachment_chip(attachment: &Attachment, warning: Option<String>, t: &Tokens) -> gpui::Div {
    let color = if warning.is_some() { t.warn } else { t.text_2 };
    div()
        .h(px(22.))
        .px(px(6.))
        .flex()
        .items_center()
        .gap(px(5.))
        .rounded(px(4.))
        .bg(t.fill)
        .when(warning.is_some(), |this| {
            this.border_1().border_color(t.warn.opacity(0.6))
        })
        .text_size(px(12.))
        .text_color(color)
        .max_w_full()
        .min_w_0()
        .overflow_hidden()
        .when(attachment.image.is_some(), |this| {
            this.child(
                gpui::img(attachment.path.clone())
                    .size(px(16.))
                    .flex_none()
                    .rounded(px(2.))
                    .object_fit(gpui::ObjectFit::Cover),
            )
        })
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(attachment.name.clone()),
        )
        .when_some(warning, |this, warning| {
            this.child(div().flex_none().child(format!("· {warning}")))
        })
}

/// The attachments in a sent message: images as thumbnails, other files as chips.
fn sent_attachments(ix: usize, attachments: &[Attachment], t: &Tokens) -> AnyElement {
    div()
        .id(("sent-attachments", ix))
        .flex()
        .flex_wrap()
        .gap(px(6.))
        .children(attachments.iter().map(|a| {
            match &a.image {
                Some(_) => gpui::img(a.path.clone())
                    .with_fallback({
                        // The image is gone from disk: show its name instead.
                        let (name, color, bg) = (a.name.clone(), t.text_2, t.bg_editor);
                        move || {
                            div()
                                .h(px(22.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .bg(bg)
                                .text_size(px(12.))
                                .text_color(color)
                                .child(name.clone())
                                .into_any_element()
                        }
                    })
                    .max_w(px(180.))
                    .max_h(px(120.))
                    .rounded(px(6.))
                    .object_fit(gpui::ObjectFit::Contain)
                    .into_any_element(),
                None => attachment_chip(a, None, t)
                    .bg(t.bg_editor)
                    .into_any_element(),
            }
        }))
        .into_any_element()
}

fn status_text(text: &'static str, color: gpui::Hsla) -> AnyElement {
    div()
        .text_size(px(12.))
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// GPUI's hover style replaces the background, and `fill` is a translucent tint,
/// so draw the tint over the solid background to keep the button opaque.
fn jump_to_end_hover_bg(t: &Tokens) -> gpui::Hsla {
    t.bg_elevated.blend(t.fill)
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
    fn jump_to_end_hover_is_opaque_and_differs_from_rest() {
        for t in [Tokens::light(), Tokens::dark()] {
            let c = jump_to_end_hover_bg(&t);
            assert!((gpui::Rgba::from(c).a - 1.0).abs() < 1e-6);
            assert_ne!(c, t.bg_elevated);
        }
    }

    #[test]
    fn tool_titles_drop_the_mcp_prefix() {
        assert_eq!(tool_title("mcp__margin__insert_text"), "Insert text");
        assert_eq!(tool_title("Read notes.md"), "Read notes.md");
        assert_eq!(tool_title("mcp__other__do_it"), "Other do it");
    }
}
