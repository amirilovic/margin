//! Turns protocol input into egui events. Ported from the T1 spike (`spikes/surface`).

use margin_editor_protocol::protocol::{self, InputEvent, WheelPhase, WheelUnit};

/// Tracks the pointer and modifiers between messages, and whether an IME composition is open.
pub struct InputState {
    pub modifiers: egui::Modifiers,
    /// Whether the host view has keyboard focus. Starts true; the host reports changes.
    pub focused: bool,
    /// Whether Cmd+V reads the pasteboard into an `egui::Event::Paste`. Off for an editor that
    /// reads the clipboard itself.
    pub paste_events: bool,
    composing: bool,
}

impl Default for InputState {
    fn default() -> Self {
        Self {
            modifiers: egui::Modifiers::default(),
            focused: true,
            paste_events: true,
            composing: false,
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
                    if mods.cmd {
                        match key {
                            egui::Key::C => out.push(egui::Event::Copy),
                            egui::Key::X => out.push(egui::Event::Cut),
                            // egui-winit reads the clipboard on Cmd+V; an offscreen editor has
                            // no winit, so the paste comes from here.
                            egui::Key::V if self.paste_events => {
                                if let Some(text) = crate::clipboard::read_text() {
                                    out.push(egui::Event::Paste(text));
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
mod tests {
    use super::*;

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
        let mut state = InputState::default();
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

    #[test]
    fn cmd_v_pastes_the_pasteboard_text() {
        let mut state = InputState::default();
        crate::clipboard::TEST_PASTEBOARD.with(|board| *board.borrow_mut() = None);
        assert!(
            !cmd_v(&mut state)
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        );
        crate::clipboard::write_text("hello from voice");
        assert_eq!(
            cmd_v(&mut state).first(),
            Some(&egui::Event::Paste("hello from voice".into()))
        );
        state.paste_events = false;
        assert!(
            !cmd_v(&mut state)
                .iter()
                .any(|event| matches!(event, egui::Event::Paste(_)))
        );
    }
}
