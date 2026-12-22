//! The agent picker (screen 03): installed agents with their models, "Add
//! an ACP agent", and "Make this the default for files I open next".

use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    prelude::FluentBuilder, px,
};
use margin_agent::registry::DetectedAgent;

use super::actor::Command;
use super::history::{agent_tile, kbd};
use super::view::primary_button;
use super::{ChatPanel, PickerState};
use crate::agents::{AgentHub, badge_for, display_path};
use crate::theme::{self, Tokens};

impl ChatPanel {
    fn installed_agents(&self, cx: &gpui::App) -> Vec<DetectedAgent> {
        AgentHub::global(cx)
            .map(|h| h.installed().cloned().collect())
            .unwrap_or_default()
    }

    pub fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.close_picker(window, cx);
            return;
        }
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().refresh();
        }
        let installed = self.installed_agents(cx);
        let highlighted = self
            .agent
            .as_deref()
            .and_then(|a| installed.iter().position(|d| d.spec.id == a))
            .unwrap_or(0);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.picker = Some(PickerState {
            highlighted,
            make_default: false,
            model: None,
            focus,
        });
        cx.notify();
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    fn highlight(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.highlighted = ix;
            picker.model = None;
        }
        cx.notify();
    }

    pub fn set_picker_model(&mut self, model: String, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.model = Some(model);
        }
        cx.notify();
    }

    pub fn set_picker_default(&mut self, make_default: bool, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.make_default = make_default;
        }
        cx.notify();
    }

    /// Highlights the agent with registry id `agent`, for tests and keys.
    pub fn pick_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        let installed = self.installed_agents(cx);
        if let Some(ix) = installed.iter().position(|d| d.spec.id == agent) {
            self.highlight(ix, cx);
        }
    }

    /// "Use <agent>": hands the chat to the highlighted agent and model.
    pub fn apply_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        let installed = self.installed_agents(cx);
        let Some(chosen) = installed.get(picker.highlighted) else {
            self.close_picker(window, cx);
            return;
        };
        let agent = chosen.spec.id.clone();
        if self.agent.as_deref() != Some(agent.as_str()) {
            if self.running {
                self.close_picker(window, cx);
                return;
            }
            // The line marks a switch mid-chat; a chat with no message yet keeps its
            // empty state.
            let mark = self
                .items
                .iter()
                .any(|i| matches!(i, super::ChatItem::User { .. }));
            if let Some(commands) = &self.commands {
                let _ = commands.send(Command::SwitchAgent {
                    agent: agent.clone(),
                    name: chosen.spec.name.clone(),
                    mark,
                });
            }
            if mark {
                self.items.push(super::ChatItem::Switched {
                    text: super::switched_text(&chosen.spec.name),
                });
            }
            self.agent = Some(agent.clone());
            self.canceller = None;
            self.models = AgentHub::global(cx).and_then(|h| h.models_for(&agent).cloned());
        }
        if let Some(model) = picker.model {
            if let Some(models) = &mut self.models {
                models.current = model.clone();
            }
            if let Some(commands) = &self.commands {
                let _ = commands.send(Command::SetModel(model));
            }
        }
        // An image chip already in the composer learns whether the new agent takes it.
        self.learn_image_support(cx);
        if picker.make_default && cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().set_default_agent(&agent);
        }
        self.close_picker(window, cx);
    }

    fn on_picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.installed_agents(cx).len();
        let Some(current) = self.picker.as_ref().map(|p| p.highlighted) else {
            return;
        };
        match event.keystroke.key.as_str() {
            "up" if current > 0 => self.highlight(current - 1, cx),
            "down" if current + 1 < count => self.highlight(current + 1, cx),
            "enter" => self.apply_picker(window, cx),
            "escape" => self.close_picker(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_picker(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.picker else {
            return div().into_any_element();
        };
        let t = theme::tokens(cx).clone();
        let installed = self.installed_agents(cx);
        let highlighted = installed.get(picker.highlighted);
        let hub = AgentHub::global(cx);
        let rows: Vec<AnyElement> = installed
            .iter()
            .enumerate()
            .map(|(ix, agent)| {
                let is_current = self.agent.as_deref() == Some(agent.spec.id.as_str());
                let models = hub
                    .and_then(|h| h.models_for(&agent.spec.id))
                    .map(|m| m.options.len());
                agent_row(ix, agent, ix == picker.highlighted, is_current, models, &t)
                    .on_click(cx.listener(move |this, _, _, cx| this.highlight(ix, cx)))
                    .into_any_element()
            })
            .collect();
        let models = highlighted.and_then(|a| {
            if self.agent.as_deref() == Some(a.spec.id.as_str()) {
                self.models.clone()
            } else {
                hub.and_then(|h| h.models_for(&a.spec.id).cloned())
            }
        });
        let chosen_model = picker
            .model
            .clone()
            .or_else(|| models.as_ref().map(|m| m.current.clone()));
        let model_rows: Vec<AnyElement> =
            match &models {
                Some(models) => models
                    .options
                    .iter()
                    .enumerate()
                    .map(|(ix, option)| {
                        let id = option.id.clone();
                        let selected = chosen_model.as_deref() == Some(option.id.as_str());
                        div()
                            .id(("model", ix))
                            .flex()
                            .gap(px(10.))
                            .py(px(6.))
                            .cursor_pointer()
                            .child(radio(selected, &t))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(option.name.clone())
                                    .when_some(option.description.clone(), |this, d| {
                                        this.child(
                                            div().text_size(px(11.5)).text_color(t.text_2).child(d),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_picker_model(id.clone(), cx)
                            }))
                            .into_any_element()
                    })
                    .collect(),
                None => vec![
                    div()
                        .py(px(6.))
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(t.text_2)
                        .child(format!(
                            "{} lists its models when its first session starts.",
                            highlighted.map_or("The agent", |a| a.spec.name.as_str())
                        ))
                        .into_any_element(),
                ],
            };
        let make_default = picker.make_default;
        let use_label = format!(
            "Use {}",
            highlighted.map_or("agent", |a| a.spec.name.as_str())
        );
        let panel = div()
            .id("agent-picker")
            .track_focus(&picker.focus)
            .occlude()
            .w(px(660.))
            .flex()
            .flex_col()
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(8.))
            .shadow(theme::popover_shadow(&t))
            .text_size(px(13.))
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_picker_key(event, window, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_picker(window, cx)))
            .child(
                div()
                    .h(px(40.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(t.border)
                    .child(format!("Agent for {}", self.file_name)),
            )
            .child(
                div()
                    .flex()
                    .child(
                        div()
                            .w(px(360.))
                            .p(px(6.))
                            .border_r_1()
                            .border_color(t.border)
                            .flex()
                            .flex_col()
                            .child(section_label("Installed ACP agents", &t))
                            .when(rows.is_empty(), |this| {
                                this.child(
                                    div()
                                        .px(px(12.))
                                        .py(px(8.))
                                        .text_color(t.text_2)
                                        .child("No ACP agent found on this Mac."),
                                )
                            })
                            .children(rows)
                            .child(section_label("Other", &t))
                            .child(
                                div()
                                    .id("add-agent")
                                    .px(px(8.))
                                    .py(px(6.))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.fill))
                                    .child(agent_tile("+", gpui::rgb(0x6e7781).into(), 22.))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .child("Add an ACP agent")
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .text_color(t.text_2)
                                                    .child("Any command that speaks ACP on stdio"),
                                            ),
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.open_agents_config(cx)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .p(px(14.))
                            .pt(px(6.))
                            .flex()
                            .flex_col()
                            .child(section_label("Model", &t).mx(px(-8.)))
                            .children(model_rows)
                            .child(
                                div()
                                    .id("make-default")
                                    .mt(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .cursor_pointer()
                                    .child(checkbox(make_default, &t))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child("Make this the default for files I open next"),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_picker_default(!make_default, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .mt(px(14.))
                                    .text_size(px(11.5))
                                    .line_height(px(16.))
                                    .text_color(t.text_2)
                                    .w_full()
                                    .child("This file has one chat and one agent. Changing the agent here hands the same chat, with its messages, the file and the selection, to the new agent."),
                            ),
                    ),
            )
            .child(
                div()
                    .h(px(40.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .border_t_1()
                    .border_color(t.border)
                    .bg(t.bg_panel)
                    .rounded_b(px(8.))
                    .text_size(px(12.))
                    .text_color(t.text_2)
                    .child(kbd("↑↓", &t))
                    .child("Agent")
                    .child(div().ml_auto().child(kbd("esc", &t)))
                    .child(
                        div()
                            .id("close-picker")
                            .cursor_pointer()
                            .child("Close")
                            .on_click(cx.listener(|this, _, window, cx| this.close_picker(window, cx))),
                    )
                    .child(
                        primary_button("use-agent", use_label, &t)
                            .ml(px(8.))
                            .child(
                                div()
                                    .px(px(3.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(gpui::white().opacity(0.6))
                                    .text_size(px(10.))
                                    .child("↵"),
                            )
                            .on_click(cx.listener(|this, _, window, cx| this.apply_picker(window, cx))),
                    ),
            );
        let _ = window;
        deferred(anchored().anchor(Anchor::BottomRight).child(panel))
            .with_priority(1)
            .into_any_element()
    }
}

fn agent_row(
    ix: usize,
    agent: &DetectedAgent,
    highlighted: bool,
    is_current: bool,
    models: Option<usize>,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    let badge = badge_for(&agent.spec.id);
    let command = agent
        .launch
        .as_ref()
        .map(|l| {
            let program = l
                .program
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| display_path(&l.program));
            std::iter::once(program)
                .chain(l.args.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    div()
        .id(("agent", ix))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .when(highlighted, |this| this.bg(t.selection))
        .when(!highlighted, |this| this.hover(|s| s.bg(t.fill)))
        .child(agent_tile(badge.glyph, badge.color, 22.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(agent.spec.name.clone())
                .child(
                    div()
                        .font_family(t.mono_font.clone())
                        .text_size(px(11.))
                        .text_color(t.text_2)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(command),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_end()
                .text_size(px(11.5))
                .text_color(t.text_2)
                .when(is_current, |this| {
                    this.child(div().text_color(t.accent_text).child("This file"))
                })
                .when_some(models, |this, n| {
                    this.child(format!("{n} {}", if n == 1 { "model" } else { "models" }))
                }),
        )
}

fn section_label(text: &'static str, t: &Tokens) -> gpui::Div {
    div()
        .px(px(8.))
        .pt(px(8.))
        .pb(px(4.))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_2)
        .child(text)
}

fn radio(selected: bool, t: &Tokens) -> impl IntoElement {
    div()
        .mt(px(2.))
        .size(px(14.))
        .flex_none()
        .rounded_full()
        .border_1()
        .border_color(if selected { t.accent } else { t.border_strong })
        .flex()
        .items_center()
        .justify_center()
        .when(selected, |this| {
            this.child(div().size(px(6.)).rounded_full().bg(t.accent))
        })
}

fn checkbox(checked: bool, t: &Tokens) -> impl IntoElement {
    div()
        .size(px(14.))
        .flex_none()
        .rounded(px(3.))
        .border_1()
        .border_color(if checked { t.accent } else { t.border_strong })
        .when(checked, |this| this.bg(t.accent))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.))
        .text_color(gpui::white())
        .when(checked, |this| this.child("✓"))
}
