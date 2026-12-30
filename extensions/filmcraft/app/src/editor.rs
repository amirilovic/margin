//! FilmCraft as a Margin editor: one embedded [`FilmcraftApp`] per tab, drawn by `margin-editor`.
//!
//! - The file is a video (MP4, M4V, MOV) or a FilmCraft project (`.fcproj`). A video opens by
//!   path (`opensPath` in the manifest): Margin sends no bytes, and the editor makes a project
//!   with the clip on one sequence. A project opens from the bytes Margin sends. The video file
//!   is never written.
//! - The project is saved through [`ProjectServices`]: FilmCraft's own `file.saveCopy` writes
//!   to the project path, and the services keep those bytes in memory for `save` to return, so
//!   Margin does the writing. The project path is the project file itself, or `<stem>.fcproj`
//!   beside the video, which is where Margin saves it first. Media paths are stored relative to
//!   it, as FilmCraft does.
//! - A tab is clean when its project is the one last saved (or opened), so one undo of an edit
//!   brings the clean state back, which FilmCraft's own revision counter does not.
//! - The app runs in embedded mode (`vendor/PATCHES.md`): no header, menus, Home screen, About
//!   or update dialogs, and no command that opens, saves, closes or switches projects.
//! - File dialogs are Margin's panels (`files.rs`). Export writes where Margin's Save panel
//!   says.
//! - File > Export opens FilmCraft's Export screen (`show_export`). The agent and the CLI export
//!   H.264 MP4 through Margin's shared export (`export.rs`).

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use eframe::App as _;
use filmcraft_engine::{FsServices, Services, Session};
use filmcraft_os_codecs::SystemCodecs;
use filmcraft_project::Project;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::theme::{ThemeKind, Tokens};
use margin_editor::{
    Editor, ExportRequest, ExportStatus, FileInfo, MarginFiles, Selection, ThemeMode,
};
use serde_json::{Value, json};

use crate::bench::Bench;
use crate::files::Dialogs;
use crate::formats::{self, Stream, Unsupported};
use crate::mcp::McpHost;

pub use crate::services::ProjectServices;

static HARDWARE: std::sync::Once = std::sync::Once::new();

/// Hands video decoding to the operating system (VideoToolbox on macOS, Media Foundation on
/// Windows, VA-API, NVDEC and GStreamer on Linux) and AAC to AudioToolbox, Media Foundation or
/// GStreamer, once per process. FilmCraft's own H.264,
/// HEVC and AAC codecs are not in this build.
///
/// The system codecs register first: the last encoder registered is asked first, so on Windows
/// NVENC (registered by `filmcraft_platform`) stays ahead of the Media Foundation H.264 encoder, and
/// on Linux VA-API, NVDEC and NVENC stay ahead of GStreamer.
fn register_hardware_decoders() {
    HARDWARE.call_once(|| {
        let system = filmcraft_os_codecs::register();
        log::info!("system codecs: {system}");
        let hardware = filmcraft_platform::register();
        log::info!("hardware decoding: {hardware:?}");
    });
}

/// What a `save` sent to Margin: the revision and the project as they were, and the bytes.
struct Sent {
    revision: u64,
    project: Arc<Project>,
    bytes: Vec<u8>,
}

