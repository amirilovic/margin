//! The agent menu above the composer. Agents are on the left, this chat's agent's models on
//! the right with a filter field, and "Agent settings…" sits in the footer. Defaults and
//! adding agents live in Settings.
//!
//! The highlight is in one of three places: the agents, the models or the settings row. Up
//! and Down stay in one list, Left and Right switch lists while the filter is empty and move
//! the filter's cursor otherwise, typing goes to the filter, Return picks and Esc clears the
//! filter, then closes.

use gpui::{
    Anchor, AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, ScrollHandle, StatefulInteractiveElement, Styled, Window, anchored, canvas,
    deferred, div, fill, point, prelude::FluentBuilder, px, size, svg,
};

use super::actor::Command;
use super::history::agent_tile;
use super::{ChatPanel, PickerState};
use crate::agents::{AgentHub, badge_for};
use crate::assets;
use crate::theme;

const ROW: f32 = 26.;
const PANEL_HEIGHT: f32 = 288.;
const LISTS_HEIGHT: f32 = 250.;
const MODEL_LIST_HEIGHT: f32 = 206.;
const FOOTER_HEIGHT: f32 = 34.;
const AGENT_COLUMN: f32 = 144.;
/// Below this panel width the agent column shows tiles only.
const NARROW: f32 = 340.;
/// The panel's width until the composer has been measured.
const DEFAULT_WIDTH: f32 = 376.;
const WAITING_FOR_REPLY: &str = "Stop the reply to change the agent.";

/// The list the highlight is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickerColumn {
    Agents,
    Models,
    Settings,
}

/// The highlighted row.
#[derive(Clone, Debug, PartialEq)]
pub enum PickerRow {
    Agent(String),
    Model(String),
    Settings,
}

