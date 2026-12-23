//! Tool calls in the transcript, collapsed into groups, and the working dots.
//!
//! Consecutive tool calls form one group, shown as a single row with a short
//! summary ("Read 3 files ›"). Expanded, the group lists one row per call, and
//! a call expands to its input and output.

use std::f32::consts::TAU;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Hsla, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px,
};
use margin_agent::events::ToolStatus;
use serde_json::Value;

use super::view::tool_title;
use super::{ChatItem, ChatPanel, PanelEditor, PermissionState, TEXT_QUIET};
use crate::theme::Tokens;

/// What a tool call did, worked out from its ACP kind and its input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallClass {
    WebSearch,
    FileSearch,
    Read,
    Edit,
    /// Margin's `save_draft`: the agent saved the untitled draft.
    Save,
    Execute,
    Fetch,
    Other,
    /// Claude Code's `ToolSearch`, which loads a tool's definition before the
    /// agent calls it. The summary leaves it out, so a web search reads as one.
    Setup,
}

/// Sorts a call by its ACP kind. Agents disagree on `search` and `fetch`:
/// Claude Code sends web searches as `fetch` with a quoted query, and file
/// searches (grep, glob) as `search`. So a query makes a web search, a URL a
/// fetch, and a pattern a file search. Margin's own MCP tools come as `other`
/// from some agents and are sorted by name.
pub fn classify(kind: &str, title: &str, input: Option<&str>) -> CallClass {
    let input: Option<Value> = input.and_then(|i| serde_json::from_str(i).ok());
    let has = |key: &str| input.as_ref().is_some_and(|v| v.get(key).is_some());
    let quoted = title.starts_with('"');
    if title == "ToolSearch" {
        return CallClass::Setup;
    }
    match kind {
        "search" if has("query") || quoted => CallClass::WebSearch,
        "search" => CallClass::FileSearch,
        "fetch" if !has("url") && (has("query") || quoted) => CallClass::WebSearch,
        "fetch" => CallClass::Fetch,
        "read" => CallClass::Read,
        "edit" | "delete" | "move" => CallClass::Edit,
        "execute" => CallClass::Execute,
        // Claude Code titles Margin's tools `margin: <name>`, other agents `mcp__margin__<name>`.
        _ if matches!(title, "mcp__margin__save_draft" | "margin: save_draft") => CallClass::Save,
        _ => match title.strip_prefix("mcp__margin__") {
            Some(name)
                if ["read", "get", "list", "find", "search"]
                    .iter()
                    .any(|verb| name.starts_with(verb)) =>
            {
                CallClass::Read
            }
            Some(_) => CallClass::Edit,
            None => CallClass::Other,
        },
    }
}

/// The word in front of a call's title in an expanded group, or `None`.
fn row_label(class: CallClass) -> Option<&'static str> {
    match class {
        CallClass::WebSearch => Some("Searched the web"),
        CallClass::FileSearch => Some("Searched"),
        CallClass::Read => Some("Read"),
        CallClass::Edit => Some("Edited"),
        CallClass::Save => Some("Saved"),
        CallClass::Execute => Some("Ran"),
        CallClass::Fetch => Some("Fetched"),
        CallClass::Other | CallClass::Setup => None,
    }
}

