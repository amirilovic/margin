//! Turns protocol input into egui events. Ported from the T1 spike (`spikes/surface`).

use std::sync::Arc;

use margin_editor_protocol::protocol::{self, InputEvent, WheelPhase, WheelUnit};

use crate::clipboard::Pasteboard;

/// Tracks the pointer and modifiers between messages, and whether an IME composition is open.
pub struct InputState {
    pub modifiers: egui::Modifiers,
    /// Whether the host view has keyboard focus. Starts true; the host reports changes.
    pub focused: bool,
    /// Whether Cmd+V reads the pasteboard into an `egui::Event::Paste`. Off for an editor that
    /// reads the clipboard itself.
    pub paste_events: bool,
    composing: bool,
    pasteboard: Box<dyn Pasteboard>,
}

impl InputState {
    /// A state that pastes from `pasteboard`.
    pub fn new(pasteboard: Box<dyn Pasteboard>) -> Self {
        Self {
            modifiers: egui::Modifiers::default(),
            focused: true,
            paste_events: true,
            composing: false,
            pasteboard,
        }
    }
}

/// `cmd` is the command key of the host's system: Cmd on macOS, Ctrl on Windows. egui calls the
/// same key `command`, and on Windows it is also `ctrl`, as egui-winit reports it.
fn modifiers(mods: protocol::Modifiers) -> egui::Modifiers {
    let windows = cfg!(windows);
    egui::Modifiers {
        alt: mods.alt,
        ctrl: mods.ctrl || (windows && mods.cmd),
        shift: mods.shift,
        mac_cmd: mods.cmd && !windows,
        command: mods.cmd,
    }
}

fn button(button: protocol::PointerButton) -> egui::PointerButton {
    match button {
        protocol::PointerButton::Left => egui::PointerButton::Primary,
        protocol::PointerButton::Right => egui::PointerButton::Secondary,
        protocol::PointerButton::Middle => egui::PointerButton::Middle,
    }
}

/// Maps a GPUI key name to an egui key.
pub fn key(name: &str) -> Option<egui::Key> {
    let mapped = match name {
        "backspace" => "Backspace",
        "delete" => "Delete",
        "enter" => "Enter",
        "escape" => "Escape",
        "tab" => "Tab",
        "space" => "Space",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "insert" => "Insert",
        // Function keys: GPUI says `f5`, egui `F5`.
        function
            if function.len() > 1
                && function.starts_with('f')
                && function[1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            return egui::Key::from_name(&function.to_ascii_uppercase());
        }
        other => {
            let mut chars = other.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => egui::Key::from_name(&c.to_ascii_uppercase().to_string()),
                _ => egui::Key::from_name(other),
            };
        }
    };
    egui::Key::from_name(mapped)
}

