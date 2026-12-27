//! The messages between Margin and a web extension's page (`designs/EXTENSIONS.md`, "Web
//! type"), the text changes Margin sends, and the theme as CSS variables.

use std::ops::Range;

use gpui::{Hsla, Rgba};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::theme::Tokens;

/// A change to the text, in UTF-8 byte offsets of the text before it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Change {
    pub range: [usize; 2],
    pub text: String,
}

/// What the page tells Margin, from the main frame of its own origin.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum PageMessage {
    /// The page's scripts ran and it can take `init`.
    Ready,
    /// How the page would like the document to open: `"source"` when it is better edited as
    /// text, such as an empty page. Ignored once the person has chosen a mode.
    Mode { mode: String },
    /// Replace the bytes `range` of the text with `text`. `base` is the text version the range
    /// refers to.
    Replace {
        base: u64,
        range: [usize; 2],
        text: String,
    },
    /// The selection in the page: the bytes it stands for in the text, a label for the chip and
    /// an address that finds it again.
    Selection {
        #[serde(default)]
        range: Option<[usize; 2]>,
        #[serde(default)]
        label: String,
        #[serde(default)]
        address: Option<String>,
        /// The sentence the agent gets about the selection instead of the default one.
        #[serde(default)]
        about: Option<String>,
    },
    /// A link was clicked: a local file opens in a tab, a web or mail address in the system.
    Open { url: String },
    /// Script for the inspector in the user's frame, run when it says hello and again whenever
    /// the page sends it. It calls `__marginConfigure(command)` there.
    Configure { command: Value },
    /// The page cannot go on, for example its editor threw while starting or never came up.
    /// Margin treats it as a crash: the tab shows its text and the Reload card.
    Failed { message: String },
    /// Something for Margin's log.
    Log { message: String },
}

/// The messages Margin sends the page, as JSON for `__marginReceive`.
pub fn init_message(
    file: &str,
    read_only: bool,
    version: u64,
    text: &str,
    frame_url: &str,
    theme: &Value,
) -> Value {
    json!({
        "t": "init",
        "file": file,
        "readOnly": read_only,
        "version": version,
        "text": text,
        "frameUrl": frame_url,
        "theme": theme,
    })
}

pub fn changed_message(version: u64, changes: &[Change]) -> Value {
    json!({"t": "changed", "version": version, "changes": changes})
}

pub fn rebase_message(version: u64, text: &str) -> Value {
    json!({"t": "rebase", "version": version, "text": text})
}

pub fn theme_message(theme: &Value) -> Value {
    json!({"t": "theme", "theme": theme})
}

/// Which view of the page the tab shows: Preview, or Edit with the inspector on.
pub fn view_message(preview: bool) -> Value {
    json!({"t": "view", "mode": if preview { "preview" } else { "edit" }})
}

/// A message from the inspector, handed to the page as it is.
pub fn inspect_message(raw: &str) -> Value {
    json!({"t": "inspect", "message": raw})
}

/// The script that hands `message` to the page.
pub fn receive_script(message: &Value) -> String {
    format!("window.__marginReceive&&window.__marginReceive({message})")
}

/// The script that hands `command` to the inspector.
pub fn configure_script(command: &Value) -> String {
    format!("window.__marginConfigure&&window.__marginConfigure({command})")
}

/// The one change that turns `old` into `new`: the bytes between their common start and their
/// common end. `None` when they are the same. Offsets fall on character boundaries.
pub fn diff(old: &str, new: &str) -> Option<Change> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let max_end = a.len().min(b.len()) - start;
    let mut end = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_end)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(a.len() - end) || !new.is_char_boundary(b.len() - end) {
        end -= 1;
    }
    Some(Change {
        range: [start, a.len() - end],
        text: new[start..b.len() - end].to_string(),
    })
}

/// Whether `range` is a valid replacement range of `text`: in bounds, in order, on character
/// boundaries.
pub fn valid_range(text: &str, range: [usize; 2]) -> Option<Range<usize>> {
    let [start, end] = range;
    (start <= end
        && end <= text.len()
        && text.is_char_boundary(start)
        && text.is_char_boundary(end))
    .then_some(start..end)
}

fn css(color: Hsla) -> String {
    let c = Rgba::from(color);
    format!(
        "rgba({}, {}, {}, {:.3})",
        (c.r * 255.).round() as u8,
        (c.g * 255.).round() as u8,
        (c.b * 255.).round() as u8,
        c.a
    )
}

