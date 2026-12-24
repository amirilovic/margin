//! The system clipboard, for the plain-text paste and copy egui expects its host to do.
//!
//! A windowed egui app gets this from `egui-winit`: the paste key reads the clipboard into an
//! `Event::Paste`, and `OutputCommand::CopyText` writes to it. An offscreen editor has no winit,
//! so this crate does both. `macos.rs` uses the general pasteboard and `windows.rs` the Win32
//! clipboard. Tests never touch the real clipboard.

#[cfg(all(target_os = "macos", not(test)))]
mod macos;
#[cfg(all(target_os = "macos", not(test)))]
pub use macos::{read_text, write_text};
#[cfg(all(windows, not(test)))]
mod windows;
#[cfg(all(windows, not(test)))]
pub use windows::{read_text, write_text};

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
