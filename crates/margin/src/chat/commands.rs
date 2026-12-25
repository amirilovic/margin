//! The `/` menu above the composer: when it opens, which commands it lists and where the
//! selection is. The panel draws it and routes the keys.

use std::time::{Duration, Instant};

use gpui::{Context, Window};
use margin_agent::events::{AgentCommand, command_in};

use super::ChatPanel;

/// How long after the session opened the agent has to report its commands, in milliseconds. The
/// menu's loading row closes after it. A slow agent reports within seconds of the session
/// opening, so the wait is long. Tests set it lower.
pub static SLASH_WAIT_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(30_000);

fn slash_wait() -> Duration {
    Duration::from_millis(SLASH_WAIT_MS.load(std::sync::atomic::Ordering::SeqCst))
}

/// The query when `text_before_caret` is `/` followed by no whitespace and nothing before the
/// `/`. `/` alone gives an empty query. `a/b`, ` /x` and `/name rest` give `None`.
pub(super) fn slash_query(text_before_caret: &str) -> Option<&str> {
    let query = text_before_caret.strip_prefix('/')?;
    (!query.contains(char::is_whitespace)).then_some(query)
}

/// The indexes of the commands whose name contains `query`, ignoring case. Names that start
/// with it come first. Within each group the agent's order stays.
pub(super) fn filter(commands: &[AgentCommand], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let (mut starting, mut containing) = (Vec::new(), Vec::new());
    for (ix, command) in commands.iter().enumerate() {
        let name = command.name.to_lowercase();
        if name.starts_with(&query) {
            starting.push(ix);
        } else if name.contains(&query) {
            containing.push(ix);
        }
    }
    starting.extend(containing);
    starting
}

/// The menu while it is open.
pub(super) struct SlashMenu {
    /// The text after the `/` that the rows are filtered by.
    pub query: String,
    /// The selected row, as a position in the filtered list.
    pub selected: usize,
    /// Set while the agent has not reported its commands yet: the menu shows one loading row.
    pub loading_since: Option<Instant>,
}

impl SlashMenu {
    /// The position after one step Up or Down in a list of `count` rows, wrapping at both ends.
    pub fn step(&self, count: usize, down: bool) -> usize {
        if count == 0 {
            return 0;
        }
        let at = self.selected.min(count - 1);
        if down {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        }
    }
}

impl ChatPanel {
    /// Whether the `/` menu shows, with commands or with its loading row.
    pub fn slash_open(&self) -> bool {
        self.slash.is_some()
    }

    /// Whether the menu shows only its "Loading commands…" row.
    pub fn slash_loading(&self) -> bool {
        self.slash
            .as_ref()
            .is_some_and(|s| s.loading_since.is_some())
    }

    /// The names the menu lists, in row order. Empty while it is closed or loading.
    pub fn slash_names(&self) -> Vec<String> {
        let list = self.agent_commands.as_deref().unwrap_or_default();
        self.slash_rows()
            .into_iter()
            .filter_map(|ix| list.get(ix))
            .map(|c| c.name.clone())
            .collect()
    }

    /// The selected row's position in [`Self::slash_names`].
    pub fn slash_selected(&self) -> Option<usize> {
        self.slash
            .as_ref()
            .filter(|s| s.loading_since.is_none())
            .map(|s| s.selected)
    }

    /// The indexes into the agent's commands that the menu lists.
    pub(super) fn slash_rows(&self) -> Vec<usize> {
        match (&self.slash, self.agent_commands.as_deref()) {
            (Some(menu), Some(list)) if menu.loading_since.is_none() => filter(list, &menu.query),
            _ => Vec::new(),
        }
    }

    /// The hint line above the input: the command the composer starts with, when the agent gave
    /// it an input hint and nothing but whitespace follows the name.
    pub(super) fn slash_hint(&self, cx: &gpui::App) -> Option<(String, String)> {
        let list = self.agent_commands.as_deref()?;
        let value = self.composer.read(cx).value();
        let command = command_in(&value, list)?;
        let hint = command.hint.clone().filter(|h| !h.is_empty())?;
        let after_name = value
            .trim()
            .strip_prefix('/')?
            .strip_prefix(command.name.as_str())?;
        after_name
            .trim()
            .is_empty()
            .then(|| (command.name.clone(), hint))
    }