pub struct FilmcraftEditor {
    app: FilmcraftApp,
    ctx: egui::Context,
    /// The frame FilmCraft's `logic` and `ui` take. It never reaches a window: with no wgpu
    /// render state the app composites on the CPU.
    frame: eframe::Frame,
    dialogs: Dialogs,
    mcp: McpHost,
    /// The project file's bytes in, and the ones `file.saveCopy` wrote.
    services: ProjectServices,
    /// Where the project lives: the `.fcproj` itself, or `<stem>.fcproj` beside the video.
    project_path: String,
    /// The video the project was made from, when the tab was opened on one.
    source: Option<String>,
    name: String,
    /// The project as the file has it: as opened or as last saved.
    clean: Option<Arc<Project>>,
    /// The answer of the last `changed` check, by revision.
    changed_at: std::cell::Cell<Option<(u64, bool)>>,
    /// The file could not be opened, so what is on screen is not the file: saving would replace it.
    broken: Option<String>,
    /// What the system's codecs can do on this machine. Tests set it.
    codecs: SystemCodecs,
    /// The notice lines for clips with a stream the build cannot decode, and the revision they
    /// were read at. The bar shows until the tab closes.
    notices: (u64, Vec<String>),
    /// The line for ingest settings the tab switched off when it opened the project.
    ingest_note: Option<String>,
    /// The project's ingest settings as the file holds them, when the tab keeps ingest off in
    /// memory (`keep_ingest_off`). `save` and `encode` write these back.
    ingest_kept: Option<filmcraft_project::IngestSettings>,
    /// Margin refused the last save, so the project stays dirty.
    failed: bool,
    /// Each `save` Margin has not answered yet, oldest first.
    sent: VecDeque<Sent>,
    /// The last encoding and the project it encodes.
    encoded: Option<(Arc<Project>, Vec<u8>)>,
    /// The exports Margin asked for that have not ended, by the id of its request.
    exports: HashMap<u64, crate::export::Running>,
    /// Exports Margin cancelled whose job has not ended. Their file is removed when it does.
    cancelled: Vec<crate::export::Running>,
    appearance: &'static str,
    opened: Instant,
    bench: Option<Bench>,
}

impl Drop for FilmcraftEditor {
    /// A tab closed during an export. Margin sends no cancel for it and stops asking, so the
    /// exports end here with their files removed.
    fn drop(&mut self) {
        crate::export::abandon(
            &self.app,
            self.exports.values().chain(self.cancelled.iter()),
        );
    }
}

impl FilmcraftEditor {
    /// Removes the file of each cancelled export whose job has ended, whether it was cancelled in
    /// time, finished first or failed. Nobody polls for these.
    fn sweep_cancelled(&mut self) {
        let app = &self.app;
        self.cancelled
            .retain(|running| !crate::export::sweep(app, running));
    }

    pub fn new(ctx: &egui::Context, files: MarginFiles) -> Self {
        filmcraft_ui_egui::framework::install_headless(ctx);
        register_hardware_decoders();
        dump_commands();
        let dialogs = Dialogs::new(files);
        let services = ProjectServices::new(Arc::new(FsServices));
        let mut app = new_app(&services, &dialogs, "dark");
        // Windows tests leave out the real audio output: cpal keeps its WASAPI device enumerator in
        // the COM apartment of the thread that first used it, and libtest ends that thread with
        // its test, so the next test to use it read freed memory (STATUS_ACCESS_VIOLATION).
        if !cfg!(all(test, windows)) {
            app.audio = Some(Box::new(crate::audio::CpalOut::new()));
            let rate = app
                .session
                .active_sequence()
                .map(|sequence| sequence.settings.sample_rate);
            app.scrub_out = Some(Box::new(crate::audio::CpalScrubOut::new(
                &app.session.prefs.audio_hardware,
                rate,
            )));
        }
        Self {
            app,
            ctx: ctx.clone(),
            frame: eframe::Frame::_new_kittest(),
            dialogs,
            mcp: McpHost,
            services,
            project_path: String::new(),
            source: None,
            name: String::new(),
            clean: None,
            changed_at: std::cell::Cell::new(None),
            broken: None,
            codecs: filmcraft_os_codecs::system_codecs(),
            notices: (u64::MAX, Vec::new()),
            ingest_note: None,
            ingest_kept: None,
            failed: false,
            sent: VecDeque::new(),
            encoded: None,
            exports: HashMap::new(),
            cancelled: Vec::new(),
            appearance: "dark",
            opened: Instant::now(),
            bench: None,
        }
    }

