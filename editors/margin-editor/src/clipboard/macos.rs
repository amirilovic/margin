//! The macOS general pasteboard, for the plain-text paste and copy egui expects its host to do.
//!
//! A windowed egui app gets this from `egui-winit`: Cmd+V reads the clipboard into an
//! `Event::Paste`, and `OutputCommand::CopyText` writes to it. An offscreen editor has no winit,
//! so this crate does both. Tests never touch the real pasteboard.

/// The text on the general pasteboard, when it holds any.
pub fn read_text() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString is a constant AppKit string.
    let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString })?;
    Some(text.to_string())
}

/// Puts `text` on the general pasteboard in place of what it held.
pub fn write_text(text: &str) -> Result<(), String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: NSPasteboardTypeString is a constant AppKit string.
    let written =
        pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    if written {
        Ok(())
    } else {
        Err("the pasteboard did not take the copied text".into())
    }
}