impl ChatPanel {
    /// The agents the menu lists, as (registry id, name): installed and not hidden in Settings.
    pub fn picker_agents(&self, cx: &gpui::App) -> Vec<(String, String)> {
        let settings = crate::settings::get(cx);
        AgentHub::global(cx)
            .map(|h| {
                h.available(&settings)
                    .map(|a| (a.spec.id.clone(), a.spec.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The models of this chat's agent that the filter keeps, as (id, name).
    pub fn picker_models(&self) -> Vec<(String, String)> {
        let filter = self
            .picker
            .as_ref()
            .map(|p| p.filter.to_lowercase())
            .unwrap_or_default();
        self.models
            .as_ref()
            .map(|models| {
                models
                    .options
                    .iter()
                    .filter(|o| {
                        filter.is_empty()
                            || o.name.to_lowercase().contains(&filter)
                            || o.id.to_lowercase().contains(&filter)
                    })
                    .map(|o| (o.id.clone(), o.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// What the model side says instead of a list: the agent has not started, or has no model
    /// choice. `None` when there is a list.
    pub fn picker_models_note(&self, cx: &gpui::App) -> Option<String> {
        if self.models.is_some() {
            return None;
        }
        let none = self
            .agent
            .as_deref()
            .is_some_and(|a| AgentHub::global(cx).is_some_and(|h| h.has_no_models(a)));
        Some(if none {
            "This agent has no model choice.".to_string()
        } else if let Some(reason) = &self.start_error {
            reason.clone()
        } else {
            "Loading models\u{2026}".to_string()
        })
    }

    /// Whether the model column offers "Try again": the agent's start failed.
    pub fn picker_can_retry(&self) -> bool {
        self.models.is_none() && self.start_error.is_some()
    }

    /// "Try again": starts the agent again.
    pub fn picker_retry(&mut self, cx: &mut Context<Self>) {
        self.start_error = None;
        self.start_in_background(cx);
        cx.notify();
    }

    /// The highlighted row, if there is one.
    pub fn picker_row(&self) -> Option<PickerRow> {
        let picker = self.picker.as_ref()?;
        match picker.column {
            PickerColumn::Agents => picker.agent.clone().map(PickerRow::Agent),
            PickerColumn::Models => picker.model.clone().map(PickerRow::Model),
            PickerColumn::Settings => Some(PickerRow::Settings),
        }
    }

    /// The text in the filter field.
    pub fn picker_filter(&self) -> Option<&str> {
        self.picker.as_ref().map(|p| p.filter.as_str())
    }

    /// The filter's cursor, as a character index.
    pub fn picker_cursor(&self) -> Option<usize> {
        self.picker.as_ref().map(|p| p.cursor)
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
            column: PickerColumn::Agents,
            agent: self.agent.clone(),
            model: None,
            settings_from: PickerColumn::Agents,
            filter: String::new(),
            cursor: 0,
            focus,
            agents_scroll: ScrollHandle::new(),
            models_scroll: ScrollHandle::new(),
        });
        // Start on this chat's current model, or on its agent when the models are not known.
        self.reset_model_highlight();
        if self.models.is_some() {
            self.set_column(PickerColumn::Models);
        }
        self.scroll_highlight();
        // Only an agent whose models are not known starts: a saved list needs no process.
        let none = self
            .agent
            .as_deref()
            .is_some_and(|a| AgentHub::global(cx).is_some_and(|h| h.has_no_models(a)));
        if self.models.is_none() && !none && self.start_error.is_none() {
            self.start_in_background(cx);
        }
        cx.notify();
    }

    pub fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.composer
            .update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    fn set_column(&mut self, column: PickerColumn) {
        if let Some(picker) = &mut self.picker {
            if column != PickerColumn::Settings {
                picker.settings_from = column;
            }
            picker.column = column;
        }
    }

    /// Puts the model highlight on the first match when a filter is typed, else on this
    /// chat's current model, as far as the list has it.
    fn reset_model_highlight(&mut self) {
        let matches = self.picker_models();
        let current = self.models.as_ref().map(|m| m.current.clone());
        let Some(picker) = &mut self.picker else {
            return;
        };
        picker.model = if picker.filter.is_empty() {
            current.filter(|c| matches.iter().any(|(id, _)| id == c))
        } else {
            matches.first().map(|(id, _)| id.clone())
        };
    }

    /// Scrolls the highlighted row into view.
    fn scroll_highlight(&self) {
        let Some(picker) = &self.picker else {
            return;
        };
        if picker.column == PickerColumn::Models
            && let Some(model) = &picker.model
            && let Some(ix) = self.picker_models().iter().position(|(id, _)| id == model)
        {
            picker.models_scroll.scroll_to_item(ix);
        }
    }

    /// The models arrived or changed while the menu is open: keep the highlight on a row.
    pub(super) fn models_arrived(&mut self, cx: &mut Context<Self>) {
        let listed = self.picker_models();
        let lost = self.picker.as_ref().is_some_and(|p| {
            !p.model
                .as_ref()
                .is_some_and(|m| listed.iter().any(|(id, _)| id == m))
        });
        if lost {
            self.reset_model_highlight();
            self.scroll_highlight();
        }
        cx.notify();
    }

    /// Highlights the agent with registry id `agent`, for tests.
    pub fn pick_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.agent = Some(agent.to_string());
        }
        self.set_column(PickerColumn::Agents);
        cx.notify();
    }

    /// Highlights the model `model`, for tests.
    #[cfg(test)]
    pub fn pick_model(&mut self, model: &str, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.picker {
            picker.model = Some(model.to_string());
        }
        self.set_column(PickerColumn::Models);
        self.scroll_highlight();
        cx.notify();
    }

    /// Replaces the filter text, with the cursor at its end, and highlights the first match.
    pub fn set_picker_filter(&mut self, filter: &str, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        picker.filter = filter.to_string();
        picker.cursor = filter.chars().count();
        self.filter_changed(cx);
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        if self.models.is_none() {
            return;
        }
        self.reset_model_highlight();
        self.set_column(PickerColumn::Models);
        if let Some(picker) = &self.picker {
            picker.models_scroll.scroll_to_top_of_item(0);
        }
        self.scroll_highlight();
        cx.notify();
    }

    /// Picks the highlighted row.
    pub fn apply_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.picker_row();
        self.choose(row, window, cx);
    }

    fn choose(&mut self, row: Option<PickerRow>, window: &mut Window, cx: &mut Context<Self>) {
        match row {
            Some(PickerRow::Agent(id)) => {
                if self.switch_agent(id, cx)
                    && let Some(picker) = &mut self.picker
                {
                    picker.filter.clear();
                    picker.cursor = 0;
                    self.reset_model_highlight();
                    self.scroll_highlight();
                }
                cx.notify();
            }
            Some(PickerRow::Model(id)) => {
                self.choose_model(id);
                self.close_picker(window, cx);
            }
            Some(PickerRow::Settings) => {
                self.close_picker(window, cx);
                window.dispatch_action(Box::new(crate::menus::OpenAgentSettings), cx);
            }
            None => {}
        }
    }

    /// Shows `agent`'s chat of this file. A running turn keeps its agent. Returns whether the
    /// chat switched.
    pub(super) fn switch_agent(&mut self, agent: String, cx: &mut Context<Self>) -> bool {
        if self.agent.as_deref() == Some(agent.as_str()) || self.running {
            return false;
        }
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::SwitchAgent {
                agent: agent.clone(),
            });
        }
        self.agent = Some(agent.clone());
        self.canceller = None;
        self.steerer = None;
        self.connecting = false;
        self.show_agent_chat(&agent, None, cx);
        // The new agent starts in the background, so its models and commands show.
        self.start_in_background(cx);
        // An image chip already in the composer learns whether the new agent takes it.
        self.learn_image_support(cx);
        if let Some(picker) = &mut self.picker {
            picker.agent = Some(agent);
        }
        true
    }

    pub(super) fn choose_model(&mut self, model: String) {
        let Some(models) = &mut self.models else {
            return;
        };
        if models.current == model {
            return;
        }
        models.current = model.clone();
        self.picked_model = Some(model.clone());
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::SetModel(model));
        }
    }

    /// Esc: clears the filter when it has text, otherwise closes the menu.
    pub fn picker_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &mut self.picker {
            Some(picker) if !picker.filter.is_empty() => {
                picker.filter.clear();
                picker.cursor = 0;
                self.filter_changed(cx);
            }
            Some(_) => self.close_picker(window, cx),
            None => {}
        }
    }