    /// Forgets the menu and everything it waits for, for a new agent, file or message.
    pub(super) fn reset_slash(&mut self) {
        self.slash = None;
        self.slash_dismissed = None;
        self.slash_gave_up = false;
        self.slash_timer = None;
        self.slash_opened_at = None;
    }

    /// Closes the menu and keeps it closed until the query changes.
    pub(super) fn close_slash(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.slash.take() {
            self.slash_dismissed = Some(menu.query);
            cx.notify();
        }
    }

    /// Checks the open rule against the composer and the agent's commands, and redraws when
    /// the menu changed.
    pub(super) fn update_slash(&mut self, cx: &mut Context<Self>) {
        if self.sync_slash(cx) {
            cx.notify();
        }
    }

    /// The open rule. Returns whether the menu changed. It does not redraw, so a render can
    /// call it.
    pub(super) fn sync_slash(&mut self, cx: &mut Context<Self>) -> bool {
        let snapshot = |this: &Self| {
            this.slash
                .as_ref()
                .map(|m| (m.query.clone(), m.selected, m.loading_since.is_some()))
        };
        let before = snapshot(self);
        let query = {
            let composer = self.composer.read(cx);
            let value = composer.value();
            value
                .get(..composer.cursor().min(value.len()))
                .and_then(slash_query)
                .map(str::to_string)
        };
        self.slash = self.slash_for(query, cx);
        snapshot(self) != before
    }

    fn slash_for(&mut self, query: Option<String>, cx: &mut Context<Self>) -> Option<SlashMenu> {
        let Some(query) = query else {
            self.slash_dismissed = None;
            return None;
        };
        if self.slash_dismissed.as_deref() == Some(query.as_str()) {
            return None;
        }
        self.slash_dismissed = None;
        if self.commands.is_none() || self.agent.is_none() || !self.has_usable_agent(cx) {
            return None;
        }
        let kept = self.slash.take().filter(|m| m.query == query);
        match self.agent_commands.as_deref() {
            Some(list) => {
                let count = filter(list, &query).len();
                (count > 0).then(|| SlashMenu {
                    selected: kept.map_or(0, |m| m.selected.min(count - 1)),
                    query,
                    loading_since: None,
                })
            }
            None if self.slash_gave_up && self.start_error.is_none() => None,
            None => {
                // A menu that opens anew starts the agent again, after a failed start too.
                if kept.is_none() {
                    self.slash_gave_up = false;
                    self.start_in_background(cx);
                }
                if self.start_error.is_some() {
                    return Some(SlashMenu {
                        selected: 0,
                        query,
                        loading_since: None,
                    });
                }
                if !self.arm_slash_timer(cx) {
                    return None;
                }
                Some(SlashMenu {
                    selected: 0,
                    query,
                    loading_since: kept
                        .and_then(|m| m.loading_since)
                        .or_else(|| Some(Instant::now())),
                })
            }
        }
    }

    /// The session opened: the agent has until [`SLASH_WAIT_MS`] from now to report its
    /// commands. The timer only runs while the menu waits for them.
    pub(super) fn start_slash_wait(&mut self, cx: &mut Context<Self>) {
        self.slash_gave_up = false;
        self.slash_timer = None;
        self.slash_opened_at = Some(Instant::now());
        self.update_slash(cx);
    }

