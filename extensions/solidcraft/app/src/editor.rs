//! SolidCraft as a Margin editor: one [`SolveApp`] per open document, drawn by `margin-editor`.
//!
//! Margin owns the file, the tabs and the window. SolidCraft draws its model view and the panels
//! its own switches leave on (`embed_editor`: no application bar, no start page, no New, Open or
//! Save of its own).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use margin_editor::{Editor, FileInfo, Selection, ThemeMode};
use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_ui_egui::SolveApp;

use crate::model::{self, Kind};

/// The scene's depth bits, stencil bits and samples. egui's own pass has no depth and one
/// sample, so SolidCraft draws the scene offscreen and shows it in egui's pass (`set_wgpu_split`).
const DEPTH_BITS: u8 = 24;
const STENCIL_BITS: u8 = 8;
const SAMPLES: u32 = 4;

/// The device SolidCraft's viewport needs: egui's own request, with the limits lowered only where
/// the adapter cannot meet them and the depth and sampling features it offers
/// (`window_device_request`). wgpu's plain defaults fail the viewport's pipelines.
pub fn device_request(adapter: &wgpu::Adapter) -> wgpu::DeviceDescriptor<'static> {
    let base = wgpu::DeviceDescriptor {
        label: Some("margin-editor (solidcraft)"),
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: 8192,
            ..wgpu::Limits::default()
        },
        ..Default::default()
    };
    solidcraft_viewport_gpu::window_device_request(adapter, base)
}

pub struct SolidcraftEditor {
    app: SolveApp,
    /// The folder this document stages its files in. Removed when the editor goes.
    dir: PathBuf,
    render_state: Option<egui_wgpu::RenderState>,
    name: String,
    kind: Kind,
    /// The design as of the open, or the last save Margin took. A change is anything that makes
    /// the design differ from it.
    baseline: Option<Arc<Document>>,
    /// Set by the save key.
    want_save: bool,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: bool,
    /// Margin refused the last save, so the file stays dirty.
    failed: bool,
    /// The design as of each `save` that Margin has not answered yet, oldest first.
    sent: VecDeque<Arc<Document>>,
    /// The last encoding, kept while the design is the same, so a history snapshot of an unchanged
    /// design is the same bytes (STEP files carry a time stamp).
    encoded: Option<(Arc<Document>, Vec<u8>)>,
}

impl SolidcraftEditor {
    pub fn new(ctx: &egui::Context) -> Self {
        // SolidCraft's UI runtime, driven by Margin: there is no window of its own.
        let _ = ctx;
        let mut app = model::new_app();
        // `MARGIN_SOLIDCRAFT_CHROME=full` keeps SolidCraft's screen as it comes (for the write-up's
        // before picture); `viewer` also hides the panels that have a switch.
        match std::env::var("MARGIN_SOLIDCRAFT_CHROME").as_deref() {
            Ok("full") => {}
            Ok("viewer") => {
                trim_chrome(&mut app);
                app.ui.show_browser = false;
                app.ui.show_timeline = false;
                app.ui.ribbon_open = false;
            }
            _ => trim_chrome(&mut app),
        }
        // Margin gives a drag and a trackpad one button, the left one. Orbit with it.
        app.preferences
            .nav_button_map
            .insert("left".to_owned(), "orbit".to_owned());
        let tag = format!("doc-{:x}", next_id());
        let dir = model::scratch_dir(&tag).unwrap_or_else(|error| {
            log::error!("{error}");
            // Drop removes this folder, so it must never be the shared temporary folder itself.
            std::env::temp_dir().join(format!("margin-solidcraft-{}-{tag}", std::process::id()))
        });
        Self {
            app,
            dir,
            render_state: None,
            name: String::new(),
            kind: Kind::Stl,
            baseline: None,
            want_save: false,
            broken: false,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
        }
    }

