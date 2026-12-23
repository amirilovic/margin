//! The start screen, shown when the window has no tabs, as in `designs/17-start-screen.png`: a
//! header with the logo and the Open file and New file buttons, a filter, type chips with
//! counts, the recent files in a bordered list of two-line rows, and a footer with the drop hint
//! and Settings. The first row is highlighted when the screen opens; arrows move the highlight
//! and Return opens it. With no recent files the list's place shows the dashed drop area.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder, px,
};
use gpui_component::input::{self, Input, InputEvent, InputState};

use super::{MarginWindow, file_name};
use crate::icons;
use crate::session::RecentFile;
use crate::settings_view::Section;
use crate::theme::Tokens;

/// The type chips, in the order they show. Only those with a file in the list appear.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileGroup {
    Markdown,
    Text,
    Code,
    Html,
    Documents,
    Spreadsheets,
    Presentations,
    Pdf,
    Images,
    Media,
    Boards,
    Other,
}

impl FileGroup {
    pub fn of(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match extension.as_str() {
            "md" | "markdown" => Self::Markdown,
            "txt" | "text" | "log" => Self::Text,
            "html" | "htm" => Self::Html,
            "rs" | "toml" | "json" | "jsonc" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts"
            | "cts" | "tsx" | "py" | "pyi" | "sh" | "bash" | "zsh" | "css" | "yaml" | "yml"
            | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "rb" | "swift" | "kt" | "sql" | "xml" => {
                Self::Code
            }
            "docx" | "doc" | "odt" | "rtf" | "pages" => Self::Documents,
            "xlsx" | "xls" | "csv" | "ods" | "numbers" => Self::Spreadsheets,
            "pptx" | "ppt" | "odp" | "key" => Self::Presentations,
            "pdf" => Self::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "heic"
            | "heif" | "svg" => Self::Images,
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "avi" | "mp3" | "m4a" | "aac" | "wav"
            | "aif" | "aiff" | "aifc" | "flac" | "caf" | "ogg" | "opus" => Self::Media,
            "figcraft" | "fig" | "jam" => Self::Boards,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Text => "Text",
            Self::Code => "Code",
            Self::Html => "HTML",
            Self::Documents => "Documents",
            Self::Spreadsheets => "Spreadsheets",
            Self::Presentations => "Presentations",
            Self::Pdf => "PDF",
            Self::Images => "Images",
            Self::Media => "Video and audio",
            Self::Boards => "Boards",
            Self::Other => "Other",
        }
    }
}

/// One recent file as the list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct RecentRow {
    pub path: PathBuf,
    pub name: String,
    /// The folder, with the home folder as `~`.
    pub folder: String,
    pub opened: Option<u64>,
    pub group: FileGroup,
}

/// The recent files that are still on disk, newest first.
pub fn present_rows(recent: &[RecentFile], exists: impl Fn(&Path) -> bool) -> Vec<RecentRow> {
    recent
        .iter()
        .filter(|r| exists(&r.path))
        .map(|r| RecentRow {
            name: file_name(&r.path),
            folder: r.path.parent().map(home_relative).unwrap_or_default(),
            opened: r.opened,
            group: FileGroup::of(&r.path),
            path: r.path.clone(),
        })
        .collect()
}

/// The chips for `rows`: one per type present, in [`FileGroup`] order.
pub fn groups(rows: &[RecentRow]) -> Vec<FileGroup> {
    let mut groups: Vec<FileGroup> = rows.iter().map(|r| r.group).collect();
    groups.sort();
    groups.dedup();
    groups
}

/// How many rows each type has, in [`FileGroup`] order, for the chips' counts.
pub fn group_counts(rows: &[RecentRow]) -> Vec<(FileGroup, usize)> {
    groups(rows)
        .into_iter()
        .map(|g| (g, rows.iter().filter(|r| r.group == g).count()))
        .collect()
}