    /// Starts the timer that ends the loading row, if none runs and the session is open.
    /// Returns false when the wait is already over.
    fn arm_slash_timer(&mut self, cx: &mut Context<Self>) -> bool {
        if self.slash_timer.is_some() {
            return true;
        }
        let Some(opened_at) = self.slash_opened_at.filter(|_| self.canceller.is_some()) else {
            return true;
        };
        let left = slash_wait().saturating_sub(opened_at.elapsed());
        if left.is_zero() {
            self.slash_gave_up = true;
            return false;
        }
        self.slash_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            this.update(cx, |this, cx| {
                if this.agent_commands.is_none() {
                    this.slash_gave_up = true;
                    this.update_slash(cx);
                }
            })
            .ok();
        }));
        true
    }

    /// The agent's connect failed: the loading row has nothing to wait for.
    pub(super) fn slash_connect_failed(&mut self, cx: &mut Context<Self>) {
        self.slash_gave_up = true;
        self.slash_timer = None;
        self.update_slash(cx);
    }

    /// Up or Down in the menu. Returns whether the key was the menu's.
    pub(super) fn slash_move(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let count = self.slash_rows().len();
        let Some(menu) = self.slash.as_mut().filter(|_| count > 0) else {
            return false;
        };
        menu.selected = menu.step(count, down);
        self.slash_scroll.scroll_to_item(menu.selected);
        cx.notify();
        true
    }

    /// Puts the selected row's command in the composer. Returns whether the key was the menu's.
    pub(super) fn slash_choose_selected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(row) = self.slash.as_ref().map(|m| m.selected) else {
            return false;
        };
        self.slash_choose(row, window, cx)
    }

    /// Puts the command of row `row` in the composer as `/name `, with the caret after it, and
    /// closes the menu. Nothing is sent. Returns whether the row exists.
    pub fn slash_choose(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(name) = self.slash_names().get(row).cloned() else {
            return false;
        };
        // Only the `/query` before the caret is replaced; text after the caret stays.
        let rest = {
            let composer = self.composer.read(cx);
            let value = composer.value();
            let at = composer.cursor().min(value.len());
            value.get(at..).unwrap_or_default().to_string()
        };
        let head = format!("/{name} ");
        let end = head.len();
        let text = format!("{head}{rest}");
        self.composer.update(cx, |composer, cx| {
            composer.set_value(text, window, cx);
            composer.set_selected_range(end..end, cx);
            composer.focus(window, cx);
        });
        self.slash = None;
        self.slash_dismissed = None;
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str) -> AgentCommand {
        AgentCommand {
            name: name.into(),
            description: String::new(),
            hint: None,
        }
    }

    fn names(commands: &[AgentCommand], query: &str) -> Vec<String> {
        filter(commands, query)
            .into_iter()
            .map(|ix| commands[ix].name.clone())
            .collect()
    }

    #[test]
    fn a_slash_at_the_start_opens_with_the_text_after_it() {
        assert_eq!(slash_query("/"), Some(""));
        assert_eq!(slash_query("/rev"), Some("rev"));
        assert_eq!(slash_query("/mcp:srv:prompt"), Some("mcp:srv:prompt"));
        assert_eq!(slash_query("/$skill"), Some("$skill"));
    }

    #[test]
    fn a_slash_anywhere_else_does_not_open() {
        assert_eq!(slash_query("see /tmp/a.md"), None);
        assert_eq!(slash_query("a/b"), None);
        assert_eq!(slash_query(" /x"), None);
        assert_eq!(slash_query(""), None);
        assert_eq!(slash_query("hello"), None);
    }

    #[test]
    fn a_name_followed_by_whitespace_closes() {
        assert_eq!(slash_query("/review "), None);
        assert_eq!(slash_query("/review what"), None);
        assert_eq!(slash_query("/review\nwhat"), None);
        assert_eq!(slash_query("/ "), None);
    }

    #[test]
    fn an_empty_query_lists_everything_in_the_agents_order() {
        let list = [command("zeta"), command("alpha"), command("mid")];
        assert_eq!(names(&list, ""), ["zeta", "alpha", "mid"]);
    }

    #[test]
    fn the_filter_matches_anywhere_in_the_name_ignoring_case() {
        let list = [command("Review"), command("init"), command("pr-review")];
        assert_eq!(names(&list, "REV"), ["Review", "pr-review"]);
        assert_eq!(names(&list, "nit"), ["init"]);
        assert!(names(&list, "zzz").is_empty());
    }

    #[test]
    fn names_that_start_with_the_query_come_first() {
        let list = [
            command("pr-review"),
            command("review-all"),
            command("review"),
        ];
        assert_eq!(names(&list, "rev"), ["review-all", "review", "pr-review"]);
    }

    #[test]
    fn the_selection_wraps_in_both_directions() {
        let menu = |selected| SlashMenu {
            query: String::new(),
            selected,
            loading_since: None,
        };
        assert_eq!(menu(0).step(3, true), 1);
        assert_eq!(menu(2).step(3, true), 0);
        assert_eq!(menu(0).step(3, false), 2);
        assert_eq!(menu(1).step(3, false), 0);
        assert_eq!(menu(5).step(3, true), 0);
        assert_eq!(menu(0).step(0, true), 0);
    }
}
