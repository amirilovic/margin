//! The messages of Margin's editor protocol (`designs/PROTOCOL.md`). Every message is a JSON
//! object with a `type` tag. One editor process serves several documents, so every message
//! except `hello` carries `doc`, the id Margin gave the document in `init`.
//!
//! File content travels as raw bytes after the JSON (`bytesLen`), not inside it. The messages
//! that carry bytes say so; [`crate::transport`] reads and writes them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The protocol version both sides send in `hello`.
pub const API: &str = "margin-1";

/// The argument Margin starts an editor executable with.
pub const EDITOR_ARG: &str = "--margin-editor";

/// The control channel is always this file descriptor in the editor process.
pub const CONTROL_FD: i32 = 3;

/// A view size in points plus the backing scale.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// A rectangle in view points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// A rectangle in the document's own units, as the editor's tools use them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The file a document was opened from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileInfo {
    /// The file name, which tells the editor the format.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemeMode {
    #[default]
    Light,
    Dark,
}

/// What the person has selected, addressed the way the editor's own tools address it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// The format's address, for example a node id or `Sheet1!B2:C4`.
    pub address: String,
    /// `node`, `text`, `cell`, `range` and so on.
    pub kind: String,
    /// Short text for a person, for example `Sticky · Went well`.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The selection's bounds in document units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<DocRect>,
    /// The selection's bounds in view points, where Margin draws the context outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_rect: Option<Rect>,
}

/// Messages Margin (the host) sends to an editor process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostMessage {
    Hello {
        api: String,
    },
    /// Open a document. The file's bytes follow the JSON. The two surfaces travel over the Mach
    /// surface channel just before this message, tagged with the same ids.
    Init {
        doc: String,
        file: FileInfo,
        #[serde(default)]
        theme: ThemeMode,
        view: View,
        surfaces: [u32; 2],
    },
    Resize {
        doc: String,
        width: f32,
        height: f32,
        scale: f32,
        surfaces: [u32; 2],
    },
    /// Margin stopped reading this surface, so the editor may draw into it again.
    FrameDone {
        doc: String,
        surface: u32,
    },
    Input {
        doc: String,
        events: Vec<InputEvent>,
    },
    Ime {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preedit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commit: Option<String>,
    },
    /// The tab is hidden: release GPU memory and stop drawing.
    Suspend {
        doc: String,
    },
    Resume {
        doc: String,
    },
    Theme {
        doc: String,
        mode: ThemeMode,
    },
    /// Encode the document and send it in `save`. `id` is set when the agent core asked, and
    /// comes back in the `save`.
    RequestSave {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
    },
    /// Margin wrote the bytes of the oldest unanswered `save`.
    Saved {
        doc: String,
    },
    /// Margin could not write the oldest unanswered `save`.
    SaveFailed {
        doc: String,
        error: String,
    },
    /// Replace the document with the bytes that follow, for example after an undo or a change on
    /// disk. Sent only when the editor has no unsaved edits, or when Margin owns them (undo).
    Reload {
        doc: String,
    },
    /// Encode the document without saving it and send it in `encoded`. Margin uses this for its
    /// history snapshots.
    Encode {
        doc: String,
        id: u64,
    },
    /// One MCP JSON-RPC message, passed through unchanged.
    Mcp {
        doc: String,
        message: Value,
    },
    /// The tab closed. Forget the document.
    Close {
        doc: String,
    },
    /// Margin left presentation mode on its own (Esc twice, or the window left full screen).
    /// Sent with `on: false` only, after the editor's own `present { on: true }`.
    Present {
        doc: String,
        on: bool,
    },
}

