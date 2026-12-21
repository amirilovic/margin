//! Messages of the editor protocol (`designs/PROTOCOL.md`, sections 1 and 2) that this
//! spike uses. Every message is a JSON object with a `type` field.

use serde::{Deserialize, Serialize};

/// The protocol version both sides send in `hello`.
pub const API: &str = "margin-1";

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

/// Messages Margin (the host) sends to an editor process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum HostMessage {
    Hello {
        api: String,
    },
    /// Open a view. The two surfaces travel over the Mach surface channel just before this
    /// message, tagged with the same ids.
    Init {
        doc: String,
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
    Suspend {
        doc: String,
    },
    Resume {
        doc: String,
    },
}

/// Messages an editor process sends to Margin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum EditorMessage {
    Hello {
        api: String,
        capabilities: Vec<String>,
    },
    /// The surface holds a finished frame. Sent only after the GPU work completed.
    Frame {
        doc: String,
        surface: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        damage: Option<Vec<Rect>>,
    },
    /// Where the IME candidate window should sit, in view points. `None` when no text
    /// field has focus.
    Caret {
        doc: String,
        rect: Option<Rect>,
    },
    Cursor {
        doc: String,
        shape: CursorShape,
    },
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
    /// `key` uses GPUI's key names: `a`, `backspace`, `left`, `enter` and so on. Text
    /// arrives separately, through `ime`, because the host's input handler owns text.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_messages_use_type_tags() -> anyhow::Result<()> {
        let message = HostMessage::Init {
            doc: "d1".into(),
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
            r#"{"type":"init","doc":"d1","view":{"width":640.0,"height":480.0,"scale":2.0},"surfaces":[1,2]}"#
        );
        assert_eq!(serde_json::from_str::<HostMessage>(&json)?, message);
        let done = serde_json::to_string(&HostMessage::FrameDone {
            doc: "d1".into(),
            surface: 2,
        })?;
        assert_eq!(done, r#"{"type":"frameDone","doc":"d1","surface":2}"#);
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
        let ime = serde_json::from_str::<HostMessage>(r#"{"type":"ime","doc":"d1","commit":"é"}"#)?;
        assert_eq!(
            ime,
            HostMessage::Ime {
                doc: "d1".into(),
                preedit: None,
                commit: Some("é".into())
            }
        );
        Ok(())
    }
}
