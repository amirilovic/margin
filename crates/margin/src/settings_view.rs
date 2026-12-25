//! The Settings dialog (screen 12): Appearance and Chat, over the window.
//!
//! Every change applies at once and is saved to `settings.json` through
//! [`crate::settings::update`]; there is no Save button. Esc or the close button closes the
//! dialog. Custom agents are kept in `agents.json`, and Margin checks that a command starts and
//! answers ACP `initialize` before it saves one.

use std::collections::BTreeMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseMoveEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    linear_color_stop, linear_gradient, prelude::FluentBuilder, px, rgb,
};
use gpui_component::button::Button;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use margin_agent::registry::{DetectedAgent, ResolvedLaunch, find_program};

use crate::agents::{AgentHub, CustomAgent, StartState, badge_for, display_path};
use crate::chat::agent_tile;
use crate::settings::{
    self, AccentChoice, ChatSide, TEXT_SIZE_DEFAULT, TEXT_SIZE_MAX, TEXT_SIZE_MIN, ThemeChoice,
};
use crate::theme::{self, Accent, Tokens};

mod extensions;
mod updates;
pub use extensions::{ExtensionRow, OpensWithRow, RemovePrompt, extension_rows, opens_with_rows};

/// How long a new agent has to answer `initialize`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Appearance,
    Chat,
    Extensions,
    Updates,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SheetStatus {
    Idle,
    Checking,
    Failed(String),
}

/// The Add agent (or Edit agent) sheet.
pub struct AgentSheet {
    /// The id of the custom agent being edited, or `None` for a new one.
    editing: Option<String>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<InputState>,
    env: Entity<TextareaState>,
    status: SheetStatus,
    _check: Option<Task<()>>,
}

pub enum SettingsDialogEvent {
    Close,
    /// Remove installed extension `id`. Unless `confirmed`, the window first asks with
    /// [`SettingsDialog::ask_remove`] when open tabs use it.
    RemoveExtension {
        id: String,
        confirmed: bool,
    },
}

pub struct SettingsDialog {
    section: Section,
    focus: FocusHandle,
    sheet: Option<AgentSheet>,
    /// A problem reading or writing `agents.json`, shown above the list.
    agents_error: Option<String>,
    /// Whether the text size slider is being dragged.
    dragging_size: bool,
    /// Ids in `agents.json`, read when the dialog opens and after it changes the file.
    custom_ids: Vec<String>,
    /// Settings › Extensions.
    extensions: extensions::ExtensionsState,
    /// Settings › Updates.
    updates: updates::UpdatesState,
}

impl EventEmitter<SettingsDialogEvent> for SettingsDialog {}

impl Focusable for SettingsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// What an agent row shows and what it can do.
struct AgentRow {
    id: String,
    name: String,
    command: String,
    installed: bool,
    custom: bool,
    hidden: bool,
}