/// A call's title for its row: the query, the path or the command, without a
/// verb that repeats the row's label, and without the quotes around a query.
pub fn row_title(class: CallClass, title: &str, input: Option<&str>) -> String {
    if class == CallClass::Save {
        // The file the agent saved: the name from its `path` argument.
        return input
            .and_then(|input| serde_json::from_str::<Value>(input).ok())
            .and_then(|input| input.get("path")?.as_str().map(str::to_string))
            .and_then(|path| {
                std::path::Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "the draft".into());
    }
    let title = tool_title(title);
    let verb = match class {
        CallClass::Read => Some("Read "),
        CallClass::Edit => Some("Edit "),
        CallClass::Fetch => Some("Fetch "),
        _ => None,
    };
    let title = verb
        .and_then(|v| title.strip_prefix(v))
        .unwrap_or(&title)
        .trim();
    match class {
        CallClass::WebSearch => title
            .strip_prefix('"')
            .and_then(|t| t.split_once('"'))
            .map(|(query, rest)| format!("{query}{rest}"))
            .unwrap_or_else(|| title.to_string()),
        _ => title.to_string(),
    }
}

/// The group's summary: "Searched the web", "Read 3 files", "Used 4 tools".
/// `noun` names what the editor holds, for "Edited the board".
pub fn summary(classes: &[CallClass], noun: &str) -> String {
    let work: Vec<CallClass> = classes
        .iter()
        .copied()
        .filter(|c| *c != CallClass::Setup)
        .collect();
    let classes: &[CallClass] = if work.is_empty() { classes } else { &work };
    let n = classes.len();
    let Some(&first) = classes.first() else {
        return String::new();
    };
    let counted = |one: &str, many: &str| {
        if n == 1 {
            one.to_string()
        } else {
            format!("{many} {n} {}", plural(one))
        }
    };
    if classes.iter().any(|c| *c != first) {
        return format!("Used {n} tools");
    }
    match first {
        CallClass::WebSearch => "Searched the web".into(),
        CallClass::FileSearch => "Searched files".into(),
        CallClass::Read => counted("Read a file", "Read"),
        CallClass::Edit => format!("Edited the {noun}"),
        CallClass::Save => format!("Saved the {noun}"),
        CallClass::Execute => counted("Ran a command", "Ran"),
        CallClass::Fetch => counted("Fetched a page", "Fetched"),
        CallClass::Other | CallClass::Setup => counted("Used a tool", "Used"),
    }
}

/// "Read a file" gives "files": the plural of the phrase's last word.
fn plural(phrase: &str) -> String {
    let word = phrase.rsplit(' ').next().unwrap_or(phrase);
    format!("{word}s")
}

/// The number of failed calls, as the group row's suffix: " · 1 failed".
pub fn failed_suffix(failed: usize) -> Option<String> {
    (failed > 0).then(|| format!(" · {failed} failed"))
}

/// The most lines of a call's input or output an expanded call shows.
const MAX_LINES: usize = 40;

fn clip_lines(text: &str) -> String {
    let mut lines = text.lines();
    let shown: Vec<&str> = lines.by_ref().take(MAX_LINES).collect();
    let mut out = shown.join("\n");
    if lines.next().is_some() {
        out.push_str("\n…");
    }
    out
}

/// Three dots that pulse in turn, in `color`. They animate only while they are
/// on screen, at most 20 frames a second, and stand still with reduced motion.
pub fn working_dots(id: &str, color: Hsla) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(3.))
        .children((0..3).map(|n| {
            div().size(px(4.)).rounded_full().bg(color).with_animation(
                SharedString::from(format!("{id}-dot-{n}")),
                Animation::new(Duration::from_millis(1200))
                    .repeat_synced()
                    .with_max_fps(20.),
                move |dot, t| {
                    let wave = 0.5 + 0.5 * (TAU * (t - n as f32 / 3.)).cos();
                    dot.opacity(0.25 + 0.75 * wave)
                },
            )
        }))
        .into_any_element()
}

/// The tool group starting at `start`: the index after its last call. Thoughts and
/// plan updates between two calls stay inside the group (the transcript draws them
/// after the group's row); anything else, such as the agent's text, ends it.
pub fn group_end(items: &[ChatItem], start: usize) -> usize {
    let mut end = start;
    for (n, item) in items.iter().enumerate().skip(start) {
        match item {
            ChatItem::Tool { .. } => end = n + 1,
            ChatItem::Thought { .. } | ChatItem::Plan { .. } => {}
            _ => break,
        }
    }
    end
}

/// Every tool group as `start..end`, in order.
pub fn tool_groups(items: &[ChatItem]) -> Vec<std::ops::Range<usize>> {
    let mut groups = Vec::new();
    let mut ix = 0;
    while ix < items.len() {
        if matches!(items[ix], ChatItem::Tool { .. }) {
            let end = group_end(items, ix);
            groups.push(ix..end);
            ix = end;
        } else {
            ix += 1;
        }
    }
    groups
}

/// One call of a group, as the group draws it.
struct Call<'a> {
    ix: usize,
    class: CallClass,
    title: &'a str,
    status: ToolStatus,
    input: &'a Option<String>,
    output: &'a Option<String>,
    open: bool,
}

fn is_running(status: ToolStatus) -> bool {
    matches!(status, ToolStatus::Pending | ToolStatus::InProgress)
}

