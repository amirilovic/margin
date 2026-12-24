use super::FigApp;
use crate::i18n::tr;

impl FigApp {
    /// Put `text` on the system clipboard. Input injected through the control channel never
    /// replaces what the user copied: this also applies to images and named SVG below. Returns
    /// whether the copy happened or was left out on purpose, so a caller may say "copied"; a write
    /// the clipboard refused is told to the user here and returns false.
    pub(crate) fn clipboard_set_text(&mut self, text: &str) -> bool {
        if self.control_synthetic {
            return true;
        }
        self.services.clipboard_set_text(text);
        self.clipboard_written()
    }

    /// Mirror a design selection with its suggested file name.
    pub(crate) fn clipboard_set_svg(&mut self, svg: &str, name: &str) -> bool {
        if self.control_synthetic {
            return true;
        }
        self.services.clipboard_set_svg(svg, name);
        self.clipboard_written()
    }

    /// [`Self::clipboard_set_text`] for an image (straight RGBA).
    pub(crate) fn clipboard_set_png(&mut self, width: u32, height: u32, rgba: &[u8]) -> bool {
        if self.control_synthetic {
            return true;
        }
        self.services.clipboard_set_png(width, height, rgba);
        self.clipboard_written()
    }

    /// Asks the services whether the write just made failed, and says so if it did.
    fn clipboard_written(&mut self) -> bool {
        let Some(why) = self.services.clipboard_write_failed() else {
            return true;
        };
        log::warn!("clipboard write failed: {why}");
        self.toast(tr("Couldn't copy to the clipboard."));
        false
    }
}