    /// Up (`down == false`) or Down inside the highlighted list.
    fn picker_move(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(column) = self.picker.as_ref().map(|p| p.column) else {
            return;
        };
        match column {
            PickerColumn::Agents => {
                let ids: Vec<String> = self
                    .picker_agents(cx)
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect();
                let at = self
                    .picker
                    .as_ref()
                    .and_then(|p| p.agent.as_ref())
                    .and_then(|a| ids.iter().position(|id| id == a));
                match step(at, ids.len(), down) {
                    Step::To(ix) => {
                        if let Some(picker) = &mut self.picker {
                            picker.agent = ids.get(ix).cloned();
                            picker.agents_scroll.scroll_to_item(ix);
                        }
                    }
                    Step::Settings => self.set_column(PickerColumn::Settings),
                    Step::Stay => {}
                }
            }
            PickerColumn::Models => {
                let ids: Vec<String> = self.picker_models().into_iter().map(|(id, _)| id).collect();
                let at = self
                    .picker
                    .as_ref()
                    .and_then(|p| p.model.as_ref())
                    .and_then(|m| ids.iter().position(|id| id == m));
                match step(at, ids.len(), down) {
                    Step::To(ix) => {
                        if let Some(picker) = &mut self.picker {
                            picker.model = ids.get(ix).cloned();
                        }
                        self.scroll_highlight();
                    }
                    Step::Settings => self.set_column(PickerColumn::Settings),
                    Step::Stay => {}
                }
            }
            PickerColumn::Settings => {
                if down {
                    return;
                }
                // Back to the last row of the list Down came from.
                let from = self.picker.as_ref().map(|p| p.settings_from);
                let models = self.picker_models();
                if from == Some(PickerColumn::Models) && !models.is_empty() {
                    if let Some(picker) = &mut self.picker {
                        picker.model = models.last().map(|(id, _)| id.clone());
                    }
                    self.set_column(PickerColumn::Models);
                    self.scroll_highlight();
                } else {
                    let agents = self.picker_agents(cx);
                    if let Some(picker) = &mut self.picker {
                        picker.agent = agents.last().map(|(id, _)| id.clone());
                        picker
                            .agents_scroll
                            .scroll_to_item(agents.len().saturating_sub(1));
                    }
                    self.set_column(PickerColumn::Agents);
                }
            }
        }
        cx.notify();
    }