impl SettingsDialog {
    pub fn new(section: Section, cx: &mut Context<Self>) -> Self {
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().refresh();
        }
        // Redraw when the settings change on disk or from another view.
        cx.observe_global::<settings::SettingsStore>(|_, cx| cx.notify())
            .detach();
        // Pi joins the agents list once it is connected, and its row goes.
        cx.observe_global::<AgentHub>(|_, cx| cx.notify()).detach();
        Self::watch_extensions(cx);
        Self {
            section,
            focus: cx.focus_handle(),
            sheet: None,
            agents_error: None,
            dragging_size: false,
            custom_ids: Self::custom_agents(cx).into_iter().map(|a| a.id).collect(),
            extensions: Default::default(),
            updates: Default::default(),
        }
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn set_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        cx.notify();
    }

    pub fn sheet_status(&self) -> Option<&SheetStatus> {
        self.sheet.as_ref().map(|s| &s.status)
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(SettingsDialogEvent::Close);
    }

    fn on_escape(&mut self, cx: &mut Context<Self>) {
        if self.cancel_remove(cx) {
            return;
        }
        if self
            .sheet
            .as_ref()
            .is_some_and(|s| s.status != SheetStatus::Checking)
        {
            self.sheet = None;
            cx.notify();
        } else if self.sheet.is_none() {
            self.close(cx);
        }
    }

    // Appearance.

    pub fn set_theme(&mut self, theme: ThemeChoice, cx: &mut Context<Self>) {
        settings::update(cx, |s| s.theme = theme);
    }

    pub fn set_chat_side(&mut self, side: ChatSide, cx: &mut Context<Self>) {
        settings::update(cx, |s| s.chat_side = side);
    }

    pub fn set_text_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = size.round().clamp(TEXT_SIZE_MIN, TEXT_SIZE_MAX);
        settings::update(cx, |s| s.text_size = size);
    }

    pub fn set_accent(&mut self, accent: AccentChoice, cx: &mut Context<Self>) {
        settings::update(cx, |s| s.accent = accent);
    }

    // Chat.

    pub fn set_default_agent(&mut self, agent: &str, cx: &mut Context<Self>) {
        apply_default_agent(agent, cx);
        self.start_default_agent(cx);
        cx.notify();
    }

    /// Starts the default agent in the background when Margin saved no models for it, so the
    /// model dropdown fills. A failed start stays failed until [`Self::retry_default_agent`]. The session belongs to no file.
    pub fn start_default_agent(&mut self, cx: &mut Context<Self>) {
        self.start_default(false, cx);
    }

    /// "Try again" in the model dropdown: starts the default agent again after a failed start.
    pub fn retry_default_agent(&mut self, cx: &mut Context<Self>) {
        self.start_default(true, cx);
    }

    fn start_default(&mut self, again: bool, cx: &mut Context<Self>) {
        let Some(hub) = AgentHub::global(cx) else {
            return;
        };
        let Some(agent) = hub.default_agent(&settings::get(cx)) else {
            return;
        };
        if hub.models_for(&agent).is_some() || hub.has_no_models(&agent) {
            return;
        }
        if again {
            AgentHub::retry_for_settings(&agent, cx);
        } else {
            AgentHub::start_for_settings(&agent, cx);
        }
        cx.notify();
    }

    /// What the model dropdown says instead of a list, and whether it offers "Try again".
    /// `None` when the default agent's models are known.
    pub fn models_note(&self, cx: &App) -> Option<(String, bool)> {
        let hub = AgentHub::global(cx)?;
        let agent = hub.default_agent(&settings::get(cx))?;
        models_note(hub, &agent)
    }

    /// `None` is the agent's own default model.
    pub fn set_default_model(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        apply_default_model(model, cx);
        cx.notify();
    }

    pub fn set_hidden(&mut self, agent: &str, hidden: bool, cx: &mut Context<Self>) {
        let agent = agent.to_string();
        settings::update(cx, |s| {
            s.hidden_agents.retain(|a| a != &agent);
            if hidden {
                // A hidden default no longer starts new files, and its model goes with it.
                if s.default_agent.as_ref() == Some(&agent) {
                    s.default_agent = None;
                    s.default_model = None;
                }
                s.hidden_agents.push(agent);
            }
        });
    }

    fn agents_path(cx: &App) -> Option<std::path::PathBuf> {
        AgentHub::global(cx).map(AgentHub::agents_config)
    }

    fn custom_agents(cx: &App) -> Vec<CustomAgent> {
        Self::agents_path(cx)
            .and_then(|path| CustomAgent::load(&path).ok())
            .unwrap_or_default()
    }

    /// Opens the Add agent sheet, or the Edit agent sheet for agent `editing`. Saving an edit of
    /// a built-in agent writes an `agents.json` entry with its id, which replaces it.
    pub fn open_sheet(
        &mut self,
        editing: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = editing
            .as_ref()
            .and_then(|id| Self::custom_agents(cx).into_iter().find(|a| &a.id == id));
        let (name, command, args, env) = match &existing {
            Some(agent) => (
                agent.display_name().to_string(),
                agent.command.clone(),
                shell_words::join(&agent.args),
                agent
                    .env
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            // A built-in agent: its current command, which the saved entry then replaces.
            None => editing
                .as_ref()
                .and_then(|id| {
                    AgentHub::global(cx)?
                        .detected()
                        .iter()
                        .find(|a| &a.spec.id == id)
                        .cloned()
                })
                .map(|agent| {
                    let (command, args) = match &agent.launch {
                        Some(l) => (l.program.display().to_string(), l.args.clone()),
                        None => agent
                            .spec
                            .launches
                            .first()
                            .map(|l| (l.command.clone(), l.args.clone()))
                            .unwrap_or_default(),
                    };
                    (
                        agent.spec.name,
                        command,
                        shell_words::join(&args),
                        String::new(),
                    )
                })
                .unwrap_or_default(),
        };
        let input =
            |value: String, placeholder: &'static str, window: &mut Window, cx: &mut App| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(value)
                })
            };
        let name = input(name, "My agent", window, cx);
        let command = input(command, "my-agent or /path/to/agent", window, cx);
        let args = input(args, "--acp", window, cx);
        let env = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx)
                .auto_grow(2, 4)
                .placeholder("MY_AGENT_MODEL=fast");
            state.set_value(env, window, cx);
            state
        });
        name.update(cx, |state, cx| state.focus(window, cx));
        self.sheet = Some(AgentSheet {
            editing,
            name,
            command,
            args,
            env,
            status: SheetStatus::Idle,
            _check: None,
        });
        cx.notify();
    }

    /// Fills the open sheet, for tests and captures.
    pub fn fill_sheet(
        &mut self,
        name: &str,
        command: &str,
        args: &str,
        env: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sheet) = &self.sheet else { return };
        let (n, c, a, e) = (
            sheet.name.clone(),
            sheet.command.clone(),
            sheet.args.clone(),
            sheet.env.clone(),
        );
        n.update(cx, |s, cx| s.set_value(name.to_string(), window, cx));
        c.update(cx, |s, cx| s.set_value(command.to_string(), window, cx));
        a.update(cx, |s, cx| s.set_value(args.to_string(), window, cx));
        e.update(cx, |s, cx| s.set_value(env.to_string(), window, cx));
        cx.notify();
    }

    fn fail(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(sheet) = &mut self.sheet {
            sheet.status = SheetStatus::Failed(message.into());
            sheet._check = None;
        }
        cx.notify();
    }

    /// "Check and add": parses the fields, starts the command and waits for its `initialize`
    /// answer, then saves the agent to `agents.json`. Any failure saves nothing.
    pub fn check_and_save(&mut self, cx: &mut Context<Self>) {
        let Some(sheet) = &self.sheet else { return };
        if sheet.status == SheetStatus::Checking {
            return;
        }
        let name = sheet.name.read(cx).value().trim().to_string();
        let command = sheet.command.read(cx).value().trim().to_string();
        let args = sheet.args.read(cx).value().to_string();
        let env = sheet.env.read(cx).value().to_string();
        let editing = sheet.editing.clone();
        if name.is_empty() || command.is_empty() {
            self.fail("Give the agent a name and a command.", cx);
            return;
        }
        let args = match shell_words::split(&args) {
            Ok(args) => args,
            Err(_) => {
                self.fail("The arguments have a quote that is not closed.", cx);
                return;
            }
        };
        let env = match parse_env(&env) {
            Ok(env) => env,
            Err(line) => {
                self.fail(
                    format!("Each environment line needs KEY=value, and \"{line}\" has no =."),
                    cx,
                );
                return;
            }
        };
        let Some(program) = find_program(&command, std::env::var_os("PATH").as_deref()) else {
            self.fail(
                format!("Margin cannot find {command}. Use a full path or a program on PATH. Nothing was saved."),
                cx,
            );
            return;
        };
        let Some(hub) = AgentHub::global(cx) else {
            self.fail("Agents are off in this Margin.", cx);
            return;
        };
        let launch = ResolvedLaunch {
            program,
            args: args.clone(),
            env: env.clone(),
            npx_package: None,
        };
        let probe = hub.probe(launch, PROBE_TIMEOUT);
        let check = cx.spawn(async move |this, cx| {
            let result = match probe.await {
                Ok(result) => result,
                Err(err) => Err(anyhow::anyhow!("the check stopped: {err}")),
            };
            this.update(cx, |this, cx| match result {
                Ok(()) => this.save_agent(editing, name, command, args, env, cx),
                Err(err) => {
                    let short = command
                        .rsplit('/')
                        .next()
                        .unwrap_or(command.as_str())
                        .to_string();
                    this.fail(
                        format!(
                            "{short} did not answer the ACP initialize request, so nothing was saved. {}",
                            probe_reason(&format!("{err:#}"))
                        ),
                        cx,
                    )
                }
            })
            .ok();
        });
        if let Some(sheet) = &mut self.sheet {
            sheet.status = SheetStatus::Checking;
            sheet._check = Some(check);
        }
        cx.notify();
    }

    fn save_agent(
        &mut self,
        editing: Option<String>,
        name: String,
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = Self::agents_path(cx) else {
            return;
        };
        let mut agents = match CustomAgent::load(&path) {
            Ok(agents) => agents,
            Err(err) => {
                self.fail(format!("Cannot read agents.json: {err:#}"), cx);
                return;
            }
        };
        let mut taken: Vec<String> = AgentHub::global(cx)
            .map(|h| h.detected().iter().map(|a| a.spec.id.clone()).collect())
            .unwrap_or_default();
        // agents.json may have gained entries since the list was detected.
        taken.extend(agents.iter().map(|a| a.id.clone()));
        let id = editing
            .clone()
            .unwrap_or_else(|| CustomAgent::new_id(&name, &taken));
        match agents.iter_mut().find(|a| a.id == id) {
            Some(agent) => {
                agent.name = Some(name);
                agent.command = command;
                agent.args = args;
                agent.env = env;
            }
            None => agents.push(CustomAgent {
                id,
                name: Some(name),
                command,
                args,
                env,
                extra: Default::default(),
            }),
        }
        if let Err(err) = CustomAgent::save(&path, &agents) {
            self.fail(format!("Cannot save agents.json: {err:#}"), cx);
            return;
        }
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().refresh();
        }
        self.custom_ids = agents.into_iter().map(|a| a.id).collect();
        self.sheet = None;
        cx.notify();
    }

    pub fn remove_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(path) = Self::agents_path(cx) else {
            return;
        };
        let result = CustomAgent::load(&path).and_then(|mut agents| {
            agents.retain(|a| a.id != id);
            CustomAgent::save(&path, &agents)
        });
        let removed = id.to_string();
        // Resetting a built-in agent keeps it, so it stays the default if it was.
        let builtin = margin_agent::registry::builtin_agents()
            .iter()
            .any(|a| a.id == id);
        settings::update(cx, |s| {
            if builtin {
                return;
            }
            if s.default_agent.as_ref() == Some(&removed) {
                s.default_agent = None;
                s.default_model = None;
            }
        });
        self.custom_ids = Self::custom_agents(cx).into_iter().map(|a| a.id).collect();
        self.agents_error = result
            .err()
            .map(|err| format!("Cannot change agents.json: {err:#}"));
        if cx.has_global::<AgentHub>() {
            cx.global_mut::<AgentHub>().refresh();
        }
        cx.notify();
    }

    fn agent_rows(&self, cx: &App) -> Vec<AgentRow> {
        let settings = settings::get(cx);
        let custom = &self.custom_ids;
        let detected: Vec<DetectedAgent> = AgentHub::global(cx)
            .map(|h| h.detected().to_vec())
            .unwrap_or_default();
        detected
            .into_iter()
            .map(|agent| {
                let command = match &agent.launch {
                    Some(launch) => std::iter::once(display_path(&launch.program))
                        .chain(launch.args.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(" "),
                    None => agent
                        .spec
                        .launches
                        .first()
                        .map(|l| {
                            std::iter::once(l.command.clone())
                                .chain(l.args.iter().cloned())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default(),
                };
                AgentRow {
                    custom: custom.contains(&agent.spec.id),
                    hidden: settings.is_hidden(&agent.spec.id),
                    installed: agent.launch.is_some(),
                    id: agent.spec.id,
                    name: agent.spec.name,
                    command,
                }
            })
            .collect()
    }
}

/// `KEY=value` lines; blank lines are skipped. The error is the first line without `=`.
fn parse_env(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line.split_once('=') {
            Some((key, value)) if !key.trim().is_empty() => {
                env.insert(key.trim().to_string(), value.to_string());
            }
            _ => return Err(line.to_string()),
        }
    }
    Ok(env)
}

/// Why a probe failed, in a sentence: the common cases in plain words, otherwise the first line
/// of the error.
fn probe_reason(error: &str) -> String {
    if error.contains("within") && error.contains("seconds") {
        format!(
            "It gave no answer within {} seconds.",
            PROBE_TIMEOUT.as_secs()
        )
    } else if error.contains("transport_closed")
        || error.contains("exited before answering")
        || error.contains("connection ended")
    {
        "It exited before answering.".to_string()
    } else {
        sentence(
            error
                .lines()
                .next()
                .unwrap_or(error)
                .trim_end_matches([':', '{', ' ']),
        )
    }
}

/// An error as a sentence: first letter up, a full stop at the end.
fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

// Rendering.

const DIALOG_W: f32 = 760.;
const DIALOG_H: f32 = 560.;
const LABEL_W: f32 = 120.;
const SLIDER_W: f32 = 260.;

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx).clone();
        let content = match self.section {
            Section::Appearance => self.render_appearance(&t, cx),
            Section::Chat => self.render_chat(&t, window, cx),
            Section::Extensions => self.render_extensions(&t, cx),
            Section::Updates => self.render_updates(&t, cx),
        };
        let title = match self.section {
            Section::Appearance => "Appearance",
            Section::Chat => "Chat",
            Section::Extensions => "Extensions",
            Section::Updates => "Updates",
        };
        let dialog = div()
            .id("settings-dialog")
            .key_context("SettingsDialog")
            .track_focus(&self.focus)
            .occlude()
            .w(px(DIALOG_W))
            .h(px(DIALOG_H))
            .flex()
            .relative()
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(12.))
            .shadow(theme::popover_shadow(&t))
            .overflow_hidden()
            .text_size(px(13.))
            .line_height(px(18.))
            .text_color(t.text)
            .font_family(t.ui_font.clone())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.on_escape(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging_size = false),
            )
            .child(self.render_sidebar(&t, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(48.))
                            .flex_none()
                            .px(px(24.))
                            .flex()
                            .items_center()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("settings-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(px(24.))
                            .pb(px(24.))
                            .child(content),
                    ),
            )
            .when_some(self.render_sheet(&t, cx), |this, sheet| this.child(sheet))
            .when_some(self.render_remove_sheet(&t, cx), |this, sheet| {
                this.child(sheet)
            });
        div()
            .id("settings-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::black().opacity(if t.is_dark() { 0.40 } else { 0.18 }))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
    }
}

