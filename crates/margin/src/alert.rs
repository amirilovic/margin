//! Text for alerts. On Linux GPUI draws the alert itself, in a box 288 px wide. Its headline wraps at
//! spaces, but its detail does not wrap at all, and a word wider than the box is cut off at the
//! right edge. `fit_message` and `fit_detail` break the text so nothing is cut. The Mac's own
//! alert wraps, and so does Windows', so there they return the text unchanged.
//!
//! GPUI gives no text width before it draws, so widths are estimates: each character has a width
//! in em from a table for the UI's sans-serif face, and the limits below were measured from
//! screenshots of the alerts on Wayland and X11 (`scripts/linux/steps/alerts.sh`).

use gpui::{App, PromptButton, PromptLevel, Window};

/// The widest line of an alert's detail that fits in the box, in em of the table in `em`. A line
/// of 38 characters of path text (18.2 em) fits, 39 (18.8 em) is cut, and a line of 36 characters
/// of shell text (19.6 em) is cut. The unit tests of the alert builders use this number.
pub const DETAIL_EM: f32 = 18.3;

/// The widest word of an alert's headline that fits, in em. The headline wraps at spaces, and 30
/// characters of text (15.2 em) fit on one line.
pub const MESSAGE_EM: f32 = 15.0;

/// Whether this platform draws alerts with GPUI's own box. Tests keep the text as written, so they
/// can compare it; `wrap` and `break_long_words` are tested on their own.
fn breaks_lines() -> bool {
    cfg!(all(target_os = "linux", not(test)))
}

/// The detail of an alert, broken into lines that fit where the platform needs it.
pub fn fit_detail(text: &str) -> String {
    if breaks_lines() {
        wrap(text, DETAIL_EM)
    } else {
        text.to_string()
    }
}

/// The headline of an alert, with any word wider than the box broken where the platform needs it.
pub fn fit_message(text: &str) -> String {
    if breaks_lines() {
        break_long_words(text, MESSAGE_EM)
    } else {
        text.to_string()
    }
}

/// `Window::prompt` with the text fitted to the alert box.
pub fn prompt<T>(
    window: &mut Window,
    level: PromptLevel,
    message: &str,
    detail: Option<&str>,
    answers: &[T],
    cx: &mut App,
) -> futures::channel::oneshot::Receiver<usize>
where
    T: Clone + Into<PromptButton>,
{
    let message = fit_message(message);
    let detail = detail.map(fit_detail);
    window.prompt(level, &message, detail.as_deref(), answers, cx)
}

/// The width of one character in em, for the UI's sans-serif face. Close enough to place a line
/// break, and a little generous for wide capitals.
fn em(c: char) -> f32 {
    match c {
        'i' | 'l' | 'j' => 0.24,
        '.' | ',' | ':' | ';' | '\'' | '|' | '!' | 'I' => 0.3,
        '"' | '-' => 0.4,
        '/' => 0.38,
        '(' | ')' | '[' | ']' => 0.35,
        'f' | 't' => 0.37,
        'r' => 0.4,
        ' ' => 0.28,
        'a' | 'c' | 'e' | 's' | 'z' => 0.55,
        'k' | 'v' | 'x' | 'y' => 0.54,
        'm' | 'M' | 'W' => 0.9,
        'w' => 0.8,
        '_' => 0.5,
        '~' | '=' => 0.6,
        '@' => 1.0,
        'A'..='Z' => 0.7,
        '0'..='9' => 0.62,
        '$' => 0.63,
        _ => 0.6,
    }
}

/// The width of `text` in em.
pub fn width(text: &str) -> f32 {
    text.chars().map(em).sum()
}

/// The width of the widest line of `text`, in em.
pub fn widest_line(text: &str) -> f32 {
    text.lines().map(width).fold(0.0, f32::max)
}

/// The width of the widest word of `text`, in em.
pub fn widest_word(text: &str) -> f32 {
    text.split_whitespace().map(width).fold(0.0, f32::max)
}

