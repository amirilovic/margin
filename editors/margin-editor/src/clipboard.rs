//! The macOS general pasteboard, for the plain-text paste and copy egui expects its host to do.
//!
//! A windowed egui app gets this from `egui-winit`: Cmd+V reads the clipboard into an
//! `Event::Paste`, and `OutputCommand::CopyText` writes to it. An offscreen editor has no winit,
//! so this crate does both. Tests never touch the real pasteboard.

/// The text on the general pasteboard, when it holds any.
#[cfg(not(test))]
pub fn read_text() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString is a constant AppKit string.
    let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString })?;
    Some(text.to_string())
}

/// Puts `text` on the general pasteboard in place of what it held.
#[cfg(not(test))]
pub fn write_text(text: &str) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: NSPasteboardTypeString is a constant AppKit string.
    let written =
        pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    if !written {
        log::warn!("the pasteboard did not take the copied text");
    }
}

#[cfg(test)]
thread_local! {
    /// The pasteboard tests read and write.
    pub static TEST_PASTEBOARD: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn read_text() -> Option<String> {
    TEST_PASTEBOARD.with(|board| board.borrow().clone())
}

#[cfg(test)]
pub fn write_text(text: &str) {
    TEST_PASTEBOARD.with(|board| *board.borrow_mut() = Some(text.to_string()));
}