impl SettingsDialog {
    fn render_sidebar(&self, t: &Tokens, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = |id: &'static str,
                   label: &'static str,
                   glyph: &'static str,
                   color: Hsla,
                   section: Section,
                   cx: &mut Context<Self>| {
            let on = self.section == section;
            div()
                .id(id)
                .h(px(28.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(on, |this| {
                    this.bg(t.fill_strong).font_weight(FontWeight::MEDIUM)
                })
                .when(!on, |this| this.hover(|s| s.bg(t.fill)))
                .child(agent_tile(glyph, color, 18.))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_section(section, cx)))
        };
        div()
            .w(px(190.))
            .flex_none()
            .h_full()
            .bg(t.bg_panel)
            // Children are clipped to a rectangle, not to the dialog's rounded corners.
            .rounded_tl(px(11.))
            .rounded_bl(px(11.))
            .border_r_1()
            .border_color(t.border)
            .p(px(8.))
            .pt(px(10.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .h(px(28.))
                    .px(px(6.))
                    .mb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("settings-close")
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .text_size(px(12.))
                            .text_color(t.text_2)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.fill))
                            .child("✕")
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Settings")),
            )
            .child(nav(
                "nav-appearance",
                "Appearance",
                "◐",
                rgb(0x8e8e93).into(),
                Section::Appearance,
                cx,
            ))
            .child(nav("nav-chat", "Chat", "✦", t.accent, Section::Chat, cx))
            .child(nav(
                "nav-extensions",
                "Extensions",
                crate::assets::PUZZLE,
                rgb(0x34c759).into(),
                Section::Extensions,
                cx,
            ))
            .child(nav(
                "nav-updates",
                "Updates",
                "↑",
                rgb(0xff9500).into(),
                Section::Updates,
                cx,
            ))
    }

    fn render_appearance(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let s = settings::get(cx);
        let theme_tile = |choice: ThemeChoice, label: &'static str, cx: &mut Context<Self>| {
            let on = s.theme == choice;
            let preview = match choice {
                ThemeChoice::System => div()
                    .size_full()
                    .flex()
                    .child(mini_window(false).w_1_2())
                    .child(mini_window(true).w_1_2()),
                ThemeChoice::Light => mini_window(false).size_full(),
                ThemeChoice::Dark => mini_window(true).size_full(),
            };
            div()
                .id(label)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.))
                .text_size(px(12.))
                .cursor_pointer()
                .child(
                    div()
                        .p(px(2.))
                        .rounded(px(9.))
                        .border_2()
                        .border_color(if on {
                            t.accent
                        } else {
                            gpui::transparent_black()
                        })
                        .child(
                            div()
                                .w(px(84.))
                                .h(px(54.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(t.border_strong)
                                .overflow_hidden()
                                .child(preview),
                        ),
                )
                .child(
                    div()
                        .when(on, |this| this.font_weight(FontWeight::MEDIUM))
                        .child(label),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.set_theme(choice, cx)))
        };
        let side = |choice: ChatSide, label: &'static str, cx: &mut Context<Self>| {
            let on = s.chat_side == choice;
            div()
                .id(label)
                .h_full()
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(5.))
                .text_size(px(12.5))
                .cursor_pointer()
                .text_color(if on { t.text } else { t.text_2 })
                .when(on, |this| {
                    this.bg(t.bg_editor)
                        .border_1()
                        .border_color(t.border_strong)
                })
                .child(side_icon(choice, if on { t.text } else { t.text_2 }))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_chat_side(choice, cx)))
        };
        let size = s.text_size();
        let steps = (TEXT_SIZE_MAX - TEXT_SIZE_MIN) as usize;
        let fraction = (size - TEXT_SIZE_MIN) / (TEXT_SIZE_MAX - TEXT_SIZE_MIN);
        let mut slider = div()
            .id("text-size-slider")
            .relative()
            .w(px(SLIDER_W))
            .h(px(22.))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(10.))
                    .h(px(3.))
                    .rounded(px(2.))
                    .bg(t.fill_strong),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(10.))
                    .h(px(3.))
                    .w(px(SLIDER_W * fraction))
                    .rounded(px(2.))
                    .bg(t.accent),
            );
        for step in 0..=steps {
            let x = SLIDER_W * step as f32 / steps as f32;
            slider = slider.child(
                div()
                    .absolute()
                    .top(px(16.))
                    .left(px(x))
                    .w(px(1.))
                    .h(px(4.))
                    .bg(t.text_3),
            );
        }
        slider = slider.child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(SLIDER_W * fraction - 8.))
                .size(px(16.))
                .rounded_full()
                .bg(gpui::white())
                .border_1()
                .border_color(gpui::black().opacity(0.25)),
        );
        // One click zone per step, centred on its tick; dragging across them moves the knob.
        let zone = SLIDER_W / steps as f32;
        for step in 0..=steps {
            let value = TEXT_SIZE_MIN + step as f32;
            slider = slider.child(
                div()
                    .id(("text-size", step))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(zone * step as f32 - zone / 2.))
                    .w(px(zone))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.dragging_size = true;
                            this.set_text_size(value, cx);
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if this.dragging_size && event.pressed_button == Some(MouseButton::Left) {
                            this.set_text_size(value, cx);
                        }
                    })),
            );
        }
        let at_default = (size - TEXT_SIZE_DEFAULT).abs() < f32::EPSILON;
        let swatches = AccentChoice::ALL
            .iter()
            .map(|&choice| {
                let on = s.accent == choice;
                let fill = match choice {
                    AccentChoice::System => None,
                    other => Some(Hsla::from(rgb(Accent::resolve(other).hex(t.is_dark())))),
                };
                div()
                    .id(choice.label())
                    .size(px(24.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_color(if on {
                        t.text_3
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .border_1()
                            .border_color(gpui::black().opacity(0.15))
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|this| match fill {
                                Some(color) => this.bg(color),
                                None => this.bg(linear_gradient(
                                    135.,
                                    linear_color_stop(rgb(0xff9500), 0.),
                                    linear_color_stop(rgb(0xaf52de), 1.),
                                )),
                            })
                            .when(on, |this| {
                                this.child(div().size(px(6.)).rounded_full().bg(gpui::white()))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.set_accent(choice, cx)))
            })
            .collect::<Vec<_>>();
        div()
            .flex()
            .flex_col()
            .child(row(
                "Theme",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .gap(px(14.))
                            .child(theme_tile(ThemeChoice::System, "System", cx))
                            .child(theme_tile(ThemeChoice::Light, "Light", cx))
                            .child(theme_tile(ThemeChoice::Dark, "Dark", cx)),
                    )
                    .child(hint(
                        "System follows macOS and switches when macOS does. Extension editors follow too.",
                        t,
                    )),
                true,
                t,
            ))
            .child(row(
                "Chat side",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .h(px(26.))
                            .p(px(2.))
                            .flex()
                            .self_start()
                            .rounded(px(6.))
                            .bg(t.fill)
                            .child(side(ChatSide::Left, "Left", cx))
                            .child(side(ChatSide::Right, "Right", cx)),
                    )
                    .child(hint("The chat sits on this side of the editor in every tab.", t)),
                false,
                t,
            ))
            .child(row(
                "Text size",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().text_size(px(11.)).text_color(t.text_2).child("A"))
                            .child(slider)
                            .child(div().text_size(px(17.)).text_color(t.text_2).child("A"))
                            .child(
                                div()
                                    .w(px(40.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_size(px(12.5))
                                    .child(format!("{} pt", size as u32)),
                            )
                            .child(
                                small_button("text-size-default", "Default", !at_default, t)
                                    .when(!at_default, |this| {
                                        this.on_click(cx.listener(|this, _, _, cx| {
                                            this.set_text_size(TEXT_SIZE_DEFAULT, cx)
                                        }))
                                    }),
                            ),
                    )
                    .child(hint(
                        "Chat, documents and code. Tabs, menus and buttons stay at 13 pt, and extension editors keep their own sizes.",
                        t,
                    )),
                false,
                t,
            ))
            .child(row(
                "Accent colour",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .children(swatches)
                            .child(
                                div()
                                    .ml(px(8.))
                                    .text_size(px(12.5))
                                    .child(s.accent.label()),
                            ),
                    )
                    .child(hint(
                        "Focus ring, caret, selection, send button, active tab and links.",
                        t,
                    )),
                false,
                t,
            ))
            .into_any_element()
    }

    fn render_chat(&self, t: &Tokens, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let s = settings::get(cx);
        let hub = AgentHub::global(cx);
        let available: Vec<(String, String)> = hub
            .map(|h| {
                h.available(&s)
                    .map(|a| (a.spec.id.clone(), a.spec.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let default_agent = hub.and_then(|h| h.default_agent(&s));
        let default_name = default_agent
            .as_deref()
            .and_then(|id| available.iter().find(|(a, _)| a == id))
            .map(|(_, name)| name.clone());
        let models = default_agent
            .as_deref()
            .and_then(|a| hub.and_then(|h| h.models_for(a)).cloned());
        let model_label: SharedString = match (&s.default_model, &models) {
            (Some(model), Some(models)) => models
                .options
                .iter()
                .find(|o| &o.id == model)
                .map(|o| o.name.clone())
                .unwrap_or_else(|| model.clone())
                .into(),
            (Some(model), None) => model.clone().into(),
            (None, _) => "Agent's default".into(),
        };
        let view = cx.entity().downgrade();
        let agents_list: Vec<(String, SharedString)> = available
            .iter()
            .map(|(id, name)| (id.clone(), name.clone().into()))
            .collect();
        let chosen_agent = default_agent.clone();
        let agent_button = dropdown_button(
            "default-agent",
            default_agent
                .as_deref()
                .map(badge_for)
                .map(|b| (b.glyph, b.color)),
            default_name
                .unwrap_or_else(|| "No agent installed".into())
                .into(),
            t,
        )
        .min_w(px(200.))
        .dropdown_menu(move |mut menu, _, _| {
            for (id, name) in &agents_list {
                let badge = badge_for(id);
                let name = name.clone();
                let view = view.clone();
                let pick = id.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(agent_tile(badge.glyph, badge.color, 16.))
                            .child(name.clone())
                    })
                    .checked(chosen_agent.as_deref() == Some(id.as_str()))
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.set_default_agent(&pick, cx))
                            .ok();
                    }),
                );
            }
            menu.min_w(px(200.))
        });
        let view = cx.entity().downgrade();
        let model_options: Option<Vec<(String, SharedString)>> = models.as_ref().map(|m| {
            m.options
                .iter()
                .map(|o| (o.id.clone(), o.name.clone().into()))
                .collect()
        });
        let chosen_model = s.default_model.clone();
        let note = default_agent
            .as_deref()
            .and_then(|a| hub.and_then(|h| models_note(h, a)))
            .unwrap_or_else(|| ("Loading models\u{2026}".into(), false));
        let opened = cx.entity().downgrade();
        let model_button = dropdown_button("default-model", None, model_label, t)
            .min_w(px(180.))
            .dropdown_menu(move |menu, _, _| {
                let pick = view.clone();
                let mut menu = menu
                    .item(
                        PopupMenuItem::new("Agent's default")
                            .checked(chosen_model.is_none())
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| this.set_default_model(None, cx))
                                    .ok();
                            }),
                    )
                    .separator();
                match &model_options {
                    Some(options) => {
                        for (id, name) in options {
                            let pick = view.clone();
                            let model = id.clone();
                            menu = menu.item(
                                PopupMenuItem::new(name.clone())
                                    .checked(chosen_model.as_deref() == Some(id.as_str()))
                                    .on_click(move |_, _, cx| {
                                        pick.update(cx, |this, cx| {
                                            this.set_default_model(Some(model.clone()), cx)
                                        })
                                        .ok();
                                    }),
                            );
                        }
                    }
                    None => {
                        let (text, retry) = &note;
                        // A failure's reason is long: it wraps inside the menu.
                        let text = text.clone();
                        menu = menu.item(
                            PopupMenuItem::element(move |_, _| {
                                div()
                                    .max_w(px(260.))
                                    .whitespace_normal()
                                    .child(text.clone())
                            })
                            .disabled(true),
                        );
                        if *retry {
                            let again = view.clone();
                            menu = menu.item(PopupMenuItem::new("Try again").on_click(
                                move |_, _, cx| {
                                    again
                                        .update(cx, |this, cx| this.retry_default_agent(cx))
                                        .ok();
                                },
                            ));
                        }
                    }
                }
                menu.min_w(px(200.))
            })
            // Opening the list starts the agent when Margin saved no models for it.
            .on_open_change(move |open, _, cx| {
                if *open {
                    opened
                        .update(cx, |this, cx| this.start_default_agent(cx))
                        .ok();
                }
            });
        let rows: Vec<AnyElement> = self
            .agent_rows(cx)
            .into_iter()
            .enumerate()
            .map(|(ix, agent)| self.render_agent_row(ix, agent, t, cx))
            .collect();
        let _ = window;
        let pi_row = self.render_pi_row(available.is_empty(), t, cx);
        div()
            .flex()
            .flex_col()
            .when_some(pi_row, |this, row| this.child(row))
            .when(!available.is_empty(), |this| {
                this.child(row_at(
                "New files start with",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(agent_button)
                            .child(model_button),
                    )
                    .child(hint(
                        "Files that are open keep their agent. Change one file's agent from the menu under its chat.",
                        t,
                    )),
                true,
                px(6.),
                t,
            ))
            })
            .child(
                div()
                    .py(px(14.))
                    .border_t_1()
                    .border_color(t.border)
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child("Agents")
                            .child(
                                small_button("add-agent", "Add agent…", true, t)
                                    .ml_auto()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_sheet(None, window, cx)
                                    })),
                            ),
                    )
                    .when_some(self.agents_error.clone(), |this, error| {
                        this.child(error_box(error, t))
                    })
                    .child(
                        div()
                            .rounded(px(8.))
                            .border_1()
                            .border_color(t.border)
                            .bg(t.bg_editor)
                            .overflow_hidden()
                            .children(rows),
                    ),
            )
            .into_any_element()
    }

    /// The Pi row above the agents: shown until Pi is connected. Its heading says whether it is
    /// the first agent.
    fn render_pi_row(
        &self,
        first_agent: bool,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pi_ready =
            AgentHub::global(cx).is_some_and(|hub| hub.installed().any(|a| a.spec.id == "pi"));
        // Without the setup service (Windows) there is nothing for the button to start.
        if pi_ready || crate::pi_setup::PiSetup::global(cx).is_none() {
            return None;
        }
        let badge = badge_for("pi");
        Some(
            div()
                .py(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if first_agent {
                            "Set up your first agent"
                        } else {
                            "Set up Pi"
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(t.border)
                        .bg(t.bg_editor)
                        .child(agent_tile(badge.glyph, badge.color, 26.))
                        .child(div().flex_1().min_w_0().child(div().child("Pi")).child(
                            div().text_color(t.text_2).child(
                                "Free coding agent. Margin downloads and connects it for you.",
                            ),
                        ))
                        .child(
                            primary_button("set-up-pi", "Set up\u{2026}", true, t)
                                .debug_selector(|| "settings-set-up-pi".into())
                                .on_click(cx.listener(|_, _, window, cx| {
                                    window.dispatch_action(Box::new(crate::menus::OpenPiSetup), cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_agent_row(
        &self,
        ix: usize,
        agent: AgentRow,
        t: &Tokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let badge = badge_for(&agent.id);
        let id = agent.id.clone();
        let builtin = margin_agent::registry::builtin_agents()
            .iter()
            .any(|a| a.id == agent.id);
        let edit_id = id.clone();
        let edit = icon_button(
            ("agent-edit", ix),
            crate::assets::PENCIL,
            "Edit the command",
            t.text_2,
            t,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_sheet(Some(edit_id.clone()), window, cx)
        }))
        .into_any_element();
        let actions: Vec<AnyElement> = if agent.custom {
            let remove_id = id.clone();
            let (icon, tip, color) = if builtin {
                (
                    crate::assets::ROTATE_CCW,
                    "Reset to the default command",
                    t.text_2,
                )
            } else {
                (crate::assets::TRASH, "Remove", t.danger)
            };
            vec![
                edit,
                icon_button(("agent-remove", ix), icon, tip, color, t)
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_agent(&remove_id, cx)))
                    .into_any_element(),
            ]
        } else {
            let hidden = agent.hidden;
            let (icon, tip) = if hidden {
                (
                    crate::assets::EYE_OFF,
                    "Hidden from the agent picker. Click to show",
                )
            } else {
                (
                    crate::assets::EYE,
                    "Shown in the agent picker. Click to hide",
                )
            };
            vec![
                edit,
                icon_button(("agent-hide", ix), icon, tip, t.text_2, t)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_hidden(&id, !hidden, cx)))
                    .into_any_element(),
            ]
        };
        div()
            .id(("agent-row", ix))
            .h(px(44.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .when(ix > 0, |this| this.border_t_1().border_color(t.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .flex_1()
                    .min_w_0()
                    .when(agent.hidden, |this| this.opacity(0.55))
                    .child(agent_tile(badge.glyph, badge.color, 22.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(agent.name.clone())
                                    .when(agent.custom && !builtin, |this| {
                                        this.child(
                                            div()
                                                .px(px(6.))
                                                .rounded(px(4.))
                                                .bg(t.fill)
                                                .text_size(px(11.))
                                                .line_height(px(16.))
                                                .font_weight(FontWeight::NORMAL)
                                                .text_color(t.text_2)
                                                .child("Custom"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(t.mono_font.clone())
                                    .text_size(px(11.))
                                    .line_height(px(14.))
                                    .text_color(t.text_2)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(agent.command.clone()),
                            ),
                    )
                    .child({
                        let (icon, tip, color) = if agent.installed {
                            (crate::assets::CIRCLE_CHECK, "Installed", t.ok)
                        } else {
                            (crate::assets::CIRCLE_DASHED, "Not installed", t.text_3)
                        };
                        div()
                            .id(("agent-installed", ix))
                            .flex_none()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(gpui::svg().path(icon).size(px(15.)).text_color(color))
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                            })
                    }),
            )
            .child(div().flex().flex_none().gap(px(2.)).children(actions))
            .into_any_element()
    }

    fn render_sheet(&self, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sheet = self.sheet.as_ref()?;
        let checking = sheet.status == SheetStatus::Checking;
        let editing = sheet.editing.is_some();
        let field = |label: &'static str, input: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(12.)).text_color(t.text_2).child(label))
                .child(input)
        };
        let input = |state: &Entity<InputState>, mono: bool| {
            Input::new(state)
                .when(mono, |this| this.font_family(t.mono_font.clone()))
                .into_any_element()
        };
        let card = div()
            .id("agent-sheet")
            .occlude()
            .w(px(460.))
            .p(px(20.))
            .pt(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_strong)
            .rounded(px(12.))
            .shadow(theme::popover_shadow(t))
            .child(
                div()
                    .text_size(px(15.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if editing { "Edit agent" } else { "Add agent" }),
            )
            .child(field("Name", input(&sheet.name, false)))
            .child(field("Command", input(&sheet.command, true)))
            .child(field("Arguments", input(&sheet.args, true)))
            .child(field(
                "Environment variables, one KEY=value per line (optional)",
                div()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(t.border_strong)
                    .bg(t.bg_editor)
                    .px(px(8.))
                    .py(px(4.))
                    .child(
                        Textarea::new(&sheet.env)
                            .appearance(false)
                            .bordered(false)
                            .font_family(t.mono_font.clone())
                            .text_size(px(12.)),
                    )
                    .into_any_element(),
            ))
            .map(|this| match &sheet.status {
                SheetStatus::Failed(message) => this.child(error_box(message.clone(), t)),
                SheetStatus::Checking => this.child(hint(
                    "Starting the agent and waiting for its initialize answer…",
                    t,
                )),
                SheetStatus::Idle => this.child(hint(
                    "Margin starts the command and checks that it answers ACP initialize before saving it.",
                    t,
                )),
            })
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        secondary_button("sheet-cancel", "Cancel", !checking, t).when(
                            !checking,
                            |this| {
                                this.on_click(cx.listener(|this, _, _, cx| {
                                    this.sheet = None;
                                    cx.notify();
                                }))
                            },
                        ),
                    )
                    .child(
                        primary_button(
                            "sheet-save",
                            if checking {
                                "Checking…"
                            } else if editing {
                                "Check and save"
                            } else {
                                "Check and add"
                            },
                            !checking,
                            t,
                        )
                        .when(!checking, |this| {
                            this.on_click(cx.listener(|this, _, _, cx| this.check_and_save(cx)))
                        }),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::black().opacity(if t.is_dark() { 0.30 } else { 0.12 }))
                .flex()
                .items_start()
                .justify_center()
                .pt(px(36.))
                .child(card)
                .into_any_element(),
        )
    }
}

/// A settings row: the label on the left, the control on the right.
fn row(label: &'static str, control: impl IntoElement, first: bool, t: &Tokens) -> gpui::Div {
    row_at(label, control, first, px(4.), t)
}

/// [`row`] with the label `label_top` from the top, to centre it on a control's first line.
fn row_at(
    label: &'static str,
    control: impl IntoElement,
    first: bool,
    label_top: gpui::Pixels,
    t: &Tokens,
) -> gpui::Div {
    div()
        .flex()
        .gap(px(16.))
        .py(px(14.))
        .when(!first, |this| this.border_t_1().border_color(t.border))
        .child(div().w(px(LABEL_W)).flex_none().pt(label_top).child(label))
        .child(div().flex_1().min_w_0().child(control))
}

fn hint(text: &'static str, t: &Tokens) -> gpui::Div {
    div()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(t.text_2)
        .child(text)
}

fn error_box(text: String, t: &Tokens) -> gpui::Div {
    div()
        .flex()
        .gap(px(8.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(6.))
        .bg(t.danger.opacity(0.10))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(t.danger)
        .child("⚠")
        .child(div().flex_1().min_w_0().child(text))
}

/// A small window drawn for a theme tile.
fn mini_window(dark: bool) -> gpui::Div {
    let (bg, bar, line): (Hsla, Hsla, Hsla) = if dark {
        (
            rgb(0x1e1e1e).into(),
            rgb(0x2a2a2c).into(),
            gpui::white().opacity(0.2),
        )
    } else {
        (
            rgb(0xffffff).into(),
            rgb(0xececec).into(),
            gpui::black().opacity(0.15),
        )
    };
    let bar_line = |w: f32| div().h(px(4.)).w(px(w)).rounded(px(2.)).bg(line);
    div()
        .bg(bg)
        .flex()
        .flex_col()
        .child(div().h(px(10.)).w_full().bg(bar))
        .child(
            div()
                .p(px(7.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(bar_line(28.))
                .child(bar_line(20.)),
        )
}

fn side_icon(side: ChatSide, color: Hsla) -> impl IntoElement {
    let pane = div().w(px(6.)).h_full().bg(color.opacity(0.55));
    div()
        .w(px(18.))
        .h(px(12.))
        .rounded(px(2.))
        .border_1()
        .border_color(color)
        .overflow_hidden()
        .flex()
        .when(side == ChatSide::Right, |this| this.justify_end())
        .child(pane)
}

fn small_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(22.))
        .px(px(8.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .bg(t.fill_strong)
        .text_color(if enabled { t.text } else { t.text_3 })
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|s| s.bg(t.fill_strong.opacity(1.5)))
        })
        .child(label)
}

/// [`small_button`] at [`primary_button`]'s size, for the button beside it.
fn secondary_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    small_button(id, label, enabled, t)
        .h(px(26.))
        .px(px(10.))
        .text_size(px(12.5))
}

fn primary_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .bg(t.accent)
        .text_color(gpui::white())
        .when(!enabled, |this| this.opacity(0.6))
        .when(enabled, |this| this.cursor_pointer())
        .child(label)
}

/// A square button that shows only an icon, with a tooltip saying what it does.
fn icon_button(
    id: (&'static str, usize),
    icon: &'static str,
    tip: &'static str,
    color: Hsla,
    t: &Tokens,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(t.fill))
        .child(gpui::svg().path(icon).size(px(15.)).text_color(color))
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
}

fn dropdown_button(
    id: impl Into<gpui::ElementId>,
    tile: Option<(&'static str, Hsla)>,
    label: SharedString,
    t: &Tokens,
) -> Button {
    Button::new(id)
        .outline()
        .h(px(30.))
        .dropdown_caret(true)
        .text_size(px(13.))
        .bg(t.bg_editor)
        .when_some(tile, |this, (glyph, color)| {
            this.child(agent_tile(glyph, color, 16.))
        })
        .child(div().flex_1().text_left().child(label))
}

/// What the model dropdown of `agent` says instead of a list, and whether it offers "Try again".
fn models_note(hub: &AgentHub, agent: &str) -> Option<(String, bool)> {
    if hub.models_for(agent).is_some() {
        return None;
    }
    if hub.has_no_models(agent) {
        return Some(("This agent has no model choice.".into(), false));
    }
    Some(match hub.settings_start_state(agent) {
        Some(StartState::Failed(reason)) => (reason.clone(), true),
        _ => ("Loading models\u{2026}".into(), false),
    })
}

/// Makes `agent` the one new files start with. The model goes back to the agent's own when the
/// agent changes. The Chat section and `margin settings set default_agent` both call this.
pub fn apply_default_agent(agent: &str, cx: &mut App) {
    let agent = agent.to_string();
    settings::update(cx, |s| {
        if s.default_agent.as_ref() != Some(&agent) {
            s.default_agent = Some(agent);
            s.default_model = None;
        }
    });
}

/// Sets the model new files start with, for the agent the Chat section shows as the default.
/// `None` is the agent's own.
pub fn apply_default_model(model: Option<String>, cx: &mut App) {
    let agent = AgentHub::global(cx).and_then(|h| h.default_agent(&settings::get(cx)));
    settings::update(cx, |s| {
        // Pin the agent the model belongs to (the one the dropdown shows), so the pair stays
        // together even when the saved default was hidden or removed.
        s.default_agent = agent;
        s.default_model = model;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_lines_parse() {
        let env = parse_env("A=1\n\n  B = two=2 \n").unwrap_or_default();
        assert_eq!(env.get("A").map(String::as_str), Some("1"));
        assert_eq!(env.get("B").map(String::as_str), Some(" two=2"));
        assert_eq!(parse_env("JUSTKEY"), Err("JUSTKEY".to_string()));
    }

    #[test]
    fn probe_failures_read_plainly() {
        assert_eq!(
            probe_reason(
                "initialize: Incoming transport closed: {\n \"reason\": \"incoming_transport_closed\"\n}"
            ),
            "It exited before answering."
        );
        assert_eq!(
            probe_reason("agent probe did not answer initialize within 10 seconds"),
            "It gave no answer within 10 seconds."
        );
        assert_eq!(
            probe_reason("spawn failed: no such file"),
            "Spawn failed: no such file."
        );
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(sentence("agent x exited."), "Agent x exited.");
        assert_eq!(sentence(""), "");
    }
}