    /// Left or Right with an empty filter: to the other list.
    fn picker_switch_list(&mut self, to_models: bool, cx: &mut Context<Self>) {
        let Some(column) = self.picker.as_ref().map(|p| p.column) else {
            return;
        };
        match (column, to_models) {
            (PickerColumn::Agents, true) if self.models.is_some() => {
                // The model it left, or the current one when it left none.
                if self
                    .picker
                    .as_ref()
                    .is_some_and(|p| p.model.is_none() && p.filter.is_empty())
                {
                    self.reset_model_highlight();
                }
                self.set_column(PickerColumn::Models);
                self.scroll_highlight();
            }
            (PickerColumn::Models, false) => {
                let agent = self.agent.clone();
                if let Some(picker) = &mut self.picker {
                    picker.agent = agent;
                }
                self.set_column(PickerColumn::Agents);
            }
            _ => return,
        }
        cx.notify();
    }

    fn on_picker_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((filter, cursor)) = self.picker.as_ref().map(|p| (p.filter.clone(), p.cursor))
        else {
            return;
        };
        let keystroke = &event.keystroke;
        let plain = !keystroke.modifiers.platform
            && !keystroke.modifiers.control
            && !keystroke.modifiers.alt;
        let length = filter.chars().count();
        match keystroke.key.as_str() {
            "up" => self.picker_move(false, cx),
            "down" => self.picker_move(true, cx),
            "left" | "right" => {
                let right = keystroke.key == "right";
                if filter.is_empty() {
                    self.picker_switch_list(right, cx);
                } else if let Some(picker) = &mut self.picker {
                    picker.cursor = if right {
                        (cursor + 1).min(length)
                    } else {
                        cursor.saturating_sub(1)
                    };
                    cx.notify();
                }
            }
            "enter" => self.apply_picker(window, cx),
            "escape" => self.picker_escape(window, cx),
            "backspace" if self.models.is_some() && cursor > 0 => {
                let mut chars: Vec<char> = filter.chars().collect();
                chars.remove(cursor - 1);
                if let Some(picker) = &mut self.picker {
                    picker.filter = chars.into_iter().collect();
                    picker.cursor = cursor - 1;
                }
                self.filter_changed(cx);
            }
            _ => match keystroke.key_char.as_deref() {
                Some(text)
                    if plain
                        && self.models.is_some()
                        && !text.is_empty()
                        && !text.contains('\n') =>
                {
                    let mut chars: Vec<char> = filter.chars().collect();
                    let typed: Vec<char> = text.chars().collect();
                    let count = typed.len();
                    chars.splice(cursor..cursor, typed);
                    if let Some(picker) = &mut self.picker {
                        picker.filter = chars.into_iter().collect();
                        picker.cursor = cursor + count;
                    }
                    self.filter_changed(cx);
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
        let width = match self.composer_width.get() {
            w if w > 0. => w,
            _ => DEFAULT_WIDTH,
        };
        let narrow = width < NARROW;
        let row = self.picker_row();
        let agents = self.picker_agents(cx);
        let models = self.picker_models();
        let model_total = self.models.as_ref().map_or(0, |m| m.options.len());
        let current_model = self.models.as_ref().map(|m| m.current.clone());
        let replying = self.running;

        let agent_rows: Vec<AnyElement> = agents
            .iter()
            .enumerate()
            .map(|(ix, (id, name))| {
                let badge = badge_for(id);
                let is_chat_agent = self.agent.as_deref() == Some(id.as_str());
                let highlighted = row == Some(PickerRow::Agent(id.clone()));
                let hover_id = id.clone();
                let click_id = id.clone();
                div()
                    .id(("picker-agent", ix))
                    .h(px(ROW))
                    .flex_none()
                    .px(px(if narrow { 6. } else { 8. }))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(is_chat_agent, |this| this.bg(t.fill_strong))
                    .when(highlighted, |this| this.bg(t.selection))
                    .when(replying && !is_chat_agent, |this| this.opacity(0.4))
                    .child(agent_tile(badge.glyph, badge.color, 16.))
                    .when(!narrow, |this| {
                        this.child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(name.clone()),
                        )
                    })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        let Some(p) = &mut this.picker else { return };
                        if p.column != PickerColumn::Agents
                            || p.agent.as_deref() != Some(hover_id.as_str())
                        {
                            p.agent = Some(hover_id.clone());
                            this.set_column(PickerColumn::Agents);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(Some(PickerRow::Agent(click_id.clone())), window, cx)
                    }))
                    .into_any_element()
            })
            .collect();