/// Messages an editor process sends to Margin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditorMessage {
    Hello {
        api: String,
        capabilities: Vec<String>,
    },
    /// The document is open. `error` says why the file did not open; the editor then shows the
    /// error and refuses to save.
    Ready {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The surface holds a finished frame. Sent only after the GPU work completed.
    Frame {
        doc: String,
        surface: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        damage: Option<Vec<Rect>>,
    },
    /// Where the IME candidate window should sit, in view points. `None` when no text field has
    /// focus.
    Caret {
        doc: String,
        rect: Option<Rect>,
    },
    Cursor {
        doc: String,
        shape: CursorShape,
    },
    /// Presentation mode (a slide show): with `on`, Margin shows only this document's surface,
    /// filling the display in full screen, until the editor sends `on: false` or Margin leaves it
    /// itself and says so with its own `present { on: false }`.
    Present {
        doc: String,
        on: bool,
    },
    /// The unsaved-changes flag changed.
    Dirty {
        doc: String,
        dirty: bool,
    },
    /// The encoded document follows, for Margin to write. Sent after `requestSave`, or when the
    /// person saves inside the editor. With `error`, nothing follows and nothing is to be written.
    Save {
        doc: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The answer to `encode`: the encoded document follows, or `error` says why there is none.
    Encoded {
        doc: String,
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// The selection after it stayed the same for 250 ms, or `None` when nothing is selected.
    Selection {
        doc: String,
        selection: Option<Selection>,
    },
    Mcp {
        doc: String,
        message: Value,
    },
}

impl HostMessage {
    /// The document the message is about, `None` for `hello`.
    pub fn doc(&self) -> Option<&str> {
        match self {
            Self::Hello { .. } => None,
            Self::Init { doc, .. }
            | Self::Resize { doc, .. }
            | Self::FrameDone { doc, .. }
            | Self::Input { doc, .. }
            | Self::Ime { doc, .. }
            | Self::Suspend { doc }
            | Self::Resume { doc }
            | Self::Theme { doc, .. }
            | Self::RequestSave { doc, .. }
            | Self::Saved { doc }
            | Self::SaveFailed { doc, .. }
            | Self::Reload { doc }
            | Self::Encode { doc, .. }
            | Self::Mcp { doc, .. }
            | Self::Close { doc }
            | Self::Present { doc, .. } => Some(doc),
        }
    }
}

impl EditorMessage {
    /// The document the message is about, `None` for `hello`.
    pub fn doc(&self) -> Option<&str> {
        match self {
            Self::Hello { .. } => None,
            Self::Ready { doc, .. }
            | Self::Frame { doc, .. }
            | Self::Caret { doc, .. }
            | Self::Cursor { doc, .. }
            | Self::Present { doc, .. }
            | Self::Dirty { doc, .. }
            | Self::Save { doc, .. }
            | Self::Encoded { doc, .. }
            | Self::Selection { doc, .. }
            | Self::Mcp { doc, .. } => Some(doc),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorShape {
    #[default]
    Default,
    Text,
    Pointer,
    Crosshair,
    Grab,
    Grabbing,
    ResizeH,
    ResizeV,
    NotAllowed,
    /// No cursor, for example during a slide show while the pointer is still.
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modifiers {
    #[serde(default, skip_serializing_if = "is_false")]
    pub shift: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub alt: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cmd: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelUnit {
    Pixel,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WheelPhase {
    Started,
    Moved,
    Ended,
}

/// One input event. Positions are in view points, relative to the view's top left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum InputEvent {
    PointerMove {
        x: f32,
        y: f32,
        mods: Modifiers,
    },
    PointerDown {
        x: f32,
        y: f32,
        button: PointerButton,
        mods: Modifiers,
        /// 1 for a single click, 2 for a double click.
        #[serde(default = "one", skip_serializing_if = "is_one")]
        clicks: u32,
    },
    PointerUp {
        x: f32,
        y: f32,
        button: PointerButton,
        mods: Modifiers,
    },
    PointerLeave,
    Wheel {
        dx: f32,
        dy: f32,
        unit: WheelUnit,
        phase: WheelPhase,
        mods: Modifiers,
    },
    /// Pinch to zoom: `delta` is the change in magnification, 0.1 for 10 % larger.
    Zoom {
        x: f32,
        y: f32,
        delta: f32,
    },
    /// `key` uses GPUI's key names: `a`, `backspace`, `left`, `enter` and so on. Text arrives
    /// separately, through `ime`, because the host's input handler owns text.
    KeyDown {
        key: String,
        mods: Modifiers,
        repeat: bool,
    },
    KeyUp {
        key: String,
        mods: Modifiers,
    },
    Focus {
        focused: bool,
    },
}

fn one() -> u32 {
    1
}

fn is_one(value: &u32) -> bool {
    *value == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_messages_use_type_tags_and_camel_case() -> anyhow::Result<()> {
        let message = HostMessage::Init {
            doc: "d1".into(),
            file: FileInfo {
                name: "retro.figcraft".into(),
                path: None,
                read_only: true,
            },
            theme: ThemeMode::Dark,
            view: View {
                width: 640.0,
                height: 480.0,
                scale: 2.0,
            },
            surfaces: [1, 2],
        };
        let json = serde_json::to_string(&message)?;
        assert_eq!(
            json,
            r#"{"type":"init","doc":"d1","file":{"name":"retro.figcraft","readOnly":true},"theme":"dark","view":{"width":640.0,"height":480.0,"scale":2.0},"surfaces":[1,2]}"#
        );
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        let done = serde_json::to_string(&HostMessage::FrameDone {
            doc: "d1".into(),
            surface: 2,
        })?;
        assert_eq!(done, r#"{"type":"frameDone","doc":"d1","surface":2}"#);
        let save = serde_json::to_string(&HostMessage::RequestSave {
            doc: "d1".into(),
            id: None,
        })?;
        assert_eq!(save, r#"{"type":"requestSave","doc":"d1"}"#);
        Ok(())
    }

    #[test]
    fn input_events_round_trip() -> anyhow::Result<()> {
        let message = HostMessage::Input {
            doc: "d1".into(),
            events: vec![
                InputEvent::PointerDown {
                    x: 1.0,
                    y: 2.0,
                    button: PointerButton::Left,
                    mods: Modifiers {
                        shift: true,
                        ..Default::default()
                    },
                    clicks: 1,
                },
                InputEvent::KeyDown {
                    key: "backspace".into(),
                    mods: Modifiers::default(),
                    repeat: false,
                },
            ],
        };
        let json = serde_json::to_string(&message)?;
        assert!(json.contains(r#""kind":"pointerDown""#));
        assert!(json.contains(r#""mods":{"shift":true}"#));
        assert!(!json.contains("clicks"));
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        Ok(())
    }

    #[test]
    fn editor_messages_round_trip() -> anyhow::Result<()> {
        let cursor = EditorMessage::Cursor {
            doc: "d1".into(),
            shape: CursorShape::ResizeH,
        };
        let json = serde_json::to_string(&cursor)?;
        assert_eq!(json, r#"{"type":"cursor","doc":"d1","shape":"resizeH"}"#);
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, cursor);
        let selection = EditorMessage::Selection {
            doc: "d1".into(),
            selection: Some(Selection {
                address: "12:4".into(),
                kind: "node".into(),
                label: "Sticky · Went well".into(),
                view_rect: Some(Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.0,
                }),
                ..Default::default()
            }),
        };
        let json = serde_json::to_string(&selection)?;
        assert!(json.contains(r#""viewRect":{"x":1.0"#));
        assert_eq!(serde_json::from_str::<EditorMessage>(&json)?, selection);
        let ime = serde_json::from_str::<HostMessage>(r#"{"type":"ime","doc":"d1","commit":"é"}"#)?;
        assert_eq!(
            ime,
            HostMessage::Ime {
                doc: "d1".into(),
                preedit: None,
                commit: Some("é".into())
            }
        );
        // A `bytesLen` field the transport added is ignored by the message types.
        let save = serde_json::from_str::<EditorMessage>(
            r#"{"type":"save","doc":"d1","id":4,"bytesLen":10}"#,
        )?;
        assert_eq!(
            save,
            EditorMessage::Save {
                doc: "d1".into(),
                id: Some(4),
                error: None
            }
        );
        assert_eq!(save.doc(), Some("d1"));
        Ok(())
    }
}
