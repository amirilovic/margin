//! The agent menu under the composer: the installed agents with a check on this chat's one, the
//! current agent's models with a check on the current model, and "Agent settings…". Defaults
//! and adding agents live in Settings.
//!
//! A long model list scrolls after [`VISIBLE_ROWS`] rows and gets a filter field; typing
//! narrows it. Arrows move through agents and models, Return picks, Esc closes.

use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, ScrollHandle, StatefulInteractiveElement, Styled, Window, anchored, deferred,
    div, prelude::FluentBuilder, px,
};

use super::actor::Command;
use super::history::agent_tile;
use super::{ChatPanel, PickerState};
use crate::agents::{AgentHub, badge_for};
use crate::theme::{self, Tokens};

/// Rows a section shows before it scrolls.
pub const VISIBLE_ROWS: usize = 8;
const ROW: f32 = 26.;

/// One row of the menu.
#[derive(Clone, Debug, PartialEq)]
pub enum PickerItem {
    Agent { id: String, name: String },
    Model { id: String, name: String },
    Settings,
}

impl ChatPanel {
    /// The agents the menu lists: installed and not hidden in Settings.
    fn menu_agents(&self, cx: &gpui::App) -> Vec<(String, String)> {
        let settings = crate::settings::get(cx);
        AgentHub::global(cx)
            .map(|h| {
                h.available(&settings)
                    .map(|a| (a.spec.id.clone(), a.spec.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Whether the current agent has enough models for a filter field.
    fn model_filter_shown(&self) -> bool {
        self.models
            .as_ref()
            .is_some_and(|m| m.options.len() > VISIBLE_ROWS)
    }

    /// Every row, in order, with the filter applied to the models.
    pub fn picker_items(&self, cx: &gpui::App) -> Vec<PickerItem> {
        let filter = self
            .picker
            .as_ref()
            .map(|p| p.filter.to_lowercase())
            .unwrap_or_default();
        let mut items: Vec<PickerItem> = self
            .menu_agents(cx)
            .into_iter()
            .map(|(id, name)| PickerItem::Agent { id, name })
            .collect();
        if let Some(models) = &self.models {
            items.extend(
                models
                    .options
                    .iter()
                    .filter(|o| {
                        filter.is_empty()
                            || o.name.to_lowercase().contains(&filter)
                            || o.id.to_lowercase().contains(&filter)
                    })
                    .map(|o| PickerItem::Model {
                        id: o.id.clone(),
                        name: o.name.clone(),
                    }),
            );
        }
        items.push(PickerItem::Settings);
        items
    }

    pub fn toggle_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            self.close_picker(window, cx);
            return;
        }
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().refresh();
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.picker = Some(PickerState {
            highlighted: None,
            filter: String::new(),
            focus,
            agents_scroll: ScrollHandle::new(),
            models_scroll: ScrollHandle::new(),
        });
        // Start on this chat's agent.
        let current = self.agent.clone();
        let items = self.picker_items(cx);
        let start = items
            .iter()
            .position(|i| matches!(i, PickerItem::Agent { id, .. } if Some(id) == current.as_ref()))
            .unwrap_or(0);
        self.highlight(start, cx);
        cx.notify();
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    /// Highlights row `ix` and scrolls it into view.
    fn highlight(&mut self, ix: usize, cx: &mut Context<Self>) {
        let items = self.picker_items(cx);
        let agents = items
            .iter()
            .filter(|i| matches!(i, PickerItem::Agent { .. }))
            .count();
        if let Some(picker) = &mut self.picker {
            let ix = ix.min(items.len().saturating_sub(1));
            picker.highlighted = items.get(ix).cloned();
            match items.get(ix) {
                Some(PickerItem::Agent { .. }) => picker.agents_scroll.scroll_to_item(ix),
                Some(PickerItem::Model { .. }) => picker.models_scroll.scroll_to_item(ix - agents),
                _ => {}
            }
        }
        cx.notify();
    }

    /// Where the highlighted row is now, if it is still in the menu.
    fn highlighted_index(&self, items: &[PickerItem]) -> Option<usize> {
        let current = self.picker.as_ref()?.highlighted.as_ref()?;
        items.iter().position(|i| i == current)
    }

    /// Highlights the agent with registry id `agent`, for tests and keys.
    pub fn pick_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        let items = self.picker_items(cx);
        if let Some(ix) = items
            .iter()
            .position(|i| matches!(i, PickerItem::Agent { id, .. } if id == agent))
        {
            self.highlight(ix, cx);
        }
    }

    /// Types into the model filter, for tests and keys.
    pub fn set_picker_filter(&mut self, filter: &str, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        picker.filter = filter.to_string();
        let items = self.picker_items(cx);
        let first_model = items
            .iter()
            .position(|i| matches!(i, PickerItem::Model { .. }));
        match first_model {
            Some(ix) => self.highlight(ix, cx),
            // Nothing matches: nothing is highlighted, and Return does nothing.
            None => {
                if let Some(picker) = &mut self.picker {
                    picker.highlighted = None;
                }
                cx.notify();
            }
        }
    }

    /// Picks the highlighted row.
    pub fn apply_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.picker_items(cx);
        let Some(ix) = self.highlighted_index(&items) else {
            return;
        };
        let item = items.get(ix).cloned();
        self.choose(item, window, cx);
    }

    fn choose(&mut self, item: Option<PickerItem>, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            Some(PickerItem::Agent { id, name }) => self.switch_agent(id, name, cx),
            Some(PickerItem::Model { id, .. }) => self.choose_model(id),
            Some(PickerItem::Settings) => {
                self.close_picker(window, cx);
                window.dispatch_action(Box::new(crate::menus::OpenAgentSettings), cx);
                return;
            }
            None => {}
        }
        self.close_picker(window, cx);
    }

    /// Hands the chat to `agent`, as the menu does. A running turn keeps its agent.
    fn switch_agent(&mut self, agent: String, name: String, cx: &mut Context<Self>) {
        if self.agent.as_deref() == Some(agent.as_str()) || self.running {
            return;
        }
        // The line marks a switch mid-chat; a chat with no message yet keeps its empty state.
        let mark = self
            .items
            .iter()
            .any(|i| matches!(i, super::ChatItem::User { .. }));
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::SwitchAgent {
                agent: agent.clone(),
                name: name.clone(),
                mark,
            });
        }
        if mark {
            self.items.push(super::ChatItem::Switched {
                text: super::switched_text(&name),
            });
        }
        self.models = AgentHub::global(cx).and_then(|h| h.models_for(&agent).cloned());
        self.agent = Some(agent);
        self.canceller = None;
        // An image chip already in the composer learns whether the new agent takes it.
        self.learn_image_support(cx);
    }

    fn choose_model(&mut self, model: String) {
        let Some(models) = &mut self.models else {
            return;
        };
        if models.current == model {
            return;
        }
        models.current = model.clone();
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::SetModel(model));
        }
    }

    fn on_picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.picker_items(cx);
        let count = items.len();
        let current = self.highlighted_index(&items);
        let Some(filter) = self.picker.as_ref().map(|p| p.filter.clone()) else {
            return;
        };
        let keystroke = &event.keystroke;
        let plain = !keystroke.modifiers.platform
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt;
        match keystroke.key.as_str() {
            "up" => match current {
                Some(c) if c > 0 => self.highlight(c - 1, cx),
                None if count > 0 => self.highlight(count - 1, cx),
                _ => {}
            },
            "down" => match current {
                Some(c) if c + 1 < count => self.highlight(c + 1, cx),
                None if count > 0 => self.highlight(0, cx),
                _ => {}
            },
            "enter" => self.apply_picker(window, cx),
            "escape" => self.close_picker(window, cx),
            "backspace" if self.model_filter_shown() && !filter.is_empty() => {
                let mut filter = filter;
                filter.pop();
                self.set_picker_filter(&filter, cx);
            }
            _ => match keystroke.key_char.as_deref() {
                Some(text) if plain && self.model_filter_shown() && !text.is_empty() => {
                    self.set_picker_filter(&format!("{filter}{text}"), cx);
                }
                _ => return,
            },
        }
        cx.stop_propagation();
    }

    pub(super) fn render_picker(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(picker) = &self.picker else {
            return div().into_any_element();
        };
        let t = theme::tokens(cx).clone();
        let items = self.picker_items(cx);
        let current_model = self.models.as_ref().map(|m| m.current.clone());
        let mut agent_rows = Vec::new();
        let mut model_rows = Vec::new();
        for (ix, item) in items.iter().enumerate() {
            let highlighted = picker.highlighted.as_ref() == Some(item);
            let chosen = item.clone();
            let hovered = item.clone();
            let row =
                match item {
                    PickerItem::Agent { id, name } => {
                        let badge = badge_for(id);
                        let checked = self.agent.as_deref() == Some(id.as_str());
                        menu_row(("picker-agent", ix), checked, highlighted, &t)
                            .child(agent_tile(badge.glyph, badge.color, 16.))
                            .child(name.clone())
                    }
                    PickerItem::Model { id, name } => {
                        let checked = current_model.as_deref() == Some(id.as_str());
                        menu_row(("picker-model", ix), checked, highlighted, &t).child(name.clone())
                    }
                    PickerItem::Settings => continue,
                }
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = &mut this.picker
                        && p.highlighted.as_ref() != Some(&hovered)
                    {
                        p.highlighted = Some(hovered.clone());
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose(Some(chosen.clone()), window, cx)
                }))
                .into_any_element();
            match item {
                PickerItem::Agent { .. } => agent_rows.push(row),
                _ => model_rows.push(row),
            }
        }
        let agent_name = self
            .agent
            .as_deref()
            .and_then(|a| AgentHub::global(cx).map(|h| h.agent_name(a)))
            .unwrap_or_else(|| "Agent".into());
        let model_count = self.models.as_ref().map_or(0, |m| m.options.len());
        let max_list = px(ROW * VISIBLE_ROWS as f32);
        let panel = div()
            .id("agent-picker")
            .track_focus(&picker.focus)
            .occlude()
            .w(px(280.))
            .p(px(5.))
            .flex()
            .flex_col()
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(8.))
            .shadow(theme::popover_shadow(&t))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.on_picker_key(event, window, cx)
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.close_picker(window, cx)))
            .child(section_label("Agent".into(), None, &t))
            .when(agent_rows.is_empty(), |this| {
                this.child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .text_color(t.text_2)
                        .child("No ACP agent found on this Mac."),
                )
            })
            .child(
                div()
                    .id("picker-agents")
                    .max_h(max_list)
                    .overflow_y_scroll()
                    .track_scroll(&picker.agents_scroll)
                    .children(agent_rows),
            )
            .when(self.models.is_some(), |this| {
                this.child(separator(&t))
                    .child(section_label(
                        format!("{agent_name} model"),
                        (model_count > VISIBLE_ROWS).then(|| model_count.to_string()),
                        &t,
                    ))
                    .when(self.model_filter_shown(), |this| {
                        this.child(filter_field(&picker.filter, &t))
                    })
                    .when(model_rows.is_empty(), |this| {
                        this.child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .text_color(t.text_3)
                                .child("No model matches."),
                        )
                    })
                    .child(
                        div()
                            .id("picker-models")
                            .max_h(max_list)
                            .overflow_y_scroll()
                            .track_scroll(&picker.models_scroll)
                            .children(model_rows),
                    )
            })
            .child(separator(&t))
            .child(
                menu_row(
                    ("picker-settings", 0),
                    false,
                    picker.highlighted == Some(PickerItem::Settings),
                    &t,
                )
                .child("Agent settings…")
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(p) = &mut this.picker
                        && p.highlighted != Some(PickerItem::Settings)
                    {
                        p.highlighted = Some(PickerItem::Settings);
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.choose(Some(PickerItem::Settings), window, cx)
                })),
            );
        deferred(anchored().anchor(Anchor::BottomLeft).child(panel))
            .with_priority(1)
            .into_any_element()
    }
}