    /// Replaces the session with a new one, keeping the audio outputs, and opens the file in it.
    fn replace_with(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.encoded = None;
        self.sent.clear();
        self.failed = false;
        self.changed_at.set(None);
        self.broken = None;
        self.notices = (u64::MAX, Vec::new());
        self.ingest_note = None;
        self.ingest_kept = None;
        let audio = self.app.audio.take();
        let scrub = self.app.scrub_out.take();
        self.app = new_app(&self.services, &self.dialogs, self.appearance);
        self.app.audio = audio;
        self.app.scrub_out = scrub;
        self.ctx.request_repaint();
        let opened = if bytes.is_empty() {
            match self.source.clone() {
                Some(video) => self.open_video(&video),
                None => self.open_project_file(),
            }
        } else {
            self.open_project_bytes(bytes)
        };
        match opened {
            Ok(()) => {
                self.ingest_note = self.switch_off_prores_ingest();
                self.keep_ingest_off();
                self.clean = Some(self.app.session.project.clone());
                self.app.session.saved_revision = self.app.session.revision;
                Ok(())
            }
            Err(why) => {
                self.broken = Some(why.clone());
                // A sentence from `formats` does not carry the file's name, which the screen's
                // heading has. Margin gets it with the name.
                if why.starts_with(&self.name) {
                    Err(why)
                } else {
                    Err(format!("{} did not open. {why}", self.name))
                }
            }
        }
    }

    /// The project in `bytes`, at the project path.
    fn open_project_bytes(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        self.services.set_project(&self.project_path, Some(bytes));
        self.app
            .session
            .execute("file.open", json!({ "path": self.project_path }))
            .map(|_| ())
            .map_err(|e| format!("{} did not open: {e}", self.name))
    }

    /// The project file on disk.
    fn open_project_file(&mut self) -> Result<(), String> {
        let bytes = std::fs::read(&self.project_path)
            .map_err(|e| format!("{} did not open: {e}", self.name))?;
        self.open_project_bytes(bytes)
    }

    /// A new project with the clip and one sequence made from it.
    fn open_video(&mut self, path: &str) -> Result<(), String> {
        self.services.set_project(&self.project_path, None);
        let stem = Path::new(&self.name)
            .file_stem()
            .map_or_else(|| self.name.clone(), |s| s.to_string_lossy().into_owned());
        let name = self.name.clone();
        let fail = |why: String| format!("{name} did not open: {why}");
        let session = &mut self.app.session;
        session
            .execute("file.newProject", json!({ "name": stem }))
            .map_err(|e| fail(e.to_string()))?;
        let imported = session
            .execute("file.import", json!({ "paths": [path] }))
            .map_err(|e| fail(e.to_string()))?;
        let item = imported["items"]
            .as_array()
            .and_then(|items| items.first())
            .and_then(Value::as_u64)
            .ok_or_else(|| fail(imported["errors"].to_string()))?;
        session
            .execute(
                "file.newSequence",
                json!({ "name": stem, "fromItem": item }),
            )
            .map_err(|e| fail(e.to_string()))?;
        // The clip is in the project, but nothing would draw it.
        if let Some(found) = self
            .unsupported()
            .into_iter()
            .find(|u| u.stream == Stream::Video)
        {
            return Err(formats::cannot_open(&found));
        }
        Ok(())
    }

    /// Ingest that makes proxies or transcodes of what is imported would encode ProRes, which this
    /// build cannot. The project opens with ingest off, and the tab says so. Margin's copy of the
    /// project is the same as the file's until the next edit, so nothing shows as changed.
    fn switch_off_prores_ingest(&mut self) -> Option<String> {
        use filmcraft_engine::proxies::{DEFAULT_PROXY_PRESET, DEFAULT_TRANSCODE_PRESET, preset};
        use filmcraft_project::IngestAction;
        let ingest = self.app.session.project.settings.ingest.clone();
        if !ingest.enabled || ingest.action == IngestAction::Copy {
            return None;
        }
        let default = if ingest.action == IngestAction::Transcode {
            DEFAULT_TRANSCODE_PRESET
        } else {
            DEFAULT_PROXY_PRESET
        };
        let id = if ingest.preset.is_empty() {
            default
        } else {
            ingest.preset.as_str()
        };
        let prores = preset(id).is_none_or(|p| p.format == filmcraft_export::Format::ProRes);
        if !prores {
            return None;
        }
        let done = self
            .app
            .session
            .execute("project.ingestSettings", json!({"enabled": false}));
        Some(match done {
            Ok(_) => formats::ingest_off(),
            Err(_) => formats::ingest_not_off(),
        })
    }

