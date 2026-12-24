//! FigCraft's platform services inside Margin. Margin owns the file: FigCraft's own File > Save
//! becomes a save request to Margin. File panels are Margin's (`margin_editor::MarginFiles`):
//! Place image and the other one-file tools open through them, and an export (FigCraft hands it
//! over as a download) asks where to write it with Margin's Save panel. Panels that would open,
//! save as or add other documents are refused quietly. The clipboard is Margin's pasteboard
//! (`margin_editor::clipboard`): text, pictures, HTML and a copied image file go through it, and a
//! refused write is reported so FigCraft can say so. URLs keep FigCraft's defaults, which do
//! nothing.

use std::cell::Cell;
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::task::Poll;

use figcraft_ui_egui::{DialogFuture, ManyFuture, Services};
use margin_editor::clipboard::{Image, Pasteboard};
use margin_editor::{FileFilter, MarginFiles, PickKind, PickRequest, Picked};

/// The file types FigCraft opens as documents: a panel for one of these would open another file.
const DOCUMENTS: &[&str] = &["figcraft", "fig", "jam", "penpot", "sketch", "xd"];

/// Whether a file of extension `ext` is a document FigCraft would open in place of Margin's.
pub fn is_document_ext(ext: &str) -> bool {
    DOCUMENTS.iter().any(|d| d.eq_ignore_ascii_case(ext))
}

/// Whether `path` is a document FigCraft would open in place of Margin's.
pub fn is_document(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(is_document_ext)
}

pub struct MarginServices {
    want_save: Rc<Cell<bool>>,
    dark: Rc<Cell<bool>>,
    files: MarginFiles,
    pasteboard: Box<dyn Pasteboard>,
    /// Why the last clipboard write failed, until FigCraft asks.
    write_failed: Option<String>,
}

/// The raster formats FigCraft reads from a copied file.
const PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tif", "tiff"];

impl MarginServices {
    pub fn new(
        want_save: Rc<Cell<bool>>,
        dark: Rc<Cell<bool>>,
        files: MarginFiles,
        pasteboard: Box<dyn Pasteboard>,
    ) -> Self {
        Self {
            want_save,
            dark,
            files,
            pasteboard,
            write_failed: None,
        }
    }

    /// Remembers whether the write just made worked.
    fn written(&mut self, result: Result<(), String>) {
        self.write_failed = result.err();
    }

    fn request(kind: PickKind, title: &str, exts: &[&str]) -> PickRequest {
        let extensions: Vec<String> = exts
            .iter()
            .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
            .collect();
        PickRequest {
            kind,
            title: (!title.is_empty()).then(|| title.to_string()),
            filters: if extensions.is_empty() {
                Vec::new()
            } else {
                vec![FileFilter {
                    name: title.to_string(),
                    extensions,
                }]
            },
            ..Default::default()
        }
    }

    /// The chosen paths of pick `id`, once Margin answered.
    fn answer(&self, id: u64) -> impl Future<Output = Option<Vec<PathBuf>>> + 'static {
        let files = self.files.clone();
        poll_fn(move |_| match files.take_answer(id) {
            // FigCraft polls its dialog on every pass, and Margin's answer brings a pass.
            None => Poll::Pending,
            Some(Picked::Paths(paths)) if !paths.is_empty() => Poll::Ready(Some(paths)),
            Some(_) => Poll::Ready(None),
        })
    }
}

impl Services for MarginServices {
    fn pick_open(&mut self, title: &str, exts: &[&str]) -> DialogFuture {
        if exts.iter().any(|e| is_document_ext(e)) {
            log::info!("refused an open panel for documents ({title})");
            return Box::pin(std::future::ready(None));
        }
        let id = self.files.pick(Self::request(PickKind::Open, title, exts));
        let answer = self.answer(id);
        Box::pin(async move { answer.await.and_then(|p| p.into_iter().next()) })
    }

    fn pick_open_many(&mut self, title: &str, exts: &[&str]) -> ManyFuture {
        if exts.iter().any(|e| is_document_ext(e)) {
            log::info!("refused an open panel for documents ({title})");
            return Box::pin(std::future::ready(None));
        }
        let id = self
            .files
            .pick(Self::request(PickKind::OpenMany, title, exts));
        Box::pin(self.answer(id))
    }