/// The rows whose name or folder contains `query`, ignoring case, of type `group` when one is
/// chosen.
pub fn filter_rows(rows: &[RecentRow], query: &str, group: Option<FileGroup>) -> Vec<RecentRow> {
    let query = query.trim().to_lowercase();
    rows.iter()
        .filter(|r| group.is_none_or(|g| r.group == g))
        .filter(|r| {
            query.is_empty()
                || r.name.to_lowercase().contains(&query)
                || r.folder.to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

/// `~` and `~/…` for the home folder and what is in it.
fn home_relative(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = path.strip_prefix(&home)
    {
        if rest.as_os_str().is_empty() {
            return "~".into();
        }
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// A moment in local time, to the minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i64,
    /// 1 to 12.
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl LocalTime {
    /// `secs` since the Unix epoch in the Mac's time zone.
    pub fn from_unix(secs: u64) -> Option<Self> {
        let time = libc::time_t::try_from(secs).ok()?;
        // SAFETY: localtime_r only writes the `tm` it is given, which is a plain C struct that
        // zeroed memory initialises.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&time, &mut tm).is_null() {
                return None;
            }
            tm
        };
        Some(Self {
            year: i64::from(tm.tm_year) + 1900,
            month: u32::try_from(tm.tm_mon + 1).ok()?,
            day: u32::try_from(tm.tm_mday).ok()?,
            hour: u32::try_from(tm.tm_hour).ok()?,
            minute: u32::try_from(tm.tm_min).ok()?,
        })
    }

    /// Days since 1970-01-01 of this date (Howard Hinnant's `days_from_civil`).
    fn day_number(self) -> i64 {
        let month = i64::from(self.month);
        let year = if month <= 2 { self.year - 1 } else { self.year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let shifted_month = (month + 9) % 12;
        let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(self.day) - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// When a file was last opened, as the list says it: "Today 14:20", "Yesterday", "3 Dec", or
/// "3 Dec 2025" in another year.
pub fn when_label(then: LocalTime, now: LocalTime) -> String {
    let days = now.day_number() - then.day_number();
    let month = MONTHS
        .get(then.month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    match days {
        // A time ahead of the clock counts as today.
        ..=0 => format!("Today {:02}:{:02}", then.hour, then.minute),
        1 => "Yesterday".into(),
        _ if then.year == now.year => format!("{} {month}", then.day),
        _ => format!("{} {month} {}", then.day, then.year),
    }
}

fn opened_label(opened: Option<u64>) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(when_label(
        LocalTime::from_unix(opened?)?,
        LocalTime::from_unix(now)?,
    ))
}

/// The start screen's state.
pub(super) struct StartScreen {
    pub(super) filter: Entity<InputState>,
    /// The type chip that is on; `None` is All.
    pub(super) group: Option<FileGroup>,
    /// The highlighted row of the filtered list, for the arrow keys and Return. The first row is
    /// the default.
    pub(super) highlight: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl StartScreen {
    pub(super) fn new(window: &mut Window, cx: &mut Context<MarginWindow>) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter recent files by name or folder")
        });
        let subscription = cx.subscribe_in(
            &filter,
            window,
            |this: &mut MarginWindow, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.reset_start_highlight();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_highlighted(window, cx),
                _ => {}
            },
        );
        Self {
            filter,
            group: None,
            highlight: 0,
            scroll: ScrollHandle::new(),
            _subscription: subscription,
        }
    }
}

impl MarginWindow {
    /// The recent files that are still on disk, newest first.
    pub fn recent_rows(&self) -> Vec<RecentRow> {
        present_rows(&self.recent, Path::exists)
    }

    /// The rows the start screen lists now, after the filter and the chip.
    pub fn start_rows(&self, cx: &gpui::App) -> Vec<RecentRow> {
        let rows = self.recent_rows();
        let group = self.start_group(&rows);
        let query = self.start.filter.read(cx).value();
        filter_rows(&rows, &query, group)
    }

    /// The chip that is on, when files of its type are still listed.
    fn start_group(&self, rows: &[RecentRow]) -> Option<FileGroup> {
        self.start
            .group
            .filter(|g| rows.iter().any(|r| r.group == *g))
    }

    /// The highlighted row of the filtered list, `None` when the list is empty.
    pub fn start_highlight(&self, cx: &gpui::App) -> Option<usize> {
        let len = self.start_rows(cx).len();
        (len > 0).then(|| self.start.highlight.min(len - 1))
    }

    /// How far the list is scrolled, for tests.
    #[cfg(test)]
    pub(super) fn start_scroll_offset(&self) -> gpui::Point<gpui::Pixels> {
        self.start.scroll.offset()
    }

    /// Highlights the first row again and scrolls the list to the top.
    fn reset_start_highlight(&mut self) {
        self.start.highlight = 0;
        self.start.scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    /// Turns a type chip on; `None` is All.
    pub fn set_start_group(&mut self, group: Option<FileGroup>, cx: &mut Context<Self>) {
        self.start.group = group;
        self.reset_start_highlight();
        cx.notify();
    }

    /// Sets the filter's text, as typing does.
    pub fn set_start_filter(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.start
            .filter
            .update(cx, |state, cx| state.set_value(text, window, cx));
        self.reset_start_highlight();
        cx.notify();
    }

    /// ⌘F on the start screen.
    pub(super) fn focus_start_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start
            .filter
            .update(cx, |state, cx| state.focus(window, cx));
    }

    /// Moves the highlight one row down or up.
    fn move_start_highlight(&mut self, down: bool, cx: &mut Context<Self>) {
        let len = self.start_rows(cx).len();
        if len > 0 {
            let at = self.start.highlight.min(len - 1);
            let next = if down {
                (at + 1).min(len - 1)
            } else {
                at.saturating_sub(1)
            };
            self.start.highlight = next;
            self.start.scroll.scroll_to_item(next);
        }
        cx.notify();
    }

    /// Opens the highlighted file, which is the newest one until an arrow moves it.
    fn open_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.start_rows(cx);
        if let Some(row) = rows.get(self.start.highlight.min(rows.len().saturating_sub(1))) {
            self.reset_start_highlight();
            self.open_paths(vec![row.path.clone()], window, cx);
        }
    }

    /// Keys on the start screen while the window itself has focus: arrows, Return, Escape, and
    /// typing, which goes to the filter.
    pub(super) fn start_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_file_menu.is_some()
            || self.settings_dialog.is_some()
            || self.pi_dialog.is_some()
            || self.recent_rows().is_empty()
        {
            return;
        }
        let keys = &event.keystroke;
        let plain = !keys.modifiers.platform && !keys.modifiers.control && !keys.modifiers.alt;
        match keys.key.as_str() {
            "down" | "up" if plain => self.move_start_highlight(keys.key == "down", cx),
            "enter" if plain => self.open_highlighted(window, cx),
            _ => {
                // A key with no character attached (as synthetic input sends) types its name
                // when that is one character.
                let fallback = (keys.key.chars().count() == 1).then_some(keys.key.as_str());
                let typed = keys
                    .key_char
                    .as_deref()
                    .or(fallback)
                    .filter(|_| plain)
                    .filter(|c| !c.is_empty() && !c.chars().any(char::is_control));
                let Some(text) = typed else { return };
                let text = text.to_string();
                self.start.filter.update(cx, |state, cx| {
                    state.focus(window, cx);
                    state.insert(text, window, cx);
                });
            }
        }
        cx.stop_propagation();
    }

    pub(super) fn render_start(&mut self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.recent_rows();
        let empty = rows.is_empty();
        let header = self.render_start_header(t, cx);
        let body = if empty {
            empty_drop_area(t)
        } else {
            self.render_recent(&rows, t, cx)
        };
        div()
            .id("start-screen")
            .debug_selector(|| "start-screen".into())
            .flex_1()
            .min_h_0()
            .bg(t.bg_editor)
            .flex()
            .justify_center()
            .px(px(32.))
            .child(
                div()
                    .w_full()
                    .max_w(px(720.))
                    .h_full()
                    .pt(px(40.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(header)
                            .child(body),
                    )
                    .child(self.render_start_footer(empty, t, cx)),
            )
            .into_any_element()
    }

    /// The logo, the title and the two buttons.
    fn render_start_header(&mut self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let new_file = start_button("new-file", "New file", "⌘N", t.fill, t.text, t.text_2, t)
            .hover({
                let hover = t.fill_strong;
                move |s| s.bg(hover)
            })
            .child(
                gpui::svg()
                    .path(crate::assets::CHEVRON_DOWN)
                    .size(px(10.))
                    .flex_none()
                    .text_color(t.text_2),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.press_new_file(event, window, cx)
                }),
            );
        let open_file = start_button(
            "open-file",
            "Open file",
            "⌘O",
            t.accent,
            gpui::white(),
            gpui::white().opacity(0.8),
            t,
        )
        .hover({
            let hover = t.accent.opacity(0.9);
            move |s| s.bg(hover)
        })
        .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx)));
        div()
            .id("start-header")
            .debug_selector(|| "start-header".into())
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(logo(t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child("Open a file"),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(t.text_2)
                            .child("Each file opens in its own tab, with a chat beside it."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .relative()
                            .child(new_file)
                            .children(self.new_file_menu_at(px(30.), t, cx)),
                    )
                    .child(open_file),
            )
            .into_any_element()
    }

    /// The drop hint on the left (with recent files) and Settings on the right.
    fn render_start_footer(
        &mut self,
        empty: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hover = t.fill;
        div()
            .id("start-footer")
            .debug_selector(|| "start-footer".into())
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(16.))
            .border_t_1()
            .border_color(t.border)
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(t.text_2)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .when(!empty, |this| {
                        this.child("Or drop a file anywhere in this window.")
                    }),
            )
            .child(
                div()
                    .id("start-settings")
                    .debug_selector(|| "start-settings".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .px(px(4.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child("Settings")
                    .child(div().font_family(t.mono_font.clone()).child("⌘,"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(Section::Appearance, window, cx)
                    })),
            )
            .into_any_element()
    }

    fn render_recent(
        &mut self,
        rows: &[RecentRow],
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group = self.start_group(rows);
        let query = self.start.filter.read(cx).value();
        let shown = filter_rows(rows, &query, group);
        let highlight = self.start.highlight.min(shown.len().saturating_sub(1));
        let chip = |id: SharedString,
                    label: &'static str,
                    count: usize,
                    on: bool,
                    value: Option<FileGroup>| {
            let fill = t.fill;
            let selector = id.to_string();
            div()
                .id(id)
                .debug_selector(move || selector)
                .h(px(22.))
                .px(px(8.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .rounded(px(4.))
                .text_size(px(12.))
                .line_height(px(16.))
                .cursor_pointer()
                .when(on, |this| {
                    this.bg(t.fill_strong)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!on, |this| {
                    this.text_color(t.text_2).hover(move |s| s.bg(fill))
                })
                .child(label)
                .child(
                    div()
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(t.text_2)
                        .child(count.to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_start_group(value, cx)))
        };
        let mut chips = vec![chip(
            "chip-All".into(),
            "All",
            rows.len(),
            group.is_none(),
            None,
        )];
        for (g, count) in group_counts(rows) {
            chips.push(chip(
                format!("chip-{}", g.label()).into(),
                g.label(),
                count,
                group == Some(g),
                Some(g),
            ));
        }
        let filter = div()
            .id("recent-filter")
            .h(px(26.))
            .w_full()
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(t.bg_editor)
            .border_1()
            .border_color(t.border_strong)
            .text_size(px(13.))
            // The filter's arrows, Return and Escape act on the list.
            .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| {
                this.move_start_highlight(true, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| {
                this.move_start_highlight(false, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                if this.start.filter.read(cx).value().is_empty() {
                    this.focus.focus(window, cx);
                } else {
                    this.set_start_filter("", window, cx);
                }
                cx.stop_propagation();
            }))
            .child(
                gpui::svg()
                    .path(crate::assets::SEARCH)
                    .size(px(11.))
                    .flex_none()
                    .text_color(t.text_2),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.start.filter).appearance(false)),
            );
        let last = shown.len().saturating_sub(1);
        let list: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(ix, row)| self.recent_row(ix, row, ix == highlight, ix == last, t, cx))
            .collect();
        let list = if list.is_empty() {
            div()
                .px(px(8.))
                .text_size(px(12.5))
                .text_color(t.text_3)
                .child("No recent file matches.")
                .into_any_element()
        } else {
            div()
                .id("recent-list")
                .debug_selector(|| "recent-list".into())
                .flex_shrink(1.)
                .min_h_0()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(t.border)
                .overflow_y_scroll()
                .track_scroll(&self.start.scroll)
                .children(list)
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .mt(px(24.))
                    .mb(px(12.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(filter)
                    .child(div().flex().flex_wrap().gap(px(4.)).children(chips)),
            )
            .child(list)
            .into_any_element()
    }

    fn recent_row(
        &self,
        ix: usize,
        row: &RecentRow,
        lit: bool,
        last: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let b = icons::badge_for(&row.path);
        let path = row.path.clone();
        let fill = t.fill;
        div()
            .id(("recent", ix))
            .debug_selector(move || format!("recent-row-{ix}"))
            .flex_none()
            .h(px(51.))
            .pl(px(10.))
            .pr(px(12.))
            .flex()
            .items_center()
            .gap(px(10.))
            .when(!last, |this| this.border_b_1().border_color(t.border))
            .cursor_pointer()
            .when(lit, |this| this.bg(t.selection))
            .when(!lit, |this| this.hover(move |s| s.bg(fill)))
            .child(file_badge(b.letter, b.color))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(move || format!("recent-name-{ix}"))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(t.text)
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(t.text_2)
                            .child(row.folder.clone()),
                    ),
            )
            .children(opened_label(row.opened).map(|label| {
                div()
                    .debug_selector(move || format!("recent-opened-{ix}"))
                    .flex_none()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(t.text_2)
                    .child(label)
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.reset_start_highlight();
                this.open_paths(vec![path.clone()], window, cx);
            }))
            .into_any_element()
    }
}

/// A 26 px header button: label and key hint, in the given colours.
fn start_button(
    id: &'static str,
    label: &'static str,
    key: &'static str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    key_color: gpui::Hsla,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(26.))
        .px(px(10.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .rounded(px(6.))
        .bg(bg)
        .cursor_pointer()
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(18.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(label),
        )
        .child(
            div()
                .font_family(t.mono_font.clone())
                .text_size(px(11.))
                .text_color(key_color)
                .child(key),
        )
}

/// A file's badge as the start screen draws it: 26 px with a 13 px letter.
fn file_badge(letter: &'static str, color: gpui::Hsla) -> impl IntoElement {
    div()
        .size(px(26.))
        .flex_none()
        .rounded(px(6.))
        .bg(color)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .font_weight(FontWeight::BOLD)
        .text_color(gpui::white())
        .child(letter)
}

/// The Margin mark: a page with a purple margin bar, as in the start screen design.
fn logo(t: &Tokens) -> impl IntoElement {
    div()
        .relative()
        .size(px(36.))
        .flex_none()
        .rounded(px(9.))
        .bg(gpui::rgb(0x1c1c1e))
        .child(
            div()
                .absolute()
                .left(px(9.))
                .top(px(7.))
                .w(px(18.))
                .h(px(22.))
                .rounded(px(2.5))
                .bg(gpui::white()),
        )
        .child(
            div()
                .absolute()
                .left(px(29.))
                .top(px(10.))
                .w(px(4.))
                .h(px(15.))
                .rounded(px(1.5))
                .bg(gpui::rgb(0xbf5af2)),
        )
        // The outline keeps the dark tile visible on the dark background.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(9.))
                .border_1()
                .border_color(t.border_strong),
        )
}

/// The drop area shown when there are no recent files. The whole window takes the drop.
fn empty_drop_area(t: &Tokens) -> AnyElement {
    let badges = ["a.md", "a.rs", "a.html", "a.png"].map(|name| {
        let b = icons::badge_for(Path::new(name));
        file_badge(b.letter, b.color)
    });
    div()
        .id("drop-zone")
        .debug_selector(|| "drop-zone".into())
        .mt(px(24.))
        .w_full()
        .h(px(320.))
        .flex_none()
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(t.border_strong)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(16.))
        .text_color(t.text_2)
        .text_size(px(12.))
        .line_height(px(16.))
        .child(div().flex().gap(px(8.)).children(badges))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child("Drop a file anywhere in this window"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_center()
                        .child("Markdown, code, HTML, images, video and audio open right away.")
                        .child(div().child(
                            "Add extensions in Settings for Word, Excel, PowerPoint and PDF files.",
                        )),
                ),
        )
        .child(div().child("Files you open will be listed here."))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn at(year: i64, month: u32, day: u32, hour: u32, minute: u32) -> LocalTime {
        LocalTime {
            year,
            month,
            day,
            hour,
            minute,
        }
    }

    #[test]
    fn opened_times_read_today_yesterday_or_the_date() {
        let now = at(2026, 12, 22, 16, 5);
        assert_eq!(when_label(at(2026, 12, 22, 14, 20), now), "Today 14:20");
        assert_eq!(when_label(at(2026, 12, 21, 23, 59), now), "Yesterday");
        assert_eq!(when_label(at(2026, 12, 3, 9, 0), now), "3 Dec");
        assert_eq!(when_label(at(2025, 12, 3, 9, 0), now), "3 Dec 2025");
        // Across a year and a month boundary.
        assert_eq!(
            when_label(at(2025, 12, 31, 22, 0), at(2026, 1, 1, 8, 0)),
            "Yesterday"
        );
        assert_eq!(
            when_label(at(2026, 2, 28, 22, 0), at(2026, 3, 1, 8, 0)),
            "Yesterday"
        );
        assert_eq!(when_label(at(2026, 12, 23, 1, 0), now), "Today 01:00");
    }

    #[test]
    fn counts_follow_the_rows_and_ignore_the_filter() {
        let recent: Vec<RecentFile> = ["/w/a.md", "/w/b.md", "/w/c.rs", "/w/d.md", "/w/e.pdf"]
            .iter()
            .map(|p| RecentFile {
                path: PathBuf::from(p),
                opened: None,
            })
            .collect();
        let rows = present_rows(&recent, |_| true);
        assert_eq!(
            group_counts(&rows),
            [
                (FileGroup::Markdown, 3),
                (FileGroup::Code, 1),
                (FileGroup::Pdf, 1)
            ]
        );
        // Filtering narrows the list but not the counts of the rows it was taken from.
        assert_eq!(filter_rows(&rows, "a", None).len(), 1);
        assert_eq!(group_counts(&rows)[0], (FileGroup::Markdown, 3));
        assert!(group_counts(&[]).is_empty());
    }

    #[test]
    fn rows_filter_by_name_or_folder_and_by_type() {
        let recent: Vec<RecentFile> = [
            "/w/plans/budget.xlsx",
            "/w/notes/plan.md",
            "/w/notes/todo.md",
            "/w/src/main.rs",
            "/w/gone.md",
        ]
        .iter()
        .map(|p| RecentFile {
            path: PathBuf::from(p),
            opened: None,
        })
        .collect();
        let rows = present_rows(&recent, |p| !p.ends_with("gone.md"));
        assert_eq!(rows.len(), 4);
        assert_eq!(
            groups(&rows),
            [
                FileGroup::Markdown,
                FileGroup::Code,
                FileGroup::Spreadsheets
            ]
        );
        let names = |rows: Vec<RecentRow>| rows.into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(
            names(filter_rows(&rows, "PLAN", None)),
            ["budget.xlsx", "plan.md"]
        );
        assert_eq!(
            names(filter_rows(&rows, "plan", Some(FileGroup::Markdown))),
            ["plan.md"]
        );
        assert!(filter_rows(&rows, "zzz", None).is_empty());
        assert_eq!(filter_rows(&rows, "", None).len(), 4);
    }
}