    /// Margin only reads the files it imports (`import_files`, the Import button and a drop). A
    /// project whose ingest settings copy, transcode or make proxies would write beside the
    /// source, so the tab runs with ingest off. The file keeps its setting: this is not an edit
    /// (no undo step, not dirty), and `project_bytes` writes the saved value back.
    fn keep_ingest_off(&mut self) {
        let project = Arc::make_mut(&mut self.app.session.project);
        if project.settings.ingest.enabled {
            self.ingest_kept = Some(project.settings.ingest.clone());
            project.settings.ingest.enabled = false;
        }
    }

    /// The clips of the open project with a stream this build cannot decode.
    fn unsupported(&self) -> Vec<Unsupported> {
        formats::unsupported_in(&self.app.session.project, &self.codecs)
    }

    /// Whether the project differs from the file's. FilmCraft's own flag counts every undo as a
    /// new revision, so it only rules out a project that cannot have changed.
    fn changed(&self) -> bool {
        let session = &self.app.session;
        if session.revision == session.saved_revision {
            return false;
        }
        if let Some((revision, changed)) = self.changed_at.get()
            && revision == session.revision
        {
            return changed;
        }
        let changed = match &self.clean {
            Some(clean) => !Arc::ptr_eq(clean, &session.project) && **clean != *session.project,
            None => true,
        };
        self.changed_at.set(Some((session.revision, changed)));
        changed
    }

    /// The project's bytes as the file holds them. Nothing changes in the session.
    fn project_bytes(&mut self) -> Result<Vec<u8>, String> {
        if let Some(why) = &self.broken {
            return Err(format!(
                "{} did not open, so it is not saved: saving would replace the file with what is on screen ({why})",
                self.name
            ));
        }
        let project = self.app.session.project.clone();
        if let Some((at, bytes)) = &self.encoded
            && Arc::ptr_eq(at, &project)
        {
            return Ok(bytes.clone());
        }
        self.services.clear_written();
        if let Some(kept) = &self.ingest_kept {
            let mut as_saved = (*project).clone();
            as_saved.settings.ingest = kept.clone();
            self.app.session.project = Arc::new(as_saved);
        }
        let saved = self
            .app
            .session
            .execute("file.saveCopy", json!({ "path": self.project_path }));
        if self.ingest_kept.is_some() {
            self.app.session.project = project.clone();
        }
        saved.map_err(|e| format!("couldn't encode {}: {e}", self.name))?;
        let bytes = self
            .services
            .take_written()
            .ok_or_else(|| format!("couldn't encode {}", self.name))?;
        self.encoded = Some((project, bytes.clone()));
        Ok(bytes)
    }
}

/// An embedded app on a session whose project file goes through `services`, with Margin's panels
/// as its file dialogs and Margin's theme.
fn new_app(services: &ProjectServices, dialogs: &Dialogs, appearance: &str) -> FilmcraftApp {
    let services: Arc<dyn Services> = Arc::new(services.clone());
    let mut session = Session::new(services);
    session.prefs.appearance.appearance_mode = appearance.to_string();
    let mut app = FilmcraftApp::new(session);
    app.embedded = true;
    app.hooks.run_dialog = Some(dialogs.runner());
    app
}

/// Whether FilmCraft imports the dropped file as media: a video, audio or still image file. A
/// project and the interchange files (EDL, XML, AAF, subtitles) are not, and Margin opens them.
fn importable(path: &Path) -> bool {
    filmcraft_media::is_importable(path)
}