impl ChatPanel {
    /// What the editor holds, for the summary of an edit: "board" for the board
    /// editor, "file" otherwise.
    fn edit_noun(&self, cx: &App) -> String {
        match &self.editor {
            Some(PanelEditor::Extension(view)) => view
                .read(cx)
                .editor()
                .id
                .rsplit('.')
                .next()
                .filter(|word| word.chars().all(|c| c.is_ascii_lowercase()))
                .unwrap_or("file")
                .to_string(),
            _ => "file".into(),
        }
    }

    /// The index of the person's last message: rows after it belong to the turn.
    fn turn_start(&self) -> Option<usize> {
        self.items
            .iter()
            .rposition(|item| matches!(item, ChatItem::User { .. }))
    }

    /// Whether the group starting at `start` has a call running in the turn
    /// that runs now. A call a finished turn left open does not count.
    fn group_running(&self, start: usize, end: usize) -> bool {
        self.running
            && self.turn_start().is_none_or(|turn| start > turn)
            && self.items[start..end]
                .iter()
                .any(|item| matches!(item, ChatItem::Tool { status, .. } if is_running(*status)))
    }

    /// Whether the working dots show at the end of the transcript: a turn runs,
    /// no text is streaming in and no permission card waits for the person. They
    /// show under a tool group too, never inside its row.
    pub fn working_dots_visible(&self) -> bool {
        if !self.running {
            return false;
        }
        match self.items.last() {
            Some(ChatItem::Agent { .. }) => self
                .last_text_at
                .is_none_or(|at| at.elapsed() >= TEXT_QUIET),
            Some(ChatItem::Permission {
                state: PermissionState::Pending(_),
                ..
            }) => false,
            _ => true,
        }
    }

    /// The first index of the newest tool group.
    pub fn last_tool_group(&self) -> Option<usize> {
        tool_groups(&self.items).last().map(|group| group.start)
    }

    /// Each tool group's first index and its row text, such as
    /// "Searched the web · 1 failed", for tests.
    #[cfg(test)]
    pub fn tool_group_rows(&self, cx: &App) -> Vec<(usize, String)> {
        let mut rows = Vec::new();
        for group in tool_groups(&self.items) {
            let ix = group.start;
            let mut classes = Vec::new();
            let mut failed = 0;
            for item in &self.items[group] {
                if let ChatItem::Tool { class, status, .. } = item {
                    classes.push(*class);
                    failed += usize::from(*status == ToolStatus::Failed);
                }
            }
            let text =
                summary(&classes, &self.edit_noun(cx)) + &failed_suffix(failed).unwrap_or_default();
            rows.push((ix, text));
        }
        rows
    }

    /// Whether the tool group starting at `start` is expanded.
    #[cfg(test)]
    pub fn tool_group_open(&self, start: usize) -> bool {
        self.open_groups.contains(&start)
    }

    /// The tool calls `start..end`, as one collapsed or expanded group.
    pub fn render_tool_group(
        &self,
        start: usize,
        end: usize,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let calls: Vec<Call> = self.items[start..end]
            .iter()
            .enumerate()
            .filter_map(|(n, item)| match item {
                ChatItem::Tool {
                    title,
                    class,
                    status,
                    input,
                    output,
                    open,
                    ..
                } => Some(Call {
                    ix: start + n,
                    class: *class,
                    title,
                    status: *status,
                    input,
                    output,
                    open: *open,
                }),
                _ => None,
            })
            .collect();
        let classes: Vec<CallClass> = calls.iter().map(|c| c.class).collect();
        let failed = calls
            .iter()
            .filter(|c| c.status == ToolStatus::Failed)
            .count();
        let open = self.open_groups.contains(&start);
        let running = self.group_running(start, end);
        let header = div()
            .id(("tool-group", start))
            .debug_selector(|| format!("tool-group-{start}"))
            .flex()
            .items_center()
            .gap(px(5.))
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(t.text_2)
            .cursor_pointer()
            .hover(|s| s.text_color(t.text))
            .child(summary(&classes, &self.edit_noun(cx)))
            .when_some(failed_suffix(failed), |this, suffix| {
                this.child(
                    div()
                        .text_color(t.danger)
                        .child(suffix.trim_start().to_string()),
                )
            })
            .child(chevron(open, t))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_tool_group(start, cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().child(header))
            .when(open, |this| {
                this.child(
                    div()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .children(calls.into_iter().enumerate().map(|(n, call)| {
                            let Call {
                                ix,
                                class,
                                title,
                                status,
                                input,
                                output,
                                open,
                            } = call;
                            let row = div()
                                .id(("tool-call", ix))
                                .debug_selector(|| format!("tool-call-{ix}"))
                                .min_h(px(36.))
                                .px(px(12.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .cursor_pointer()
                                .hover(|s| s.bg(t.fill.opacity(0.5)))
                                .when_some(row_label(class), |this, label| {
                                    this.child(div().flex_none().text_color(t.text_3).child(label))
                                })
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(row_title(class, title, input.as_deref())),
                                )
                                .when(status == ToolStatus::Failed, |this| {
                                    this.child(
                                        div()
                                            .flex_none()
                                            .text_size(px(12.))
                                            .text_color(t.danger)
                                            .child("✕ Failed"),
                                    )
                                })
                                .child(div().flex_none().child(chevron(open, t)))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_tool_call(ix, cx)
                                    }),
                                );
                            div()
                                .flex()
                                .flex_col()
                                .when(n > 0, |this| this.border_t_1().border_color(t.border))
                                .child(row)
                                .when(open, |this| {
                                    this.child(call_details(input, output, status, running, t))
                                })
                        })),
                )
            })
            .into_any_element()
    }
}