    fn pick_save(&mut self, title: &str, name: &str, exts: &[&str]) -> DialogFuture {
        if exts.iter().any(|e| is_document_ext(e)) {
            log::info!("refused a save panel for documents ({title})");
            return Box::pin(std::future::ready(None));
        }
        let mut request = Self::request(PickKind::Save, title, exts);
        request.file_name = Some(name.to_string());
        let id = self.files.pick(request);
        let answer = self.answer(id);
        Box::pin(async move { answer.await.and_then(|p| p.into_iter().next()) })
    }

    /// Saves go out as downloads, so FigCraft hands the file over instead of asking for a path.
    fn downloads(&self) -> bool {
        true
    }

    /// File > Save inside FigCraft asks Margin to save the open file; it stays unsaved until
    /// Margin's `saved` arrives. Any other download (an export, a plugin's file) asks where to go
    /// with Margin's Save panel and is written there. Another document is never written.
    fn download(&mut self, name: &str, bytes: &[u8]) -> bool {
        let ext = Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_string();
        if ext.eq_ignore_ascii_case("figcraft") {
            self.want_save.set(true);
            return false;
        }
        if is_document_ext(&ext) {
            log::info!("refused a download of {name}: Margin keeps only the open file");
            return false;
        }
        let exts: Vec<&str> = if ext.is_empty() {
            Vec::new()
        } else {
            vec![ext.as_str()]
        };
        let mut request = Self::request(PickKind::Save, "", &exts);
        request.file_name = Some(name.to_string());
        let _ = self.files.save(request, bytes.to_vec());
        true
    }

    fn system_dark(&self) -> Option<bool> {
        Some(self.dark.get())
    }

    fn clipboard_set_text(&mut self, text: &str) {
        let result = self.pasteboard.write_text(text);
        self.written(result);
    }

    fn clipboard_set_png(&mut self, width: u32, height: u32, rgba: &[u8]) {
        let image = Image {
            width,
            height,
            rgba: rgba.to_vec(),
        };
        let result = self.pasteboard.write_image(&image);
        self.written(result);
    }

    fn clipboard_write_failed(&mut self) -> Option<String> {
        self.write_failed.take()
    }

    fn clipboard_get_text(&mut self) -> Option<String> {
        self.pasteboard.read_text()
    }

    fn clipboard_get_html(&mut self) -> Option<String> {
        self.pasteboard.read_html()
    }

    fn clipboard_get_image(&mut self) -> Option<(u32, u32, Vec<u8>)> {
        let image = self.pasteboard.read_image()?;
        Some((image.width, image.height, image.rgba))
    }

    /// The one picture file a Finder copy holds. Several files, or one that is not a raster
    /// picture, are not a picture paste.
    fn clipboard_image_file(&mut self) -> Option<PathBuf> {
        let mut files = self.pasteboard.read_files();
        if files.len() != 1 {
            return None;
        }
        let file = files.pop()?;
        let ext = file.extension().and_then(|e| e.to_str())?;
        PICTURES
            .iter()
            .any(|p| p.eq_ignore_ascii_case(ext))
            .then_some(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use margin_editor::clipboard::MemoryPasteboard;

    #[test]
    fn documents_are_refused_and_pictures_are_not() {
        for ext in ["figcraft", "FIG", "jam"] {
            assert!(is_document_ext(ext), "{ext}");
        }
        for ext in ["png", "svg", "pdf", "csv", "json"] {
            assert!(!is_document_ext(ext), "{ext}");
        }
        assert!(is_document(Path::new("/a/board.figcraft")));
        assert!(!is_document(Path::new("/a/photo.jpg")));
    }

    #[test]
    fn a_document_panel_answers_cancelled_without_asking_margin() {
        let files = MarginFiles::new(egui::Context::default());
        let mut services = MarginServices::new(
            Rc::new(Cell::new(false)),
            Rc::new(Cell::new(false)),
            files.clone(),
            Box::new(MemoryPasteboard::new()),
        );
        drop(services.pick_open("Add library", &["figcraft"]));
        assert!(!files.pending(), "no panel for a document");
        drop(services.pick_open("Place image", &["png", "jpg"]));
        assert!(files.pending(), "a picture panel goes to Margin");
    }
}
