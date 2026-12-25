//! The history popover (clock icon in the title bar, ⌘Y), as in screen 06,
//! and the small helpers that describe a step.

use std::time::{Duration, SystemTime};

use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point,
    prelude::FluentBuilder, px,
};
use margin_agent::history::{Author, EntryKind, HistoryEntry};

use super::ChatPanel;
use crate::agents::{AgentHub, badge_for};
use crate::theme::{self, TITLEBAR_HEIGHT, Tokens};

/// What changed between two versions of a text, as the Edited card shows
/// it: the lines of the new text that differ (`Lines 3–6`) and the size of
/// the change (`+4 lines`).
pub fn describe_change(before: &str, after: &str) -> (String, String) {
    let old: Vec<&str> = before.split_inclusive('\n').collect();
    let new: Vec<&str> = after.split_inclusive('\n').collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    let added = new.len() - prefix - suffix;
    let removed = old.len() - prefix - suffix;
    let first = prefix + 1;
    let label = if added <= 1 {
        format!("Line {first}")
    } else {
        format!("Lines {first}\u{2013}{}", prefix + added)
    };
    let lines = |n: usize| if n == 1 { "line" } else { "lines" };
    let size = match (added, removed) {
        (a, 0) => format!("+{a} {}", lines(a)),
        (0, r) => format!("\u{2212}{r} {}", lines(r)),
        (a, r) if a == r => format!("{a} {} rewritten", lines(a)),
        (a, r) => format!("+{a} \u{2212}{r} lines"),
    };
    (label, size)
}

/// "just now", "4 min ago", "2 h ago", "3 days ago".
pub fn ago(time: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(time).unwrap_or(Duration::ZERO).as_secs();
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => match secs / 86400 {
            1 => "yesterday".into(),
            days => format!("{days} days ago"),
        },
    }
}

/// Where a step of the history stands: undone already, and whether Undo works on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StepState {
    pub undone: bool,
    pub can_undo: bool,
}

/// The state of each step of `entries`, which are newest first. Undo works only on the newest
/// step, when it is the agent's and not undone. Every other version gets Restore, which records a
/// new step and loses nothing. The popover and `margin history` both read this.
pub fn step_states(entries: &[HistoryEntry]) -> Vec<StepState> {
    let undone: Vec<&str> = entries
        .iter()
        .filter_map(|e| match &e.kind {
            EntryKind::Undo { undoes } => Some(undoes.as_str()),
            EntryKind::Change => None,
        })
        .collect();
    entries
        .iter()
        .enumerate()
        .map(|(ix, entry)| {
            let undone = undone.contains(&entry.id.as_str());
            StepState {
                undone,
                can_undo: ix == 0 && entry.kind == EntryKind::Change && entry.is_agent() && !undone,
            }
        })
        .collect()
}

fn entry_time(entry: &HistoryEntry) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(entry.time_ms)
}