        let model_rows: Vec<AnyElement> = models
            .iter()
            .enumerate()
            .map(|(ix, (id, name))| {
                let checked = current_model.as_deref() == Some(id.as_str());
                let highlighted = row == Some(PickerRow::Model(id.clone()));
                let hover_id = id.clone();
                let click_id = id.clone();
                div()
                    .id(("picker-model", ix))
                    .h(px(ROW))
                    .flex_none()
                    .pl(px(if checked { 9. } else { 28. }))
                    .pr(px(8.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .cursor_pointer()
                    .when(highlighted, |this| this.bg(t.selection))
                    .when(checked, |this| {
                        this.child(
                            svg()
                                .path(assets::CHECK)
                                .size(px(10.))
                                .flex_none()
                                .text_color(t.accent_text),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(checked, |this| this.font_weight(FontWeight::MEDIUM))
                            .child(name.clone()),
                    )
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        let Some(p) = &mut this.picker else { return };
                        if p.column != PickerColumn::Models
                            || p.model.as_deref() != Some(hover_id.as_str())
                        {
                            p.model = Some(hover_id.clone());
                            this.set_column(PickerColumn::Models);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(Some(PickerRow::Model(click_id.clone())), window, cx)
                    }))
                    .into_any_element()
            })
            .collect();

        let message = |text: String| {
            div()
                .min_h(px(ROW))
                .flex_none()
                .px(px(8.))
                .py(px(4.))
                .text_color(t.text_2)
                .child(text)
        };

        // The agent column.
        let agents_column = div()
            .w(px(if narrow {
                6. + 6. + 16. + 12.
            } else {
                AGENT_COLUMN
            }))
            .h(px(LISTS_HEIGHT))
            .flex_none()
            .p(px(6.))
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(t.border)
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .px(px(8.))
                    .pb(px(6.))
                    .flex()
                    .items_start()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(t.text_2)
                    .when(!narrow, |this| this.child("Agent")),
            )
            .when(agent_rows.is_empty() && !narrow, |this| {
                this.child(message("No ACP agent found on this Mac.".into()))
            })
            .child(
                div()
                    .id("picker-agents")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&picker.agents_scroll)
                    .children(agent_rows),
            )
            .when(replying && !narrow, |this| {
                this.child(
                    div()
                        .h(px(36.))
                        .flex_none()
                        .px(px(8.))
                        .pt(px(6.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(t.text_2)
                        .child(WAITING_FOR_REPLY),
                )
            });

        // The model column.
        let filter_empty = picker.filter.is_empty();
        let models_column = div()
            .flex_1()
            .min_w_0()
            .h(px(LISTS_HEIGHT))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .when_some(self.picker_models_note(cx), |this, note| {
                // The filter's place stays empty, so the note sits where the first row is.
                this.child(div().h(px(ROW)).flex_none())
                    .child(message(note))
            })
            .when(self.picker_can_retry(), |this| {
                this.child(
                    div()
                        .id("picker-retry")
                        .h(px(ROW))
                        .flex_none()
                        .px(px(8.))
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_color(t.accent_text)
                        .hover(|this| this.bg(t.selection))
                        .child("Try again")
                        .on_click(cx.listener(|this, _, _, cx| this.picker_retry(cx))),
                )
            })
            .when(self.models.is_some(), |this| {
                let before: String = picker.filter.chars().take(picker.cursor).collect();
                let after: String = picker.filter.chars().skip(picker.cursor).collect();
                this.child(
                    div()
                        .h(px(ROW))
                        .flex_none()
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(5.))
                        .border_1()
                        .border_color(if filter_empty {
                            t.border_strong
                        } else {
                            t.accent
                        })
                        .bg(t.bg_editor)
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .child(
                            svg()
                                .path(assets::SEARCH)
                                .size(px(10.))
                                .flex_none()
                                .text_color(t.text_2),
                        )
                        .child(if filter_empty {
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(t.text_2)
                                .child(format!("Filter {model_total} models"))
                        } else {
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(t.text)
                                .child(before)
                                .child(div().w(px(1.)).h(px(14.)).flex_none().bg(t.accent))
                                .child(after)
                        })
                        .when(!filter_empty, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(t.text_2)
                                    .child(format!("{} of {}", models.len(), model_total)),
                            )
                        }),
                )
                .child(
                    div()
                        .relative()
                        .h(px(MODEL_LIST_HEIGHT))
                        .flex_none()
                        .when(models.is_empty(), |this| {
                            this.child(message("No model matches.".into()))
                        })
                        .child(
                            div()
                                .id("picker-models")
                                .size_full()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .track_scroll(&picker.models_scroll)
                                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                                .children(model_rows),
                        )
                        .child(scrollbar(picker.models_scroll.clone(), t.text_3)),
                )
            });

        let settings_highlighted = row == Some(PickerRow::Settings);
        let footer = div()
            .h(px(FOOTER_HEIGHT))
            .flex_none()
            .px(px(14.))
            .flex()
            .items_center()
            .border_t_1()
            .border_color(t.border)
            .child(
                div()
                    .id("picker-settings")
                    .h(px(ROW))
                    .flex_none()
                    .px(px(8.))
                    .ml(px(-8.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .when(settings_highlighted, |this| this.bg(t.selection))
                    .child("Agent settings…")
                    .on_mouse_move(cx.listener(|this, _, _, cx| {
                        if this
                            .picker
                            .as_ref()
                            .is_some_and(|p| p.column != PickerColumn::Settings)
                        {
                            this.set_column(PickerColumn::Settings);
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choose(Some(PickerRow::Settings), window, cx)
                    })),
            )
            .child(
                div()
                    .ml_auto()
                    .pl(px(8.))
                    .min_w_0()
                    .overflow_hidden()
                    .text_right()
                    .text_size(px(11.))
                    .line_height(px(14.))
                    .text_color(t.text_2)
                    .child(if narrow && replying {
                        WAITING_FOR_REPLY
                    } else {
                        "← → switch list"
                    }),
            );

        let panel = div()
            .id("agent-picker")
            .track_focus(&picker.focus)
            .occlude()
            .w(px(width))
            .h(px(PANEL_HEIGHT))
            .p(px(1.))
            .flex()
            .flex_col()
            .overflow_hidden()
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
            .child(
                div()
                    .flex()
                    .h(px(LISTS_HEIGHT))
                    .flex_none()
                    .child(agents_column)
                    .child(models_column),
            )
            .child(footer);
        deferred(anchored().anchor(Anchor::BottomLeft).child(panel))
            .with_priority(1)
            .into_any_element()
    }
}

enum Step {
    To(usize),
    Settings,
    Stay,
}

/// Where Up or Down goes in a list of `count` rows with the highlight at `at`. Down from the
/// last row, or from a list with no rows, goes to "Agent settings…".
fn step(at: Option<usize>, count: usize, down: bool) -> Step {
    match (at, down) {
        (_, true) if count == 0 => Step::Settings,
        (None, true) => Step::To(0),
        (None, false) if count > 0 => Step::To(count - 1),
        (Some(ix), true) if ix + 1 >= count => Step::Settings,
        (Some(ix), true) => Step::To(ix + 1),
        (Some(ix), false) if ix > 0 => Step::To(ix - 1),
        _ => Step::Stay,
    }
}

/// A thumb at the right edge of a scrolling list, drawn from its scroll handle. GPUI's own
/// scrollbar is transparent in this theme.
pub(super) fn scrollbar(handle: ScrollHandle, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let max = handle.max_offset().y.abs();
            if max <= px(0.) {
                return;
            }
            let view = bounds.size.height;
            let thumb = (view * (view / (view + max))).max(px(24.));
            let progress = (handle.offset().y.abs() / max).clamp(0., 1.);
            let top = (view - thumb) * progress;
            window.paint_quad(
                fill(
                    gpui::Bounds {
                        origin: point(bounds.origin.x, bounds.origin.y + top),
                        size: size(bounds.size.width, thumb),
                    },
                    color,
                )
                .corner_radii(px(2.5)),
            );
        },
    )
    .absolute()
    .top_0()
    .right_0()
    .bottom_0()
    .w(px(5.))
}
