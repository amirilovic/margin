//! The Windows clipboard, as UTF-16 text (`CF_UNICODETEXT`).

use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

/// The clipboard, opened until dropped. Another program may hold it for a moment, so opening
/// retries a few times.
struct Open;

impl Open {
    fn new() -> Option<Self> {
        for _ in 0..10 {
            // SAFETY: Opens the clipboard for this thread; closed in `Drop`.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        None
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: Closes the clipboard this value opened.
        let _ = unsafe { CloseClipboard() };
    }
}

/// The text on the clipboard, when it holds any.
pub fn read_text() -> Option<String> {
    let _open = Open::new()?;
    // SAFETY: The clipboard is open. The block stays locked only while it is read.
    unsafe {
        let data = GetClipboardData(CF_UNICODETEXT.0.into()).ok()?;
        let global = HGLOBAL(data.0);
        let ptr = GlobalLock(global) as *const u16;
        if ptr.is_null() {
            return None;
        }
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
        let _ = GlobalUnlock(global);
        Some(text)
    }
}

/// Puts `text` on the clipboard in place of what it held.
pub fn write_text(text: &str) -> Result<(), String> {
    let Some(_open) = Open::new() else {
        return Err("the clipboard is busy; the copied text was not written".into());
    };
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: The clipboard is open. The block is moved to the clipboard, which owns it after
    // `SetClipboardData` succeeds.
    unsafe {
        let _ = EmptyClipboard();
        let global = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)
            .map_err(|e| format!("the clipboard has no room for the copied text: {e}"))?;
        let ptr = GlobalLock(global) as *mut u16;
        if ptr.is_null() {
            return Err("the clipboard block could not be locked".into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(global);
        SetClipboardData(CF_UNICODETEXT.0.into(), Some(HANDLE(global.0)))
            .map(|_| ())
            .map_err(|e| format!("the clipboard did not take the copied text: {e}"))
    }
}