/// The path of the project file for `file`: itself, or `<stem>.fcproj` beside a video.
pub fn project_path_for(path: &str) -> String {
    let path = Path::new(path);
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("fcproj"))
    {
        path.to_string_lossy().into_owned()
    } else {
        path.with_extension("fcproj").to_string_lossy().into_owned()
    }
}

impl Editor for FilmcraftEditor {
    fn open(&mut self, file: &FileInfo, bytes: Vec<u8>) -> Result<(), String> {
        let Some(path) = file.path.clone() else {
            return Err("FilmCraft needs the file's path".into());
        };
        self.name = file.name.clone();
        self.project_path = project_path_for(&path);
        let is_project = self.project_path == path;
        self.source = (!is_project).then_some(path);
        self.opened = Instant::now();
        log::info!("BENCH open wall_ms={}", wall_ms());
        let result = self.replace_with(bytes);
        self.bench = Bench::from_env(self.opened);
        result
    }

    fn reload(&mut self, bytes: Vec<u8>) {
        // Margin reloads only a tab without unsaved edits, or one whose edits it undoes, so
        // replacing the project loses nothing. A `saved` for the old one is not coming.
        if let Err(why) = self.replace_with(bytes) {
            log::error!("reload failed: {why}");
        }
    }

    fn is_dirty(&self) -> bool {
        self.failed || (self.broken.is_none() && self.changed())
    }

    fn save(&mut self) -> Result<Vec<u8>, String> {
        let bytes = self.project_bytes()?;
        self.sent.push_back(Sent {
            revision: self.app.session.revision,
            project: self.app.session.project.clone(),
            bytes: bytes.clone(),
        });
        Ok(bytes)
    }

    fn save_answered(&mut self, saved: bool) {
        let Some(sent) = self.sent.pop_front() else {
            return;
        };
        self.failed = !saved;
        if saved {
            self.clean = Some(sent.project);
            self.changed_at.set(None);
            // Edits made since the save stay unsaved: only the revision as sent counts as saved.
            if self.app.session.revision >= sent.revision {
                self.app.session.saved_revision = sent.revision;
            }
            let _ = sent.bytes;
        }
        self.ctx.request_repaint();
    }

    fn encode(&mut self) -> Result<Vec<u8>, String> {
        self.project_bytes()
    }

    /// File > Export opens FilmCraft's own Export screen for the active sequence, as its Export
    /// button does. Nothing is written until the person confirms there.
    fn show_export(&mut self) {
        if self.broken.is_some() {
            return;
        }
        if let Err(why) =
            filmcraft_ui_egui::menus::invoke(&mut self.app, &self.ctx, "mode.export", json!({}))
        {
            log::warn!("the export screen did not open: {why}");
        }
        self.ctx.request_repaint();
    }

    /// An export of the whole active sequence as H.264 MP4 into Margin's file, with FilmCraft's
    /// default settings. The render is FilmCraft's own background job.
    fn begin_export(&mut self, request: ExportRequest) -> Option<Result<(), String>> {
        if let Some(why) = &self.broken {
            return Some(Err(format!(
                "{} did not open, so there is nothing to export ({why})",
                self.name
            )));
        }
        let id = request.id;
        let started =
            crate::export::start(&mut self.app, &request, &self.project_path, &self.codecs);
        self.ctx.request_repaint();
        Some(started.map(|running| {
            self.exports.insert(id, running);
        }))
    }

    fn poll_export(&mut self, id: u64) -> ExportStatus {
        let Some(running) = self.exports.get(&id) else {
            return ExportStatus::Failed("FilmCraft has no such export".into());
        };
        let status = crate::export::poll(&self.app, running);
        if !matches!(status, ExportStatus::Running(_)) {
            self.exports.remove(&id);
        }
        self.ctx.request_repaint();
        status
    }

    fn cancel_export(&mut self, id: u64) {
        if let Some(running) = self.exports.remove(&id) {
            crate::export::cancel(&self.app, &running);
            self.cancelled.push(running);
            self.sweep_cancelled();
        }
    }