fn menu_row(
    id: (&'static str, usize),
    checked: bool,
    highlighted: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(ROW))
        .flex_none()
        .px(px(8.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .overflow_hidden()
        .whitespace_nowrap()
        .when(highlighted, |this| this.bg(t.selection))
        .child(
            div()
                .w(px(12.))
                .flex_none()
                .text_size(px(12.))
                .text_color(t.accent_text)
                .when(checked, |this| this.child("✓")),
        )
}

fn section_label(text: String, count: Option<String>, t: &Tokens) -> gpui::Div {
    div()
        .px(px(8.))
        .pt(px(6.))
        .pb(px(3.))
        .flex()
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text_2)
        .child(text)
        .when_some(count, |this, count| {
            this.child(
                div()
                    .ml_auto()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(t.text_3)
                    .child(count),
            )
        })
}

fn separator(t: &Tokens) -> gpui::Div {
    div().h(px(1.)).mx(px(4.)).my(px(5.)).bg(t.border)
}

fn filter_field(filter: &str, t: &Tokens) -> gpui::Div {
    let empty = filter.is_empty();
    div()
        .h(px(24.))
        .mx(px(4.))
        .mt(px(2.))
        .mb(px(4.))
        .px(px(7.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(5.))
        .border_1()
        .border_color(if empty { t.border_strong } else { t.accent })
        .bg(t.bg_editor)
        .text_size(px(12.))
        .child(div().text_color(t.text_3).child("⌕"))
        .child(if empty {
            div().text_color(t.text_3).child("Type to filter models")
        } else {
            div().text_color(t.text).child(filter.to_string())
        })
}
