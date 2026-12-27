//! Embedded mode (Margin's patch): FilmCraft as one project in a tab of a host that owns the file
//! and the window.
//!
//! With [`crate::FilmcraftApp::embedded`] on, the app draws no header, menu bar, mode switch or
//! Home screen, never shows the About, Recovery or update dialogs, hides the panels that browse
//! the disk or hold other projects' things, and refuses the commands in [`BLOCKED`]. Every command
//! id is in exactly one of [`BLOCKED`] and [`ALLOWED`]: a registry test in the host fails on an id
//! in neither, so a command that FilmCraft adds later is decided on purpose.

use serde_json::Value;

use crate::dock::PanelKind;

/// How an id matches: exactly, or as a prefix that ends in a dot.
#[derive(Clone, Copy)]
pub enum Rule {
    Exact(&'static str),
    Prefix(&'static str),
}

impl Rule {
    fn matches(self, id: &str) -> bool {
        match self {
            Rule::Exact(name) => id == name,
            Rule::Prefix(prefix) => id.starts_with(prefix),
        }
    }
}

use Rule::{Exact, Prefix};

/// Commands the host refuses: they open, create, close, save or switch projects, write outside
/// the project, show what the host owns (the window, its settings, updates, help), run code,
/// download models, record, or browse the disk.
pub const BLOCKED: &[Rule] = &[
    Exact("file.newProject"),
    Exact("file.openDemoProject"),
    Exact("file.importDemoFootage"),
    Exact("file.open"),
    Prefix("file.close"),
    Prefix("file.save"),
    Exact("file.revert"),
    Exact("file.recover"),
    Exact("file.discardRecovery"),
    Exact("file.recoveryList"),
    Prefix("file.autoSave"),
    Exact("file.listAutoSaves"),
    Exact("file.projectManager"),
    Exact("file.templates"),
    Exact("file.newProjectFromTemplate"),
    Exact("file.reveal"),
    Exact("file.importAaf"),
    Exact("file.exportInterchange"),
    Exact("file.exportEdl"),
    Exact("file.exportAle"),
    Exact("file.exportOtio"),
    Exact("file.exportFcp7Xml"),
    Exact("file.exportFcpxml"),
    Exact("file.exportAaf"),
    Exact("file.exportOmf"),
    Exact("file.exportSelectionProject"),
    Exact("file.exportGraphicsTemplate"),
    Exact("file.mediaPropertiesFile"),
    Exact("file.replaceFonts"),
    Exact("file.projectSettings.scratchDisks"),
    Exact("mode.import"),
    Prefix("app."),
    Prefix("prefs."),
    Prefix("help."),
    Prefix("shortcuts."),
    Prefix("script."),
    Prefix("tts."),
    Prefix("voiceover."),
    Prefix("transcript."),
    Prefix("mediaCache."),
    Prefix("mediaBrowser."),
    Prefix("window.workspace."),
    Exact("window.dockAction"),
    Exact("window.dockPanel"),
    Exact("window.floatPanel"),
    Exact("window.closePanel"),
    Exact("window.openSearch"),
    Exact("window.toggleFullScreen"),
    Exact("view.fullScreenProgram"),
    Prefix("view.theme."),
    Exact("view.appearanceMode.next"),
    Exact("media.autoRelink"),
    Exact("media.search"),
    Exact("media.createProxies"),
    // Commands that encode ProRes in the background: render files for the render bar, and the
    // ingest settings that make proxies or transcodes on import.
    Exact("sequence.renderEffectsInToOut"),
    Exact("sequence.renderInToOut"),
    Exact("sequence.renderSelection"),
    Exact("project.ingestSettings"),
];

/// Commands that edit the one project, or act on what it holds, or export it.
pub const ALLOWED: &[Rule] = &[
    Prefix("file.new"),
    Exact("file.import"),
    Exact("file.importImageSequence"),
    Exact("file.importFromMediaBrowser"),
    Exact("file.exportMedia"),
    Exact("file.exportFrame"),
    Exact("file.mediaProperties"),
    Exact("file.projectSettings.general"),
    Exact("mode.edit"),
    Exact("mode.export"),
    Prefix("export."),
    Prefix("media."),
    Prefix("project."),
    Prefix("projectPanel."),
    Prefix("events."),
    Prefix("window."),
    Prefix("view."),
    Prefix("timeline."),
    Prefix("clip."),
    Prefix("sequence."),
    Prefix("edit."),
    Prefix("multicam."),
    Prefix("graphics."),
    Prefix("markers."),
    Prefix("trim."),
    Prefix("captions."),
    Prefix("mixer."),
    Prefix("effects."),
    Prefix("tool."),
    Prefix("textPanel."),
    Prefix("playhead."),
    Prefix("masks."),
    Prefix("playback."),
    Prefix("source."),
    Prefix("essentialSound."),
    Prefix("presets."),
    Prefix("lumetri."),
    Prefix("audio."),
    Prefix("lut."),
    Prefix("labels."),
    Prefix("clipMixer."),
    Prefix("colors."),
    Prefix("history."),
    Prefix("metadata."),
    Prefix("jobs."),
    Prefix("state."),
    Prefix("scopes."),
    Prefix("perf."),
    Prefix("panel."),
    Prefix("fonts."),
    Prefix("command."),
    Prefix("color."),
];

/// The panels an embedded app never shows: the ones that browse the disk, list the project's
/// media bins or hold things the host does not offer.
pub fn hidden_panel(panel: PanelKind) -> bool {
    matches!(
        panel,
        PanelKind::Project
            | PanelKind::MediaBrowser
            | PanelKind::Libraries
            | PanelKind::ProjectNotes
            | PanelKind::Events
            | PanelKind::Script
            | PanelKind::TextToSpeech
            | PanelKind::Progress
    )
}

/// The command ids of the panels [`hidden_panel`] hides (`window.panel.<Kind>`).
fn hidden_panel_command(id: &str) -> bool {
    PanelKind::ALL.iter().any(|p| hidden_panel(*p) && crate::menus::panel_command_id(*p) == id)
}

/// Whether the host refuses `id`. An id in neither list is refused too.
pub fn blocked(id: &str) -> bool {
    if hidden_panel_command(id) {
        return true;
    }
    if BLOCKED.iter().any(|rule| rule.matches(id)) {
        return true;
    }
    !ALLOWED.iter().any(|rule| rule.matches(id))
}

/// Whether `id` is in one of the two lists, so a registry test can find the ones that are in none.
pub fn decided(id: &str) -> bool {
    BLOCKED.iter().chain(ALLOWED).any(|rule| rule.matches(id)) || hidden_panel_command(id)
}

/// The sentence a refused command answers with.
pub fn refusal(id: &str) -> String {
    format!("{id} is not available here: the host owns the file, its window and its settings")
}

/// Whether a call by an agent or a script is refused: a blocked command, or any call that names a
/// file on disk to read or write (`path`, `paths`, `file`, `files`, `folder`, `directory`).
pub fn blocked_call(id: &str, params: &Value) -> bool {
    const PATH_KEYS: &[&str] = &["path", "paths", "file", "files", "folder", "directory"];
    blocked(id) || PATH_KEYS.iter().any(|key| params.get(*key).is_some_and(|v| v.is_string() || v.is_array()))
}

/// Control methods the host refuses: they close or resize the window or capture it to a file.
/// `ui.panel.show` of a hidden panel and the keys of `ui.set` that switch workspace, theme or
/// settings are refused where they are handled.
pub fn blocked_method(method: &str) -> bool {
    matches!(method, "app.quit" | "ui.screenshot" | "ui.resize")
}

use crate::FilmcraftApp;
use crate::state::Mode;
use crate::theme::Tokens;

/// The height of the strip with Back above the Export screen.
const EXPORT_BAR: f32 = 30.0;

impl FilmcraftApp {
    /// Runs before each pass of an embedded app: no header, menu bar or Home screen, no About,
    /// Recovery or update dialog, and none of the hidden panels in the layout.
    pub fn embedded_prepare(&mut self) {
        self.ui.show_header = false;
        self.ui.show_menu_bar = false;
        if matches!(self.dialog, Some(crate::Dialog::About | crate::Dialog::Recovery)) {
            self.dialog = None;
        }
        if self.ui.mode == Mode::Import {
            self.ui.mode = Mode::Edit;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.disable_updates();
        self.report_failed_jobs();
        for panel in PanelKind::ALL {
            if hidden_panel(panel) && self.ui.dock.contains(&panel) {
                let _ = self.apply_dock(craft_behavior::dock::Action::close(panel));
            }
        }
    }
}

impl FilmcraftApp {
    /// Puts the reason an export or render job failed in the status line. The Progress panel that
    /// shows it in the full app is hidden here, so without this a refused or failed export would
    /// end silently. A cancelled job is the person's own doing and says nothing.
    fn report_failed_jobs(&mut self) {
        while let Some(job) = self.session.jobs.get(self.embedded_jobs_seen) {
            let result = job.result.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            let Some(result) = result else { break };
            if let Err(why) = result
                && why != "cancelled"
            {
                self.ui.status = format!("{} failed: {why}", job.label);
            }
            self.embedded_jobs_seen += 1;
        }
    }
}

/// A small button in a bar: its rect, and whether it was clicked.
fn bar_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: egui::Rect, id: &str, label: &str) -> bool {
    let t = app.tokens;
    let resp = ui.interact(rect, egui::Id::unique(("embedded", id)), egui::Sense::click());
    app.auto.add(&format!("embedded.{id}"), rect, label);
    let fill = if resp.hovered() { t.hover } else { t.header_bg };
    ui.painter().rect_filled(rect, 4.0, fill);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, Tokens::ui(12.0), if resp.hovered() { t.text } else { t.text_dim });
    resp.clicked()
}

/// The strip above the Export screen, with the one way back to editing. Returns what is left of `body`.
pub(crate) fn export_bar(app: &mut FilmcraftApp, ui: &mut egui::Ui, body: egui::Rect) -> egui::Rect {
    let bar = egui::Rect::from_min_size(body.min, egui::vec2(body.width(), EXPORT_BAR));
    ui.painter().rect_filled(bar, 0.0, app.tokens.header_bg);
    let back = egui::Rect::from_min_size(bar.min + egui::vec2(8.0, 4.0), egui::vec2(120.0, EXPORT_BAR - 8.0));
    if bar_button(app, ui, back, "back", "Back to editing") {
        app.set_mode(Mode::Edit);
    }
    egui::Rect::from_min_max(egui::pos2(body.min.x, bar.max.y), body.max)
}

/// The Export button at the right end of the status bar, unless a job shows its progress there.
/// Returns where the status text must end.
pub(crate) fn status_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, bar: egui::Rect, right: f32) -> f32 {
    if app.ui.mode != Mode::Edit || right < bar.max.x {
        return right;
    }
    let button = egui::Rect::from_min_size(egui::pos2(bar.max.x - 84.0, bar.min.y + 2.0), egui::vec2(76.0, bar.height() - 4.0));
    if bar_button(app, ui, button, "export", "Export…") {
        app.set_mode(Mode::Export);
    }
    button.min.x - 8.0
}