/// `text` with every word wider than `limit` em broken into pieces on lines of their own. The
/// spaces and line breaks of the rest stay, for a box that wraps at spaces itself.
pub fn break_long_words(text: &str, limit: f32) -> String {
    text.split('\n')
        .map(|line| {
            line.split(' ')
                .map(|word| {
                    if width(word) > limit {
                        break_word(word, limit).join("\n")
                    } else {
                        word.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Breaks `text` into lines of at most `limit` em. Line breaks and blank lines in the text stay. A
/// line breaks at spaces. A word wider than a line, such as a path, breaks after a `/`, and only
/// when it has none that fits, in the middle.
pub fn wrap(text: &str, limit: f32) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let mut current = String::new();
        for word in line.split(' ') {
            if word.is_empty() {
                continue;
            }
            if width(word) > limit {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
                let mut pieces = break_word(word, limit);
                current = pieces.pop().unwrap_or_default();
                out.extend(pieces);
            } else if current.is_empty() {
                current = word.to_string();
            } else if width(&current) + em(' ') + width(word) <= limit {
                current.push(' ');
                current.push_str(word);
            } else {
                out.push(std::mem::replace(&mut current, word.to_string()));
            }
        }
        out.push(current);
    }
    out.join("\n")
}

/// The pieces of a word wider than `limit`: cut after `/` where it can, otherwise anywhere.
fn break_word(word: &str, limit: f32) -> Vec<String> {
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();
    for part in word.split_inclusive('/') {
        if width(&current) + width(part) <= limit {
            current.push_str(part);
            continue;
        }
        if !current.is_empty() {
            pieces.push(std::mem::take(&mut current));
        }
        for c in part.chars() {
            if width(&current) + em(c) > limit {
                pieces.push(std::mem::take(&mut current));
            }
            current.push(c);
        }
    }
    if !current.is_empty() {
        pieces.push(current);
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_measured_lines_come_out_as_measured() {
        assert!(width("~/.local/share/applications/margin.des") <= DETAIL_EM);
        assert!(width("~/.local/share/applications/margin.desk") > DETAIL_EM);
        assert!(width("export PATH=\"$HOME/.local/bin:$PATH\"") > DETAIL_EM);
        assert!(width("Installed the margin command a") <= MESSAGE_EM + 0.5);
    }

    #[test]
    fn short_text_stays_as_written() {
        assert_eq!(wrap("Added Margin.", DETAIL_EM), "Added Margin.");
        assert_eq!(wrap("one\n\ntwo", DETAIL_EM), "one\n\ntwo");
        assert_eq!(
            break_long_words("Added Margin to the applications menu.", MESSAGE_EM),
            "Added Margin to the applications menu."
        );
    }

    #[test]
    fn words_break_at_spaces() {
        let lines = wrap("The update-desktop-database command was not found", 13.0);
        assert!(widest_line(&lines) <= 13.0, "{lines}");
        assert!(lines.lines().count() >= 3, "{lines}");
        assert!(
            lines.lines().any(|l| l == "update-desktop-database"),
            "{lines}"
        );
        assert_eq!(
            lines.replace('\n', " "),
            "The update-desktop-database command was not found"
        );
    }

    #[test]
    fn a_long_path_breaks_after_a_slash() {
        let lines = wrap(
            "Margin wrote ~/.local/share/applications/margin.desktop and its icons under ~/.local/share/icons.",
            DETAIL_EM,
        );
        assert!(widest_line(&lines) <= DETAIL_EM, "{lines}");
        assert!(
            lines.contains("~/.local/share/applications/\nmargin.desktop"),
            "{lines}"
        );
    }

    #[test]
    fn a_word_without_a_slash_breaks_in_the_middle() {
        let lines = wrap(&"x".repeat(80), DETAIL_EM);
        assert!(widest_line(&lines) <= DETAIL_EM);
        assert_eq!(lines.replace('\n', ""), "x".repeat(80));
    }

    #[test]
    fn nothing_is_lost_or_added() {
        let text = "/home/averyveryverylongusername/.local/share/applications/Margin-0.1.0-linux-x64-capture.AppImage is a link to /somewhere/else/entirely/than/here/margin";
        let lines = wrap(text, DETAIL_EM);
        assert!(widest_line(&lines) <= DETAIL_EM, "{lines}");
        assert_eq!(lines.replace(['\n', ' '], ""), text.replace(' ', ""));
        let words = break_long_words(text, MESSAGE_EM);
        assert!(widest_word(&words) <= MESSAGE_EM, "{words}");
        assert_eq!(words.replace(['\n', ' '], ""), text.replace(' ', ""));
    }
}