impl ChatPanel {
    /// The popover, anchored under the clock icon at the window's top right.
    pub(super) fn render_history(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme::tokens(cx).clone();
        let entries = self.history_entries(cx);
        let now = SystemTime::now();
        let states = step_states(&entries);
        let mut rows: Vec<AnyElement> = Vec::new();
        // Entries are newest first, so the first one is the file as it is now.
        let current = entries.first().and_then(|e| e.after_hash.clone());
        for (ix, entry) in entries.iter().enumerate() {
            let can_undo = states[ix].can_undo;
            let can_restore = ix > 0
                && entry.kind == EntryKind::Change
                && entry.after_hash.is_some()
                && entry.after_hash != current;
            let who = match &entry.by {
                Author::Agent { agent } => {
                    AgentHub::global(cx).map_or_else(|| agent.clone(), |h| h.agent_name(agent))
                }
                Author::Person => "You".into(),
            };
            let size = size_words(entry);
            let mut meta = format!(
                "{who} \u{00b7} {} \u{00b7} {size}",
                ago(entry_time(entry), now)
            );
            if states[ix].undone {
                meta.push_str(" \u{00b7} undone");
            }
            let id = entry.id.clone();
            let action = if can_undo {
                Some(
                    small_button(("undo-step", ix), "Undo", true, &t)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.undo(Some(id.clone()), cx);
                        }))
                        .into_any_element(),
                )
            } else if can_restore {
                Some(
                    small_button(("restore-step", ix), "Restore", false, &t)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restore_step(&id, cx);
                        }))
                        .into_any_element(),
                )
            } else {
                None
            };
            rows.push(
                history_row(
                    avatar(&entry.by, &t),
                    entry.summary.clone(),
                    meta,
                    action,
                    can_undo,
                    &t,
                )
                .into_any_element(),
            );
        }
        if let Some((opened_bytes, opened_at)) = &self.opened {
            let meta = format!("{} \u{00b7} as saved on disk", ago(*opened_at, now));
            // No Restore when the file already is the opened version.
            let is_current = current
                .as_ref()
                .is_none_or(|hash| *hash == margin_agent::history::hash_hex(opened_bytes));
            rows.push(
                history_row(
                    opened_mark(&t).into_any_element(),
                    format!("Opened {}", self.file_name),
                    meta,
                    (!is_current).then(|| {
                        small_button("restore", "Restore", false, &t)
                            .on_click(cx.listener(|this, _, _, cx| this.restore_opened(cx)))
                            .into_any_element()
                    }),
                    false,
                    &t,
                )
                .into_any_element(),
            );
        }
        let viewport = window.viewport_size();
        let popover = div()
            .id("history-popover")
            .occlude()
            .w(px(400.))
            .max_h(viewport.height - TITLEBAR_HEIGHT - px(24.))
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
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_history(cx)))
            .child(
                div()
                    .h(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .border_b_1()
                    .border_color(t.border)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("History"))
                    .child(div().text_color(t.text_2).child(self.file_name.clone()))
                    .child(div().ml_auto().child(kbd(crate::keys::hint("⌘Y"), &t))),
            )
            .child(
                div()
                    .id("history-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(px(4.))
                    .child(
                        div()
                            .px(px(12.))
                            .pt(px(6.))
                            .pb(px(4.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_2)
                            .child(if entries.is_empty() {
                                "No steps yet"
                            } else {
                                "Steps, newest first"
                            }),
                    )
                    .children(rows),
            )
            .when_some(self.history_message.clone(), |this, message| {
                this.child(
                    div()
                        .px(px(12.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(t.border)
                        .text_size(px(12.))
                        .text_color(t.danger)
                        .child(message),
                )
            })
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(t.border)
                    .text_size(px(11.5))
                    .line_height(px(16.))
                    .text_color(t.text_2)
                    .child(
                        "Undo reverts the latest step. Restore puts back the file as it was after that step, as a new step, so nothing is lost.",
                    ),
            );
        deferred(
            anchored()
                .anchor(Anchor::TopRight)
                .position(point(viewport.width - px(12.), TITLEBAR_HEIGHT + px(6.)))
                .child(popover),
        )
        .with_priority(1)
        .into_any_element()
    }
}

fn size_words(entry: &HistoryEntry) -> String {
    let delta = entry.bytes_after as i64 - entry.bytes_before as i64;
    match delta {
        0 => "same size".into(),
        d if d > 0 => format!("+{d} bytes"),
        d => format!("\u{2212}{} bytes", -d),
    }
}

fn history_row(
    icon: AnyElement,
    title: String,
    meta: String,
    action: Option<AnyElement>,
    highlighted: bool,
    t: &Tokens,
) -> impl IntoElement {
    div()
        .mx(px(4.))
        .px(px(8.))
        .py(px(7.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .gap(px(10.))
        .when(highlighted, |this| this.bg(t.selection))
        .child(icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().line_height(px(18.)).child(title))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(px(16.))
                        .text_color(t.text_2)
                        .child(meta),
                ),
        )
        .when_some(action, |this, action| {
            this.child(div().flex_none().text_size(px(12.)).child(action))
        })
}

fn avatar(by: &Author, t: &Tokens) -> AnyElement {
    match by {
        Author::Agent { agent } => {
            let badge = badge_for(agent);
            agent_tile(badge.glyph, badge.color, 22.).into_any_element()
        }
        Author::Person => div()
            .size(px(22.))
            .flex_none()
            .rounded_full()
            .bg(t.text_2)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.))
            .font_weight(FontWeight::BOLD)
            .text_color(t.bg_editor)
            .child(person_initials())
            .into_any_element(),
    }
}

