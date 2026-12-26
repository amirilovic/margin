//! The system clipboard, for the paste and copy egui expects its host to do.
//!
//! A windowed egui app gets this from `egui-winit`: the paste key reads the clipboard into an
//! `Event::Paste`, and `OutputCommand::CopyText` writes to it. An offscreen editor has no winit,
//! so this crate does both, and gives editors the same [`Pasteboard`] for the copy and paste
//! their own services do. [`SystemPasteboard`] is the real one. `macos.rs` and `windows.rs` read
//! and write its text, and arboard its pictures, HTML and file lists. [`MemoryPasteboard`] is
//! the one tests use: automated tests never touch the real clipboard.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::{deliver, install};

#[cfg(target_os = "linux")]
use linux as text;
#[cfg(target_os = "macos")]
use macos as text;
#[cfg(windows)]
use windows as text;

/// The most pixels a picture may have to be read from or written to the clipboard.
const MAX_PIXELS: u64 = 100_000_000;

/// A picture as straight (not premultiplied) RGBA, four bytes a pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// Whether the buffer is exactly width × height × 4 bytes and the picture is not larger than
    /// the clipboard takes.
    pub fn is_valid(&self) -> bool {
        let pixels = u64::from(self.width) * u64::from(self.height);
        pixels > 0
            && pixels <= MAX_PIXELS
            && pixels
                .checked_mul(4)
                .is_some_and(|bytes| usize::try_from(bytes).is_ok_and(|n| n == self.rgba.len()))
    }

    /// The picture as egui's premultiplied pixels.
    pub fn to_color_image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied(
            [self.width as usize, self.height as usize],
            &self.rgba,
        )
    }

    /// An egui picture as straight RGBA.
    pub fn from_color_image(image: &egui::ColorImage) -> Self {
        let rgba = image
            .pixels
            .iter()
            .flat_map(|pixel| pixel.to_srgba_unmultiplied())
            .collect();
        Self {
            width: image.size[0] as u32,
            height: image.size[1] as u32,
            rgba,
        }
    }
}

/// What an editor needs of the system clipboard.
pub trait Pasteboard {
    /// The plain text on the clipboard, when it holds any.
    fn read_text(&self) -> Option<String>;
    /// Puts `text` on the clipboard in place of what it held.
    fn write_text(&self, text: &str) -> Result<(), String>;
    /// The picture on the clipboard, when it holds one.
    fn read_image(&self) -> Option<Image>;
    /// Puts `image` on the clipboard in place of what it held.
    fn write_image(&self, image: &Image) -> Result<(), String>;
    /// The HTML on the clipboard, when it holds any.
    fn read_html(&self) -> Option<String>;
    /// The files on the clipboard, such as a Finder copy. Empty when it holds none.
    fn read_files(&self) -> Vec<PathBuf>;
}

/// The system clipboard. Making one touches nothing: each call opens the clipboard itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemPasteboard;

/// A [`Pasteboard`] on the system clipboard, for the run path.
pub fn system() -> Box<dyn Pasteboard> {
    Box::new(SystemPasteboard)
}

#[cfg(any(target_os = "macos", windows))]
fn open() -> Result<arboard::Clipboard, String> {
    arboard::Clipboard::new().map_err(|e| format!("the clipboard did not open: {e}"))
}

#[cfg(any(target_os = "macos", windows))]
impl Pasteboard for SystemPasteboard {
    fn read_text(&self) -> Option<String> {
        text::read_text()
    }

    fn write_text(&self, value: &str) -> Result<(), String> {
        text::write_text(value)
    }

    fn read_image(&self) -> Option<Image> {
        let data = open().ok()?.get().image().ok()?;
        let image = Image {
            width: u32::try_from(data.width).ok()?,
            height: u32::try_from(data.height).ok()?,
            rgba: data.bytes.into_owned(),
        };
        image.is_valid().then_some(image)
    }

    fn write_image(&self, image: &Image) -> Result<(), String> {
        if !image.is_valid() {
            return Err("the picture is empty, too large or malformed".into());
        }
        open()?
            .set()
            .image(arboard::ImageData {
                width: image.width as usize,
                height: image.height as usize,
                bytes: std::borrow::Cow::Borrowed(&image.rgba),
            })
            .map_err(|e| format!("the clipboard did not take the picture: {e}"))
    }

    fn read_html(&self) -> Option<String> {
        open().ok()?.get().html().ok()
    }

    fn read_files(&self) -> Vec<PathBuf> {
        open()
            .ok()
            .and_then(|mut clipboard| clipboard.get().file_list().ok())
            .unwrap_or_default()
    }
}

/// Linux: text goes through Margin (see `linux.rs`). Pictures, HTML and file lists do not:
/// the editor has no window, and the host's clipboard calls carry text only.
#[cfg(not(any(target_os = "macos", windows)))]
impl Pasteboard for SystemPasteboard {
    fn read_text(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        return text::read_text();
        #[cfg(not(target_os = "linux"))]
        None
    }