impl InputState {
    /// Converts one protocol event. Appends zero or more egui events.
    pub fn push(&mut self, event: InputEvent, out: &mut Vec<egui::Event>) {
        match event {
            InputEvent::PointerMove { x, y, mods } => {
                self.modifiers = modifiers(mods);
                out.push(egui::Event::PointerMoved(egui::pos2(x, y)));
            }
            InputEvent::PointerDown {
                x,
                y,
                button: b,
                mods,
                ..
            }
            | InputEvent::PointerUp {
                x,
                y,
                button: b,
                mods,
            } => {
                let pressed = matches!(event, InputEvent::PointerDown { .. });
                self.modifiers = modifiers(mods);
                out.push(egui::Event::PointerButton {
                    pos: egui::pos2(x, y),
                    button: button(b),
                    pressed,
                    modifiers: self.modifiers,
                });
            }
            InputEvent::PointerLeave => out.push(egui::Event::PointerGone),
            InputEvent::Wheel {
                dx,
                dy,
                unit,
                phase,
                mods,
            } => {
                self.modifiers = modifiers(mods);
                out.push(egui::Event::MouseWheel {
                    unit: match unit {
                        WheelUnit::Pixel => egui::MouseWheelUnit::Point,
                        WheelUnit::Line => egui::MouseWheelUnit::Line,
                    },
                    delta: egui::vec2(dx, dy),
                    phase: match phase {
                        WheelPhase::Started => egui::TouchPhase::Start,
                        WheelPhase::Moved => egui::TouchPhase::Move,
                        WheelPhase::Ended => egui::TouchPhase::End,
                    },
                    source: match unit {
                        WheelUnit::Pixel => egui::MouseWheelSource::Unknown,
                        WheelUnit::Line => egui::MouseWheelSource::Wheel,
                    },
                    modifiers: self.modifiers,
                });
            }
            InputEvent::Zoom { delta, .. } => out.push(egui::Event::Zoom(1.0 + delta)),
            InputEvent::KeyDown {
                key: name,
                mods,
                repeat,
            } => {
                self.modifiers = modifiers(mods);
                if let Some(key) = key(&name) {
                    // The copy and cut events follow the key press, as a browser sends them. An
                    // editor that runs a copy chord (Shift+Cmd+C) from the press and from the
                    // event skips the event once the press ran it, which needs the press first.
                    let mut after_key = None;
                    if mods.cmd {
                        match key {
                            egui::Key::C => after_key = Some(egui::Event::Copy),
                            egui::Key::X => after_key = Some(egui::Event::Cut),
                            // egui-winit reads the clipboard on Cmd+V; an offscreen editor has
                            // no winit, so the paste comes from here, ahead of the press. The
                            // pasteboard is read once for text, so a dictation tool that
                            // restores it after the first read does not lose the text. A
                            // picture comes only when there is no text.
                            egui::Key::V if self.paste_events => {
                                if let Some(text) =
                                    self.pasteboard.read_text().filter(|t| !t.is_empty())
                                {
                                    out.push(egui::Event::Paste(text));
                                } else if let Some(image) = self.pasteboard.read_image() {
                                    out.push(egui::Event::PasteImage(Arc::new(
                                        image.to_color_image(),
                                    )));
                                }
                            }
                            _ => {}
                        }
                    }
                    out.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat,
                        modifiers: self.modifiers,
                    });
                    out.extend(after_key);
                }
            }
            InputEvent::KeyUp { key: name, mods } => {
                self.modifiers = modifiers(mods);
                if let Some(key) = key(&name) {
                    out.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: self.modifiers,
                    });
                }
            }
            InputEvent::Focus { focused } => {
                self.focused = focused;
                out.push(egui::Event::WindowFocused(focused));
            }
            // Files are not egui events: the document gives them to egui's raw input.
            InputEvent::FilesHovered { .. } | InputEvent::FilesDropped { .. } => {}
        }
    }

    /// Converts an `ime` message. Committed text with no open composition is plain typing.
    pub fn push_ime(
        &mut self,
        preedit: Option<String>,
        commit: Option<String>,
        out: &mut Vec<egui::Event>,
    ) {
        if let Some(text) = commit {
            if self.composing {
                out.push(egui::Event::Ime(egui::ImeEvent::Commit(text)));
            } else if !text.is_empty() {
                out.push(egui::Event::Text(text));
            }
            self.composing = false;
        }
        if let Some(text) = preedit {
            let chars = text.chars().count();
            if text.is_empty() && !self.composing {
                return;
            }
            self.composing = !text.is_empty();
            out.push(egui::Event::Ime(egui::ImeEvent::Preedit {
                text,
                active_range_chars: Some(chars..chars),
            }));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::clipboard::{Image, MemoryPasteboard};

    #[test]
    fn maps_gpui_key_names() {
        assert_eq!(key("backspace"), Some(egui::Key::Backspace));
        assert_eq!(key("left"), Some(egui::Key::ArrowLeft));
        assert_eq!(key("a"), Some(egui::Key::A));
        assert_eq!(key("7"), Some(egui::Key::Num7));
        assert_eq!(key("f13-not-a-key"), None);
        assert_eq!(key("f5"), Some(egui::Key::F5));
        assert_eq!(key("f12"), Some(egui::Key::F12));
        assert_eq!(key("f"), Some(egui::Key::F));
    }

    #[test]
    fn dead_key_composition_commits_through_ime() {
        let mut state = InputState::new(Box::new(MemoryPasteboard::new()));
        let mut out = Vec::new();
        state.push_ime(Some("´".into()), None, &mut out);
        state.push_ime(None, Some("é".into()), &mut out);
        state.push_ime(None, Some("x".into()), &mut out);
        assert_eq!(
            out,
            vec![
                egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "´".into(),
                    active_range_chars: Some(1..1)
                }),
                egui::Event::Ime(egui::ImeEvent::Commit("é".into())),
                egui::Event::Text("x".into()),
            ]
        );
    }

    fn cmd_v(state: &mut InputState) -> Vec<egui::Event> {
        let mut out = Vec::new();
        let mods = protocol::Modifiers {
            cmd: true,
            ..Default::default()
        };
        state.push(
            InputEvent::KeyDown {
                key: "v".into(),
                mods,
                repeat: false,
            },
            &mut out,
        );
        out
    }

    fn with_board() -> (InputState, MemoryPasteboard) {
        let board = MemoryPasteboard::new();
        (InputState::new(Box::new(board.clone())), board)
    }

    fn picture() -> Image {
        Image {
            width: 1,
            height: 2,
            rgba: vec![1, 2, 3, 128, 4, 5, 6, 255],
        }
    }

    fn pastes(events: &[egui::Event]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, egui::Event::Paste(_)))
            .count()
    }

    fn picture_pastes(events: &[egui::Event]) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, egui::Event::PasteImage(_)))
            .count()
    }

    #[test]
    fn a_copy_chord_sends_the_key_before_the_copy_event() {
        let (mut state, _board) = with_board();
        let mut out = Vec::new();
        let mods = protocol::Modifiers {
            cmd: true,
            shift: true,
            ..Default::default()
        };
        state.push(
            InputEvent::KeyDown {
                key: "c".into(),
                mods,
                repeat: false,
            },
            &mut out,
        );
        assert!(matches!(
            out.as_slice(),
            [
                egui::Event::Key {
                    key: egui::Key::C,
                    ..
                },
                egui::Event::Copy
            ]
        ));
    }

    #[test]
    fn cmd_v_pastes_the_pasteboard_text() {
        let (mut state, board) = with_board();
        assert_eq!(pastes(&cmd_v(&mut state)), 0);
        board.write_text("hello from voice").unwrap();
        assert_eq!(
            cmd_v(&mut state).first(),
            Some(&egui::Event::Paste("hello from voice".into()))
        );
        state.paste_events = false;
        assert_eq!(pastes(&cmd_v(&mut state)), 0);
    }

    #[test]
    fn cmd_v_reads_the_pasteboard_once_when_it_holds_text() {
        let (mut state, board) = with_board();
        board.write_text("dictated").unwrap();
        let events = cmd_v(&mut state);
        assert_eq!(board.reads(), 1);
        assert_eq!(pastes(&events), 1);
        assert_eq!(picture_pastes(&events), 0);
    }

    #[test]
    fn cmd_v_with_only_a_picture_pastes_it_once() {
        let (mut state, board) = with_board();
        board.write_image(&picture()).unwrap();
        let events = cmd_v(&mut state);
        assert_eq!(picture_pastes(&events), 1);
        assert_eq!(pastes(&events), 0);
        assert!(matches!(
            events.last(),
            Some(egui::Event::Key {
                key: egui::Key::V,
                ..
            })
        ));
        let Some(egui::Event::PasteImage(image)) = events.first() else {
            return;
        };
        assert_eq!(image.resolution(), [1, 2]);
    }

    #[test]
    fn a_finder_copy_with_a_name_is_text() {
        let (mut state, board) = with_board();
        board.put_files(vec!["/tmp/a.png".into()], Some("a.png"));
        let events = cmd_v(&mut state);
        assert_eq!(pastes(&events), 1);
        assert_eq!(picture_pastes(&events), 0);
    }

    #[test]
    fn an_editor_that_reads_the_clipboard_itself_gets_no_paste_events() {
        let (mut state, board) = with_board();
        board.write_image(&picture()).unwrap();
        state.paste_events = false;
        let events = cmd_v(&mut state);
        assert_eq!(picture_pastes(&events), 0);
        assert_eq!(pastes(&events), 0);
        assert_eq!(board.reads(), 0);
    }
}