/// A chevron pointing right when collapsed and down when expanded, in `text-3`. An icon, not a
/// glyph: "⌄" sits below the text's middle in SF Pro.
fn chevron(open: bool, t: &Tokens) -> AnyElement {
    gpui::svg()
        .path(if open {
            crate::assets::CHEVRON_DOWN
        } else {
            crate::assets::CHEVRON_RIGHT
        })
        .flex_none()
        .size(px(12.))
        .text_color(t.text_3)
        .into_any_element()
}

/// An expanded call: its input and its output, each in a small mono block.
fn call_details(
    input: &Option<String>,
    output: &Option<String>,
    status: ToolStatus,
    group_running: bool,
    t: &Tokens,
) -> AnyElement {
    // A call a stopped turn left open is not running any more.
    let running = group_running && is_running(status);
    let block = |label: &'static str, text: String, color: Hsla| {
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(div().text_size(px(11.)).text_color(t.text_3).child(label))
            .child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(5.))
                    .bg(t.fill)
                    .font_family(t.mono_font.clone())
                    .text_size(px(11.5))
                    .line_height(px(16.))
                    .text_color(color)
                    .child(text),
            )
    };
    let output_text = match (output, status) {
        (Some(text), _) => Some(clip_lines(text)),
        (None, _) if running => Some("Running…".into()),
        (None, _) => None,
    };
    let output_color = if status == ToolStatus::Failed {
        t.danger
    } else {
        t.text_2
    };
    div()
        .px(px(12.))
        .pb(px(10.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .when_some(input.as_deref(), |this, text| {
            this.child(block("Input", clip_lines(text), t.text_2))
        })
        .when_some(output_text, |this, text| {
            this.child(block("Output", text, output_color))
        })
        .when(input.is_none() && output.is_none() && !running, |this| {
            this.child(
                div()
                    .text_size(px(12.))
                    .text_color(t.text_3)
                    .child("The agent sent no input or output for this call."),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_are_sorted_by_kind_and_input() {
        use CallClass::*;
        assert_eq!(classify("search", "\"rust gpui\"", None), WebSearch);
        assert_eq!(classify("search", "q", Some(r#"{"query":"x"}"#)), WebSearch);
        assert_eq!(
            classify("search", "grep foo", Some(r#"{"pattern":"foo"}"#)),
            FileSearch
        );
        // Claude Code's WebSearch and WebFetch both come as `fetch`.
        assert_eq!(
            classify("fetch", "\"news today\"", Some(r#"{"query":"news today"}"#)),
            WebSearch
        );
        assert_eq!(
            classify(
                "fetch",
                "Fetch https://x.org",
                Some(r#"{"url":"https://x.org"}"#)
            ),
            Fetch
        );
        assert_eq!(classify("read", "Read a.md", None), Read);
        assert_eq!(classify("edit", "Edit a.md", None), Edit);
        assert_eq!(classify("execute", "ls", None), Execute);
        assert_eq!(classify("think", "Task", None), Other);
        assert_eq!(classify("other", "mcp__margin__read_document", None), Read);
        assert_eq!(classify("other", "mcp__margin__replace_text", None), Edit);
        assert_eq!(classify("other", "mcp__web__lookup", None), Other);
        assert_eq!(
            classify(
                "other",
                "ToolSearch",
                Some(r#"{"query":"select:WebSearch"}"#)
            ),
            Setup
        );
    }

    #[test]
    fn summaries_count_by_kind_and_fall_back_to_tools() {
        use CallClass::*;
        assert_eq!(
            summary(&[WebSearch, WebSearch, WebSearch], "file"),
            "Searched the web"
        );
        assert_eq!(summary(&[Read], "file"), "Read a file");
        assert_eq!(summary(&[Read, Read, Read], "file"), "Read 3 files");
        assert_eq!(summary(&[Edit, Edit], "board"), "Edited the board");
        assert_eq!(summary(&[Execute, Execute], "file"), "Ran 2 commands");
        assert_eq!(summary(&[Execute], "file"), "Ran a command");
        assert_eq!(summary(&[Fetch, Fetch], "file"), "Fetched 2 pages");
        assert_eq!(summary(&[Other], "file"), "Used a tool");
        assert_eq!(
            summary(&[Read, Edit, Execute, Other], "file"),
            "Used 4 tools"
        );
        // Claude Code loads WebSearch with ToolSearch first; the group still reads as a search.
        assert_eq!(
            summary(&[Setup, WebSearch, WebSearch], "file"),
            "Searched the web"
        );
        assert_eq!(summary(&[Setup], "file"), "Used a tool");
        assert_eq!(failed_suffix(0), None);
        assert_eq!(failed_suffix(1).as_deref(), Some(" · 1 failed"));
    }

    #[test]
    fn row_titles_drop_repeated_verbs_and_quotes() {
        use CallClass::*;
        assert_eq!(row_title(WebSearch, "\"grid calls\"", None), "grid calls");
        assert_eq!(
            row_title(WebSearch, "\"grid\" (allowed: a.org)", None),
            "grid (allowed: a.org)"
        );
        assert_eq!(row_title(Read, "Read src/main.rs", None), "src/main.rs");
        assert_eq!(
            row_title(Fetch, "Fetch https://x.org", None),
            "https://x.org"
        );
        assert_eq!(row_title(Execute, "cargo test", None), "cargo test");
        assert_eq!(
            row_title(Edit, "mcp__margin__insert_text", None),
            "Insert text"
        );
        // A save reads as "Saved Weekly notes.md".
        let save = "mcp__margin__save_draft";
        assert_eq!(classify("other", save, None), Save);
        assert_eq!(classify("other", "margin: save_draft", None), Save);
        assert_eq!(
            row_title(
                Save,
                save,
                Some(r#"{"path":"/Users/me/Notes/Weekly notes.md"}"#)
            ),
            "Weekly notes.md"
        );
        assert_eq!(row_title(Save, save, None), "the draft");
        assert_eq!(summary(&[Save], "file"), "Saved the file");
    }

    fn call(title: &str) -> ChatItem {
        ChatItem::Tool {
            id: title.into(),
            title: title.into(),
            kind: "fetch".into(),
            class: CallClass::WebSearch,
            status: ToolStatus::Completed,
            input: None,
            output: None,
            open: false,
        }
    }

    fn thought() -> ChatItem {
        ChatItem::Thought {
            text: "Thinking".into(),
            open: false,
        }
    }

    #[test]
    fn thoughts_between_calls_stay_in_the_group_and_text_splits_it() {
        let items = vec![
            call("a"),
            thought(),
            call("b"),
            thought(),
            ChatItem::Agent { text: "So".into() },
            call("c"),
        ];
        // The thought after the last call is not part of the group.
        assert_eq!(tool_groups(&items), [0..3, 5..6]);
    }

    #[test]
    fn long_input_is_clipped_to_forty_lines() {
        let text: String = (0..50).map(|n| format!("{n}\n")).collect();
        let clipped = clip_lines(&text);
        assert_eq!(clipped.lines().count(), 41);
        assert!(clipped.ends_with('…'));
        assert_eq!(clip_lines("a\nb"), "a\nb");
    }
}