    fn adopt(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.encoded = None;
        self.sent.clear();
        self.failed = false;
        match model::open(&mut self.app, &self.dir, name, bytes) {
            Ok(kind) => {
                self.kind = kind;
                self.baseline = Some(model::snapshot(&self.app));
                self.broken = false;
                Ok(())
            }
            Err(error) => {
                log::error!("couldn't open {name}: {error}");
                self.broken = true;
                Err(error)
            }
        }
    }

    fn encode_design(&mut self) -> Result<(Vec<u8>, Arc<Document>), String> {
        if self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen",
                self.name
            ));
        }
        let doc = model::snapshot(&self.app);
        if let Some((cached, bytes)) = &self.encoded
            && Arc::ptr_eq(cached, &doc)
        {
            return Ok((bytes.clone(), doc));
        }
        let bytes = model::export(&mut self.app, &self.dir, self.kind)
            .map_err(|e| format!("couldn't write {}: {e}", self.name))?;
        self.encoded = Some((doc.clone(), bytes.clone()));
        Ok((bytes, doc))
    }
}

impl Drop for SolidcraftEditor {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// SolidCraft's own switches for a host that owns the files and the window: no application bar,
/// no start page, no New, Open, Save or Close of its own.
fn trim_chrome(app: &mut SolveApp) {
    app.embed_editor = true;
}

fn next_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Editor for SolidcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        self.name = if file.name.is_empty() {
            "model.stl".to_owned()
        } else {
            file.name.clone()
        };
        let name = self.name.clone();
        self.adopt(&name, &bytes)
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        let name = self.name.clone();
        if let Err(error) = self.adopt(&name, &bytes) {
            log::error!("reload failed: {error}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed
            || self
                .baseline
                .as_ref()
                .is_some_and(|baseline| model::changed_since(&self.app, baseline))
    }

    fn take_save_request(&mut self) -> bool {
        std::mem::take(&mut self.want_save)
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let (bytes, doc) = self.encode_design()?;
        self.sent.push_back(doc);
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(sent) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        if saved {
            // Edits made since the save stay unsaved: only the design as sent counts as saved.
            self.baseline = Some(sent);
        }
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.encode_design().map(|(bytes, _)| bytes)
    }

    fn selection(&mut self, _ctx: &egui::Context) -> Option<Selection> {
        None
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let id = message
            .get("id")
            .filter(|id| id.is_string() || id.is_number())?;
        Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32603, "message": "the SolidCraft trial has no agent tools"},
        }))
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        let dark = mode == ThemeMode::Dark;
        self.app.preferences.theme = if dark { "dark" } else { "light" }.to_owned();
        self.app.ui.dark = dark;
    }

    fn set_render_state(&mut self, rs: &egui_wgpu::RenderState) {
        let samples = self
            .app
            .set_wgpu_split(rs, DEPTH_BITS, STENCIL_BITS, SAMPLES);
        log::info!(
            "SolidCraft view: {:?}, {samples}x samples",
            rs.adapter.get_info().backend
        );
        self.render_state = Some(rs.clone());
    }

    fn before_input(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Keys that would make, open or close a design. Margin handles these itself and does not
        // forward them; this is for any that still arrive. The save key asks Margin to save.
        raw.events.retain(|event| match key_chord(event) {
            Some(egui::Key::S) => {
                self.want_save = true;
                false
            }
            Some(egui::Key::N | egui::Key::O | egui::Key::W | egui::Key::F4) => false,
            _ => true,
        });
        self.app.raw_input_hook(raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.app.logic(&ctx);
        self.app.ui(ui);
        self.app.retain_view_pictures(self.render_state.as_ref());
    }
}

/// The key of a ⌘ chord (a key press with the command key and no alt), if the event is one.
fn key_chord(event: &egui::Event) -> Option<egui::Key> {
    match event {
        egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } if modifiers.command && !modifiers.alt => Some(*key),
        _ => None,
    }
}
