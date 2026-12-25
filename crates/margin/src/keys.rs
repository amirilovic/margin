//! Key bindings that name the shortcut key by role, not by key.
//!
//! GPUI's `KeyBinding::new` takes fixed modifiers, so it cannot say "the secondary key", which is
//! Cmd on macOS and Ctrl elsewhere. [`binding`] reads `secondary-` through the system GPUI runs
//! on, so one list of shortcuts serves every system.

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

/// A binding for `keystrokes` (which may start with `secondary-`) in `context`.
///
/// A shortcut that cannot be read is logged and bound to a key nobody has (F24), so one typo
/// cannot stop the app from starting.
pub fn binding<A: Action>(
    cx: &App,
    keystrokes: &str,
    action: A,
    context: Option<&str>,
) -> KeyBinding {
    let predicate = context.and_then(|c| match KeyBindingContextPredicate::parse(c) {
        Ok(predicate) => Some(Rc::new(predicate)),
        Err(error) => {
            log::error!("key context {c:?}: {error}");
            None
        }
    });
    match KeyBinding::load(keystrokes, action.boxed_clone(), predicate, false, None, cx) {
        Ok(binding) => binding,
        Err(error) => {
            log::error!("key binding {keystrokes:?}: {error}");
            KeyBinding::new("f24", action, None)
        }
    }
}

/// The keystroke for `keystrokes` (one keystroke, which may start with `secondary-`), for
/// showing a shortcut in a tooltip. An unreadable one is the empty keystroke.
pub fn keystroke(cx: &App, keystrokes: &str) -> gpui::Keystroke {
    gpui::Keystroke::parse_with_os(keystrokes, cx.platform_info().os).unwrap_or_default()
}

/// A shortcut label as the system writes it. The labels in the interface are Mac glyphs
/// (`⌘N`); elsewhere the same shortcut is Ctrl+N. A label with no entry is shown as it is.
pub fn hint(label: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        return label;
    }
    match label {
        "⌘N" => "Ctrl+N",
        "⌘O" => "Ctrl+O",
        "⌘," => "Ctrl+,",
        "⌘Y" => "Ctrl+Y",
        "⌘Z" => "Ctrl+Z",
        "Zoom out (⌘−)" => "Zoom out (Ctrl+−)",
        "Zoom in (⌘+)" => "Zoom in (Ctrl++)",
        "Fit the diagram (⌘0)" => "Fit the diagram (Ctrl+0)",
        other => other,
    }
}