/// The theme as the values of the CSS variables the page gets on its root, without the leading
/// `--margin-`. The page sets `--margin-bg-editor` and the rest from this.
pub fn theme_vars(t: &Tokens) -> Value {
    json!({
        "mode": if t.appearance == crate::theme::Appearance::Dark { "dark" } else { "light" },
        "vars": {
            "bg-editor": css(t.bg_editor),
            "bg-panel": css(t.bg_panel),
            "bg-elevated": css(t.bg_elevated),
            "fill": css(t.fill),
            "border": css(t.border),
            "text": css(t.text),
            "text-2": css(t.text_2),
            "text-3": css(t.text_3),
            "accent": css(t.accent),
            "danger": css(t.danger),
            "warn": css(t.warn),
            "ui-font": t.ui_font.to_string(),
            "mono-font": t.mono_font.to_string(),
        },
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_view_message_names_the_mode() {
        assert_eq!(view_message(true), json!({"t": "view", "mode": "preview"}));
        assert_eq!(view_message(false), json!({"t": "view", "mode": "edit"}));
    }

    #[test]
    fn a_change_is_the_bytes_between_the_common_start_and_end() {
        assert_eq!(diff("abc", "abc"), None);
        assert_eq!(
            diff("hello world", "hello brave world"),
            Some(Change {
                range: [6, 6],
                text: "brave ".into()
            })
        );
        assert_eq!(
            diff("<p>a</p>", "<p></p>"),
            Some(Change {
                range: [3, 4],
                text: String::new()
            })
        );
        assert_eq!(
            diff("aaa", "aa"),
            Some(Change {
                range: [2, 3],
                text: String::new()
            })
        );
        // Applying the change gives the new text, also across multi-byte characters.
        for (old, new) in [
            ("café au lait", "cafe au lait"),
            ("ééé", "éé"),
            ("a→b→c", "a→x→c"),
            ("", "new"),
            ("gone", ""),
            ("日本語", "日本人語"),
        ] {
            let change = diff(old, new).unwrap();
            let mut text = old.to_string();
            text.replace_range(change.range[0]..change.range[1], &change.text);
            assert_eq!(text, new, "{old:?} to {new:?}");
        }
    }

    #[test]
    fn page_messages_parse() {
        let parse = |json: &str| serde_json::from_str::<PageMessage>(json);
        assert_eq!(
            parse(r#"{"t":"replace","base":3,"range":[4,9],"text":"x"}"#).unwrap(),
            PageMessage::Replace {
                base: 3,
                range: [4, 9],
                text: "x".into()
            }
        );
        assert_eq!(
            parse(r#"{"t":"selection","range":[1,2],"label":"p","address":"p.a"}"#).unwrap(),
            PageMessage::Selection {
                range: Some([1, 2]),
                label: "p".into(),
                address: Some("p.a".into()),
                about: None
            }
        );
        assert_eq!(
            parse(r#"{"t":"selection","label":"Rectangle","address":"a,b","about":"The person selected it."}"#)
                .unwrap(),
            PageMessage::Selection {
                range: None,
                label: "Rectangle".into(),
                address: Some("a,b".into()),
                about: Some("The person selected it.".into())
            }
        );
        assert_eq!(
            parse(r#"{"t":"selection"}"#).unwrap(),
            PageMessage::Selection {
                range: None,
                label: String::new(),
                address: None,
                about: None
            }
        );
        assert!(parse(r#"{"t":"ready"}"#).is_ok());
        assert_eq!(
            parse(r#"{"t":"failed","message":"x"}"#).unwrap(),
            PageMessage::Failed {
                message: "x".into()
            }
        );
        assert_eq!(
            parse(r#"{"t":"mode","mode":"source"}"#).unwrap(),
            PageMessage::Mode {
                mode: "source".into()
            }
        );
        assert!(parse(r#"{"t":"nonsense"}"#).is_err());
        assert!(parse(r#"{"t":"replace","base":-1,"range":[0,0],"text":""}"#).is_err());
    }

    #[test]
    fn a_replacement_range_must_fit_the_text() {
        assert_eq!(valid_range("héllo", [0, 1]), Some(0..1));
        assert_eq!(valid_range("héllo", [1, 2]), None);
        assert_eq!(valid_range("héllo", [3, 2]), None);
        assert_eq!(valid_range("héllo", [0, 7]), None);
        assert_eq!(valid_range("héllo", [6, 6]), Some(6..6));
    }

    #[test]
    fn scripts_carry_the_message_as_json() {
        let script = receive_script(&rebase_message(4, "a\"b</script>"));
        assert!(script.starts_with("window.__marginReceive&&window.__marginReceive({"));
        assert!(script.contains(r#"\"b</script>"#));
    }
}
