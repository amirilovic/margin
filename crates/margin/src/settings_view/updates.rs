//! Settings › Updates: whether Margin checks for a newer version by itself, the running
//! version, and a button that checks now.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder, px,
};

use super::{SettingsDialog, hint, row, secondary_button};
use crate::settings;
use crate::theme::Tokens;
use crate::update::{Outcome, Updates, check};

/// The section's own state in the dialog.
#[derive(Default)]
pub struct UpdatesState {
    /// What the last check from this section found.
    pub(super) answer: Option<String>,
    pub(super) checking: bool,
    _check: Option<Task<()>>,
}

impl SettingsDialog {
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.updates.checking {
            return;
        }
        self.updates.checking = true;
        self.updates.answer = None;
        let check = Updates::check_now(cx);
        self.updates._check = Some(cx.spawn(async move |this, cx| {
            let outcome = check.await;
            this.update(cx, |this, cx| {
                let (message, detail) = check::answer(&outcome, cx);
                this.updates.checking = false;
                this.updates.answer = Some(match (&outcome, detail) {
                    (Outcome::Failed(_), Some(detail)) => format!("{message} {detail}"),
                    _ => message,
                });
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub(super) fn render_updates(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let on = settings::get(cx).update_automatically;
        let switch = div()
            .id("update-automatically")
            .w(px(34.))
            .h(px(20.))
            .p(px(2.))
            .flex()
            .rounded(px(10.))
            .cursor_pointer()
            .bg(if on { t.accent } else { t.fill_strong })
            .when(on, |this| this.justify_end())
            .child(
                div()
                    .size(px(16.))
                    .rounded(px(8.))
                    .bg(gpui::white())
                    .shadow_sm(),
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                settings::update(cx, |s| s.update_automatically = !on);
            }));
        let enabled = cx
            .try_global::<Updates>()
            .is_some_and(|u| !matches!(u.state(), crate::update::State::Off));
        let version = format!("Margin {}", env!("CARGO_PKG_VERSION"));
        let checking = self.updates.checking;
        let check_button = secondary_button(
            "check-for-updates",
            if checking {
                "Checking…"
            } else {
                "Check for Updates"
            },
            !checking,
            t,
        )
        .on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx)));
        div()
            .flex()
            .flex_col()
            .child(row(
                "Update automatically",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(switch)
                    .child(hint(
                        "Margin checks shortly after it starts and once a day, and shows a banner when a newer version is out. Off, it checks only when you choose Check for Updates.",
                        t,
                    )),
                true,
                t,
            ))
            .child(row(
                "Version",
                div().font_weight(FontWeight::MEDIUM).child(version),
                false,
                t,
            ))
            .child(row(
                "Check now",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().flex().child(check_button))
                    .when_some(self.updates.answer.clone(), |this, answer| {
                        this.child(div().text_size(px(12.)).text_color(t.text_2).child(answer))
                    })
                    .when(shows_off_hint(enabled, &self.updates), |this| {
                        this.child(hint("Updates are off for this build.", t))
                    }),
                false,
                t,
            ))
            .into_any_element()
    }
}

/// The fixed "off for this build" hint shows until a check answers. The answer for such a
/// build says the same sentence, so showing both would repeat it.
fn shows_off_hint(enabled: bool, updates: &UpdatesState) -> bool {
    !enabled && updates.answer.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_off_sentence_shows_once() {
        let mut state = UpdatesState::default();
        assert!(shows_off_hint(false, &state));
        assert!(!shows_off_hint(true, &state));
        state.answer = Some("Updates are off for this build.".to_string());
        assert!(!shows_off_hint(false, &state));
    }
}
