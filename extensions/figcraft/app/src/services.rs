//! FigCraft's platform services inside Margin. Margin owns the file: FigCraft's own File > Save
//! becomes a save request to Margin, and nothing else is written anywhere. Dialogs, URLs and the
//! clipboard keep FigCraft's defaults, which do nothing.

use std::cell::Cell;
use std::rc::Rc;

use figcraft_ui_egui::Services;

pub struct MarginServices {
    want_save: Rc<Cell<bool>>,
    dark: Rc<Cell<bool>>,
}

impl MarginServices {
    pub fn new(want_save: Rc<Cell<bool>>, dark: Rc<Cell<bool>>) -> Self {
        Self { want_save, dark }
    }
}

impl Services for MarginServices {
    /// Saves go out as downloads, so FigCraft hands the file over instead of asking for a path.
    fn downloads(&self) -> bool {
        true
    }

    /// File > Save inside FigCraft: ask Margin to save the open file. Refused here, so the file
    /// stays unsaved until Margin's `saved` arrives. Other downloads (exports, plugins) have
    /// nowhere to go.
    fn download(&mut self, name: &str, _bytes: &[u8]) -> bool {
        if name.to_ascii_lowercase().ends_with(".figcraft") {
            self.want_save.set(true);
        } else {
            log::info!("refused a download of {name}: Margin keeps only the open file");
        }
        false
    }

    fn system_dark(&self) -> Option<bool> {
        Some(self.dark.get())
    }
}