    fn write_text(&self, value: &str) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        return text::write_text(value);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = value;
            Err("this system has no clipboard support".into())
        }
    }

    fn read_image(&self) -> Option<Image> {
        None
    }

    fn write_image(&self, _image: &Image) -> Result<(), String> {
        Err("this system has no clipboard support".into())
    }

    fn read_html(&self) -> Option<String> {
        None
    }

    fn read_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }
}

#[derive(Default)]
struct Memory {
    text: Option<String>,
    image: Option<Image>,
    html: Option<String>,
    files: Vec<PathBuf>,
    reads: usize,
    writes: usize,
    fail_writes: bool,
}

/// A clipboard in memory, for tests. Clones share one state, so a test keeps a handle while the
/// code under test owns another. Like the real clipboard, a write replaces everything on it.
#[derive(Clone, Default)]
pub struct MemoryPasteboard {
    state: Rc<RefCell<Memory>>,
}

impl MemoryPasteboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes every write fail (or work again).
    pub fn set_fail_writes(&self, fail: bool) {
        self.state.borrow_mut().fail_writes = fail;
    }

    /// How many reads of any kind the clipboard has answered.
    pub fn reads(&self) -> usize {
        self.state.borrow().reads
    }

    /// How many writes the clipboard has taken. A refused write is not counted.
    pub fn writes(&self) -> usize {
        self.state.borrow().writes
    }

    /// Puts HTML on the clipboard in place of what it held, as another app would.
    pub fn put_html(&self, html: &str) {
        let mut state = self.state.borrow_mut();
        state.clear();
        state.html = Some(html.to_string());
    }

    /// Puts files on the clipboard in place of what it held, as a Finder copy does. The text
    /// stays, since Finder also offers the file's name as text.
    pub fn put_files(&self, files: Vec<PathBuf>, name: Option<&str>) {
        let mut state = self.state.borrow_mut();
        state.clear();
        state.files = files;
        state.text = name.map(str::to_string);
    }
}

impl Memory {
    fn clear(&mut self) {
        self.text = None;
        self.image = None;
        self.html = None;
        self.files.clear();
    }
}

impl Pasteboard for MemoryPasteboard {
    fn read_text(&self) -> Option<String> {
        let mut state = self.state.borrow_mut();
        state.reads += 1;
        state.text.clone()
    }

    fn write_text(&self, text: &str) -> Result<(), String> {
        let mut state = self.state.borrow_mut();
        if state.fail_writes {
            return Err("the pasteboard refused the write".into());
        }
        state.clear();
        state.text = Some(text.to_string());
        state.writes += 1;
        Ok(())
    }

    fn read_image(&self) -> Option<Image> {
        let mut state = self.state.borrow_mut();
        state.reads += 1;
        state.image.clone()
    }

    fn write_image(&self, image: &Image) -> Result<(), String> {
        let mut state = self.state.borrow_mut();
        if state.fail_writes {
            return Err("the pasteboard refused the write".into());
        }
        if !image.is_valid() {
            return Err("the picture is empty, too large or malformed".into());
        }
        state.clear();
        state.image = Some(image.clone());
        state.writes += 1;
        Ok(())
    }

    fn read_html(&self) -> Option<String> {
        let mut state = self.state.borrow_mut();
        state.reads += 1;
        state.html.clone()
    }

    fn read_files(&self) -> Vec<PathBuf> {
        let mut state = self.state.borrow_mut();
        state.reads += 1;
        state.files.clone()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn image(width: u32, height: u32) -> Image {
        Image {
            width,
            height,
            rgba: vec![9; (width * height * 4) as usize],
        }
    }

    #[test]
    fn a_picture_must_fit_its_buffer_and_the_size_limit() {
        assert!(image(2, 3).is_valid());
        assert!(!image(0, 3).is_valid());
        let mut short = image(2, 3);
        short.rgba.pop();
        assert!(!short.is_valid());
        let huge = Image {
            width: 20_000,
            height: 20_000,
            rgba: Vec::new(),
        };
        assert!(!huge.is_valid());
    }

    #[test]
    fn a_write_replaces_what_the_memory_pasteboard_held() {
        let board = MemoryPasteboard::new();
        board.write_image(&image(1, 1)).unwrap();
        board.write_text("hi").unwrap();
        assert_eq!(board.read_image(), None);
        assert_eq!(board.read_text().as_deref(), Some("hi"));
        board.set_fail_writes(true);
        assert!(board.write_text("no").is_err());
        assert_eq!(board.writes(), 2);
        assert_eq!(board.read_text().as_deref(), Some("hi"));
    }

    #[test]
    fn straight_pixels_survive_a_trip_through_egui() {
        let straight = Image {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 10, 20, 30, 0],
        };
        let back = Image::from_color_image(&straight.to_color_image());
        assert_eq!(&back.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(back.rgba[7], 0);
    }
}