    fn selection(&mut self, _ctx: &egui::Context) -> Option<Selection> {
        None
    }

    fn mcp(&mut self, message: Value) -> Option<Value> {
        let reply = self.mcp.handle(&mut self.app, &self.ctx, message);
        self.ctx.request_repaint();
        reply
    }

    fn set_theme(&mut self, mode: ThemeMode) {
        self.appearance = match mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
        };
        self.app.session.prefs.appearance.appearance_mode = self.appearance.to_string();
        self.ctx.request_repaint();
    }

    fn before_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // A media file dropped here is imported, as FilmCraft does. Margin opens every other file
        // as its own tab, a project included, so those never reach FilmCraft.
        raw.dropped_files.retain(|file| importable(file.path()));
        raw.hovered_files
            .retain(|file| file.path.as_deref().is_some_and(importable));
        self.dialogs.poll();
        self.app.raw_input_hook(ctx, raw);
        self.app.logic(ctx, &mut self.frame);
        if let Some(bench) = &mut self.bench {
            bench.step(&mut self.app, ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.sweep_cancelled();
        // The app sets its own colours on its first pass, which a screen drawn here comes before.
        let tokens = Tokens::for_kind(if self.appearance == "light" {
            ThemeKind::Light
        } else {
            ThemeKind::Dark
        });
        // A file that did not open leaves an empty project, which FilmCraft would draw as a
        // blank editor with its demo button. Say why instead.
        if let Some(why) = &self.broken {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, tokens.panel_bg);
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 3.0).max(0.0));
                ui.add(egui::Label::new(
                    egui::RichText::new(format!("{} did not open", self.name))
                        .heading()
                        .color(tokens.text),
                ));
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(why.as_str()).color(tokens.text)).wrap(),
                );
                ui.add_space(8.0);
                ui.add(egui::Label::new(
                    egui::RichText::new("The file is not changed and is not saved over.")
                        .color(tokens.text_dim),
                ));
            });
            return;
        }
        let revision = self.app.session.revision;
        if self.notices.0 != revision {
            let mut lines: Vec<String> = self.ingest_note.iter().cloned().collect();
            lines.extend(self.unsupported().iter().map(formats::notice));
            self.notices = (revision, lines);
        }
        // Linux: the export screen lists H.264 only when both encoders exist, so say why not
        let mut shown = self.notices.1.clone();
        shown.extend(formats::export_notice(&self.codecs));
        if shown.is_empty() {
            self.app.ui(ui, &mut self.frame);
            return;
        }
        // The notice sits in a strip above the editor, which draws in what is left.
        let full = ui.max_rect();
        let bar = egui::Frame::new()
            .fill(tokens.header_bg)
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for line in &shown {
                    ui.add(
                        egui::Label::new(egui::RichText::new(line.as_str()).color(tokens.text))
                            .wrap(),
                    );
                }
            });
        let rest =
            egui::Rect::from_min_max(egui::pos2(full.min.x, bar.response.rect.max.y), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rest), |ui| {
            self.app.ui(ui, &mut self.frame);
        });
    }
}

/// Wall-clock milliseconds since the Unix epoch.
pub fn wall_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Spike only (#109): with `FILMCRAFT_DUMP_COMMANDS=<path>`, writes every registered command id,
/// engine and UI-only, one per line, for the block and allow list of a one-file tab.
fn dump_commands() {
    let Some(path) = std::env::var_os("FILMCRAFT_DUMP_COMMANDS") else {
        return;
    };
    let mut lines: Vec<String> = filmcraft_engine::command_specs()
        .iter()
        .map(|spec| format!("engine\t{}\t{}", spec.id, spec.label))
        .collect();
    lines.extend(
        filmcraft_ui_egui::menus::external_commands()
            .iter()
            .map(|command| format!("ui\t{}", command.id)),
    );
    if let Err(error) = std::fs::write(&path, lines.join("\n")) {
        log::error!("could not write the command list: {error}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "editor_tests.rs"]
mod editor_tests;