fn person_initials() -> String {
    std::env::var("USER")
        .ok()
        .and_then(|u| u.chars().next())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "Y".into())
}

fn opened_mark(t: &Tokens) -> impl IntoElement {
    div()
        .size(px(22.))
        .flex_none()
        .rounded(px(5.))
        .bg(t.fill_strong)
        .flex()
        .items_center()
        .justify_center()
        .child(clock_icon(t.text_2, 11.))
}

/// A tile with an agent's logo in white, or its letter for an agent without a logo (see
/// `agents::AgentBadge::glyph`).
pub fn agent_tile(glyph: &'static str, color: gpui::Hsla, size: f32) -> impl IntoElement {
    let tile = div()
        .size(px(size))
        .flex_none()
        .rounded(px(size / 4.5))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_color(gpui::white());
    // core-names: allow the app's own icon files
    if glyph.ends_with(".svg") {
        // core-names: end
        tile.child(
            gpui::svg()
                .path(glyph)
                .size(px((size * 0.64).round()))
                .text_color(gpui::white()),
        )
    } else {
        tile.text_size(px(size * 0.55))
            .line_height(px(size))
            .child(glyph)
    }
}

/// A clock drawn from a ring and two hands.
pub fn clock_icon(color: gpui::Hsla, size: f32) -> impl IntoElement {
    let hand = (size * 0.32).max(3.);
    let center = size / 2.;
    div()
        .relative()
        .size(px(size))
        .flex_none()
        .rounded_full()
        .border(px(1.3))
        .border_color(color)
        .child(
            div()
                .absolute()
                .left(px(center - 1.3 - 0.6))
                .top(px(center - hand - 0.6))
                .w(px(1.3))
                .h(px(hand))
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .left(px(center - 1.3 - 0.6))
                .top(px(center - 1.3 - 0.6))
                .w(px(hand * 0.85))
                .h(px(1.3))
                .bg(color),
        )
}

pub fn small_button(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    strong: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    let hover = t.fill_strong;
    div()
        .id(id)
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.text)
        .when(strong, |this| this.bg(t.fill_strong))
        .when(!strong, |this| this.text_color(t.text_2))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .child(label)
}

pub fn kbd(label: &'static str, t: &Tokens) -> impl IntoElement {
    div()
        .px(px(4.))
        .rounded(px(4.))
        .border_1()
        .border_color(t.border_strong)
        .font_family(t.mono_font.clone())
        .text_size(px(10.5))
        .line_height(px(14.))
        .text_color(t.text_3)
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_changes_by_line() {
        let before = "# A\n\nbody\n";
        assert_eq!(
            describe_change(before, "# A\n\n## Summary\n\nShort.\n\nbody\n"),
            ("Lines 3\u{2013}6".into(), "+4 lines".into())
        );
        assert_eq!(
            describe_change(before, "# A\n\nnew body\n"),
            ("Line 3".into(), "1 line rewritten".into())
        );
        assert_eq!(
            describe_change(before, "# A\n"),
            ("Line 2".into(), "\u{2212}2 lines".into())
        );
    }

    #[test]
    fn says_how_long_ago() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert_eq!(ago(now, now), "just now");
        assert_eq!(ago(now - Duration::from_secs(240), now), "4 min ago");
        assert_eq!(ago(now - Duration::from_secs(7300), now), "2 h ago");
        assert_eq!(ago(now - Duration::from_secs(90_000), now), "yesterday");
        assert_eq!(ago(now + Duration::from_secs(5), now), "just now");
    }
}
